// SPDX-License-Identifier: MPL-2.0
//! FilesWindow preview, dialog and menu rendering.

use crate::render::icon_vcenter;
use super::*;

impl FilesWindow {
    #[allow(clippy::too_many_arguments)]
    pub fn draw_preview(
        &self,
        scene: &mut Scene,
        sheet: Rect,
        regions: &mut Vec<(Rect, Hit)>,
        look: &LookConfig,
        theme: &ThemePalette,
        layout: &mut LayoutInfo,
        suppress_text: bool,
        hover_anim: &HashMap<Hit, f32>,
        press_anim: &HashMap<Hit, f32>,
    ) {
        let av = |map: &HashMap<Hit, f32>, hit: &Hit| map.get(hit).copied().unwrap_or(0.0);
        let scale = (look.dp(100.) / 100.).clamp(0.7, 1.5).min(self.target.logical_w as f32 / 540.);
        let dp = |v: f32| v * scale;
        let rgb = |v: [u8; 3]| {
            [
                v[0] as f32 / 255.,
                v[1] as f32 / 255.,
                v[2] as f32 / 255.,
                1.,
            ]
        };
        let ink = rgb(theme.on_surface);
        let dim = rgb(theme.on_surface_variant);
        let accent = rgb(theme.primary);
        let accent_container = rgb(theme.primary_container);
        let on_accent_container = rgb(theme.on_primary_container);
        let high = rgb(theme.surface_container_high);
        let highest = rgb(theme.surface_container_highest);
        let alpha = look.files_background_alpha();
        let panel_fill = with_alpha(rgb(theme.surface_container), (alpha * 0.88).clamp(0.25, 1.0));
        if sheet.w <= 1.0 || sheet.h <= 1.0 {
            return;
        }
        scene.round_rect(sheet.x, sheet.y, sheet.w, sheet.h, dp(24.), panel_fill);
        regions.push((sheet, Hit::DialogCard));
        let margin = dp(14.);
        let inner_x = sheet.x + margin;
        let inner_w = (sheet.w - margin * 2.0).max(dp(40.));
        let selected = self.selected_entries();
        let tab = self.active_tab();
        let (title, subtitle, rows, image, text, glyph_name, kind) = if selected.len() > 1 {
            let files = selected.iter().filter(|e| !e.folder).count();
            let folders = selected.len() - files;
            let bytes: u64 = selected.iter().map(|e| e.bytes).sum();
            (
                format!("{} items", selected.len()),
                "Selected".to_owned(),
                vec![
                    (
                        "Items".to_owned(),
                        format!("{files} files, {folders} folders"),
                    ),
                    ("Size".to_owned(), format_size(bytes)),
                ],
                None,
                None,
                "folder",
                "many",
            )
        } else if selected.len() == 1 {
            let entry = &selected[0];
            let data = self.preview.data.as_ref().filter(|data| {
                matches!(&self.preview.subject, Some(PreviewSubject::One(path)) if path == &entry.path)
                    && if entry.folder {
                        data.is_dir
                    } else {
                        data.asset.is_some() || data.text.is_some() || data.error.is_some()
                    }
            });
            let mut rows = vec![("Kind".to_owned(), kind_label(category(entry)).to_owned())];
            if entry.folder {
                if let Some((files, dirs, more)) = data.and_then(|data| data.folder_counts) {
                    let mut text = if files + dirs == 0 {
                        "Empty".to_owned()
                    } else if files > 0 && dirs > 0 {
                        format!("{dirs} folders, {files} files")
                    } else if dirs > 0 {
                        format!("{dirs} folder{}", if dirs == 1 { "" } else { "s" })
                    } else {
                        format!("{files} file{}", if files == 1 { "" } else { "s" })
                    };
                    if more {
                        text.push_str(" or more");
                    }
                    rows.push(("Contains".to_owned(), text));
                }
            } else {
                rows.push(("Size".to_owned(), format_size(entry.bytes)));
            }
            if let Some((w, h)) = data.and_then(|data| data.image_dims) {
                rows.push(("Dimensions".to_owned(), format!("{w} × {h}")));
            }
            if !entry.modified_text.is_empty() {
                rows.push(("Modified".to_owned(), entry.modified_text.clone()));
            }
            rows.push(("Path".to_owned(), entry.path.to_string_lossy().into_owned()));
            let cat = category(entry);
            let kind = if entry.folder {
                "folder"
            } else if let Some(data) = data {
                if data.asset.is_some() {
                    "image"
                } else if data.text.is_some() {
                    "text"
                } else {
                    "file"
                }
            } else if cat == Category::Image {
                "image"
            } else if cat == Category::Text {
                "text"
            } else {
                "file"
            };
            (
                entry.name.clone(),
                String::new(),
                rows,
                data.and_then(|data| data.asset.clone()),
                data.and_then(|data| data.text.clone()),
                glyph(cat),
                kind,
            )
        } else if let Some(tab) = tab {
            let path = tab.path().to_path_buf();
            let data = self.preview.data.as_ref().filter(|data| {
                matches!(&self.preview.subject, Some(PreviewSubject::Folder(subject)) if subject == &path)
                    && data.is_dir
            });
            let mut rows = Vec::new();
            if let Some((files, dirs, more)) = data.and_then(|data| data.folder_counts) {
                let mut text = if files + dirs == 0 {
                    "Empty".to_owned()
                } else if files > 0 && dirs > 0 {
                    format!("{dirs} folders, {files} files")
                } else if dirs > 0 {
                    format!("{dirs} folder{}", if dirs == 1 { "" } else { "s" })
                } else {
                    format!("{files} file{}", if files == 1 { "" } else { "s" })
                };
                if more {
                    text.push_str(" or more");
                }
                rows.push(("Contains".to_owned(), text));
            }
            if let Ok(meta) = fs::metadata(&path) {
                if let Ok(modified) = meta.modified() {
                    rows.push(("Modified".to_owned(), format_modified(modified)));
                }
            }
            rows.push(("Path".to_owned(), path.to_string_lossy().into_owned()));
            (
                path_title(&path, &self.home),
                "This folder".to_owned(),
                rows,
                None,
                None,
                if path == Path::new("/") { "hard_drive" } else { "folder" },
                "folder",
            )
        } else {
            (
                "Nothing to preview".to_owned(),
                "Pick something to see it here".to_owned(),
                Vec::new(),
                None,
                None,
                "preview",
                "none",
            )
        };
        let hero_h = if kind == "text" {
            (inner_w * 1.05).min((sheet.h - dp(150.)).max(dp(90.)))
        } else {
            (inner_w * 0.72).min((sheet.h - dp(150.)).max(dp(90.)))
        };
        let hero = Rect {
            x: inner_x,
            y: sheet.y + margin,
            w: inner_w,
            h: hero_h.max(dp(80.)),
        };
        scene.round_rect(
            hero.x,
            hero.y,
            hero.w,
            hero.h,
            dp(18.),
            with_alpha(high, (alpha * 0.9).clamp(0.3, 1.0)),
        );
        if !suppress_text {
            if let Some(asset) = image {
                let pad = dp(8.);
                let box_w = (hero.w - pad * 2.0).max(1.0);
                let box_h = (hero.h - pad * 2.0).max(1.0);
                let iw = asset.width as f32;
                let ih = asset.height as f32;
                let scale_fit = (box_w / iw).min(box_h / ih).max(0.01);
                let fw = iw * scale_fit;
                let fh = ih * scale_fit;
                scene.image_rounded(
                    hero.cx() - fw * 0.5,
                    hero.cy() - fh * 0.5,
                    fw,
                    fh,
                    dp(10.),
                    asset,
                    1.0,
                );
            } else if let Some(text) = text {
                let font = dp(11.);
                let line_h = font * 1.32;
                let max_lines = ((hero.h - dp(16.)) / line_h).floor().max(0.0) as usize;
                let lines: Vec<String> = text
                    .lines()
                    .take(max_lines)
                    .map(|line| ellipsize(line, hero.w - dp(16.), font))
                    .collect();
                if lines.is_empty() {
                    scene.text(
                        hero.x + dp(10.),
                        text_vcenter(hero.y + dp(20.), font),
                        "(empty file)",
                        font,
                        400,
                        dim,
                        FontFamily::Mono,
                    );
                } else {
                    for (line_index, line) in lines.iter().enumerate() {
                        scene.text(
                            hero.x + dp(10.),
                            hero.y + dp(9.) + line_index as f32 * line_h,
                            line,
                            font,
                            400,
                            with_alpha(ink, 0.88),
                            FontFamily::Mono,
                        );
                    }
                }
            } else {
                scene.text_anchored(
                    hero.cx(),
                    icon_vcenter(hero.cy(), (hero.h * 0.5).min(dp(96.))),
                    glyph_name,
                    (hero.h * 0.5).min(dp(96.)),
                    400,
                    accent,
                    FontFamily::Icons,
                    TextAnchor::Center,
                );
            }
            let text_top = hero.bottom() + dp(12.);
            let title_size = dp(15.);
            let shown_title = ellipsize(&title, inner_w, title_size);
            scene.text(
                inner_x,
                text_vcenter(text_top + title_size * 0.5, title_size),
                shown_title,
                title_size,
                600,
                ink,
                FontFamily::Sans,
            );
            let mut y = text_top + title_size + dp(4.);
            if !subtitle.is_empty() {
                let size = dp(12.5);
                let shown = ellipsize(&subtitle, inner_w, size);
                scene.text(
                    inner_x,
                    text_vcenter(y + size * 0.5, size),
                    shown,
                    size,
                    450,
                    dim,
                    FontFamily::Sans,
                );
                y += size + dp(10.);
            }
            let label_size = dp(11.);
            let value_size = dp(12.5);
            let row_gap = dp(7.);
            for (label_text, value_text) in &rows {
                let row_h = label_size + value_size + dp(3.);
                if y + row_h > sheet.bottom() - dp(44.) {
                    break;
                }
                let shown_label = ellipsize(label_text, inner_w, label_size);
                scene.text(
                    inner_x,
                    text_vcenter(y + label_size * 0.5, label_size),
                    shown_label,
                    label_size,
                    500,
                    dim,
                    FontFamily::Sans,
                );
                y += label_size + dp(1.);
                let shown_value = ellipsize(value_text, inner_w, value_size);
                scene.text(
                    inner_x,
                    text_vcenter(y + value_size * 0.5, value_size),
                    shown_value,
                    value_size,
                    450,
                    ink,
                    FontFamily::Sans,
                );
                y += value_size + row_gap;
            }
            // Action buttons at the bottom of the sheet.
            let button_h = dp(30.);
            let button_y = sheet.bottom() - margin - button_h;
            if button_y > y + dp(4.) {
                let open_rect = Rect {
                    x: inner_x,
                    y: button_y,
                    w: dp(76.),
                    h: button_h,
                };
                let props_rect = Rect {
                    x: open_rect.right() + dp(8.),
                    y: button_y,
                    w: dp(104.),
                    h: button_h,
                };
                let has_selection = !selected.is_empty();
                if has_selection {
                    scene.round_rect(
                        open_rect.x,
                        open_rect.y,
                        open_rect.w,
                        open_rect.h,
                        dp(15.),
                        accent_container,
                    );
                }
                let hit = Hit::PreviewOpen;
                let ht = if has_selection { av(hover_anim, &hit) } else { 0.0 };
                if ht > 0.01 {
                    scene.round_rect(
                        open_rect.x,
                        open_rect.y,
                        open_rect.w,
                        open_rect.h,
                        dp(15.),
                        with_alpha(highest, 0.6 * ht),
                    );
                }
                if has_selection {
                    scene.text_anchored(
                        open_rect.cx(),
                        text_vcenter(open_rect.cy(), dp(13.)),
                        "Open",
                        dp(13.),
                        600,
                        on_accent_container,
                        FontFamily::Sans,
                        TextAnchor::Center,
                    );
                    regions.push((open_rect, Hit::PreviewOpen));
                }
                let hit = Hit::PreviewProperties;
                let ht = av(hover_anim, &hit);
                scene.round_rect(
                    props_rect.x,
                    props_rect.y,
                    props_rect.w,
                    props_rect.h,
                    dp(15.),
                    with_alpha(highest, 0.45 + 0.5 * ht),
                );
                scene.text_anchored(
                    props_rect.cx(),
                    text_vcenter(props_rect.cy(), dp(13.)),
                    "Properties",
                    dp(13.),
                    600,
                    accent,
                    FontFamily::Sans,
                    TextAnchor::Center,
                );
                regions.push((props_rect, Hit::PreviewProperties));
            }
        }
        let _ = press_anim;
        let _ = layout;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_dialog(
        &self,
        scene: &mut Scene,
        dialog: &Dialog,
        w: f32,
        h: f32,
        regions: &mut Vec<(Rect, Hit)>,
        look: &LookConfig,
        theme: &ThemePalette,
        modal_t: f32,
        hover_anim: &HashMap<Hit, f32>,
        press_anim: &HashMap<Hit, f32>,
    ) {
        let av = |map: &HashMap<Hit, f32>, hit: &Hit| map.get(hit).copied().unwrap_or(0.0);
        let scale = (look.dp(100.) / 100.).clamp(0.7, 1.5).min(w / 540.);
        let dp = |v: f32| v * scale;
        let rgb = |v: [u8; 3]| {
            [
                v[0] as f32 / 255.,
                v[1] as f32 / 255.,
                v[2] as f32 / 255.,
                1.,
            ]
        };
        let ink = rgb(theme.on_surface);
        let dim = rgb(theme.on_surface_variant);
        let accent = rgb(theme.primary);
        let accent_container = rgb(theme.primary_container);
        let on_accent_container = rgb(theme.on_primary_container);
        let error = rgb(theme.error);
        let error_container = rgb(theme.error_container);
        let on_error_container = rgb(theme.on_error_container);
        let high = rgb(theme.surface_container_high);
        let highest = rgb(theme.surface_container_highest);
        let outline = rgb(theme.outline_variant);
        let max_w = (w - dp(48.)).max(dp(200.));
        let card_w = max_w.min(if matches!(dialog.kind, DialogKind::Properties) {
            dp(480.)
        } else {
            dp(430.)
        });
        let pad = dp(22.);
        let title_size = dp(17.);
        let title = ellipsize(&dialog.title, card_w - pad * 2.0, title_size);
        let body_size = dp(13.);
        let body_lines = if dialog.text.is_empty() {
            Vec::new()
        } else {
            wrap_text(&dialog.text, card_w - pad * 2.0, body_size, 4)
        };
        let row_label_size = dp(11.);
        let row_value_size = dp(12.5);
        let max_rows = if matches!(dialog.kind, DialogKind::Properties) {
            let available = (h - dp(48.) - pad * 2.0 - dp(150.)).max(dp(40.));
            let row_h = row_label_size + row_value_size + dp(9.);
            ((available / row_h).floor() as usize).min(dialog.rows.len())
        } else {
            0
        };
        let row_h = row_label_size + row_value_size + dp(9.);
        let mut card_h = pad * 2.0 + title_size + dp(6.) + body_lines.len() as f32 * body_size * 1.3;
        if !dialog.text.is_empty() && !body_lines.is_empty() {
            card_h += dp(8.);
        }
        card_h += max_rows as f32 * row_h + dp(8.) + dp(36.);
        card_h = card_h.min(h - dp(32.));
        let card = Rect {
            x: (w - card_w) * 0.5,
            y: ((h - card_h) * 0.5).max(dp(12.)),
            w: card_w,
            h: card_h,
        };
        let scale_in = 0.96 + 0.04 * modal_t;
        let draw_card = Rect {
            x: card.cx() - card.w * scale_in * 0.5,
            y: card.cy() - card.h * scale_in * 0.5,
            w: card.w * scale_in,
            h: card.h * scale_in,
        };
        scene.round_rect(draw_card.x, draw_card.y, draw_card.w, draw_card.h, dp(26.), high);
        scene.round_rect(draw_card.x + 1.0, draw_card.y + 1.0, draw_card.w - 2.0, draw_card.h - 2.0, dp(25.), [0.0; 4]);
        let _ = outline;
        regions.push((draw_card, Hit::DialogCard));
        let x = card.x + pad;
        let mut y = card.y + pad;
        scene.text(
            x,
            text_vcenter(y + title_size * 0.5, title_size),
            title,
            title_size,
            600,
            ink,
            FontFamily::Sans,
        );
        y += title_size + dp(8.);
        for line in body_lines.iter().take(4) {
            scene.text(
                x,
                text_vcenter(y + body_size * 0.5, body_size),
                ellipsize(line, card_w - pad * 2.0, body_size),
                body_size,
                450,
                dim,
                FontFamily::Sans,
            );
            y += body_size * 1.3;
        }
        if matches!(dialog.kind, DialogKind::Properties) {
            y += dp(4.);
            for (label_text, value_text) in dialog.rows.iter().take(max_rows) {
                let shown_label = ellipsize(label_text, card_w - pad * 2.0, row_label_size);
                scene.text(
                    x,
                    text_vcenter(y + row_label_size * 0.5, row_label_size),
                    shown_label,
                    row_label_size,
                    500,
                    dim,
                    FontFamily::Sans,
                );
                y += row_label_size + dp(1.);
                let shown_value = ellipsize(value_text, card_w - pad * 2.0, row_value_size);
                scene.text(
                    x,
                    text_vcenter(y + row_value_size * 0.5, row_value_size),
                    shown_value,
                    row_value_size,
                    450,
                    ink,
                    FontFamily::Sans,
                );
                y += row_value_size + dp(8.);
            }
        }
        let button_h = dp(34.);
        let button_y = card.bottom() - pad - button_h;
        let mut bx = card.right() - pad;
        for (index, button) in dialog.buttons.iter().enumerate().rev() {
            let bw = (text_width_estimate(&button.label, dp(13.)) + dp(28.)).max(dp(64.));
            bx -= bw;
            let rect = Rect {
                x: bx,
                y: button_y,
                w: bw,
                h: button_h,
            };
            let hit = Hit::DialogChoice(index);
            let ht = av(hover_anim, &hit);
            let pt = av(press_anim, &hit);
            if button.primary {
                scene.round_rect(
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    button_h * 0.5,
                    if button.danger {
                        error_container
                    } else {
                        accent_container
                    },
                );
            } else if ht > 0.01 {
                scene.round_rect(
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    button_h * 0.5,
                    with_alpha(highest, 0.75 * ht),
                );
            }
            if pt > 0.01 {
                scene.round_rect(
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    button_h * 0.5,
                    with_alpha(accent, 0.14 * pt),
                );
            }
            let text_color = if button.primary {
                if button.danger {
                    on_error_container
                } else {
                    on_accent_container
                }
            } else if button.danger {
                error
            } else {
                accent
            };
            scene.text_anchored(
                rect.cx(),
                text_vcenter(rect.cy(), dp(13.)),
                &button.label,
                dp(13.),
                600,
                text_color,
                FontFamily::Sans,
                TextAnchor::Center,
            );
            regions.push((rect, hit));
            bx -= dp(8.);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_menu(
        &self,
        scene: &mut Scene,
        menu: &Menu,
        w: f32,
        h: f32,
        regions: &mut Vec<(Rect, Hit)>,
        look: &LookConfig,
        theme: &ThemePalette,
        modal_t: f32,
        hover_anim: &HashMap<Hit, f32>,
        press_anim: &HashMap<Hit, f32>,
    ) {
        let av = |map: &HashMap<Hit, f32>, hit: &Hit| map.get(hit).copied().unwrap_or(0.0);
        let scale = (look.dp(100.) / 100.).clamp(0.7, 1.5).min(w / 540.);
        let dp = |v: f32| v * scale;
        let rgb = |v: [u8; 3]| {
            [
                v[0] as f32 / 255.,
                v[1] as f32 / 255.,
                v[2] as f32 / 255.,
                1.,
            ]
        };
        let ink = rgb(theme.on_surface);
        let dim = rgb(theme.on_surface_variant);
        let accent = rgb(theme.primary);
        let error = rgb(theme.error);
        let high = rgb(theme.surface_container_high);
        let highest = rgb(theme.surface_container_highest);
        let outline = rgb(theme.outline_variant);
        let row_h = dp(34.);
        let sep_h = dp(9.);
        let pad = dp(6.);
        let heading_size = dp(12.5);
        let mut menu_w = dp(202.);
        for item in &menu.items {
            if item.sep {
                continue;
            }
            let extra = if item.hint.is_empty() { 0.0 } else { dp(68.) };
            let row = dp(48.) + text_width_estimate(&item.label, heading_size) + extra;
            menu_w = menu_w.max(row);
        }
        menu_w = menu_w.min(dp(300.)).min(w - dp(16.));
        let mut menu_h = pad * 2.0;
        for item in &menu.items {
            menu_h += if item.sep { sep_h } else { row_h };
        }
        let x = menu.x.min(w - menu_w - dp(8.)).max(dp(8.));
        let y = if menu.y + menu_h > h - dp(8.) {
            (menu.y - menu_h).max(dp(8.))
        } else {
            menu.y
        };
        let card = Rect {
            x,
            y,
            w: menu_w,
            h: menu_h,
        };
        scene.round_rect(card.x, card.y, card.w, card.h, dp(18.), high);
        scene.outlined_round_rect(card.x, card.y, card.w, card.h, dp(18.), 1.0, [0.0; 4], with_alpha(outline, 0.8));
        regions.push((card, Hit::MenuCard));
        let mut row_y = card.y + pad;
        for (index, item) in menu.items.iter().enumerate() {
            if item.sep {
                scene.round_rect(
                    card.x + dp(10.),
                    row_y + sep_h * 0.5,
                    card.w - dp(20.),
                    1.0,
                    0.5,
                    with_alpha(outline, 0.55),
                );
                row_y += sep_h;
                continue;
            }
            let rect = Rect {
                x: card.x + dp(4.),
                y: row_y,
                w: card.w - dp(8.),
                h: row_h,
            };
            let hit = Hit::MenuRow(index);
            let focused = menu.focus == Some(index);
            let ht = if item.disabled { 0.0 } else { av(hover_anim, &hit) };
            if focused || ht > 0.01 {
                scene.round_rect(
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    dp(12.),
                    with_alpha(highest, if focused { 0.9 } else { 0.6 * ht }),
                );
            }
            let pt = if item.disabled { 0.0 } else { av(press_anim, &hit) };
            if pt > 0.01 {
                scene.round_rect(
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    dp(12.),
                    with_alpha(accent, 0.14 * pt),
                );
            }
            let text_color = if item.disabled {
                with_alpha(dim, 0.4)
            } else if item.danger {
                error
            } else {
                ink
            };
            let icon_color = if item.disabled {
                with_alpha(dim, 0.4)
            } else if item.checked {
                accent
            } else if item.danger {
                error
            } else {
                dim
            };
            scene.text_anchored(
                rect.x + dp(18.),
                icon_vcenter(rect.cy(), dp(17.)),
                if item.checked && !item.icon.is_empty() {
                    item.icon
                } else if item.icon.is_empty() {
                    "check"
                } else {
                    item.icon
                },
                dp(17.),
                400,
                icon_color,
                FontFamily::Icons,
                TextAnchor::Center,
            );
            let label_x = rect.x + dp(36.);
            let label_w = (rect.w - dp(44.)).max(dp(20.));
            let shown = ellipsize(&item.label, label_w, heading_size);
            scene.text(
                label_x,
                text_vcenter(rect.cy(), heading_size),
                shown,
                heading_size,
                if item.danger { 550 } else { 500 },
                text_color,
                FontFamily::Sans,
            );
            if !item.hint.is_empty() {
                scene.text_anchored(
                    rect.right() - dp(10.),
                    text_vcenter(rect.cy(), dp(11.)),
                    item.hint,
                    dp(11.),
                    450,
                    with_alpha(dim, 0.75),
                    FontFamily::Mono,
                    TextAnchor::End,
                );
            }
            if !item.disabled {
                regions.push((rect, hit));
            }
            let _ = modal_t;
            row_y += row_h;
        }
    }

}
