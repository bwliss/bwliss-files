// SPDX-License-Identifier: MPL-2.0
//! FilesWindow path-bar and sidebar rendering.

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
        layout: &mut LayoutInfo,
    ) {
        let style = files_ui_style(theme, look, self.target.logical_w as f32);
        let av = |map: &HashMap<Hit, f32>, hit: &Hit| map.get(hit).copied().unwrap_or(0.0);
        let as_admin = self.active_tab().is_some_and(|tab| tab.as_admin);
        let filter_query = self.active_tab().and_then(|tab| {
            let query = tab.query.trim();
            if query.is_empty() {
                None
            } else if tab.search_truncated {
                Some(format!("Search: {query} · limited"))
            } else {
                Some(format!("Search: {query}"))
            }
        });
        let drop_path = if self.drag.is_some() || self.dnd_hover.is_some() {
            self.hover
                .as_ref()
                .and_then(|hit| self.drop_target_for_hit(Some(hit)))
        } else {
            None
        };
        regions.push((rect, Hit::PathBar));
        layout.path_bar = rect;
        layout.path_max_scroll = 0.0;
        layout.path_scroll_metrics = None;

        let mut crumb_labels: Vec<String> = Vec::new();
        let mut crumb_icons: Vec<Option<&'static str>> = Vec::new();
        let mut crumb_paths: Vec<PathBuf> = Vec::new();
        if let Ok(rest) = nav_path.strip_prefix(&self.home) {
            crumb_labels.push("Home".into());
            crumb_icons.push(Some("home"));
            crumb_paths.push(self.home.clone());
            let mut acc = self.home.clone();
            for component in rest.components() {
                acc.push(component.as_os_str());
                let label = component.as_os_str().to_string_lossy().into_owned();
                if !label.is_empty() {
                    crumb_labels.push(label);
                    crumb_icons.push(None);
                    crumb_paths.push(acc.clone());
                }
            }
        } else {
            crumb_labels.push("File system".into());
            crumb_icons.push(Some("hard_drive"));
            crumb_paths.push(PathBuf::from("/"));
            let mut acc = PathBuf::from("/");
            for component in nav_path.components() {
                if matches!(component, std::path::Component::RootDir) {
                    continue;
                }
                acc.push(component.as_os_str());
                let label = component.as_os_str().to_string_lossy().into_owned();
                crumb_labels.push(label);
                crumb_icons.push(None);
                crumb_paths.push(acc.clone());
            }
        }
        let crumbs: Vec<glint::files_ui::PathCrumb<'_>> = crumb_labels
            .iter()
            .zip(crumb_icons.iter())
            .map(|(label, icon)| glint::files_ui::PathCrumb {
                label: label.as_str(),
                icon: *icon,
            })
            .collect();
        let edit = self
            .bar_edit
            .as_ref()
            .map(|edit| glint::files_ui::PathEdit {
                text: edit.text.as_str(),
                placeholder: if edit.mode == EditMode::Path {
                    "Go to a folder or type a path…"
                } else {
                    "Search files and folders…"
                },
                icon: if edit.mode == EditMode::Path {
                    "folder_open"
                } else {
                    "search"
                },
                caret_visible: widgets::caret_blink_visible(self.caret_elapsed),
                cursor: edit.text.len(),
                anchor: edit.text.len(),
            });
        let hovered = crumb_paths
            .iter()
            .position(|path| self.hover.as_ref() == Some(&Hit::Crumb(path.clone())));
        let pressed = crumb_paths
            .iter()
            .position(|path| self.pressed.as_ref() == Some(&Hit::Crumb(path.clone())));
        let drop_target = drop_path
            .as_ref()
            .and_then(|path| crumb_paths.iter().position(|p| p == path));
        let input = glint::files_ui::PathBarInput {
            crumbs: if edit.is_some() || filter_query.is_some() {
                &[]
            } else {
                &crumbs
            },
            edit,
            filter: if self.bar_edit.is_none() {
                filter_query.as_deref()
            } else {
                None
            },
            admin: as_admin,
            drop_target,
            clear_hover: av(hover_anim, &Hit::EditClear),
            scroll: self.path_scroll,
            follow_end: self.path_scroll_follow_end,
            hover: hovered,
            press: pressed,
            scroll_hover: self.hover == Some(Hit::PathScrollbar),
            scroll_press: self.drag.is_some() && self.path_scroll_drag.is_some(),
        };
        let painted = glint::files_ui::paint_path_bar(scene, rect, &input, &style);
        layout.path_max_scroll = painted.max_scroll;
        layout.path_scroll_metrics = painted.scrollbar;
        if let Some(clear) = painted.clear {
            regions.push((clear, Hit::EditClear));
        }
        for (rect, path) in painted.clipped_crumbs.iter().zip(crumb_paths.iter()) {
            if rect.w > 0.0 {
                regions.push((*rect, Hit::Crumb(path.clone())));
            }
        }
        if let Some(metrics) = painted.scrollbar {
            regions.push((metrics.track, Hit::PathScrollbar));
        }
        let _ = press_anim;
    }

    pub fn modifiers_copy_hint(&self) -> bool {
        self.current_modifiers.ctrl
    }

    pub fn suggestions_visible(&self) -> bool {
        !self.suggestions_cache.is_empty() && self.suggestions_open.value > 0.004
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_path_suggestions(
        &self,
        scene: &mut Scene,
        regions: &mut Vec<(Rect, Hit)>,
        path_rect: Rect,
        look: &LookConfig,
        theme: &ThemePalette,
        hover_anim: &HashMap<Hit, f32>,
    ) {
        if !self.suggestions_visible() {
            return;
        }
        let open_v = self.suggestions_open.value.clamp(0.0, 1.08);
        let alpha = self.suggestions_open.value.clamp(0.0, 1.0);
        let swap = self.suggestions_swap.clamp(0.0, 1.0);
        let interactive = self
            .bar_edit
            .as_ref()
            .is_some_and(|edit| edit.mode == EditMode::Path && !edit.suggestions.is_empty());
        let list = &self.suggestions_cache;
        let max_rows = list.len().min(7);
        let w = self.target.logical_w as f32;
        let style = files_ui_style(theme, look, w);
        let dp = |v: f32| style.dp(v);
        let row_h = dp(38.0);
        let pad = dp(6.0);
        let anim_rows = self
            .suggestions_rows
            .value
            .max(1.0)
            .min(7.0);
        let lift_y = (1.0 - open_v) * -dp(8.0);
        let panel_w = path_rect.w.max(dp(300.0)).min((w - dp(24.0)).max(dp(120.0)));
        let panel_x = path_rect.x.min(w - dp(14.0) - panel_w).max(dp(12.0));
        let panel = Rect {
            x: panel_x,
            y: path_rect.bottom() + dp(6.0) + lift_y,
            w: panel_w,
            h: pad * 2.0 + anim_rows * row_h,
        };
        let rgb = |v: [u8; 3]| {
            [
                v[0] as f32 / 255.0,
                v[1] as f32 / 255.0,
                v[2] as f32 / 255.0,
                1.0,
            ]
        };
        let ink = rgb(theme.on_surface);
        let dim = rgb(theme.on_surface_variant);
        let accent = rgb(theme.primary);
        scene.soft_shadow_round_rect(
            panel.x,
            panel.y + dp(4.0),
            panel.w,
            panel.h,
            dp(16.0),
            dp(18.0),
            [0.0, 0.0, 0.0, 0.36 * alpha],
        );
        scene.outlined_round_rect(
            panel.x,
            panel.y,
            panel.w,
            panel.h,
            dp(16.0),
            1.0,
            with_alpha(rgb(theme.surface_container_high), alpha),
            with_alpha(rgb(theme.outline_variant), 0.75 * alpha),
        );
        if interactive {
            regions.push((panel, Hit::SuggestionPanel));
        }

        let pick_y = self
            .suggestions_pick_y
            .value
            .clamp(0.0, max_rows.saturating_sub(1) as f32);
        let pill_y = panel.y + pad + pick_y * row_h + dp(1.0);
        if pill_y + row_h - dp(2.0) <= panel.bottom() - pad * 0.25 {
            let pill_vis = ((panel.bottom() - pad * 0.5 - pill_y) / row_h).clamp(0.0, 1.0);
            scene.round_rect(
                panel.x + pad * 0.5,
                pill_y,
                panel.w - pad,
                row_h - dp(2.0),
                dp(11.0),
                with_alpha(accent, 0.14 * alpha * pill_vis),
            );
        }

        let label_size = style.title_small.0;
        let label_weight = style.title_small.1;
        let detail_size = style.body_small.0;
        let swap_y = (1.0 - swap) * dp(3.0);
        let active_pick = self
            .bar_edit
            .as_ref()
            .map(|edit| edit.suggestion_pick)
            .unwrap_or(self.suggestions_pick_cache);
        for (index, suggestion) in list.iter().take(max_rows).enumerate() {
            let row = Rect {
                x: panel.x + pad * 0.5,
                y: panel.y + pad + index as f32 * row_h,
                w: panel.w - pad,
                h: row_h,
            };
            let row_vis = ((panel.bottom() - pad * 0.5 - row.y) / row_h).clamp(0.0, 1.0);
            if row_vis <= 0.05 {
                continue;
            }
            let row_alpha = alpha * swap * row_vis;
            let hit = Hit::Suggestion(index);
            let hovered = active_pick == index;
            let ht = hover_anim.get(&hit).copied().unwrap_or(0.0);
            if !hovered && ht > 0.01 {
                scene.round_rect(
                    row.x,
                    row.y + dp(1.0),
                    row.w,
                    row.h - dp(2.0),
                    dp(11.0),
                    with_alpha(accent, 0.10 * ht * alpha * row_vis),
                );
            }
            let cy = row.cy() + swap_y;
            let icon_x = row.x + dp(20.0);
            let icon_size = dp(18.0);
            scene.text_anchored(
                icon_x,
                icon_vcenter(cy, icon_size),
                if suggestion.folder {
                    "folder"
                } else {
                    "description"
                },
                icon_size,
                400,
                with_alpha(if hovered || ht > 0.01 { accent } else { dim }, row_alpha),
                FontFamily::Icons,
                TextAnchor::Center,
            );
            scene.icon_fill(1.0);
            let detail_w = (row.w * 0.38).clamp(dp(70.0), dp(190.0));
            let label_x = row.x + dp(40.0);
            let label_w = (row.w - dp(56.0) - detail_w).max(dp(48.0));
            let label = ellipsize(&suggestion.label, label_w, label_size);
            scene.text(
                label_x,
                text_vcenter(cy, label_size),
                label,
                label_size,
                label_weight,
                with_alpha(ink, row_alpha),
                FontFamily::Sans,
            );
            let detail = ellipsize(&suggestion.detail, detail_w, detail_size);
            scene.text_anchored(
                row.right() - dp(14.0),
                text_vcenter(cy, detail_size),
                detail,
                detail_size,
                450,
                with_alpha(dim, 0.78 * row_alpha),
                FontFamily::Mono,
                TextAnchor::End,
            );
            if interactive {
                regions.push((row, hit));
            }
        }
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
        is_drawer: bool,
        hover_anim: &HashMap<Hit, f32>,
        press_anim: &HashMap<Hit, f32>,
    ) -> Option<(f32, f32)> {
        let style = files_ui_style(theme, look, self.target.logical_w as f32);
        let dp = |v: f32| style.dp(v);
        let av = |map: &HashMap<Hit, f32>, hit: &Hit| map.get(hit).copied().unwrap_or(0.0);
        if sheet.w <= 1.0 || sheet.h <= 1.0 {
            return None;
        }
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
        let sec_data: [(&str, Vec<(String, &'static str, PathBuf)>, &str); 4] = [
            ("Places", places, "No places"),
            ("Bookmarks", bookmark_rows, "No bookmarks"),
            ("Mounts", mount_rows, "No mounted drives"),
            ("Network", network_rows, "No network locations"),
        ];
        let drop_target = if self.drag.is_some() || self.dnd_hover.is_some() {
            self.hover
                .as_ref()
                .and_then(|hit| self.drop_target_for_hit(Some(hit)))
        } else {
            None
        };
        let current = self.current_path().to_path_buf();
        let row_h = dp(42.0);
        let heading_h = dp(28.0);
        let section_body_h: [f32; 4] = std::array::from_fn(|index| {
            sidebar_section_body_height(
                sec_data[index].1.len(),
                row_h,
                dp(6.0),
                dp(26.0),
                &self.sections_open[index],
            )
        });
        let section_revealed: [bool; 4] =
            std::array::from_fn(|index| self.sections_open[index].eased() > 0.01);

        let top = sheet.y + dp(6.0) - self.sidebar_scroll;
        let mut active_target: Option<(f32, f32)> = None;
        let mut probe_y = top;
        for (section_index, (_, rows, _)) in sec_data.iter().enumerate() {
            probe_y += heading_h;
            let body_top = probe_y;
            probe_y += section_body_h[section_index];
            if !section_revealed[section_index] || rows.is_empty() {
                continue;
            }
            let mut row_y = body_top;
            for (_, _, path) in rows {
                if *path == current {
                    active_target = Some((row_y + dp(1.0), row_y + row_h - dp(1.0)));
                }
                row_y += row_h;
            }
        }
        let mut row_storage: Vec<Vec<glint::files_ui::SidebarRow<'_>>> = Vec::new();
        let mut paths_by_id: Vec<PathBuf> = Vec::new();
        let mut y = top;
        for (section_index, (_, rows, _)) in sec_data.iter().enumerate() {
            let mut painted_rows = Vec::with_capacity(rows.len());
            y += heading_h;
            if section_revealed[section_index] {
                let mut row_y = y;
                for (label, glyph_name, path) in rows {
                    let rect_y = row_y;
                    let id = paths_by_id.len();
                    paths_by_id.push(path.clone());
                    let hit = Hit::Place(path.clone());
                    let active = *path == current;
                    let lit = if self.sidebar_pill_alpha > 0.05 && self.sidebar_pill_init {
                        let overlap_top = rect_y.max(self.sidebar_pill_top);
                        let overlap_bot = (rect_y + row_h).min(self.sidebar_pill_bottom);
                        ((overlap_bot - overlap_top) / row_h.max(1.0)).clamp(0.0, 1.0)
                            * self.sidebar_pill_alpha
                    } else if active {
                        1.0
                    } else {
                        0.0
                    };
                    painted_rows.push(glint::files_ui::SidebarRow {
                        id,
                        label: label.as_str(),
                        icon: *glyph_name,
                        lit,
                        hover: av(hover_anim, &hit),
                        press: av(press_anim, &hit),
                        drop_target: drop_target.as_ref() == Some(path),
                    });
                    row_y += row_h;
                }
            }
            y += section_body_h[section_index];
            row_storage.push(painted_rows);
        }
        let sections: Vec<glint::files_ui::SidebarSection<'_>> = sec_data
            .iter()
            .enumerate()
            .map(
                |(index, (title, _, empty))| glint::files_ui::SidebarSection {
                    id: index,
                    title,
                    rows: &row_storage[index],
                    empty_text: empty,
                    body_h: section_body_h[index],
                    revealed: section_revealed[index],
                    open_t: self.sections_open[index].eased(),
                },
            )
            .collect();
        let input = glint::files_ui::SidebarInput {
            sections: &sections,
            scroll_y: self.sidebar_scroll,
            pill: (self.sidebar_pill_alpha > 0.01 && self.sidebar_pill_init).then_some((
                self.sidebar_pill_top,
                self.sidebar_pill_bottom,
                self.sidebar_pill_alpha,
            )),
        };
        let painted = glint::files_ui::paint_sidebar(scene, sheet, &input, &style, is_drawer);
        for (id, rect) in painted.headings {
            regions.push((rect, Hit::Section(id)));
        }
        for (id, rect) in painted.rows {
            if let Some(path) = paths_by_id.get(id) {
                regions.push((rect, Hit::Place(path.clone())));
            }
        }
        layout.sidebar_content_h = painted.content_h;
        active_target
    }
}
