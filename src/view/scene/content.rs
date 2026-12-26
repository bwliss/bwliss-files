// SPDX-License-Identifier: MPL-2.0
//! FilesWindow preview pane, modal dialog and context menu rendering.

use super::*;
use crate::render::icon_vcenter;

impl FilesWindow {
    #[allow(clippy::too_many_arguments)]
    pub fn draw_preview(
        &self,
        scene: &mut Scene,
        sheet: Rect,
        regions: &mut Vec<(Rect, Hit)>,
        look: &LookConfig,
        theme: &ThemePalette,
        _layout: &mut LayoutInfo,
        hover_anim: &HashMap<Hit, f32>,
        _press_anim: &HashMap<Hit, f32>,
    ) {
        if sheet.w <= 1.0 || sheet.h <= 1.0 {
            return;
        }
        let style = files_ui_style(theme, look, self.target.logical_w as f32);
        let dp = |v: f32| style.dp(v);
        let av = |map: &HashMap<Hit, f32>, hit: &Hit| map.get(hit).copied().unwrap_or(0.0);
        regions.push((sheet, Hit::DialogCard));
        let selected = self.selected_entries();
        let tab = self.active_tab();
        let mut row_labels: Vec<&'static str> = Vec::new();
        let mut row_values: Vec<String> = Vec::new();
        let mut stack_icons: Vec<&'static str> = Vec::new();
        let mut text_lines: Vec<String> = Vec::new();
        let (title, subtitle, image, text, glyph_name, kind): (
            String,
            String,
            Option<std::sync::Arc<glint::icons::IconAsset>>,
            Option<String>,
            &'static str,
            &'static str,
        ) = if selected.len() > 1 {
            let files = selected.iter().filter(|e| !e.folder).count();
            let folders = selected.len() - files;
            let bytes: u64 = selected.iter().map(|e| e.bytes).sum();
            row_labels.push("Items");
            row_values.push(format!("{files} files, {folders} folders"));
            row_labels.push("Size");
            row_values.push(format_size(bytes));
            stack_icons = selected
                .iter()
                .take(3)
                .map(|e| glyph(category(e)))
                .collect();
            (
                format!("{} items", selected.len()),
                "Selected".to_owned(),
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
            row_labels.push("Kind");
            row_values.push(kind_label(category(entry)).to_owned());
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
                    row_labels.push("Contains");
                    row_values.push(text);
                }
            } else {
                row_labels.push("Size");
                row_values.push(format_size(entry.bytes));
            }
            if let Some((w, h)) = data.and_then(|data| data.image_dims) {
                row_labels.push("Dimensions");
                row_values.push(format!("{w} × {h}"));
            }
            if !entry.modified_text.is_empty() {
                row_labels.push("Modified");
                row_values.push(entry.modified_text.clone());
            }
            row_labels.push("Path");
            row_values.push(entry.path.to_string_lossy().into_owned());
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
                row_labels.push("Contains");
                row_values.push(text);
            }
            if let Ok(meta) = fs::metadata(&path) {
                if let Ok(modified) = meta.modified() {
                    row_labels.push("Modified");
                    row_values.push(format_modified(modified));
                }
            }
            row_labels.push("Path");
            row_values.push(path.to_string_lossy().into_owned());
            (
                path_title(&path, &self.home),
                "This folder".to_owned(),
                None,
                None,
                if path == Path::new("/") {
                    "hard_drive"
                } else {
                    "folder"
                },
                "folder",
            )
        } else {
            (
                "Nothing to preview".to_owned(),
                "Pick something to see it here".to_owned(),
                None,
                None,
                "preview",
                "none",
            )
        };
        if kind == "text" {
            if let Some(text) = text.as_deref() {
                let margin = dp(14.0);
                let inner_w = (sheet.w - margin * 2.0).max(dp(40.0));
                let hero_h = (inner_w * 1.02)
                    .min((sheet.h - dp(160.0)).max(dp(96.0)))
                    .max(dp(84.0));
                let font = dp(11.0);
                let line_h = font * 1.35;
                let max_lines = ((hero_h - dp(18.0)) / line_h).floor().max(0.0) as usize;
                text_lines = wrap_mono_text(text, inner_w - dp(24.0), font, max_lines);
            }
        }
        let rows: Vec<glint::files_ui::PreviewRow<'_>> = row_labels
            .iter()
            .zip(row_values.iter())
            .map(|(label, value)| glint::files_ui::PreviewRow {
                label,
                value: value.as_str(),
            })
            .collect();
        let preview_kind = match kind {
            "text" => glint::files_ui::PreviewKind::Text,
            "image" => glint::files_ui::PreviewKind::Image,
            "many" => glint::files_ui::PreviewKind::Many,
            _ => glint::files_ui::PreviewKind::Icon,
        };
        let model = glint::files_ui::PreviewModel {
            title: &title,
            subtitle: &subtitle,
            rows: &rows,
            kind: preview_kind,
            image,
            text_lines: &text_lines,
            icon: glyph_name,
            stack_icons: &stack_icons,
            show_open: self.chooser.is_none(),
        };
        let painted = glint::files_ui::paint_preview_pane(
            scene,
            sheet,
            &model,
            &style,
            av(hover_anim, &Hit::PreviewOpen),
            av(hover_anim, &Hit::PreviewProperties),
        );
        if let Some(rect) = painted.open {
            regions.push((rect, Hit::PreviewOpen));
        }
        if let Some(rect) = painted.properties {
            regions.push((rect, Hit::PreviewProperties));
        }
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
    ) -> (Rect, f32) {
        if matches!(dialog.kind, DialogKind::OpenWith) {
            return self.draw_open_with_dialog(
                scene, dialog, w, h, regions, look, theme, modal_t, hover_anim, press_anim,
            );
        }
        if matches!(dialog.kind, DialogKind::NameFolder) {
            return self
                .draw_name_folder_dialog(scene, dialog, w, h, regions, look, theme, modal_t);
        }
        let style = files_ui_style(theme, look, w);
        let av = |map: &HashMap<Hit, f32>, hit: &Hit| map.get(hit).copied().unwrap_or(0.0);
        let rows: Vec<glint::files_ui::PreviewRow<'_>> = dialog
            .rows
            .iter()
            .map(|(label, value)| glint::files_ui::PreviewRow {
                label: label.as_str(),
                value: value.as_str(),
            })
            .collect();
        let buttons: Vec<glint::files_ui::DialogButtonSpec<'_>> = dialog
            .buttons
            .iter()
            .map(|button| glint::files_ui::DialogButtonSpec {
                label: button.label.as_str(),
                primary: button.primary,
                danger: button.danger,
            })
            .collect();
        let hover = dialog
            .buttons
            .iter()
            .enumerate()
            .find(|(index, _)| av(hover_anim, &Hit::DialogChoice(*index)) > 0.01)
            .map(|(index, _)| index);
        let press = dialog
            .buttons
            .iter()
            .enumerate()
            .find(|(index, _)| av(press_anim, &Hit::DialogChoice(*index)) > 0.01)
            .map(|(index, _)| index);
        let model = glint::files_ui::FileDialogModel {
            title: dialog.title.as_str(),
            text: dialog.text.as_str(),
            rows: &rows,
            buttons: &buttons,
            show_rows: matches!(dialog.kind, DialogKind::Properties),
        };
        let painted =
            glint::files_ui::paint_file_dialog(scene, w, h, &model, &style, modal_t, hover, press);
        regions.push((painted.card, Hit::DialogCard));
        for (index, rect) in painted.buttons.into_iter().enumerate() {
            regions.push((rect, Hit::DialogChoice(index)));
        }
        (painted.card, style.rad(26.0))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_open_with_dialog(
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
    ) -> (Rect, f32) {
        let Some(data) = dialog.open_with.as_ref() else {
            return (Rect::new(0.0, 0.0, 0.0, 0.0), 0.0);
        };
        let style = files_ui_style(theme, look, w);
        let dp = |v: f32| style.dp(v);
        let apps: Vec<glint::modal::OpenWithApp<'_>> = data
            .apps
            .iter()
            .map(|app| glint::modal::OpenWithApp {
                id: app.app.id.as_str(),
                name: app.app.name.as_str(),
                icon: app.icon.clone(),
                glyph: app.glyph,
                default: app.default,
            })
            .collect();
        let hover_row = match &self.hover {
            Some(Hit::OpenWithRow(index)) => Some(*index),
            _ => None,
        };
        let av = |map: &HashMap<Hit, f32>, hit: &Hit| map.get(hit).copied().unwrap_or(0.0);
        let state = glint::modal::OpenWithState {
            picked: data.picked,
            always: data.always,
            hover: hover_row,
            hover_always: self.hover == Some(Hit::OpenWithAlways),
            hover_confirm: self.hover == Some(Hit::DialogChoice(1)),
            hover_cancel: self.hover == Some(Hit::DialogChoice(0)),
            pick_pos: data.pick_pos,
            always_t: data.always_t,
            hover_t: hover_row
                .map(|index| av(hover_anim, &Hit::OpenWithRow(index)))
                .unwrap_or(0.0),
            scroll_rows: data.scroll_rows,
            scrollbar_hover_t: av(hover_anim, &Hit::OpenWithScrollbar),
            scrollbar_press_t: av(press_anim, &Hit::OpenWithScrollbar),
        };
        let always_label = {
            let app_name = data
                .apps
                .get(data.picked)
                .map(|app| app.app.name.as_str())
                .unwrap_or("");
            if app_name.is_empty() {
                String::new()
            } else {
                let ext = data
                    .paths
                    .first()
                    .and_then(|path| path.extension())
                    .map(|e| format!(".{}", e.to_string_lossy()))
                    .unwrap_or_else(|| data.mime.clone());
                format!("Always use {app_name} for {ext}")
            }
        };
        let ostyle = glint::modal::OpenWithStyle {
            modal: glint::modal::ModalDialogStyle {
                radius: style.rad(28.0),
                glass_alpha: look.glass_alpha.clamp(0.0, 1.0),
                // The window overlay already paints the dim scrim.
                scrim_alpha: 0.0,
                elevation: glint::widgets::Elevation::Low,
                width: dp(420.0),
                pad: dp(24.0),
            },
            title_size: style.headline_small.0,
            subtitle_size: style.body_medium.0,
            row_size: role_size(look, TypeRole::BodyLarge).max(1.0),
            tag_size: style.label_small.0,
            always_size: style.body_medium.0,
            row_h: dp(48.0),
            icon_size: dp(28.0),
            max_visible: 4,
        };
        let painted = glint::modal::paint_open_with(
            scene,
            Rect::new(0.0, 0.0, w, h),
            &dialog.title,
            &dialog.text,
            &always_label,
            &apps,
            &state,
            &ostyle,
            theme,
            modal_t,
        );
        regions.push((painted.card, Hit::DialogCard));
        for (index, rect) in painted.rows.into_iter().enumerate() {
            regions.push((rect, Hit::OpenWithRow(index)));
        }
        if let Some(rect) = painted.always {
            regions.push((rect, Hit::OpenWithAlways));
        }
        if let Some(rect) = painted.scrollbar {
            regions.push((rect, Hit::OpenWithScrollbar));
        }
        if let Some(rect) = painted.cancel {
            regions.push((rect, Hit::DialogChoice(0)));
        }
        if let Some(rect) = painted.confirm {
            regions.push((rect, Hit::DialogChoice(1)));
        }
        (painted.card, ostyle.modal.radius)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_name_folder_dialog(
        &self,
        scene: &mut Scene,
        dialog: &Dialog,
        w: f32,
        h: f32,
        regions: &mut Vec<(Rect, Hit)>,
        look: &LookConfig,
        theme: &ThemePalette,
        modal_t: f32,
    ) -> (Rect, f32) {
        let Some(input) = dialog.name_input.as_ref() else {
            return (Rect::new(0.0, 0.0, 0.0, 0.0), 0.0);
        };
        let style = files_ui_style(theme, look, w);
        let dp = |v: f32| style.dp(v);
        let taken: Vec<String> = self
            .active_tab()
            .map(|tab| tab.entries.iter().map(|e| e.name.clone()).collect())
            .unwrap_or_default();
        let problem = dialog.name_problem(&taken);
        let problem_visible = !problem.is_empty() && problem.trim() == problem;
        let title_size = style.headline_small.0;
        let field_h = dp(52.0);
        let problem_h = if problem_visible { dp(20.0) } else { 0.0 };
        let pad = dp(24.0);
        let content_h =
            pad + title_size * 1.32 + dp(16.0) + field_h + problem_h + dp(16.0) + dp(40.0) + pad;
        let mstyle = glint::modal::ModalDialogStyle {
            radius: style.rad(28.0),
            glass_alpha: look.glass_alpha.clamp(0.0, 1.0),
            scrim_alpha: 0.0,
            elevation: glint::widgets::Elevation::Low,
            width: dp(420.0),
            pad,
        };
        let card = glint::modal::modal_card_rect(Rect::new(0.0, 0.0, w, h), content_h, &mstyle);
        let scale = 0.94 + 0.06 * modal_t;
        glint::modal::paint_modal_card(scene, card, theme, &mstyle, modal_t, scale);
        regions.push((card, Hit::DialogCard));
        let x = card.x + pad;
        let inner_w = (card.w - pad * 2.0).max(1.0);
        let mut y = card.y + pad;
        let shown_title = glint::desktop_widgets::fit_text(&dialog.title, title_size, 650, inner_w);
        scene.text(
            x,
            text_vcenter(y + title_size * 0.66, title_size),
            shown_title,
            title_size,
            650,
            with_alpha(style.ink(), modal_t),
            FontFamily::Sans,
        );
        y += title_size * 1.32 + dp(16.0);
        let field_rect = Rect::new(x, y, inner_w, field_h);
        regions.push((field_rect, Hit::DialogInput));
        let font = style.body_medium;
        let field_style = glint::field::TextFieldStyle {
            background: with_alpha(style.highest(), modal_t),
            border: if problem_visible {
                with_alpha(style.error(), modal_t)
            } else {
                with_alpha(style.accent(), modal_t)
            },
            border_width: 1.5,
            radius: field_h * 0.5,
            font_size: font.0,
            weight: font.1,
            pad_x: dp(16.0),
            leading_icon: None,
            trailing_icon: None,
            icon_size: font.0 * 1.25,
            icon_gap: dp(8.0),
            enabled: true,
        };
        let colors = glint::field::TextFieldColors {
            text: with_alpha(style.ink(), modal_t),
            placeholder: with_alpha(style.dim(), modal_t),
            selection: with_alpha(style.accent(), 0.35 * modal_t),
            caret: with_alpha(style.accent(), modal_t),
            leading: with_alpha(style.dim(), modal_t),
            trailing: with_alpha(style.dim(), modal_t),
        };
        let spec = glint::field::TextFieldSpec {
            text: &input.text,
            cursor: input.cursor,
            anchor: input.anchor,
            placeholder: "",
            caret_visible: widgets::caret_blink_visible(self.caret_elapsed),
        };
        glint::field::paint_text_field(scene, field_rect, &spec, &field_style, &colors);
        y += field_h;
        if problem_visible {
            let shown = glint::desktop_widgets::fit_text(
                &problem,
                style.body_small.0,
                style.body_small.1,
                inner_w,
            );
            scene.text(
                x,
                text_vcenter(y + problem_h * 0.5, style.body_small.0),
                shown,
                style.body_small.0,
                style.body_small.1,
                with_alpha(style.error(), modal_t),
                FontFamily::Sans,
            );
        }
        y += problem_h + dp(16.0);
        let btn_h = dp(40.0);
        let confirm_w = dp(104.0);
        let cancel_w = dp(88.0);
        let confirm = Rect::new(card.right() - pad - confirm_w, y, confirm_w, btn_h);
        let cancel = Rect::new(confirm.x - dp(8.0) - cancel_w, y, cancel_w, btn_h);
        let tint_theme = *theme;
        glint::widgets::button(
            scene,
            cancel,
            "Cancel",
            &tint_theme,
            glint::widgets::ButtonVariant::Text,
            glint::widgets::ControlState {
                hovered: self.hover == Some(Hit::DialogChoice(0)),
                pressed: self.pressed == Some(Hit::DialogChoice(0)),
                focused: false,
                disabled: false,
            },
            1.0,
        );
        glint::widgets::button(
            scene,
            confirm,
            "Create",
            &tint_theme,
            glint::widgets::ButtonVariant::Filled,
            glint::widgets::ControlState {
                hovered: self.hover == Some(Hit::DialogChoice(1)),
                pressed: self.pressed == Some(Hit::DialogChoice(1)),
                focused: false,
                disabled: !problem.is_empty(),
            },
            1.0,
        );
        regions.push((cancel, Hit::DialogChoice(0)));
        regions.push((confirm, Hit::DialogChoice(1)));
        (card, mstyle.radius)
    }

    pub fn draw_menu(
        &self,
        scene: &mut Scene,
        menu: &Menu,
        w: f32,
        h: f32,
        regions: &mut Vec<(Rect, Hit)>,
        look: &LookConfig,
        theme: &ThemePalette,
        menu_t: f32,
        hover_anim: &HashMap<Hit, f32>,
        press_anim: &HashMap<Hit, f32>,
    ) {
        let av = |map: &HashMap<Hit, f32>, hit: &Hit| map.get(hit).copied().unwrap_or(0.0);
        let scale = (look.dp(100.) / 100.).clamp(0.7, 1.5).min(w / 540.);
        let dp = |v: f32| v * scale;
        // Corner-scaled radius for card-sized radii (v >= 8), through the
        // local scale so the narrow-window cap still applies.
        let rad = |v: f32| {
            if v >= 8.0 {
                dp(v) * look.corner_scale
            } else {
                dp(v)
            }
        };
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
        let highest = rgb(theme.surface_container_highest);
        let outline = rgb(theme.outline_variant);
        let row_h = dp(36.);
        let sep_h = dp(9.);
        let pad = dp(6.);
        let heading_size = role_size(look, TypeRole::LabelLarge);
        let mut menu_w = dp(212.);
        for item in &menu.items {
            if item.sep {
                continue;
            }
            let extra = if item.hint.is_empty() {
                0.0
            } else {
                text_width_estimate(item.hint, role_size(look, TypeRole::BodySmall)) + dp(28.)
            };
            let row = dp(52.) + text_width_estimate(&item.label, heading_size) + extra;
            menu_w = menu_w.max(row);
        }
        menu_w = menu_w.min(dp(330.)).min(w - dp(16.));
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
        let t = menu_t.clamp(0.0, 1.0);
        let (_, scale) = self.menu_enter.transform();
        let unscaled = Rect::new(x, y, menu_w, menu_h);
        let card = widgets::menu_scaled_rect(unscaled, (x, y), scale);
        if t > 0.0005 {
            widgets::shadow(scene, card, dp(16.), Elevation::Medium, theme);
            widgets::menu_card(scene, card, t, theme);
        }
        regions.push((unscaled, Hit::MenuCard));
        let mut row_y = card.y + pad;
        for (index, item) in menu.items.iter().enumerate() {
            if item.sep {
                scene.round_rect(
                    card.x + dp(12.),
                    row_y + sep_h * 0.5,
                    card.w - dp(24.),
                    1.0,
                    0.5,
                    with_alpha(outline, 0.42 * t),
                );
                row_y += sep_h;
                continue;
            }
            let rect = Rect {
                x: card.x + dp(6.),
                y: row_y,
                w: card.w - dp(12.),
                h: row_h,
            };
            let hit = Hit::MenuRow(index);
            let focused = menu.focus == Some(index);
            let ht = if item.disabled {
                0.0
            } else {
                av(hover_anim, &hit)
            };
            if focused || ht > 0.01 {
                scene.round_rect(
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    rad(10.),
                    with_alpha(
                        if item.danger { error } else { highest },
                        (if focused { 0.9 } else { 0.72 * ht })
                            * if item.danger { 0.22 } else { 1.0 }
                            * t,
                    ),
                );
            }
            let pt = if item.disabled {
                0.0
            } else {
                av(press_anim, &hit)
            };
            if pt > 0.01 {
                scene.round_rect(
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    rad(10.),
                    with_alpha(accent, 0.14 * pt * t),
                );
            }
            let text_color = if item.disabled {
                with_alpha(dim, 0.38 * t)
            } else if item.danger {
                with_alpha(error, t)
            } else {
                with_alpha(ink, t)
            };
            let icon_color = if item.disabled {
                with_alpha(dim, 0.38 * t)
            } else if item.checked {
                with_alpha(accent, t)
            } else if item.danger {
                with_alpha(error, t)
            } else {
                with_alpha(dim, t)
            };
            scene.text_anchored(
                rect.x + dp(18.),
                icon_vcenter(rect.cy(), dp(18.)),
                if item.checked && !item.icon.is_empty() {
                    item.icon
                } else if item.icon.is_empty() {
                    "check"
                } else {
                    item.icon
                },
                dp(18.),
                400,
                icon_color,
                FontFamily::Icons,
                TextAnchor::Center,
            );
            let label_x = rect.x + dp(38.);
            let hint_reserve = if item.hint.is_empty() {
                0.0
            } else {
                text_width_estimate(item.hint, role_size(look, TypeRole::BodySmall)) + dp(18.)
            };
            let label_w = (rect.w - dp(48.) - hint_reserve).max(dp(20.));
            let shown = ellipsize(&item.label, label_w, heading_size);
            scene.text(
                label_x,
                text_vcenter(rect.cy(), heading_size),
                shown,
                heading_size,
                role_weight(TypeRole::LabelLarge),
                text_color,
                FontFamily::Sans,
            );
            if !item.hint.is_empty() {
                scene.text_anchored(
                    rect.right() - dp(10.),
                    text_vcenter(rect.cy(), role_size(look, TypeRole::BodySmall)),
                    item.hint,
                    role_size(look, TypeRole::BodySmall),
                    role_weight(TypeRole::BodySmall),
                    with_alpha(dim, secondary_alpha(theme, 0.72) * t),
                    FontFamily::Sans,
                    TextAnchor::End,
                );
            }
            if !item.disabled {
                regions.push((rect, hit));
            }
            row_y += row_h;
        }
    }
}
