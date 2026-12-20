// SPDX-License-Identifier: MPL-2.0
//! FilesWindow path-bar, sidebar and hint rendering.

use crate::render::icon_vcenter;
use super::*;

impl FilesWindow {
    #[allow(clippy::too_many_arguments)]
    pub fn draw_path_bar(
        &self,
        scene: &mut Scene,
        rect: Rect,
        regions: &mut Vec<(Rect, Hit)>,
        nav_path: &Path,
        look: &LookConfig,
        theme: &ThemePalette,
        hover_anim: &HashMap<Hit, f32>,
        press_anim: &HashMap<Hit, f32>,
    ) {
        let av = |map: &HashMap<Hit, f32>, hit: &Hit| map.get(hit).copied().unwrap_or(0.0);
        let w = self.target.logical_w as f32;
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
        let highest = rgb(theme.surface_container_highest);
        let alpha = look.files_background_alpha();
        let bg = with_alpha(rgb(theme.surface_container_high), (alpha * 0.86).clamp(0.32, 1.0));
        let drop_target = self
            .drag
            .as_ref()
            .and_then(|_| self.hover.as_ref())
            .and_then(|hit| self.drop_target_for_hit(Some(hit)));
        scene.round_rect(rect.x, rect.y, rect.w, rect.h, rect.h * 0.5, bg);
        regions.push((rect, Hit::PathBar));
        let draw_icon = |scene: &mut Scene, cx: f32, cy: f32, name: &str, size: f32, color| {
            scene.text_anchored(
                cx,
                icon_vcenter(cy, size),
                name,
                size,
                400,
                color,
                FontFamily::Icons,
                TextAnchor::Center,
            );
        };
        let clear_rect = Rect {
            x: rect.right() - dp(30.),
            y: rect.cy() - dp(12.),
            w: dp(24.),
            h: dp(24.),
        };
        let draw_clear = |scene: &mut Scene, regions: &mut Vec<(Rect, Hit)>| {
            let hit = Hit::EditClear;
            let ht = av(hover_anim, &hit);
            if ht > 0.01 {
                scene.round_rect(
                    clear_rect.x,
                    clear_rect.y,
                    clear_rect.w,
                    clear_rect.h,
                    dp(12.),
                    with_alpha(highest, 0.8 * ht),
                );
            }
            draw_icon(
                scene,
                clear_rect.cx(),
                clear_rect.cy(),
                "close",
                dp(14.),
                dim,
            );
            regions.push((clear_rect, hit));
        };
        if let Some(edit) = &self.bar_edit {
            scene.outlined_round_rect(
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                rect.h * 0.5,
                dp(1.5),
                [0.0; 4],
                accent,
            );
            draw_icon(
                scene,
                rect.x + dp(21.),
                rect.cy(),
                if edit.mode == EditMode::Path {
                    "folder_open"
                } else {
                    "search"
                },
                dp(18.),
                accent,
            );
            let text_x = rect.x + dp(40.);
            let text_w = (rect.w - dp(54.) - if edit.text.is_empty() { 0.0 } else { dp(28.) }).max(dp(20.));
            let font = dp(14.);
            let (shown, color) = if edit.text.is_empty() {
                (
                    ellipsize(
                        if edit.mode == EditMode::Path {
                            "Go to a folder…"
                        } else {
                            "Filter this folder…"
                        },
                        text_w,
                        font,
                    ),
                    with_alpha(dim, 0.65),
                )
            } else {
                (ellipsize_left(&edit.text, text_w, font), ink)
            };
            scene.text(
                text_x,
                text_vcenter(rect.cy(), font),
                shown.clone(),
                font,
                500,
                color,
                FontFamily::Sans,
            );
            let cursor_offset = if edit.text.is_empty() {
                0.0
            } else {
                text_width_estimate(&shown, font).min(text_w)
            };
            let cursor_x = (text_x + cursor_offset + dp(1.)).min(text_x + text_w);
            scene.round_rect(
                cursor_x,
                rect.cy() - dp(8.),
                dp(1.5),
                dp(16.),
                dp(0.75),
                accent,
            );
            if !edit.text.is_empty() {
                draw_clear(scene, regions);
            }
        } else if let Some(tab) = self.active_tab() {
            if !tab.query.is_empty() {
                draw_icon(
                    scene,
                    rect.x + dp(21.),
                    rect.cy(),
                    "search",
                    dp(18.),
                    accent,
                );
                let text_x = rect.x + dp(40.);
                let text_w = (rect.w - dp(82.)).max(dp(20.));
                let font = dp(14.);
                let text = ellipsize(&format!("Filter: {}", tab.query), text_w, font);
                scene.text(
                    text_x,
                    text_vcenter(rect.cy(), font),
                    text,
                    font,
                    500,
                    ink,
                    FontFamily::Sans,
                );
                draw_clear(scene, regions);
            } else {
                draw_icon(
                    scene,
                    rect.x + dp(21.),
                    rect.cy(),
                    if nav_path == Path::new("/") {
                        "hard_drive"
                    } else {
                        "folder"
                    },
                    dp(18.),
                    accent,
                );
                let mut crumbs: Vec<(String, &'static str, PathBuf)> = Vec::new();
                if let Ok(rest) = nav_path.strip_prefix(&self.home) {
                    crumbs.push(("Home".into(), "home", self.home.clone()));
                    let mut acc = self.home.clone();
                    for component in rest.components() {
                        acc.push(component.as_os_str());
                        let label = component.as_os_str().to_string_lossy().into_owned();
                        if !label.is_empty() {
                            crumbs.push((label, "", acc.clone()));
                        }
                    }
                } else {
                    crumbs.push(("File system".into(), "hard_drive", PathBuf::from("/")));
                    let mut acc = PathBuf::from("/");
                    for component in nav_path.components() {
                        if matches!(component, std::path::Component::RootDir) {
                            continue;
                        }
                        acc.push(component.as_os_str());
                        let label = component.as_os_str().to_string_lossy().into_owned();
                        crumbs.push((label, "", acc.clone()));
                    }
                }
                let area_x = rect.x + dp(38.);
                let area_w = (rect.w - dp(48.)).max(dp(20.));
                let font = dp(13.);
                let widths: Vec<f32> = crumbs
                    .iter()
                    .map(|(label, glyph_name, _)| {
                        dp(18.)
                            + if glyph_name.is_empty() { 0.0 } else { dp(20.) }
                            + text_width_estimate(label, font)
                    })
                    .collect();
                let chevron_w = dp(14.);
                let mut total: f32 = widths.iter().sum::<f32>()
                    + chevron_w * crumbs.len().saturating_sub(1) as f32;
                let mut start = 0usize;
                while start + 1 < crumbs.len() && total > area_w {
                    total -= widths[start] + chevron_w;
                    start += 1;
                }
                let mut x = area_x;
                if start > 0 {
                    scene.text(
                        x,
                        text_vcenter(rect.cy(), font),
                        "…",
                        font,
                        500,
                        dim,
                        FontFamily::Sans,
                    );
                    x += dp(16.);
                }
                for index in start..crumbs.len() {
                    let (label, glyph_name, path) = &crumbs[index];
                    if index > start {
                        draw_icon(
                            scene,
                            x + chevron_w * 0.5,
                            rect.cy(),
                            "chevron_right",
                            dp(13.),
                            dim,
                        );
                        x += chevron_w;
                    }
                    let width = widths[index];
                    let crumb_rect = Rect {
                        x,
                        y: rect.y + dp(4.),
                        w: width.max(dp(20.)),
                        h: rect.h - dp(8.),
                    };
                    let last = index + 1 == crumbs.len();
                    let hit = Hit::Crumb(path.clone());
                    if last {
                        scene.round_rect(
                            crumb_rect.x,
                            crumb_rect.y,
                            crumb_rect.w,
                            crumb_rect.h,
                            crumb_rect.h * 0.5,
                            with_alpha(highest, 0.55),
                        );
                    }
                    let ht = av(hover_anim, &hit);
                    if ht > 0.01 {
                        scene.round_rect(
                            crumb_rect.x,
                            crumb_rect.y,
                            crumb_rect.w,
                            crumb_rect.h,
                            crumb_rect.h * 0.5,
                            with_alpha(accent, 0.2 * ht),
                        );
                    }
                    let pt = av(press_anim, &hit);
                    if pt > 0.01 {
                        scene.round_rect(
                            crumb_rect.x,
                            crumb_rect.y,
                            crumb_rect.w,
                            crumb_rect.h,
                            crumb_rect.h * 0.5,
                            with_alpha(accent, 0.14 * pt),
                        );
                    }
                    if drop_target.as_ref() == Some(path) {
                        scene.outlined_round_rect(
                            crumb_rect.x,
                            crumb_rect.y,
                            crumb_rect.w,
                            crumb_rect.h,
                            crumb_rect.h * 0.5,
                            dp(1.5),
                            with_alpha(accent, 0.14),
                            accent,
                        );
                    }
                    let mut text_x = x + dp(9.);
                    if !glyph_name.is_empty() {
                        draw_icon(
                            scene,
                            x + dp(19.),
                            rect.cy(),
                            glyph_name,
                            dp(16.),
                            if last { ink } else { dim },
                        );
                        text_x = x + dp(29.);
                    }
                    let max_text = (crumb_rect.right() - dp(7.) - text_x).max(dp(10.));
                    let shown = ellipsize(label, max_text, font);
                    scene.text(
                        text_x,
                        text_vcenter(rect.cy(), font),
                        shown,
                        font,
                        if last { 600 } else { 500 },
                        if last { ink } else { dim },
                        FontFamily::Sans,
                    );
                    regions.push((crumb_rect, hit));
                    x += width;
                }
            }
        }
        let _ = press_anim;
    }

    pub fn modifiers_copy_hint(&self) -> bool {
        self.current_modifiers.ctrl
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_sidebar(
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
        regions.push((sheet, Hit::SidebarBackground));

        let places: Vec<(String, &'static str, PathBuf)> = self
            .places
            .iter()
            .map(|(name, icon, path)| (name.clone(), *icon, path.clone()))
            .collect();
        let mut bookmark_rows = Vec::new();
        for (label, path) in &self.bookmarks {
            if places.iter().any(|(_, _, place)| place == path) {
                continue;
            }
            bookmark_rows.push((label.clone(), "bookmark", path.clone()));
        }
        let mount_rows: Vec<(String, &'static str, PathBuf)> = self
            .mounts
            .iter()
            .map(|(label, path)| (label.clone(), "hard_drive", path.clone()))
            .collect();
        let network_rows: Vec<(String, &'static str, PathBuf)> = self
            .network
            .iter()
            .map(|(label, path)| (label.clone(), "lan", path.clone()))
            .collect();
        let sections: [(&str, Vec<(String, &'static str, PathBuf)>, &str); 4] = [
            ("Places", places, "No places"),
            ("Bookmarks", bookmark_rows, "No bookmarks"),
            ("Mounts", mount_rows, "No mounted drives"),
            ("Network", network_rows, "No network locations"),
        ];
        let drop_target = self
            .drag
            .as_ref()
            .and_then(|_| self.hover.as_ref())
            .and_then(|hit| self.drop_target_for_hit(Some(hit)));
        let current = self.current_path();
        let hover = self.hover.clone();
        let pressed = self.pressed.clone();
        let mut y = sheet.y + dp(8.) - self.sidebar_scroll;
        let clip_top = sheet.y;
        let clip_bottom = sheet.bottom();
        let row_h = dp(38.);
        let heading_h = dp(26.);
        for (section_index, (title, rows, empty_text)) in sections.iter().enumerate() {
            let heading_rect = Rect {
                x: sheet.x + dp(6.),
                y,
                w: (sheet.w - dp(12.)).max(0.0),
                h: heading_h,
            };
            let visible = heading_rect.y >= clip_top - 0.01 && heading_rect.bottom() <= clip_bottom + 0.01;
            if visible {
                let hit = Hit::Section(section_index);
                let h = av(hover_anim, &hit);
                if h > 0.01 && !suppress_text {
                    scene.round_rect(
                        heading_rect.x,
                        heading_rect.y,
                        heading_rect.w,
                        heading_rect.h,
                        dp(10.),
                        with_alpha(highest, 0.5 * h),
                    );
                }
                if !suppress_text {
                    scene.text_anchored(
                        heading_rect.x + dp(10.),
                        icon_vcenter(heading_rect.cy(), dp(13.)),
                        if self.sections_open[section_index] {
                            "expand_more"
                        } else {
                            "chevron_right"
                        },
                        dp(13.),
                        400,
                        dim,
                        FontFamily::Icons,
                        TextAnchor::Center,
                    );
                    let size = dp(12.);
                    let text = ellipsize(title, heading_rect.w - dp(36.), size);
                    scene.text(
                        heading_rect.x + dp(26.),
                        text_vcenter(heading_rect.cy(), size),
                        text,
                        size,
                        600,
                        dim,
                        FontFamily::Sans,
                    );
                }
                regions.push((heading_rect, Hit::Section(section_index)));
            }
            y += heading_h;
            let open = self.sections_open[section_index];
            if !open {
                continue;
            }
            if rows.is_empty() {
                let hint_rect = Rect {
                    x: sheet.x + dp(8.),
                    y,
                    w: (sheet.w - dp(16.)).max(0.0),
                    h: dp(26.),
                };
                if hint_rect.y >= clip_top && hint_rect.bottom() <= clip_bottom && !suppress_text {
                    let size = dp(11.5);
                    let text = ellipsize(empty_text, hint_rect.w - dp(20.), size);
                    scene.text(
                        hint_rect.x + dp(22.),
                        text_vcenter(hint_rect.y + dp(14.), size),
                        text,
                        size,
                        450,
                        with_alpha(dim, 0.7),
                        FontFamily::Sans,
                    );
                }
                y += dp(26.);
                continue;
            }
            for (label, glyph_name, path) in rows {
                let rect = Rect {
                    x: sheet.x + dp(6.),
                    y,
                    w: (sheet.w - dp(12.)).max(0.0),
                    h: row_h,
                };
                if rect.y >= clip_top - 0.01 && rect.bottom() <= clip_bottom + 0.01 {
                    let hit = Hit::Place(path.clone());
                    let active = *path == current;
                    let sel_t = if active { 1.0 } else { 0.0 };
                    if active {
                        scene.round_rect(
                            rect.x,
                            rect.y + dp(1.),
                            rect.w,
                            rect.h - dp(2.),
                            (rect.h - dp(2.)) * 0.5,
                            with_alpha(accent_container, 0.95),
                        );
                    }
                    let ht = av(hover_anim, &hit);
                    if ht > 0.01 && !active {
                        scene.round_rect(
                            rect.x,
                            rect.y + dp(1.),
                            rect.w,
                            rect.h - dp(2.),
                            (rect.h - dp(2.)) * 0.5,
                            with_alpha(highest, 0.6 * ht),
                        );
                    }
                    let pt = av(press_anim, &hit);
                    if pt > 0.01 {
                        scene.round_rect(
                            rect.x,
                            rect.y + dp(1.),
                            rect.w,
                            rect.h - dp(2.),
                            (rect.h - dp(2.)) * 0.5,
                            with_alpha(accent, 0.16 * pt),
                        );
                    }
                    if drop_target.as_ref() == Some(path) {
                        scene.outlined_round_rect(
                            rect.x,
                            rect.y + dp(1.),
                            rect.w,
                            rect.h - dp(2.),
                            (rect.h - dp(2.)) * 0.5,
                            dp(2.),
                            with_alpha(accent, 0.16),
                            accent,
                        );
                    }
                    if !suppress_text {
                        let color = mix_rgb(if active { accent } else { dim }, on_accent_container, sel_t * 0.85);
                        scene.text_anchored(
                            rect.x + dp(24.),
                            icon_vcenter(rect.cy(), dp(19.)),
                            *glyph_name,
                            dp(19.),
                            400,
                            color,
                            FontFamily::Icons,
                            TextAnchor::Center,
                        );
                        let text_size = dp(13.5);
                        let text_color = mix_rgb(ink, on_accent_container, sel_t * 0.85);
                        let text = ellipsize(label, rect.w - dp(52.), text_size);
                        scene.text(
                            rect.x + dp(42.),
                            text_vcenter(rect.cy(), text_size),
                            text,
                            text_size,
                            if active { 600 } else { 500 },
                            text_color,
                            FontFamily::Sans,
                        );
                    }
                    regions.push((rect, hit));
                }
                y += row_h;
            }
            y += dp(4.);
        }
        layout.sidebar_content_h = (y + self.sidebar_scroll - sheet.y).max(0.0);
        if layout.sidebar_content_h > sheet.h + 1.0 {
            let frac = (sheet.h / layout.sidebar_content_h).clamp(0.05, 1.0);
            let thumb_h = (sheet.h * frac).max(dp(28.));
            let max_scroll = layout.sidebar_content_h - sheet.h;
            let t = (self.sidebar_scroll / max_scroll.max(0.0001)).clamp(0.0, 1.0);
            let thumb_y = sheet.y + (sheet.h - thumb_h) * t;
            scene.round_rect(
                sheet.right() - dp(6.),
                thumb_y,
                dp(3.),
                thumb_h,
                dp(1.5),
                with_alpha(dim, 0.4),
            );
        }
        let _ = hover;
        let _ = pressed;
        let _ = high;
    }
}
