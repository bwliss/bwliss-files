// SPDX-License-Identifier: MPL-2.0
//! FilesWindow top-level scene composition and rendering.

use crate::render::icon_vcenter;
use super::*;

impl FilesWindow {
    pub fn scene(&mut self, theme: &ThemePalette, look: &LookConfig) -> Scene {
        let rgb = |v: [u8; 3]| {
            [
                v[0] as f32 / 255.,
                v[1] as f32 / 255.,
                v[2] as f32 / 255.,
                1.,
            ]
        };
        let alpha = look.files_background_alpha();
        let mut clear = rgb(theme.surface_container_low);
        clear[3] = alpha;
        let mut scene = Scene::new(clear);
        let w = self.target.logical_w as f32;
        let h = self.target.logical_h as f32;
        let scale = (look.dp(100.) / 100.).clamp(0.7, 1.5).min(w / 540.);
        let dp = |v: f32| v * scale;
        let ink = rgb(theme.on_surface);
        let dim = rgb(theme.on_surface_variant);
        let accent = rgb(theme.primary);
        let accent_container = rgb(theme.primary_container);
        let on_accent_container = rgb(theme.on_primary_container);
        let surface = rgb(theme.surface);
        let high = rgb(theme.surface_container_high);
        let highest = rgb(theme.surface_container_highest);
        let error = rgb(theme.error);
        let secondary_container = rgb(theme.secondary_container);
        let panel_alpha = (alpha * 0.62).clamp(0.12, 1.0);
        let panel_fill = with_alpha(surface, panel_alpha);
        let high_fill = with_alpha(high, (alpha * 0.85).clamp(0.28, 1.0));

        let hover_anim = &self.hover_anim;
        let press_anim = &self.press_anim;
        let select_anim = &self.select_anim;
        let av = |map: &HashMap<Hit, f32>, hit: &Hit| map.get(hit).copied().unwrap_or(0.0);
        let nav_path = self.current_path();
        let narrow = w < dp(700.);
        let top_h = dp(58.);
        let tab_h = dp(34.);
        let dock_w = if narrow { 0.0 } else { self.dock_w.clamp(0.0, dp(240.)) };
        let drawer_w = if narrow && self.drawer_open {
            self.dock_w.clamp(0.0, w * 0.82)
        } else {
            0.0
        };
        let preview_w = if narrow { 0.0 } else { self.preview_w.max(0.0) };
        let chooser_h = if self.chooser { dp(58.) } else { 0.0 };
        let content_x = if narrow {
            dp(12.)
        } else {
            dock_w.max(dp(12.))
        };
        let content_right = w - dp(12.) - preview_w;
        let content_y = top_h + tab_h + dp(4.);
        let content_bottom = h - chooser_h - dp(10.);
        let content = Rect {
            x: content_x,
            y: content_y,
            w: (content_right - content_x).max(dp(80.)),
            h: (content_bottom - content_y).max(dp(60.)),
        };
        let overlay_open = self.dialog.is_some() || self.menu.is_some();
        let drawer_overlay = narrow && drawer_w > 0.5;
        let suppress_content = overlay_open || drawer_overlay;

        let mut regions: Vec<(Rect, Hit)> = Vec::new();
        let mut visible_items: Vec<(usize, Rect)> = Vec::new();
        let mut layout = LayoutInfo {
            row_h: dp(ROW_H),
            ..LayoutInfo::default()
        };
        let rounded = |scene: &mut Scene, rect: Rect, radius: f32, fill: [f32; 4]| {
            if rect.w > 0.0 && rect.h > 0.0 && fill[3] > 0.0 {
                scene.round_rect(rect.x, rect.y, rect.w, rect.h, radius, fill);
            }
        };
        let icon = |scene: &mut Scene, cx: f32, cy: f32, name: &str, size: f32, color: [f32; 4]| {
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
        let label = |scene: &mut Scene,
                     x: f32,
                     cy: f32,
                     text: &str,
                     width: f32,
                     color: [f32; 4],
                     size_base: f32,
                     weight: u16| {
            let size = dp(size_base);
            let fitted = ellipsize(text, width, size);
            scene.text(
                x,
                text_vcenter(cy, size),
                fitted,
                size,
                weight,
                color,
                FontFamily::Sans,
            );
        };
        let label_right = |scene: &mut Scene,
                           right: f32,
                           cy: f32,
                           text: &str,
                           width: f32,
                           color: [f32; 4],
                           size_base: f32,
                           weight: u16,
                           family: FontFamily| {
            let size = dp(size_base);
            let fitted = ellipsize(text, width, size);
            scene.text_anchored(
                right,
                text_vcenter(cy, size),
                fitted,
                size,
                weight,
                color,
                family,
                TextAnchor::End,
            );
        };
        let hover_fill_button = |scene: &mut Scene,
                                 rect: Rect,
                                 hit: &Hit,
                                 active: bool,
                                 enabled: bool,
                                 regions: &mut Vec<(Rect, Hit)>| {
            let radius = rect.h * 0.5;
            if active {
                rounded(
                    scene,
                    rect,
                    radius,
                    with_alpha(secondary_container, if enabled { 0.95 } else { 0.4 }),
                );
            }
            let ht = av(hover_anim, hit);
            if enabled && ht > 0.01 {
                rounded(
                    scene,
                    rect,
                    radius,
                    with_alpha(highest, 0.9 * ht),
                );
            }
            let pt = av(press_anim, hit);
            if enabled && pt > 0.01 {
                rounded(
                    scene,
                    rect,
                    radius,
                    with_alpha(theme_primary(theme), 0.35 * pt),
                );
            }
            if enabled {
                regions.push((rect, hit.clone()));
            }
        };

        // ---- Top bar
        let cy = top_h * 0.5;
        let btn = dp(38.);
        let toggle_rect = Rect {
            x: dp(12.),
            y: cy - btn * 0.5,
            w: btn,
            h: btn,
        };
        hover_fill_button(
            &mut scene,
            toggle_rect,
            &Hit::SidebarToggle,
            if narrow { self.drawer_open } else { self.prefs.sidebar },
            true,
            &mut regions,
        );
        icon(
            &mut scene,
            toggle_rect.cx(),
            toggle_rect.cy(),
            "menu",
            dp(21.),
            if narrow && self.drawer_open {
                accent
            } else {
                dim
            },
        );
        let nav_x = if !narrow && dock_w > dp(70.) {
            (dock_w - dp(10.) - (btn * 3.0 + dp(4.))).max(dp(56.))
        } else {
            dp(56.)
        };
        let mut nav_x_cur = nav_x;
        for (hit, glyph_name, enabled) in [
            (Hit::Back, "arrow_back", self.active_tab().is_some_and(|tab| tab.current > 0)),
            (
                Hit::Forward,
                "arrow_forward",
                self.active_tab()
                    .is_some_and(|tab| tab.current + 1 < tab.history.len()),
            ),
            (
                Hit::Up,
                "arrow_upward",
                self.active_tab().is_some_and(|tab| {
                    tab.path().parent().is_some_and(|parent| parent != tab.path())
                }),
            ),
        ] {
            let rect = Rect {
                x: nav_x_cur,
                y: cy - btn * 0.5,
                w: btn,
                h: btn,
            };
            hover_fill_button(&mut scene, rect, &hit, false, true, &mut regions);
            icon(
                &mut scene,
                rect.cx(),
                rect.cy(),
                glyph_name,
                dp(21.),
                if enabled { dim } else { with_alpha(dim, 0.35) },
            );
            nav_x_cur += btn + dp(2.);
        }

        let has_selection = self
            .active_tab()
            .is_some_and(|tab| !tab.selected.is_empty());
        let mut tools: Vec<(Hit, &'static str, bool, bool)> = Vec::new();
        if narrow {
            tools.push((
                Hit::ViewMode,
                if self.prefs.grid { "view_list" } else { "grid_view" },
                self.prefs.grid,
                true,
            ));
            tools.push((Hit::More, "more_vert", false, true));
        } else {
            tools.push((Hit::Preview, "preview", self.prefs.preview, true));
            tools.push((
                Hit::ViewMode,
                if self.prefs.grid { "view_list" } else { "grid_view" },
                self.prefs.grid,
                true,
            ));
            tools.push((Hit::SortButton, "sort", false, true));
            tools.push((Hit::Refresh, "refresh", false, true));
            tools.push((Hit::Hidden, "visibility", self.prefs.hidden, true));
            tools.push((Hit::NewFolder, "create_new_folder", false, !self.chooser));
            tools.push((Hit::TrashSelected, "delete", false, has_selection));
        }
        let tool_gap = dp(2.);
        let tools_total = tools.len() as f32 * (btn + tool_gap) - tool_gap;
        let mut tools_x = (w - dp(12.) - tools_total).max(dp(60.));
        let tools_left = tools_x;
        for (hit, glyph_name, active, enabled) in tools.iter() {
            let rect = Rect {
                x: tools_x,
                y: cy - btn * 0.5,
                w: btn,
                h: btn,
            };
            hover_fill_button(&mut scene, rect, hit, *active, *enabled, &mut regions);
            if matches!(hit, Hit::More) {
                layout.more = Some(rect);
            }
            let color = if !*enabled {
                with_alpha(dim, 0.35)
            } else if *active {
                accent
            } else {
                dim
            };
            icon(&mut scene, rect.cx(), rect.cy(), glyph_name, dp(21.), color);
            tools_x += btn + tool_gap;
        }
        let _ = tools_left;

        let path_rect = Rect {
            x: nav_x_cur + dp(4.),
            y: cy - dp(20.),
            w: (tools_left - dp(8.) - (nav_x_cur + dp(4.))).max(dp(48.)),
            h: dp(40.),
        };
        self.draw_path_bar(
            &mut scene,
            path_rect,
            &mut regions,
            &nav_path,
            look,
            theme,
            &hover_anim,
            &press_anim,
        );

        // ---- Tabs strip
        let tab_strip_x = content_x;
        let tab_strip_w = (w - dp(12.) - tab_strip_x).max(dp(80.));
        let chip_h = dp(30.);
        let chip_y = top_h + dp(1.);
        let chip_gap = dp(5.);
        let tab_count = self.tabs.len().max(1);
        let available = (tab_strip_w - dp(38.)).max(dp(60.));
        let chip_base = ((available - chip_gap * (tab_count.saturating_sub(1)) as f32)
            / tab_count as f32)
            .clamp(dp(46.), dp(190.));
        let mut chip_rects: Vec<Rect> = Vec::new();
        let mut cx = tab_strip_x;
        for _index in 0..self.tabs.len() {
            let rect = Rect {
                x: cx,
                y: chip_y,
                w: chip_base.min(tab_strip_x + tab_strip_w - cx).max(0.0),
                h: chip_h,
            };
            chip_rects.push(rect);
            cx += chip_base + chip_gap;
        }
        let active_chip = chip_rects.get(self.active).copied();
        // Pill under the active chip uses the animated pill rect; chips draw
        // their labels afterwards.
        let mut tab_pill_rect = self.tab_pill;
        if let Some(active_rect) = active_chip {
            if !self.tab_pill_init {
                tab_pill_rect = active_rect;
            }
        }
        rounded(&mut scene, tab_pill_rect, chip_h * 0.5, high_fill);
        for (index, rect) in chip_rects.iter().enumerate() {
            let hit = Hit::Tab(index);
            let ht = av(hover_anim, &hit);
            if index != self.active && ht > 0.01 && !suppress_content {
                rounded(&mut scene, *rect, chip_h * 0.5, with_alpha(highest, 0.8 * ht));
            }
            if !suppress_content {
                let tab = &self.tabs[index];
                let title = path_title(tab.path(), &self.home);
                let title_width = (rect.w - dp(54.)).max(dp(10.));
                label(
                    &mut scene,
                    rect.x + dp(26.),
                    rect.cy(),
                    &title,
                    title_width,
                    if index == self.active { ink } else { dim },
                    12.5,
                    if index == self.active { 600 } else { 500 },
                );
                icon(
                    &mut scene,
                    rect.x + dp(13.),
                    rect.cy(),
                    if tab.path() == Path::new("/") {
                        "hard_drive"
                    } else if tab.path() == self.home {
                        "home"
                    } else {
                        "folder"
                    },
                    dp(16.),
                    if index == self.active { accent } else { dim },
                );
            }
            regions.push((*rect, hit));
            if rect.w > dp(72.) {
                let close_rect = Rect {
                    x: rect.right() - dp(26.),
                    y: rect.y + (rect.h - dp(24.)) * 0.5,
                    w: dp(24.),
                    h: dp(24.),
                };
                let close_hit = Hit::TabClose(index);
                let close_ht = av(hover_anim, &close_hit);
                if close_ht > 0.01 && !suppress_content {
                    rounded(&mut scene, close_rect, dp(12.), with_alpha(highest, 0.9 * close_ht));
                }
                if !suppress_content {
                    icon(
                        &mut scene,
                        close_rect.cx(),
                        close_rect.cy(),
                        "close",
                        dp(14.),
                        dim,
                    );
                }
                regions.push((close_rect, close_hit));
            }
        }
        let new_tab_rect = Rect {
            x: (cx + dp(2.)).min(tab_strip_x + tab_strip_w - dp(28.)),
            y: chip_y + dp(2.),
            w: dp(26.),
            h: dp(26.),
        };
        if self.chooser {
            layout.select_folder = Some(new_tab_rect);
        }
        let new_tab_hit = Hit::NewTab;
        let nt_hover = av(hover_anim, &new_tab_hit);
        if nt_hover > 0.01 && !suppress_content {
            rounded(&mut scene, new_tab_rect, dp(13.), with_alpha(highest, 0.8 * nt_hover));
        }
        if !suppress_content {
            icon(
                &mut scene,
                new_tab_rect.cx(),
                new_tab_rect.cy(),
                "add",
                dp(18.),
                dim,
            );
        }
        regions.push((new_tab_rect, new_tab_hit));
        layout.tabs = chip_rects;
        let mut pill_target = self.tab_pill_target;
        if let Some(active_rect) = active_chip {
            pill_target = Some(active_rect);
        }

        // ---- Content pane and items
        if content.w > 0.0 && content.h > 0.0 {
            rounded(&mut scene, content, dp(26.), panel_fill);
            regions.push((content, Hit::Background));
        }
        let status_h = dp(30.);
        let snack_reserved = if self.snack.is_some() { dp(44.) } else { 0.0 };
        let mut max_scroll_out = 0.0f32;
        let tabs_snapshot = self.active_tab();
        if let Some(tab) = tabs_snapshot {
            let entries = &tab.entries;
            let shown = &tab.shown;
            let inner_x = content.x + dp(12.);
            let inner_w = (content.w - dp(24.)).max(dp(60.));
            let inner_right = inner_x + inner_w;
            let view_top = content.y + dp(40.);
            let view_bottom = (content.bottom() - status_h - snack_reserved - dp(2.)).max(view_top + 4.);
            let view_h = (view_bottom - view_top).max(1.);
            let row_h = dp(ROW_H);
            let total_selected = tab.selected.clone();
            let drop_target = self.drag.as_ref().and_then(|_| {
                self.hover
                    .as_ref()
                    .and_then(|hit| self.drop_target_for_hit(Some(hit)))
            });

            if self.prefs.grid {
                let icon_px = dp(self.prefs.icon_size.clamp(32.0, 192.0));
                let min_w = (icon_px + dp(44.)).max(icon_px * 1.55);
                let cols = ((inner_w / min_w).floor() as usize).max(1);
                let cell_w = inner_w / cols as f32;
                let cell_h = icon_px + dp(56.);
                let rows = (shown.len() + cols - 1) / cols;
                let content_h = rows as f32 * cell_h;
                let max_scroll = (content_h - view_h).max(0.0);
                max_scroll_out = max_scroll;
                layout.grid_cols = cols;
                layout.cell_w = cell_w;
                layout.cell_h = cell_h;
                layout.row_h = cell_h;
                layout.viewport = Rect {
                    x: inner_x,
                    y: view_top,
                    w: inner_w,
                    h: view_h,
                };
                let scroll_y = tab.scroll_y.clamp(0.0, max_scroll);
                for slot in 0..shown.len() {
                    let i = shown[slot];
                    let Some(entry) = entries.get(i) else {
                        continue;
                    };
                    let col = slot % cols;
                    let row = slot / cols;
                    let cell = Rect {
                        x: inner_x + col as f32 * cell_w,
                        y: view_top + row as f32 * cell_h - scroll_y,
                        w: cell_w,
                        h: cell_h,
                    };
                    if cell.y < view_top - 0.01 || cell.bottom() > view_bottom + 0.01 {
                        continue;
                    }
                    visible_items.push((slot, cell));
                    let card = Rect {
                        x: cell.x + dp(4.),
                        y: cell.y + dp(3.),
                        w: (cell.w - dp(8.)).max(0.0),
                        h: (cell.h - dp(6.)).max(0.0),
                    };
                    let path = &entry.path;
                    let sel_t = select_anim.get(path).copied().unwrap_or(if total_selected.contains(&slot) { 1.0 } else { 0.0 });
                    let is_drop = drop_target.as_ref() == Some(&entry.path) && entry.folder;
                    rounded(
                        &mut scene,
                        card,
                        dp(18.),
                        with_alpha(accent_container, 0.95 * sel_t),
                    );
                    if is_drop {
                        scene.outlined_round_rect(
                            card.x,
                            card.y,
                            card.w,
                            card.h,
                            dp(18.),
                            dp(2.),
                            with_alpha(accent, 0.18),
                            accent,
                        );
                    }
                    let hit = Hit::Row(slot);
                    let ht = av(hover_anim, &hit);
                    if ht > 0.01 {
                        rounded(&mut scene, card, dp(18.), with_alpha(highest, 0.55 * ht));
                    }
                    let pt = av(press_anim, &hit);
                    let glyph_size = icon_px * (1.0 - 0.08 * pt);
                    let is_cut = self
                        .clipboard
                        .as_ref()
                        .is_some_and(|clip| clip.cut && clip.paths.contains(&entry.path));
                    let content_alpha = (if is_cut { 0.5 } else { 1.0 })
                        * (if entry.name.starts_with('.') { 0.68 } else { 1.0 });
                    let selected_color = mix_rgb(ink, on_accent_container, sel_t);
                    let color = with_alpha(
                        if entry.folder { accent } else { dim },
                        content_alpha,
                    );
                    icon(
                        &mut scene,
                        cell.cx(),
                        cell.y + dp(10.) + glyph_size * 0.5,
                        glyph(category(entry)),
                        glyph_size,
                        if sel_t > 0.4 {
                            with_alpha(selected_color, content_alpha)
                        } else {
                            color
                        },
                    );
                    let renaming = self
                        .rename
                        .as_ref()
                        .is_some_and(|edit| edit.index == slot);
                    if !suppress_content && !renaming {
                        let text_color = with_alpha(selected_color, content_alpha);
                        let name = ellipsize(&entry.name, card.w - dp(12.), dp(12.5));
                        scene.text_anchored(
                            cell.cx(),
                            text_vcenter(cell.bottom() - dp(17.), dp(12.5)),
                            name,
                            dp(12.5),
                            if sel_t > 0.4 { 600 } else { 500 },
                            text_color,
                            FontFamily::Sans,
                            TextAnchor::Center,
                        );
                    }
                    if let Some(edit) = self.rename.as_ref().filter(|_| renaming && !suppress_content) {
                        let edit_rect = Rect {
                            x: card.x + dp(8.),
                            y: cell.bottom() - dp(31.),
                            w: (card.w - dp(16.)).max(dp(40.)),
                            h: dp(25.),
                        };
                        scene.outlined_round_rect(
                            edit_rect.x,
                            edit_rect.y,
                            edit_rect.w,
                            edit_rect.h,
                            dp(8.),
                            dp(1.5),
                            with_alpha(surface, 0.98),
                            accent,
                        );
                        let font_size = dp(12.);
                        let shown_text = ellipsize_left(&edit.text, edit_rect.w - dp(10.), font_size);
                        scene.text_anchored(
                            edit_rect.cx(),
                            text_vcenter(edit_rect.cy(), font_size),
                            shown_text,
                            font_size,
                            500,
                            ink,
                            FontFamily::Sans,
                            TextAnchor::Center,
                        );
                        let _ = (edit, edit_rect);
                    }
                    regions.push((card, hit));
                }
                if shown.is_empty() && tab.pending.is_none() && tab.error.is_none() {
                    if !suppress_content {
                        icon(
                            &mut scene,
                            content.cx(),
                            content.y + content.h * 0.42,
                            if tab.query.is_empty() { "folder_open" } else { "search" },
                            dp(52.),
                            with_alpha(dim, 0.75),
                        );
                        label(
                            &mut scene,
                            content.cx() - dp(120.),
                            content.y + content.h * 0.42 + dp(48.),
                            if tab.query.is_empty() {
                                "This folder is empty"
                            } else {
                                "No matching files"
                            },
                            dp(240.),
                            dim,
                            14.,
                            500,
                        );
                    }
                }
            } else {
                let show_modified = inner_w >= dp(520.);
                let show_type = inner_w >= dp(300.);
                let col_size = dp(80.).min(inner_w * 0.22);
                let col_mod = if show_modified {
                    dp(128.).min(inner_w * 0.24)
                } else {
                    0.0
                };
                let col_type = if show_type {
                    dp(90.).min(inner_w * 0.2)
                } else {
                    0.0
                };
                let gap = dp(8.);
                let size_right = inner_right;
                let type_right = size_right - col_size - gap;
                let mod_right = type_right - if show_type { col_type + gap } else { 0.0 };
                let name_right = mod_right
                    - if show_modified { col_mod + gap } else { 0.0 };
                let text_x = inner_x + dp(38.);
                let name_width = (name_right - text_x - dp(4.)).max(dp(30.));
                let header_y = content.y + dp(4.);
                let header_h = dp(34.);
                let header_cy = header_y + header_h * 0.5;
                let sort_keys: Vec<(&str, f32, f32, SortKey)> = {
                    let mut cols = vec![
                        ("Name", text_x, name_width, SortKey::Name),
                        ("Size", size_right - dp(8.), col_size - dp(8.), SortKey::Size),
                    ];
                    if show_modified {
                        cols.push((
                            "Modified",
                            mod_right - dp(8.),
                            col_mod - dp(8.),
                            SortKey::Modified,
                        ));
                    }
                    if show_type {
                        cols.push(("Type", type_right - dp(6.), col_type - dp(6.), SortKey::Kind));
                    }
                    cols
                };
                for (title, col_x, col_w, key) in sort_keys {
                    let rect = Rect {
                        x: col_x - dp(4.),
                        y: header_y,
                        w: (col_w + dp(8.)).max(dp(20.)),
                        h: header_h,
                    };
                    let hit = Hit::Sort(key);
                    let ht = av(hover_anim, &hit);
                    if ht > 0.01 && !suppress_content {
                        rounded(&mut scene, rect, dp(10.), with_alpha(highest, 0.5 * ht));
                    }
                    let active = self.prefs.sort_key == key;
                    let arrow = if active {
                        if self.prefs.sort_desc {
                            " ↓"
                        } else {
                            " ↑"
                        }
                    } else {
                        ""
                    };
                    let text = format!("{title}{arrow}");
                    if key == SortKey::Size {
                        label_right(
                            &mut scene,
                            col_x,
                            header_cy,
                            &text,
                            col_w,
                            if active { accent } else { dim },
                            12.5,
                            600,
                            FontFamily::Sans,
                        );
                    } else {
                        label(
                            &mut scene,
                            col_x,
                            header_cy,
                            &text,
                            col_w,
                            if active { accent } else { dim },
                            12.5,
                            600,
                        );
                    }
                    regions.push((rect, hit));
                }
                let content_h = shown.len() as f32 * row_h;
                let max_scroll = (content_h - view_h).max(0.0);
                max_scroll_out = max_scroll;
                layout.row_h = row_h;
                layout.viewport = Rect {
                    x: inner_x,
                    y: view_top,
                    w: inner_w,
                    h: view_h,
                };
                let scroll_y = tab.scroll_y.clamp(0.0, max_scroll);
                for slot in 0..shown.len() {
                    let i = shown[slot];
                    let Some(entry) = entries.get(i) else {
                        continue;
                    };
                    let row = Rect {
                        x: content.x + dp(10.),
                        y: view_top + slot as f32 * row_h - scroll_y,
                        w: (content.w - dp(20.)).max(0.0),
                        h: row_h,
                    };
                    if row.y < view_top - 0.01 || row.bottom() > view_bottom + 0.01 {
                        continue;
                    }
                    visible_items.push((slot, row));
                    let plate = Rect {
                        x: row.x + dp(6.),
                        y: row.y + dp(1.),
                        w: (row.w - dp(12.)).max(0.0),
                        h: (row_h - dp(2.)).max(0.0),
                    };
                    let path = &entry.path;
                    let sel_t = select_anim.get(path).copied().unwrap_or(if total_selected.contains(&slot) { 1.0 } else { 0.0 });
                    let is_drop = drop_target.as_ref() == Some(&entry.path) && entry.folder;
                    let plate_y = plate.cy() - plate.h * (0.97 + 0.03 * sel_t) * 0.5;
                    let plate_h = plate.h * (0.97 + 0.03 * sel_t);
                    let draw_plate = Rect {
                        x: plate.x,
                        y: plate_y,
                        w: plate.w,
                        h: plate_h,
                    };
                    rounded(
                        &mut scene,
                        draw_plate,
                        plate_h * 0.5,
                        with_alpha(accent_container, 0.95 * sel_t),
                    );
                    if is_drop {
                        scene.outlined_round_rect(
                            draw_plate.x,
                            draw_plate.y,
                            draw_plate.w,
                            draw_plate.h,
                            plate_h * 0.5,
                            dp(2.),
                            with_alpha(accent, 0.16),
                            accent,
                        );
                    }
                    let hit = Hit::Row(slot);
                    let ht = av(hover_anim, &hit);
                    if ht > 0.01 {
                        rounded(
                            &mut scene,
                            draw_plate,
                            plate_h * 0.5,
                            with_alpha(highest, 0.55 * ht),
                        );
                    }
                    let pt = av(press_anim, &hit);
                    if pt > 0.01 {
                        rounded(
                            &mut scene,
                            draw_plate,
                            plate_h * 0.5,
                            with_alpha(accent, 0.12 * pt),
                        );
                    }
                    let is_cut = self
                        .clipboard
                        .as_ref()
                        .is_some_and(|clip| clip.cut && clip.paths.contains(&entry.path));
                    let content_alpha = (if is_cut { 0.5 } else { 1.0 })
                        * (if entry.name.starts_with('.') { 0.68 } else { 1.0 });
                    let selected_color = mix_rgb(ink, on_accent_container, sel_t);
                    let primary_color = with_alpha(selected_color, content_alpha);
                    let dim_color = with_alpha(
                        mix_rgb(dim, on_accent_container, sel_t),
                        content_alpha,
                    );
                    let glyph_size = dp(21.);
                    let glyph_x = content.x + dp(34.);
                    icon(
                        &mut scene,
                        glyph_x,
                        row.cy(),
                        glyph(category(entry)),
                        glyph_size,
                        if entry.folder {
                            with_alpha(accent, content_alpha)
                        } else {
                            dim_color
                        },
                    );
                    if entry.symlink {
                        icon(
                            &mut scene,
                            glyph_x + dp(9.),
                            row.cy() + dp(9.),
                            "link",
                            dp(11.),
                            dim_color,
                        );
                    }
                    if !suppress_content {
                        let renaming = self
                            .rename
                            .as_ref()
                            .is_some_and(|edit| edit.index == slot);
                        if !renaming {
                            label(
                                &mut scene,
                                text_x,
                                row.cy(),
                                &entry.name,
                                name_width,
                                primary_color,
                                14.,
                                if sel_t > 0.5 { 500 } else { 450 },
                            );
                        }
                        label_right(
                            &mut scene,
                            size_right - dp(8.),
                            row.cy(),
                            &entry.size,
                            col_size - dp(8.),
                            dim_color,
                            13.,
                            400,
                            FontFamily::Mono,
                        );
                        if show_modified {
                            label_right(
                                &mut scene,
                                mod_right - dp(8.),
                                row.cy(),
                                &entry.modified_text,
                                col_mod - dp(8.),
                                dim_color,
                                12.5,
                                400,
                                FontFamily::Mono,
                            );
                        }
                        if show_type {
                            label(
                                &mut scene,
                                type_right - col_type + dp(2.),
                                row.cy(),
                                kind_label(category(entry)),
                                col_type - dp(6.),
                                dim_color,
                                12.5,
                                400,
                            );
                        }
                    }
                    if self.rename.as_ref().is_some_and(|edit| edit.index == slot) {
                        if let Some(edit) = &self.rename {
                            let edit_rect = Rect {
                                x: text_x - dp(4.),
                                y: row.cy() - dp(14.),
                                w: (name_right - text_x + dp(4.)).max(dp(70.)),
                                h: dp(28.),
                            };
                            scene.outlined_round_rect(
                                edit_rect.x,
                                edit_rect.y,
                                edit_rect.w,
                                edit_rect.h,
                                dp(8.),
                                dp(1.5),
                                with_alpha(surface, 0.98),
                                accent,
                            );
                            let font_size = dp(14.);
                            let shown_text = ellipsize_left(
                                &edit.text,
                                edit_rect.w - dp(14.),
                                font_size,
                            );
                            scene.text(
                                edit_rect.x + dp(7.),
                                text_vcenter(edit_rect.cy(), font_size),
                                shown_text,
                                font_size,
                                500,
                                ink,
                                FontFamily::Sans,
                            );
                        }
                    }
                    regions.push((plate, hit));
                }
                if shown.is_empty() && tab.pending.is_none() && tab.error.is_none() {
                    if !suppress_content {
                        icon(
                            &mut scene,
                            content.cx(),
                            content.y + content.h * 0.40,
                            if tab.query.is_empty() { "folder_open" } else { "search" },
                            dp(52.),
                            with_alpha(dim, 0.75),
                        );
                        scene.text_anchored(
                            content.cx(),
                            text_vcenter(content.y + content.h * 0.40 + dp(48.), dp(14.)),
                            if tab.query.is_empty() {
                                "This folder is empty"
                            } else {
                                "No matching files"
                            },
                            dp(14.),
                            500,
                            dim,
                            FontFamily::Sans,
                            TextAnchor::Center,
                        );
                    }
                }
            }
            // Loading / error states.
            if tab.pending.is_some() && !suppress_content {
                scene.text_anchored(
                    content.cx(),
                    text_vcenter(content.y + content.h * 0.46, dp(14.)),
                    "Loading…",
                    dp(14.),
                    500,
                    dim,
                    FontFamily::Sans,
                    TextAnchor::Center,
                );
            } else if let Some(err) = &tab.error {
                if !suppress_content {
                    label(
                        &mut scene,
                        content.x + dp(20.),
                        content.y + content.h * 0.46,
                        err,
                        content.w - dp(40.),
                        error,
                        14.,
                        500,
                    );
                }
            }
        }

        // Status bar.
        if content.w > 0.0 && content.h > 0.0 {
            let status_y = content.bottom() - status_h * 0.5 - dp(2.);
            let status_text = if let Some(tab) = self.active_tab() {
                if let Some(err) = &tab.error {
                    err.clone()
                } else if tab.pending.is_some() {
                    "Loading…".into()
                } else if tab.shown.is_empty() {
                    if tab.query.is_empty() {
                        "Empty folder".into()
                    } else {
                        "No matching files".into()
                    }
                } else if !tab.selected.is_empty() {
                    let selected = tab.selected.len();
                    let files_bytes: u64 = tab
                        .selected
                        .iter()
                        .filter_map(|&index| tab.shown.get(index))
                        .filter_map(|&entry| tab.entries.get(entry))
                        .filter(|entry| !entry.folder)
                        .map(|entry| entry.bytes)
                        .sum();
                    if files_bytes > 0 {
                        format!(
                            "{} of {} selected · {}",
                            selected,
                            tab.shown.len(),
                            format_size(files_bytes)
                        )
                    } else {
                        format!("{} of {} selected", selected, tab.shown.len())
                    }
                } else {
                    format!("{} items", tab.shown.len())
                }
            } else {
                String::new()
            };
            let status_color = if self
                .active_tab()
                .is_some_and(|tab| tab.error.is_some())
            {
                error
            } else {
                dim
            };
            if !suppress_content {
                label(
                    &mut scene,
                    content.x + dp(16.),
                    status_y,
                    &status_text,
                    content.w - dp(32.),
                    status_color,
                    12.5,
                    500,
                );
                if self.drag.is_some() {
                    let count = self.drag.as_ref().map_or(0, |drag| drag.paths.len());
                    let count_text = if count == 1 {
                        " 1 item".to_owned()
                    } else {
                        format!(" {count} items")
                    };
                    let drop_text = format!(
                        "Drop to {}{count_text}",
                        if self.modifiers_copy_hint() { "copy" } else { "move" }
                    );
                    label_right(
                        &mut scene,
                        content.right() - dp(16.),
                        status_y,
                        &drop_text,
                        content.w * 0.5,
                        accent,
                        12.5,
                        500,
                        FontFamily::Sans,
                    );
                }
            }
        }

        // ---- Sidebar (wide sidebar here; narrow drawer is drawn after content)
        let sidebar_w = if narrow { drawer_w } else { dock_w };
        let sidebar_rect = Rect {
            x: dp(8.),
            y: top_h + dp(4.),
            w: (sidebar_w - dp(16.)).max(0.0),
            h: (h - top_h - dp(8.) - chooser_h - dp(10.)).max(40.),
        };
        layout.sidebar = sidebar_rect;
        if !narrow && sidebar_rect.w > 2.0 {
            self.draw_sidebar(&mut scene, sidebar_rect, &mut regions, look, theme, &mut layout, suppress_content, &hover_anim, &press_anim);
        }

        // ---- Preview pane
        if preview_w > 1.0 && !narrow {
            let sheet_w = (preview_w - dp(12.)).max(0.0);
            let sheet = Rect {
                x: w - dp(12.) - sheet_w,
                y: content_y,
                w: sheet_w,
                h: (content_bottom - content_y).max(60.),
            };
            layout.preview = sheet;
            self.draw_preview(&mut scene, sheet, &mut regions, look, theme, &mut layout, suppress_content, &hover_anim, &press_anim);
        }

        // ---- Snackbar (reserved strip above status bar)
        if let Some(snack) = self.snack.as_ref().filter(|_| !drawer_overlay) {
            let snack_h = dp(40.);
            let snack_rect = Rect {
                x: content.x + dp(14.),
                y: content.bottom() - status_h - dp(46.) + dp(3.) + (1.0 - snack.opacity) * dp(14.),
                w: (content.w - dp(28.)).max(dp(60.)),
                h: snack_h,
            };
            let op = snack.opacity.clamp(0.0, 1.0);
            rounded(
                &mut scene,
                snack_rect,
                snack_h * 0.5,
                with_alpha(highest_fill_or(highest, alpha), 0.97 * op),
            );
            let action_w = if snack.action.is_some() { dp(74.) } else { 0.0 };
            label(
                &mut scene,
                snack_rect.x + dp(16.),
                snack_rect.cy(),
                &snack.message,
                snack_rect.w - dp(28.) - action_w,
                with_alpha(ink, op),
                13.,
                500,
            );
            if let Some(action) = &snack.action {
                let act_rect = Rect {
                    x: snack_rect.right() - action_w - dp(4.),
                    y: snack_rect.y + dp(4.),
                    w: action_w,
                    h: snack_rect.h - dp(8.),
                };
                let hit = Hit::SnackAction;
                let ht = av(hover_anim, &hit);
                if ht > 0.01 {
                    rounded(&mut scene, act_rect, dp(16.), with_alpha(accent, 0.16 * ht * op));
                }
                scene.text_anchored(
                    act_rect.cx(),
                    text_vcenter(act_rect.cy(), dp(13.)),
                    action,
                    dp(13.),
                    600,
                    with_alpha(accent, op),
                    FontFamily::Sans,
                    TextAnchor::Center,
                );
                regions.push((act_rect, hit));
            }
        }

        // ---- Chooser bar
        if self.chooser && !drawer_overlay {
            let bar = Rect {
                x: dp(12.),
                y: h - chooser_h - dp(2.),
                w: (w - dp(24.)).max(dp(80.)),
                h: (chooser_h - dp(8.)).max(dp(40.)),
            };
            layout.chooser_rect = bar;
            rounded(&mut scene, bar, dp(22.), high_fill);
            regions.push((bar, Hit::DialogCard));
            let selection = self.selected_paths();
            let (left_text, accept_enabled) = if selection.len() == 1 {
                (
                    format!("Selected: {}", path_title(&selection[0], &self.home)),
                    true,
                )
            } else if selection.len() > 1 {
                (format!("{} items selected", selection.len()), true)
            } else {
                (
                    format!("Folder: {}", path_title(&self.current_path(), &self.home)),
                    true,
                )
            };
            let cancel_w = dp(76.);
            let folder_w = dp(126.);
            let accept_w = dp(72.);
            let gap = dp(8.);
            let accept_rect = Rect {
                x: bar.right() - dp(12.) - accept_w,
                y: bar.cy() - dp(16.),
                w: accept_w,
                h: dp(32.),
            };
            let folder_rect = Rect {
                x: accept_rect.x - gap - folder_w,
                y: accept_rect.y,
                w: folder_w,
                h: dp(32.),
            };
            let cancel_rect = Rect {
                x: folder_rect.x - gap - cancel_w,
                y: accept_rect.y,
                w: cancel_w,
                h: dp(32.),
            };
            layout.select_file = Some(accept_rect);
            label(
                &mut scene,
                bar.x + dp(18.),
                bar.cy(),
                &left_text,
                (cancel_rect.x - bar.x - dp(28.)).max(dp(20.)),
                ink,
                13.,
                500,
            );
            for (rect, hit, text, primary) in [
                (cancel_rect, Hit::ChooserCancel, "Cancel", false),
                (folder_rect, Hit::ChooserFolder, "Select folder", false),
                (accept_rect, Hit::ChooserAccept, "Open", true),
            ] {
                if primary && accept_enabled {
                    rounded(&mut scene, rect, dp(16.), accent_container);
                }
                let ht = av(hover_anim, &hit);
                if ht > 0.01 {
                    rounded(&mut scene, rect, dp(16.), with_alpha(highest, 0.7 * ht));
                }
                scene.text_anchored(
                    rect.cx(),
                    text_vcenter(rect.cy(), dp(13.)),
                    text,
                    dp(13.),
                    600,
                    if primary && accept_enabled {
                        on_accent_container
                    } else {
                        accent
                    },
                    FontFamily::Sans,
                    TextAnchor::Center,
                );
                regions.push((rect, hit));
            }
        }

        // ---- Narration/hint for narrow drawer
        if narrow && drawer_overlay {
            let scrim = Rect {
                x: 0.0,
                y: top_h,
                w,
                h: (h - top_h).max(0.0),
            };
            let dim_t = (drawer_w / dp(SIDEBAR_W)).clamp(0.0, 1.0);
            rounded(&mut scene, scrim, 0.0, [0.0, 0.0, 0.0, 0.32 * dim_t]);
            regions.push((scrim, Hit::DrawerScrim));
            let drawer_rect = Rect {
                x: dp(8.),
                y: top_h + dp(4.),
                w: (drawer_w - dp(16.)).max(0.0),
                h: (h - top_h - dp(8.) - chooser_h - dp(10.)).max(40.),
            };
            layout.sidebar = drawer_rect;
            self.draw_sidebar(
                &mut scene,
                drawer_rect,
                &mut regions,
                look,
                theme,
                &mut layout,
                false,
                &hover_anim,
                &press_anim,
            );
        }

        // ---- Selection band
        if let Some(band) = &self.band {
            let x0 = band.from.0.min(band.to.0);
            let y0 = band.from.1.min(band.to.1);
            let x1 = band.from.0.max(band.to.0);
            let y1 = band.from.1.max(band.to.1);
            if (x1 - x0) > 3.0 || (y1 - y0) > 3.0 {
                scene.outlined_round_rect(
                    x0,
                    y0,
                    x1 - x0,
                    y1 - y0,
                    dp(8.),
                    1.0,
                    with_alpha(accent, 0.14),
                    with_alpha(accent, 0.55),
                );
            }
        }

        // ---- Dialog / menu overlays (suppress background text/images so they
        // cannot paint over the overlay cards).
        if overlay_open {
            scene.texts.clear();
            scene.images.clear();
            let modal_t = self.modal_alpha.clamp(0.0, 1.0);
            rounded(
                &mut scene,
                Rect { x: 0.0, y: 0.0, w, h },
                0.0,
                [0.0, 0.0, 0.0, 0.55 * modal_t],
            );
            let scrim_hit = if self.menu.is_some() {
                Hit::MenuScrim
            } else {
                Hit::ModalScrim
            };
            regions.push((Rect { x: 0.0, y: 0.0, w, h }, scrim_hit));
            if let Some(dialog) = &self.dialog {
                self.draw_dialog(
                    &mut scene,
                    dialog,
                    w,
                    h,
                    &mut regions,
                    look,
                    theme,
                    modal_t,
                    &hover_anim,
                    &press_anim,
                );
            }
            if let Some(menu) = &self.menu {
                self.draw_menu(
                    &mut scene,
                    menu,
                    w,
                    h,
                    &mut regions,
                    look,
                    theme,
                    modal_t,
                    &hover_anim,
                    &press_anim,
                );
            }
        }

        // Apply hovered/pressed regions in reverse draw order for pointer input.
        // (Drawn overlays appended their regions after the background.)
        self.regions = regions;
        self.layout = layout;
        self.max_scroll = max_scroll_out;
        self.tab_pill_target = pill_target;
        self.visible_items = visible_items;
        self.dirty = false;
        scene
    }

}
