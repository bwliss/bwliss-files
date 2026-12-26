// SPDX-License-Identifier: MPL-2.0
//! FilesWindow top-level scene composition and layered overlay rendering.

use super::*;
use crate::render::icon_vcenter;

impl FilesWindow {
    fn tooltip_label_for(&self, hit: &Hit) -> Option<&'static str> {
        match hit {
            Hit::SidebarToggle => Some("Sidebar (Ctrl+B)"),
            Hit::Back => Some("Back"),
            Hit::Forward => Some("Forward"),
            Hit::Up => Some("Up"),
            Hit::Preview => {
                if self.prefs.preview {
                    Some("Hide preview (Alt+P)")
                } else {
                    Some("Show preview (Alt+P)")
                }
            }
            Hit::ViewMode => {
                if self.prefs.grid {
                    Some("Show as list (Ctrl+2)")
                } else {
                    Some("Show as grid (Ctrl+1)")
                }
            }
            Hit::SortButton => Some("Sort"),
            Hit::HeaderMore => Some("More"),
            Hit::NewTab => Some("New tab (Ctrl+T)"),
            _ => None,
        }
    }

    pub fn scenes(&mut self, theme: &ThemePalette, look: &LookConfig) -> (Scene, Option<Scene>) {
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
        // Corner-scaled radius for card-sized radii (v >= 8), through the
        // local scale so the narrow-window cap still applies.
        let rad = |v: f32| {
            if v >= 8.0 {
                dp(v) * look.corner_scale
            } else {
                dp(v)
            }
        };
        let ink = rgb(theme.on_surface);
        let dim = rgb(theme.on_surface_variant);
        let accent = rgb(theme.primary);
        let accent_container = rgb(theme.primary_container);
        let on_accent_container = rgb(theme.on_primary_container);
        let error_container = rgb(theme.error_container);
        let on_error_container = rgb(theme.on_error_container);
        let lowest = rgb(theme.surface_container_lowest);
        let high = rgb(theme.surface_container_high);
        let highest = rgb(theme.surface_container_highest);
        let outline = rgb(theme.outline_variant);
        let secondary_container = rgb(theme.secondary_container);
        let pane_fill = with_alpha(lowest, (alpha * 0.86).clamp(0.52, 0.96));
        let high_fill = with_alpha(high, (alpha * 0.94).clamp(0.68, 1.0));

        let hover_anim = &self.hover_anim;
        let press_anim = &self.press_anim;
        let select_anim = &self.select_anim;
        let av = |map: &HashMap<Hit, f32>, hit: &Hit| map.get(hit).copied().unwrap_or(0.0);
        let nav_path = self.current_path();
        let narrow = w < dp(700.);
        let top_h = dp(HEADER_H);
        let tab_h = dp(TAB_STRIP_H);
        let dock_w = if narrow {
            0.0
        } else {
            self.dock_w.clamp(0.0, dp(SIDEBAR_W))
        };
        let drawer_w = if narrow && self.drawer_open {
            self.dock_w.clamp(0.0, w * 0.82)
        } else {
            0.0
        };
        let preview_w = if narrow { 0.0 } else { self.preview_w.max(0.0) };
        let chooser_h = match self.chooser.as_ref() {
            Some(cfg) if cfg.is_save_single() => dp(104.),
            Some(_) => dp(62.),
            None => 0.0,
        };
        let content_x = if narrow { dp(12.) } else { dock_w.max(dp(12.)) };
        let content_right = w - dp(12.) - preview_w;
        // Administrator banner strip (root instance only), between the tab
        // strip and the content pane, like Nautilus's admin warning.
        let banner_h = if self.admin { dp(30.) } else { 0.0 };
        let content_y = top_h + tab_h + banner_h;
        let content_bottom = h - chooser_h - dp(12.);
        let content = Rect {
            x: content_x,
            y: content_y,
            w: (content_right - content_x).max(dp(80.)),
            h: (content_bottom - content_y).max(dp(60.)),
        };
        let drawer_overlay = narrow && drawer_w > 0.5;
        let overlay_open =
            self.dialog.is_some() || self.dialog_closing.is_some() || self.menu.is_some();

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
                     role: TypeRole| {
            let size = role_size(look, role);
            let weight = role_weight(role);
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
                           role: TypeRole,
                           family: FontFamily| {
            let size = role_size(look, role);
            let weight = role_weight(role);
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

        // Top header bar (64dp tall, matching Lumen: toggle, nav aligned with sidebar, path pill, 4 tools).
        let cy = top_h * 0.5;
        let btn = dp(38.);
        let toolbar_style = glint::navigation::ToolbarStyle {
            button_size: btn,
            icon_size: dp(21.),
            state_tint: ink,
            active_fill: with_alpha(secondary_container, 0.95),
            idle_ink: dim,
            active_ink: accent,
            disabled_ink: with_alpha(dim, 0.34),
        };
        let toolbar_btn = |scene: &mut Scene,
                           rect: Rect,
                           hit: &Hit,
                           glyph: &'static str,
                           active: bool,
                           enabled: bool,
                           regions: &mut Vec<(Rect, Hit)>| {
            let button = glint::navigation::ToolbarButton {
                icon: glyph,
                label: "",
                active,
                disabled: !enabled,
            };
            glint::navigation::paint_toolbar_button_progress(
                scene,
                rect,
                &button,
                av(hover_anim, hit),
                av(press_anim, hit),
                &toolbar_style,
            );
            if enabled {
                regions.push((rect, hit.clone()));
            }
        };
        let toggle_rect = Rect {
            x: dp(12.),
            y: cy - btn * 0.5,
            w: btn,
            h: btn,
        };
        let toggle_active = narrow && self.drawer_open;
        {
            // Menu toggle carries accent ink when the drawer is open.
            let mut active_style = toolbar_style;
            active_style.active_fill = [0.0; 4];
            active_style.active_ink = accent;
            glint::navigation::paint_toolbar_button_progress(
                &mut scene,
                toggle_rect,
                &glint::navigation::ToolbarButton {
                    icon: "menu",
                    label: "",
                    active: toggle_active,
                    disabled: false,
                },
                av(hover_anim, &Hit::SidebarToggle),
                av(press_anim, &Hit::SidebarToggle),
                &active_style,
            );
            regions.push((toggle_rect, Hit::SidebarToggle));
        }
        let nav_x = if !narrow && dock_w > dp(70.) {
            (dock_w - dp(10.) - (btn * 3.0 + dp(4.))).max(dp(56.))
        } else {
            dp(56.)
        };
        let mut nav_x_cur = nav_x;
        for (hit, glyph_name, enabled) in [
            (
                Hit::Back,
                "arrow_back",
                self.active_tab().is_some_and(|tab| tab.current > 0),
            ),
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
                    tab.path()
                        .parent()
                        .is_some_and(|parent| parent != tab.path())
                }),
            ),
        ] {
            let rect = Rect {
                x: nav_x_cur,
                y: cy - btn * 0.5,
                w: btn,
                h: btn,
            };
            toolbar_btn(
                &mut scene,
                rect,
                &hit,
                glyph_name,
                false,
                enabled,
                &mut regions,
            );
            nav_x_cur += btn + dp(2.);
        }

        let tools: Vec<(Hit, &'static str, bool, bool)> = if narrow {
            vec![
                (
                    Hit::ViewMode,
                    if self.prefs.grid {
                        "view_list"
                    } else {
                        "grid_view"
                    },
                    self.prefs.grid,
                    true,
                ),
                (Hit::HeaderMore, "more_vert", false, true),
            ]
        } else {
            vec![
                (Hit::Preview, "preview", self.prefs.preview, true),
                (
                    Hit::ViewMode,
                    if self.prefs.grid {
                        "view_list"
                    } else {
                        "grid_view"
                    },
                    self.prefs.grid,
                    true,
                ),
                (Hit::SortButton, "sort", false, true),
                (Hit::HeaderMore, "more_vert", false, true),
            ]
        };
        let tool_gap = dp(2.);
        let tools_total = tools.len() as f32 * (btn + tool_gap) - tool_gap;
        let mut tools_x = (w - dp(12.) - tools_total).max(dp(60.));
        let tools_left = tools_x;
        for (hit, glyph_name, active, enabled) in &tools {
            let rect = Rect {
                x: tools_x,
                y: cy - btn * 0.5,
                w: btn,
                h: btn,
            };
            toolbar_btn(
                &mut scene,
                rect,
                hit,
                glyph_name,
                *active,
                *enabled,
                &mut regions,
            );
            if matches!(hit, Hit::HeaderMore) {
                layout.more = Some(rect);
            }
            tools_x += btn + tool_gap;
        }

        let path_rect = Rect {
            x: nav_x_cur + dp(8.),
            y: cy - dp(21.),
            w: (tools_left - dp(10.) - (nav_x_cur + dp(8.))).max(dp(48.)),
            h: dp(42.),
        };
        self.draw_path_bar(
            &mut scene,
            path_rect,
            &mut regions,
            &nav_path,
            look,
            theme,
            hover_anim,
            press_anim,
            &mut layout,
        );

        // Animated navigation tab strip (44dp tall, 36dp pill chips).
        let tab_strip_x = content_x;
        let tab_strip_w = (w - dp(12.) - tab_strip_x).max(dp(80.));
        let chip_h = dp(TAB_CHIP_H);
        let chip_y = top_h + (tab_h - chip_h) * 0.5;
        let chip_gap = dp(6.);
        let tab_count = self.tabs.len().max(1);
        let available = (tab_strip_w - dp(42.)).max(dp(60.));
        let chip_base = ((available - chip_gap * (tab_count.saturating_sub(1)) as f32)
            / tab_count as f32)
            .clamp(dp(48.), dp(210.));
        let mut chip_rects: Vec<Rect> = Vec::new();
        let mut cx = tab_strip_x;
        for tab in &self.tabs {
            let enter = self
                .tab_anims
                .get(&tab.id)
                .map(|a| ease_out_cubic(a.enter))
                .unwrap_or(1.0);
            let w_anim = (chip_base * enter).max(0.0);
            let rect = Rect {
                x: cx,
                y: chip_y,
                w: w_anim.min(tab_strip_x + tab_strip_w - cx).max(0.0),
                h: chip_h,
            };
            chip_rects.push(rect);
            cx += w_anim + chip_gap * enter;
        }
        let active_chip = chip_rects.get(self.active).copied();
        let tab_pill_rect = if let Some(active_rect) = active_chip {
            if !self.tab_pill_init {
                active_rect
            } else {
                self.tab_pill
            }
        } else {
            self.tab_pill
        };
        rounded(&mut scene, tab_pill_rect, look.pill(chip_h), high_fill);
        for closing in &self.closing_tabs {
            let op = closing.keep.clamp(0.0, 1.0);
            let cw = closing.w * op;
            if cw > dp(8.) {
                let rect = Rect {
                    x: closing.x,
                    y: chip_y,
                    w: cw,
                    h: chip_h,
                };
                rounded(
                    &mut scene,
                    rect,
                    look.pill(chip_h),
                    with_alpha(high, 0.4 * op),
                );
                if cw > dp(34.) {
                    icon(
                        &mut scene,
                        rect.x + dp(18.),
                        rect.cy(),
                        closing.icon,
                        dp(16.),
                        with_alpha(dim, 0.5 * op),
                    );
                }
            }
        }
        for (index, rect) in chip_rects.iter().enumerate() {
            if rect.w < dp(8.) {
                continue;
            }
            let tab = &self.tabs[index];
            let enter = self
                .tab_anims
                .get(&tab.id)
                .map(|a| a.enter.clamp(0.0, 1.0))
                .unwrap_or(1.0);
            let hit = Hit::Tab(index);
            let close_hit = Hit::TabClose(index);
            // Hovering/interacting with the child close button must keep the
            // parent tab's hover highlight stable instead of flickering off.
            let ht = av(hover_anim, &hit)
                .max(av(hover_anim, &close_hit))
                .max(av(press_anim, &close_hit));
            if index != self.active && ht > 0.01 {
                let radius = look.pill(chip_h);
                rounded(
                    &mut scene,
                    *rect,
                    radius,
                    with_alpha(ink, 0.08 * ht * enter),
                );
            }
            let title = path_title(tab.path(), &self.home);
            let is_active = index == self.active;
            if rect.w > dp(32.) {
                let icon_name = if tab.as_admin {
                    "lock_open"
                } else if tab.path() == Path::new("/") {
                    "hard_drive"
                } else if tab.path() == self.home {
                    "home"
                } else {
                    "folder"
                };
                icon(
                    &mut scene,
                    rect.x + dp(17.),
                    rect.cy(),
                    icon_name,
                    glint::navigation::hover_grown_icon_size(dp(17.), ht, 0.0),
                    with_alpha(if is_active { accent } else { dim }, enter),
                );
                scene.icon_fill(1.0);
            }
            if rect.w > dp(62.) {
                let show_close =
                    rect.w > dp(84.) && (is_active || ht > 0.05 || self.tabs.len() > 1);
                let title_width =
                    (rect.w - if show_close { dp(62.) } else { dp(40.) }).max(dp(10.));
                label(
                    &mut scene,
                    rect.x + dp(31.),
                    rect.cy(),
                    &title,
                    title_width,
                    with_alpha(if is_active { ink } else { dim }, enter),
                    TypeRole::LabelLarge,
                );
            }
            regions.push((*rect, hit));
            if rect.w > dp(84.) && (is_active || ht > 0.05 || self.tabs.len() > 1) {
                let close_rect = Rect {
                    x: rect.right() - dp(29.),
                    y: rect.y + (rect.h - dp(24.)) * 0.5,
                    w: dp(24.),
                    h: dp(24.),
                };
                let close_hit = Hit::TabClose(index);
                let close_ht = av(hover_anim, &close_hit);
                if close_ht > 0.01 {
                    rounded(
                        &mut scene,
                        close_rect,
                        look.pill(close_rect.h),
                        with_alpha(highest, 0.9 * close_ht),
                    );
                }
                icon(
                    &mut scene,
                    close_rect.cx(),
                    close_rect.cy(),
                    "close",
                    glint::navigation::hover_grown_icon_size(dp(15.), close_ht, 0.0),
                    with_alpha(
                        if is_active {
                            dim
                        } else {
                            with_alpha(dim, 0.72)
                        },
                        enter,
                    ),
                );
                scene.icon_fill(1.0);
                regions.push((close_rect, close_hit));
            }
        }
        let new_tab_rect = Rect {
            x: (cx + dp(2.)).min(tab_strip_x + tab_strip_w - dp(30.)),
            y: chip_y + (chip_h - dp(28.)) * 0.5,
            w: dp(28.),
            h: dp(28.),
        };
        if self.is_chooser() {
            layout.select_folder = Some(new_tab_rect);
        }
        let new_tab_hit = Hit::NewTab;
        toolbar_btn(
            &mut scene,
            new_tab_rect,
            &new_tab_hit,
            "add",
            false,
            true,
            &mut regions,
        );
        layout.tabs = chip_rects;
        let pill_target = active_chip.or(self.tab_pill_target);

        // Administrator banner: persistent root signalling under the tabs.
        if self.admin && banner_h > 0.0 {
            let banner = Rect {
                x: content_x,
                y: top_h + tab_h,
                w: (content_right - content_x).max(dp(80.)),
                h: banner_h,
            };
            rounded(
                &mut scene,
                banner,
                look.pill(banner.h),
                with_alpha(error_container, 0.92),
            );
            icon(
                &mut scene,
                banner.x + dp(18.),
                banner.cy(),
                "shield_lock",
                dp(16.),
                on_error_container,
            );
            scene.icon_fill(1.0);
            label(
                &mut scene,
                banner.x + dp(30.),
                banner.cy(),
                "Administrator mode — changes here apply as root",
                (banner.w - dp(44.)).max(dp(60.)),
                on_error_container,
                TypeRole::LabelLarge,
            );
        }

        // Main floating content pane.
        if content.w > 0.0 && content.h > 0.0 {
            rounded(&mut scene, content, rad(24.), pane_fill);
            scene.outlined_round_rect(
                content.x,
                content.y,
                content.w,
                content.h,
                rad(24.),
                1.0,
                [0.0; 4],
                with_alpha(outline, 0.16),
            );
            regions.push((content, Hit::Background));
        }
        let status_h = dp(34.);
        let snack_reserved = if self.snack.is_some() { dp(46.) } else { 0.0 };
        let mut max_scroll_out = 0.0f32;
        let mut content_scrollbar_metrics: Option<ScrollbarMetrics> = None;
        if let Some(tab) = self.tabs.get(self.active) {
            let entries = &tab.entries;
            let shown = &tab.shown;
            let push_x = tab.view_push;
            let view_fade = tab.view_fade.clamp(0.0, 1.0);
            let inner_x = content.x + dp(14.);
            let inner_w = (content.w - dp(28.)).max(dp(60.));
            let view_top = content.y + dp(42.);
            let view_bottom =
                (content.bottom() - status_h - snack_reserved - dp(2.)).max(view_top + 4.);
            let view_h = (view_bottom - view_top).max(1.);
            let total_selected = tab.selected.clone();
            let drop_target = if self.drag.is_some() || self.dnd_hover.is_some() {
                self.hover
                    .as_ref()
                    .and_then(|hit| self.drop_target_for_hit(Some(hit)))
            } else {
                None
            };

            if tab.pending.is_some() && shown.is_empty() {
                if tab_loading_visible(tab) {
                    scene.loading_indicator(
                        content.cx(),
                        content.y + content.h * 0.44,
                        dp(56.),
                        self.loading_phase,
                        accent,
                        Some(with_alpha(accent_container, 0.85)),
                    );
                    let msg = "Loading…";
                    scene.text_anchored(
                        content.cx(),
                        text_vcenter(
                            content.y + content.h * 0.44 + dp(46.),
                            role_size(look, TypeRole::BodyMedium),
                        ),
                        msg,
                        role_size(look, TypeRole::BodyMedium),
                        role_weight(TypeRole::BodyMedium),
                        dim,
                        FontFamily::Sans,
                        TextAnchor::Center,
                    );
                }
            } else if let Some(err) = &tab.error {
                let is_perm = matches!(err, FolderError::PermissionDenied { .. });
                let (title_text, body_text, btn_label, btn_icon, btn_hit) = match err {
                    FolderError::PermissionDenied { owner, message, .. } => (
                        match owner {
                            Some(name) => format!("This folder belongs to {name}"),
                            None => "You can't open this folder".to_owned(),
                        },
                        message.clone(),
                        "Open as administrator",
                        "shield_lock",
                        Hit::UnlockFolder,
                    ),
                    FolderError::Other(message) => (
                        "This folder can't be opened".to_owned(),
                        message.clone(),
                        "Retry",
                        "refresh",
                        Hit::RetryFolder,
                    ),
                };
                let cookie_sz = dp(92.);
                let block_cx = content.cx();
                let block_cy = content.y + content.h * 0.38;
                let badge_fill = if is_perm {
                    with_alpha(error_container, 0.92)
                } else {
                    with_alpha(high, 0.92)
                };
                let badge_ink = if is_perm { on_error_container } else { accent };
                scene.material_shape(
                    block_cx - cookie_sz * 0.5,
                    block_cy - cookie_sz * 0.5 - dp(24.),
                    cookie_sz,
                    cookie_sz,
                    MaterialShape::Cookie9Sided,
                    badge_fill,
                );
                icon(
                    &mut scene,
                    block_cx,
                    block_cy - dp(24.),
                    if is_perm { "lock" } else { "folder_off" },
                    dp(38.),
                    badge_ink,
                );
                scene.icon_fill(1.0);
                let title_y = block_cy + dp(38.);
                scene.text_anchored(
                    block_cx,
                    text_vcenter(title_y, role_size(look, TypeRole::TitleMedium)),
                    ellipsize(
                        &title_text,
                        content.w - dp(48.),
                        role_size(look, TypeRole::TitleMedium),
                    ),
                    role_size(look, TypeRole::TitleMedium),
                    role_weight(TypeRole::TitleMedium),
                    ink,
                    FontFamily::Sans,
                    TextAnchor::Center,
                );
                let body_max_w = (content.w - dp(80.)).clamp(dp(180.), dp(380.));
                let body_lines = wrap_text(
                    &body_text,
                    body_max_w,
                    role_size(look, TypeRole::BodyMedium),
                    3,
                );
                let mut by = title_y + dp(24.);
                for line in &body_lines {
                    scene.text_anchored(
                        block_cx,
                        text_vcenter(by, role_size(look, TypeRole::BodyMedium)),
                        line,
                        role_size(look, TypeRole::BodyMedium),
                        role_weight(TypeRole::BodyMedium),
                        dim,
                        FontFamily::Sans,
                        TextAnchor::Center,
                    );
                    by += dp(18.);
                }
                // Centre the icon+label group in the pill. The text
                // width must be the renderer's own estimate
                // (glint `text_width`): the crude per-char estimate
                // under-measured long labels, so the text overran the
                // pill's right padding and the group sat left-heavy.
                // 40dp M3 button height, 20dp side padding.
                let label_size = role_size(look, TypeRole::LabelLarge);
                let geom = pill_geometry(
                    block_cx,
                    dp(18.),
                    dp(8.),
                    glint::desktop_widgets::text_width(
                        btn_label,
                        label_size,
                        role_weight(TypeRole::LabelLarge),
                    ),
                    dp(20.),
                    dp(132.),
                );
                let btn_w = geom.btn_w;
                let btn_h = dp(40.);
                let btn_rect = Rect {
                    x: block_cx - btn_w * 0.5,
                    y: by + dp(12.),
                    w: btn_w,
                    h: btn_h,
                };
                rounded(
                    &mut scene,
                    btn_rect,
                    look.pill(btn_h),
                    if is_perm { accent_container } else { high_fill },
                );
                let ht = av(hover_anim, &btn_hit);
                if ht > 0.01 {
                    rounded(
                        &mut scene,
                        btn_rect,
                        look.pill(btn_h),
                        with_alpha(if is_perm { on_accent_container } else { ink }, 0.1 * ht),
                    );
                }
                let pt = av(press_anim, &btn_hit);
                if pt > 0.01 {
                    rounded(
                        &mut scene,
                        btn_rect,
                        look.pill(btn_h),
                        with_alpha(accent, 0.16 * pt),
                    );
                }
                let b_ink = if is_perm { on_accent_container } else { ink };
                icon(
                    &mut scene,
                    geom.icon_cx,
                    btn_rect.cy(),
                    btn_icon,
                    dp(18.),
                    b_ink,
                );
                scene.text(
                    geom.text_x,
                    text_vcenter(btn_rect.cy(), role_size(look, TypeRole::LabelLarge)),
                    btn_label,
                    role_size(look, TypeRole::LabelLarge),
                    role_weight(TypeRole::LabelLarge),
                    b_ink,
                    FontFamily::Sans,
                );
                regions.push((btn_rect, btn_hit));
            } else if shown.is_empty() {
                let title_text = if tab.query.is_empty() {
                    "This folder is empty".to_owned()
                } else {
                    format!("Nothing matches “{}”", tab.query)
                };
                // Title-only empty state: no subtitle line under the label.
                let body = "";
                glint::feedback::paint_empty_state(
                    &mut scene,
                    content,
                    if tab.query.is_empty() {
                        "folder_open"
                    } else {
                        "search"
                    },
                    &title_text,
                    body,
                    &glint::feedback::EmptyStateStyle {
                        icon_size: dp(38.),
                        title_size: role_size(look, TypeRole::TitleMedium),
                        body_size: role_size(look, TypeRole::BodySmall),
                        ink,
                        dim,
                    },
                );
            } else {
                let style = files_ui_style(theme, look, w);
                let viewport = Rect {
                    x: inner_x,
                    y: view_top,
                    w: inner_w,
                    h: view_h,
                };
                let grid_mode = self.prefs.grid;
                let display_icon_px = self.display_icon_size.clamp(32.0, 192.0);
                let icon_px_scaled = dp(display_icon_px);
                let min_w = (icon_px_scaled + dp(44.0)).max(icon_px_scaled * 1.55);
                let grid_cols_now = ((inner_w / min_w).floor() as usize).max(1);
                let grid_cell_w = inner_w / grid_cols_now as f32;
                let grid_cell_h = icon_px_scaled + dp(58.0);
                let list_row_h = dp(42.0);
                let rename = self.rename.as_ref();
                let caret_visible = widgets::caret_blink_visible(self.caret_elapsed);
                let mut names = Vec::with_capacity(shown.len());
                let mut sizes = Vec::with_capacity(shown.len());
                let mut modifieds = Vec::with_capacity(shown.len());
                let mut kinds = Vec::with_capacity(shown.len());
                let mut meta: Vec<(
                    usize,
                    &'static str,
                    glint::render::Rgba,
                    f32,
                    f32,
                    f32,
                    bool,
                    bool,
                    bool,
                    bool,
                    f32,
                    f32,
                    f32,
                    f32,
                )> = Vec::with_capacity(shown.len());
                for slot in 0..shown.len() {
                    let i = shown[slot];
                    let Some(entry) = entries.get(i) else {
                        names.push(String::new());
                        sizes.push(String::new());
                        modifieds.push(String::new());
                        kinds.push(String::new());
                        meta.push((
                            slot, "", [0.0; 4], 0.0, 0.0, 0.0, false, false, false, false, 0.0,
                            0.0, 1.0, 1.0,
                        ));
                        continue;
                    };
                    let (slot_x, slot_y) = if grid_mode {
                        let col = slot % grid_cols_now;
                        let row = slot / grid_cols_now;
                        (inner_x + col as f32 * grid_cell_w, view_top + row as f32 * grid_cell_h)
                    } else {
                        (content.x + dp(10.0), view_top + slot as f32 * list_row_h)
                    };
                    let anim = self
                        .item_anims
                        .entry(entry.path.clone())
                        .or_insert_with(|| ItemAnim::new(self.cascading, slot, self.motion_scale));
                    if anim.placed && anim.last_grid == grid_mode && anim.last_slot != slot {
                        let dx = anim.last_x - slot_x;
                        let dy = anim.last_y - slot_y;
                        if dx.abs() > 0.5 || dy.abs() > 0.5 {
                            let sx = anim.slide_x.value + dx;
                            let sy = anim.slide_y.value + dy;
                            anim.slide_x = glint::motion::Spring::spatial(
                                sx,
                                glint::motion::MotionScheme::Expressive,
                                glint::motion::MotionRole::DefaultSpatial,
                            );
                            anim.slide_x.retarget(0.0);
                            anim.slide_y = glint::motion::Spring::spatial(
                                sy,
                                glint::motion::MotionScheme::Expressive,
                                glint::motion::MotionRole::DefaultSpatial,
                            );
                            anim.slide_y.retarget(0.0);
                        }
                    }
                    anim.last_x = slot_x;
                    anim.last_y = slot_y;
                    anim.last_slot = slot;
                    anim.last_grid = grid_mode;
                    anim.placed = true;
                    let off_x = anim.slide_x.value;
                    let off_y = anim.slide_y.value;
                    let item_enter = anim.enter;
                    let item_pop = anim.pop.value;
                    names.push(entry.name.clone());
                    sizes.push(entry.size.clone());
                    modifieds.push(entry.modified_text.clone());
                    let cat = category(entry);
                    kinds.push(kind_label(cat).to_owned());
                    let cat_color = match cat {
                        Category::Folder | Category::Audio => accent,
                        Category::Image | Category::Archive => rgb(theme.tertiary),
                        Category::Video => rgb(theme.secondary),
                        Category::Pdf => rgb(theme.error),
                        Category::Text | Category::Other => dim,
                    };
                    let sel_t = select_anim.get(&entry.path).copied().unwrap_or(
                        if total_selected.contains(&slot) {
                            1.0
                        } else {
                            0.0
                        },
                    );
                    let hit = Hit::Row(slot);
                    let ht = av(hover_anim, &hit);
                    let pt = av(press_anim, &hit);
                    let is_cut = self
                        .clipboard
                        .as_ref()
                        .is_some_and(|clip| clip.cut && clip.paths.contains(&entry.path));
                    let hidden = entry.name.starts_with('.');
                    let is_drop = drop_target.as_ref() == Some(&entry.path) && entry.folder;
                    let join_up = total_selected.contains(&slot)
                        && slot > 0
                        && total_selected.contains(&(slot - 1));
                    let join_down = total_selected.contains(&slot)
                        && slot + 1 < shown.len()
                        && total_selected.contains(&(slot + 1));
                    meta.push((
                        slot,
                        glyph(cat),
                        cat_color,
                        sel_t,
                        ht,
                        pt,
                        is_cut,
                        hidden,
                        is_drop,
                        entry.symlink,
                        off_x,
                        off_y,
                        item_enter,
                        item_pop,
                    ));
                    let _ = (join_up, join_down, entry.folder);
                }
                let items: Vec<glint::files_ui::FileItem<'_>> = meta
                    .iter()
                    .enumerate()
                    .map(
                        |(
                            slot,
                            &(
                                id,
                                icon_glyph,
                                cat_color,
                                sel_t,
                                hover,
                                press,
                                cut,
                                hidden,
                                drop,
                                symlink,
                                offset_x,
                                offset_y,
                                enter,
                                pop,
                            ),
                        )| {
                            let entry = entries.get(shown.get(slot).copied().unwrap_or(usize::MAX));
                            let join_up = total_selected.contains(&slot)
                                && slot > 0
                                && total_selected.contains(&(slot - 1));
                            let join_down = total_selected.contains(&slot)
                                && slot + 1 < shown.len()
                                && total_selected.contains(&(slot + 1));
                            let rename_edit =
                                rename.filter(|edit| edit.index == slot).map(|edit| {
                                    glint::files_ui::FileItemEdit {
                                        text: edit.text.as_str(),
                                        cursor: edit.cursor,
                                        anchor: edit.sel_start.unwrap_or(edit.cursor),
                                        caret_visible,
                                    }
                                });
                            glint::files_ui::FileItem {
                                id,
                                preview_path: entry
                                    .filter(|entry| !entry.folder)
                                    .map(|entry| entry.path.as_path()),
                                name: names.get(slot).map_or("", String::as_str),
                                icon: icon_glyph,
                                category_color: cat_color,
                                size: sizes.get(slot).map_or("", String::as_str),
                                modified: modifieds.get(slot).map_or("", String::as_str),
                                kind: kinds.get(slot).map_or("", String::as_str),
                                sel_t,
                                hover,
                                press,
                                cut,
                                hidden,
                                symlink,
                                drop_target: drop && entry.is_some_and(|e| e.folder),
                                join_up,
                                join_down,
                                rename: rename_edit,
                                offset_x,
                                offset_y,
                                enter,
                                pop,
                            }
                        },
                    )
                    .collect();
                let sort_key = match self.prefs.sort_key {
                    SortKey::Name => glint::files_ui::FileSortKey::Name,
                    SortKey::Size => glint::files_ui::FileSortKey::Size,
                    SortKey::Modified => glint::files_ui::FileSortKey::Modified,
                    SortKey::Kind => glint::files_ui::FileSortKey::Kind,
                };
                let sort_hover = self.hover.as_ref().and_then(|hit| match hit {
                    Hit::Sort(SortKey::Name) => Some(0),
                    Hit::Sort(SortKey::Size) => Some(1),
                    Hit::Sort(SortKey::Modified) => Some(2),
                    Hit::Sort(SortKey::Kind) => Some(3),
                    _ => None,
                });
                let scrollbar_hover =
                    self.hover == Some(Hit::ContentScrollbar) || self.scrollbar_drag.is_some();
                let input = glint::files_ui::FileViewInput {
                    items: &items,
                    viewport,
                    scroll_y: tab.scroll_y,
                    push_x,
                    push_y: tab.view_settle_y,
                    shift_y: self.view_shift_y.value,
                    view_fade,
                    grid: grid_mode.then_some(glint::files_ui::GridSpec {
                        icon_px: display_icon_px,
                    }),
                    sort: glint::files_ui::FileSort {
                        key: sort_key,
                        desc: self.prefs.sort_desc,
                    },
                    sort_hover,
                    scrollbar_hover,
                    scrollbar_press: self.scrollbar_drag.is_some(),
                };
                let painted = if grid_mode {
                    glint::files_ui::paint_file_grid(
                        &mut scene,
                        content,
                        &input,
                        &style,
                        &mut self.thumbnails,
                    )
                } else {
                    glint::files_ui::paint_file_list(
                        &mut scene,
                        content,
                        &input,
                        &style,
                        &mut self.thumbnails,
                    )
                };
                if grid_mode {
                    layout.grid_cols = painted.grid_cols;
                    layout.cell_w = painted.cell_w;
                    layout.cell_h = painted.cell_h;
                    layout.row_h = painted.cell_h;
                } else {
                    layout.row_h = painted.row_h;
                }
                layout.viewport = viewport;
                max_scroll_out = painted.max_scroll;
                content_scrollbar_metrics = painted.scrollbar;
                for (id, rect) in painted.items {
                    visible_items.push((id, rect));
                    let hit_rect = if grid_mode {
                        Rect {
                            x: rect.x + dp(4.),
                            y: rect.y + dp(3.),
                            w: (rect.w - dp(8.)).max(0.0),
                            h: (rect.h - dp(6.)).max(0.0),
                        }
                    } else {
                        Rect {
                            x: rect.x + dp(2.),
                            y: rect.y + dp(1.),
                            w: (rect.w - dp(4.)).max(0.0),
                            h: (rect.h - dp(2.)).max(0.0),
                        }
                    };
                    regions.push((hit_rect, Hit::Row(id)));
                }
                for (index, rect) in painted.headers {
                    let key = match index {
                        0 => SortKey::Name,
                        1 => SortKey::Size,
                        2 => SortKey::Modified,
                        _ => SortKey::Kind,
                    };
                    regions.push((rect, Hit::Sort(key)));
                }
                // Paint shrink-away exiting ghosts for recently deleted items.
                for ghost in &self.exiting_items {
                    let t = (ghost.elapsed / ghost.duration.max(0.001)).clamp(0.0, 1.0);
                    let alpha = (1.0 - t).max(0.0);
                    let pop = 1.0 - 0.2 * (t * t * t);
                    let cx = ghost.x + ghost.w * 0.5;
                    let cy = ghost.y + ghost.h * 0.5;
                    if cy < view_top - ghost.h || cy > view_bottom + ghost.h {
                        continue;
                    }
                    if ghost.grid {
                        let gbox = ghost.icon_px * pop;
                        let gcy = ghost.y + dp(12.0) + ghost.icon_px * 0.5;
                        scene.round_rect(
                            cx - gbox * 0.52,
                            gcy - gbox * 0.52,
                            gbox * 1.04,
                            gbox * 1.04,
                            dp(14.0).min(gbox * 0.28),
                            with_alpha(dim, 0.12 * alpha),
                        );
                        icon(&mut scene, cx, gcy, ghost.icon, gbox * 0.62, with_alpha(dim, alpha));
                        scene.icon_fill(1.0);
                        scene.text_anchored(
                            cx,
                            text_vcenter(ghost.y + ghost.h - dp(18.0), role_size(look, TypeRole::BodySmall)),
                            ellipsize(&ghost.name, (ghost.w - dp(16.0)).max(24.0), role_size(look, TypeRole::BodySmall)),
                            role_size(look, TypeRole::BodySmall),
                            role_weight(TypeRole::BodySmall),
                            with_alpha(ink, alpha),
                            FontFamily::Sans,
                            TextAnchor::Center,
                        );
                    } else {
                        icon(&mut scene, inner_x + dp(18.0), cy, ghost.icon, dp(21.0) * pop, with_alpha(dim, alpha));
                        scene.text(
                            inner_x + dp(42.0),
                            text_vcenter(cy, role_size(look, TypeRole::BodyMedium)),
                            ellipsize(&ghost.name, (inner_w - dp(80.0)).max(40.0), role_size(look, TypeRole::BodyMedium)),
                            role_size(look, TypeRole::BodyMedium),
                            role_weight(TypeRole::BodyMedium),
                            with_alpha(ink, alpha),
                            FontFamily::Sans,
                        );
                    }
                }
            }
        }

        if let Some(metrics) = content_scrollbar_metrics {
            regions.push((metrics.track, Hit::ContentScrollbar));
        }
        layout.scrollbar_metrics = content_scrollbar_metrics;

        // Status bar inside the bottom of the content pane.
        if content.w > 0.0 && content.h > 0.0 {
            let status_y = content.bottom() - status_h * 0.5 - dp(1.);
            let status_text = if let Some(tab) = self.tabs.get(self.active) {
                let admin_suffix = if tab.as_admin {
                    " · As administrator"
                } else {
                    ""
                };
                if tab_loading_visible(tab) {
                    "Loading…".into()
                } else if tab.error.is_some() {
                    String::new()
                } else if tab.shown.is_empty() {
                    if tab.query.is_empty() {
                        format!("0 items{admin_suffix}")
                    } else {
                        format!("0 matches{admin_suffix}")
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
                            "{selected} of {} selected · {}{admin_suffix}",
                            tab.shown.len(),
                            format_size(files_bytes)
                        )
                    } else {
                        format!("{selected} of {} selected{admin_suffix}", tab.shown.len())
                    }
                } else {
                    let n = tab.shown.len();
                    format!(
                        "{n} {}{admin_suffix}",
                        if n == 1 { "item" } else { "items" }
                    )
                }
            } else {
                String::new()
            };
            label(
                &mut scene,
                content.x + dp(20.),
                status_y,
                &status_text,
                content.w * 0.65,
                dim,
                TypeRole::LabelMedium,
            );
            if self.drag.is_some() || self.dnd_hover.is_some() {
                let count_text = match &self.drag {
                    Some(drag) if drag.paths.len() == 1 => " 1 item".to_owned(),
                    Some(drag) => format!(" {} items", drag.paths.len()),
                    None => String::new(),
                };
                let drop_text = format!(
                    "Drop to {}{count_text}",
                    if self.modifiers_copy_hint() {
                        "copy"
                    } else {
                        "move"
                    }
                );
                label_right(
                    &mut scene,
                    content.right() - dp(20.),
                    status_y,
                    &drop_text,
                    content.w * 0.45,
                    accent,
                    TypeRole::LabelMedium,
                    FontFamily::Sans,
                );
            } else if let Some(free) = self.active_tab().and_then(|tab| tab.free_bytes) {
                let free_text = format!("{} free", format_size(free));
                label_right(
                    &mut scene,
                    content.right() - dp(20.),
                    status_y,
                    &free_text,
                    content.w * 0.35,
                    dim,
                    TypeRole::LabelMedium,
                    FontFamily::Sans,
                );
            }
        }

        // Wide sidebar (sits directly on the translucent frame).
        let sidebar_w = if narrow { drawer_w } else { dock_w };
        let sidebar_rect = Rect {
            x: dp(6.),
            y: top_h + dp(2.),
            w: (sidebar_w - dp(12.)).max(0.0),
            h: (h - top_h - dp(6.) - chooser_h - dp(8.)).max(40.),
        };
        layout.sidebar = sidebar_rect;
        let mut sidebar_target = self.sidebar_pill_target;
        if !narrow && sidebar_rect.w > 2.0 {
            sidebar_target = self.draw_sidebar(
                &mut scene,
                sidebar_rect,
                &mut regions,
                look,
                theme,
                &mut layout,
                false,
                hover_anim,
                press_anim,
            );
        }

        // Preview pane.
        if preview_w > 1.0 && !narrow {
            let sheet_w = (preview_w - dp(12.)).max(0.0);
            let sheet = Rect {
                x: w - dp(12.) - sheet_w,
                y: content_y,
                w: sheet_w,
                h: (content_bottom - content_y).max(60.),
            };
            layout.preview = sheet;
            self.draw_preview(
                &mut scene,
                sheet,
                &mut regions,
                look,
                theme,
                &mut layout,
                hover_anim,
                press_anim,
            );
        }

        // Snackbar inside the reserved strip above the status bar.
        if let Some(snack) = self.snack.as_ref().filter(|_| !drawer_overlay) {
            let snack_h = dp(40.);
            let snack_rect = Rect {
                x: content.x + dp(14.),
                y: content.bottom() - status_h - dp(44.) + (1.0 - snack.opacity) * dp(12.),
                w: (content.w - dp(28.)).max(dp(60.)),
                h: snack_h,
            };
            let op = snack.opacity.clamp(0.0, 1.0);
            rounded(
                &mut scene,
                snack_rect,
                look.pill(snack_h),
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
                TypeRole::BodyMedium,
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
                    rounded(
                        &mut scene,
                        act_rect,
                        look.pill(act_rect.h),
                        with_alpha(accent, 0.16 * ht * op),
                    );
                }
                scene.text_anchored(
                    act_rect.cx(),
                    text_vcenter(act_rect.cy(), role_size(look, TypeRole::LabelLarge)),
                    action,
                    role_size(look, TypeRole::LabelLarge),
                    role_weight(TypeRole::LabelLarge),
                    with_alpha(accent, op),
                    FontFamily::Sans,
                    TextAnchor::Center,
                );
                regions.push((act_rect, hit));
            }
        }

        // Lively Material 3 Chooser action bar (open, multi-open, directory, save, save-files).
        if let Some(cfg) = self.chooser.clone() {
            if !drawer_overlay {
                let bar = Rect {
                    x: dp(12.),
                    y: h - chooser_h - dp(2.),
                    w: (w - dp(24.)).max(dp(120.)),
                    h: (chooser_h - dp(8.)).max(dp(44.)),
                };
                layout.chooser_rect = bar;
                scene.outlined_round_rect(
                    bar.x,
                    bar.y,
                    bar.w,
                    bar.h,
                    rad(20.),
                    1.0,
                    high_fill,
                    with_alpha(outline, 0.4),
                );
                regions.push((bar, Hit::DialogCard));

                let gap = dp(8.);
                let btn_h = dp(34.);
                let save_single = cfg.is_save_single();
                let action_row_cy = if save_single {
                    bar.bottom() - dp(24.)
                } else {
                    bar.cy()
                };

                // Top row in SaveFile mode: Material 3 outlined filename input + overwrite warning chip.
                if save_single {
                    let input_h = dp(34.);
                    let input_y = bar.y + dp(10.);
                    let label_w = dp(64.);
                    label(
                        &mut scene,
                        bar.x + dp(16.),
                        input_y + input_h * 0.5,
                        "Name",
                        label_w,
                        dim,
                        TypeRole::LabelLarge,
                    );
                    let candidate_exists = !self.chooser_name.trim().is_empty()
                        && self.current_path().join(self.chooser_name.trim()).exists();
                    let warn_w = if candidate_exists { dp(138.) } else { 0.0 };
                    let input_x = bar.x + dp(16.) + label_w;
                    let input_w = (bar.right() - dp(14.) - input_x - warn_w - if warn_w > 0.0 { gap } else { 0.0 }).max(dp(90.));
                    let input_rect = Rect {
                        x: input_x,
                        y: input_y,
                        w: input_w,
                        h: input_h,
                    };
                    let focused = self.chooser_name_focused;
                    scene.outlined_round_rect(
                        input_rect.x,
                        input_rect.y,
                        input_rect.w,
                        input_rect.h,
                        rad(10.),
                        if focused { 1.8 } else { 1.0 },
                        with_alpha(lowest, 0.96),
                        if focused {
                            accent
                        } else {
                            with_alpha(outline, 0.6)
                        },
                    );
                    let font_sz = role_size(look, TypeRole::BodyMedium);
                    let tx = input_rect.x + dp(12.);
                    let avail = (input_rect.w - dp(24.)).max(dp(16.));
                    if self.chooser_name.is_empty() {
                        label(
                            &mut scene,
                            tx,
                            input_rect.cy(),
                            "Enter file name…",
                            avail,
                            with_alpha(dim, 0.55),
                            TypeRole::BodyMedium,
                        );
                    } else {
                        // Selection highlight when anchor != cursor
                        let a = self.chooser_name_anchor.min(self.chooser_name.len());
                        let c = self.chooser_name_cursor.min(self.chooser_name.len());
                        let body_w = role_weight(TypeRole::BodyMedium);
                        if focused && a != c {
                            let (lo, hi) = if a < c { (a, c) } else { (c, a) };
                            let x0 = tx
                                + glint::desktop_widgets::text_width(
                                    &self.chooser_name[..lo],
                                    font_sz,
                                    body_w,
                                );
                            let x1 = (tx
                                + glint::desktop_widgets::text_width(
                                    &self.chooser_name[..hi],
                                    font_sz,
                                    body_w,
                                ))
                            .min(input_rect.right() - dp(8.));
                            rounded(
                                &mut scene,
                                Rect {
                                    x: x0,
                                    y: input_rect.y + dp(6.),
                                    w: (x1 - x0).max(2.0),
                                    h: input_rect.h - dp(12.),
                                },
                                4.0,
                                with_alpha(accent, 0.25),
                            );
                        }
                        label(
                            &mut scene,
                            tx,
                            input_rect.cy(),
                            &self.chooser_name,
                            avail,
                            ink,
                            TypeRole::BodyMedium,
                        );
                    }
                    if focused && widgets::caret_blink_visible(self.caret_elapsed) {
                        let byte = self.chooser_name_cursor.min(self.chooser_name.len());
                        let cx = (tx
                            + glint::desktop_widgets::text_width(
                                &self.chooser_name[..byte],
                                font_sz,
                                role_weight(TypeRole::BodyMedium),
                            ))
                        .min(input_rect.right() - dp(10.));
                        let ch = input_rect.h * 0.54;
                        scene.round_rect(
                            cx,
                            input_rect.cy() - ch * 0.5,
                            1.8,
                            ch,
                            0.9,
                            accent,
                        );
                    }
                    regions.push((input_rect, Hit::ChooserNameInput));

                    if candidate_exists {
                        let wr = Rect {
                            x: input_rect.right() + gap,
                            y: input_rect.y + dp(3.),
                            w: warn_w,
                            h: input_h - dp(6.),
                        };
                        rounded(&mut scene, wr, look.pill(wr.h), with_alpha(error_container, 0.9));
                        scene.text_anchored(
                            wr.cx(),
                            text_vcenter(wr.cy(), role_size(look, TypeRole::LabelSmall)),
                            "Exists · will replace",
                            role_size(look, TypeRole::LabelSmall),
                            600,
                            on_error_container,
                            FontFamily::Sans,
                            TextAnchor::Center,
                        );
                    }
                }

                // Action buttons on the right of the action row
                let accept_label = cfg.effective_accept_label();
                let accept_w = (glint::desktop_widgets::text_width(
                    accept_label,
                    role_size(look, TypeRole::LabelLarge),
                    role_weight(TypeRole::LabelLarge),
                ) + dp(32.))
                .max(dp(84.));
                let cancel_w = dp(78.);
                let show_folder_btn = cfg.mode == crate::chooser::ChooserMode::SaveFiles;
                let folder_w = if show_folder_btn { dp(124.) } else { 0.0 };
                let has_filters = !cfg.filters.is_empty();
                let filter_label = cfg
                    .current_filter()
                    .map(|f| f.label.as_str())
                    .unwrap_or("All files");
                let filter_w = if has_filters {
                    (glint::desktop_widgets::text_width(
                        filter_label,
                        role_size(look, TypeRole::LabelMedium),
                        role_weight(TypeRole::LabelMedium),
                    ) + dp(38.))
                    .clamp(dp(96.), dp(180.))
                } else {
                    0.0
                };

                let mut rx = bar.right() - dp(14.);
                let accept_rect = Rect {
                    x: rx - accept_w,
                    y: action_row_cy - btn_h * 0.5,
                    w: accept_w,
                    h: btn_h,
                };
                rx = accept_rect.x - gap;
                let folder_rect = if show_folder_btn {
                    let r = Rect {
                        x: rx - folder_w,
                        y: accept_rect.y,
                        w: folder_w,
                        h: btn_h,
                    };
                    rx = r.x - gap;
                    Some(r)
                } else {
                    None
                };
                let cancel_rect = Rect {
                    x: rx - cancel_w,
                    y: accept_rect.y,
                    w: cancel_w,
                    h: btn_h,
                };
                rx = cancel_rect.x - gap;
                let filter_rect = if has_filters {
                    let r = Rect {
                        x: rx - filter_w,
                        y: accept_rect.y,
                        w: filter_w,
                        h: btn_h,
                    };
                    rx = r.x - gap;
                    Some(r)
                } else {
                    None
                };
                layout.select_file = Some(accept_rect);

                // Left status pill: lively selection count or destination folder summary
                let selection = self.selected_paths();
                let left_text = if save_single {
                    format!("In: {}", path_title(&self.current_path(), &self.home))
                } else if cfg.mode == crate::chooser::ChooserMode::SaveFiles && !cfg.save_files.is_empty() {
                    format!(
                        "Save {} files into {}",
                        cfg.save_files.len(),
                        path_title(&self.current_path(), &self.home)
                    )
                } else if selection.len() == 1 {
                    path_title(&selection[0], &self.home)
                } else if selection.len() > 1 {
                    format!("{} files selected", selection.len())
                } else {
                    format!("Folder: {}", path_title(&self.current_path(), &self.home))
                };
                let pill_avail = (rx - bar.x - dp(22.)).max(dp(24.));
                let pill_text_w = glint::desktop_widgets::text_width(
                    &left_text,
                    role_size(look, TypeRole::LabelLarge),
                    role_weight(TypeRole::LabelLarge),
                ) + dp(26.);
                let badge_rect = Rect {
                    x: bar.x + dp(14.),
                    y: action_row_cy - dp(14.),
                    w: pill_text_w.min(pill_avail),
                    h: dp(28.),
                };
                rounded(
                    &mut scene,
                    badge_rect,
                    look.pill(badge_rect.h),
                    with_alpha(
                        if selection.is_empty() {
                            highest
                        } else {
                            secondary_container
                        },
                        0.85,
                    ),
                );
                label(
                    &mut scene,
                    badge_rect.x + dp(12.),
                    badge_rect.cy(),
                    &left_text,
                    (badge_rect.w - dp(22.)).max(dp(12.)),
                    ink,
                    TypeRole::LabelLarge,
                );

                // Filter dropdown button
                if let Some(fr) = filter_rect {
                    let ht = av(hover_anim, &Hit::ChooserFilterButton);
                    scene.outlined_round_rect(
                        fr.x,
                        fr.y,
                        fr.w,
                        fr.h,
                        look.pill(fr.h),
                        1.0,
                        with_alpha(
                            if self.chooser_filter_open {
                                secondary_container
                            } else {
                                lowest
                            },
                            0.9,
                        ),
                        with_alpha(
                            if self.chooser_filter_open {
                                accent
                            } else {
                                outline
                            },
                            0.65,
                        ),
                    );
                    if ht > 0.01 {
                        rounded(&mut scene, fr, look.pill(fr.h), with_alpha(ink, 0.08 * ht));
                    }
                    let pt_f = av(press_anim, &Hit::ChooserFilterButton);
                    if pt_f > 0.01 {
                        rounded(&mut scene, fr, look.pill(fr.h), with_alpha(ink, 0.10 * pt_f));
                    }
                    for (r_hit, (rx, ry), tween) in &self.ripples {
                        if *r_hit == Hit::ChooserFilterButton {
                            let (grow, fade) = tween.progress();
                            glint::widgets::press_ripple(
                                &mut scene,
                                fr,
                                [look.pill(fr.h); 4],
                                (*rx - fr.x, *ry - fr.y),
                                grow,
                                fade,
                                0.16,
                                ink,
                            );
                        }
                    }
                    label(
                        &mut scene,
                        fr.x + dp(12.),
                        fr.cy(),
                        filter_label,
                        (fr.w - dp(32.)).max(dp(16.)),
                        ink,
                        TypeRole::LabelMedium,
                    );
                    icon(
                        &mut scene,
                        fr.right() - dp(14.),
                        fr.cy(),
                        if self.chooser_filter_open {
                            "expand_less"
                        } else {
                            "expand_more"
                        },
                        dp(17.),
                        dim,
                    );
                    regions.push((fr, Hit::ChooserFilterButton));

                    // Floating Material 3 filter selector card directly above the filter button
                    if self.chooser_filter_open {
                        let row_h = dp(32.);
                        let pad = dp(6.);
                        let card_h = pad * 2.0 + cfg.filters.len() as f32 * row_h;
                        let card_w = fr.w.max(dp(180.));
                        let card_x = (fr.right() - card_w).max(dp(12.));
                        let card_y = (fr.y - card_h - dp(6.)).max(top_h + dp(8.));
                        let card = Rect {
                            x: card_x,
                            y: card_y,
                            w: card_w,
                            h: card_h,
                        };
                        scene.soft_shadow_round_rect(
                            card.x,
                            card.y + dp(3.),
                            card.w,
                            card.h,
                            rad(14.),
                            dp(12.),
                            [0.0, 0.0, 0.0, 0.28],
                        );
                        scene.outlined_round_rect(
                            card.x,
                            card.y,
                            card.w,
                            card.h,
                            rad(14.),
                            1.0,
                            high_fill,
                            with_alpha(outline, 0.5),
                        );
                        regions.push((card, Hit::DialogCard));
                        for (idx, filt) in cfg.filters.iter().enumerate() {
                            let rr = Rect {
                                x: card.x + pad,
                                y: card.y + pad + idx as f32 * row_h,
                                w: card.w - pad * 2.0,
                                h: row_h,
                            };
                            let opt_hit = Hit::ChooserFilterOption(idx);
                            let active = idx == cfg.active_filter;
                            if active {
                                rounded(
                                    &mut scene,
                                    rr,
                                    rad(8.),
                                    with_alpha(secondary_container, 0.9),
                                );
                            }
                            let h_opt = av(hover_anim, &opt_hit);
                            let p_opt = av(press_anim, &opt_hit);
                            let r_opt = rad((8.0 + 3.0 * p_opt).min(rr.h * 0.5));
                            if h_opt > 0.01 {
                                rounded(&mut scene, rr, r_opt, with_alpha(ink, 0.10 * h_opt));
                            }
                            if p_opt > 0.01 {
                                rounded(&mut scene, rr, r_opt, with_alpha(ink, 0.12 * p_opt));
                            }
                            for (r_hit, (rx, ry), tween) in &self.ripples {
                                if *r_hit == opt_hit {
                                    let (grow, fade) = tween.progress();
                                    glint::widgets::press_ripple(
                                        &mut scene,
                                        rr,
                                        [r_opt; 4],
                                        (*rx - rr.x, *ry - rr.y),
                                        grow,
                                        fade,
                                        0.16,
                                        ink,
                                    );
                                }
                            }
                            label(
                                &mut scene,
                                rr.x + dp(10.),
                                rr.cy(),
                                &filt.label,
                                (rr.w - dp(32.)).max(dp(20.)),
                                ink,
                                TypeRole::LabelMedium,
                            );
                            if active {
                                icon(
                                    &mut scene,
                                    rr.right() - dp(14.),
                                    rr.cy(),
                                    "check",
                                    dp(16.),
                                    accent,
                                );
                            }
                            regions.push((rr, opt_hit));
                        }
                    }
                }

                // Cancel / Select folder / Primary accept buttons with spring press morph
                let mut btns: Vec<(Rect, Hit, &str, bool)> =
                    vec![(cancel_rect, Hit::ChooserCancel, "Cancel", false)];
                if let Some(fr) = folder_rect {
                    btns.push((fr, Hit::ChooserFolder, "Select folder", false));
                }
                btns.push((accept_rect, Hit::ChooserAccept, accept_label, true));
                for (rect, hit, text, primary) in btns {
                    let pt = av(press_anim, &hit);
                    let ht = av(hover_anim, &hit);
                    let r_btn = (look.pill(rect.h) * (1.0 - 0.35 * pt)).max(dp(8.));
                    if primary {
                        rounded(&mut scene, rect, r_btn, accent_container);
                    }
                    if ht > 0.01 {
                        rounded(
                            &mut scene,
                            rect,
                            r_btn,
                            with_alpha(if primary { ink } else { highest }, 0.14 * ht),
                        );
                    }
                    if pt > 0.01 {
                        rounded(
                            &mut scene,
                            rect,
                            r_btn,
                            with_alpha(if primary { ink } else { accent }, 0.12 * pt),
                        );
                    }
                    for (r_hit, (rx, ry), tween) in &self.ripples {
                        if *r_hit == hit {
                            let (grow, fade) = tween.progress();
                            glint::widgets::press_ripple(
                                &mut scene,
                                rect,
                                [r_btn; 4],
                                (*rx - rect.x, *ry - rect.y),
                                grow,
                                fade,
                                0.18,
                                if primary { on_accent_container } else { accent },
                            );
                        }
                    }
                    scene.text_anchored(
                        rect.cx(),
                        text_vcenter(rect.cy(), role_size(look, TypeRole::LabelLarge)),
                        text,
                        role_size(look, TypeRole::LabelLarge),
                        role_weight(TypeRole::LabelLarge),
                        if primary { on_accent_container } else { accent },
                        FontFamily::Sans,
                        TextAnchor::Center,
                    );
                    regions.push((rect, hit));
                }
            }
        }

        // Selection marquee band.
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
                    rad(8.),
                    1.0,
                    with_alpha(accent, 0.14),
                    with_alpha(accent, 0.55),
                );
            }
        }

        // Separate overlay scene rendered via Renderer::render_layers so menus and
        // dialogs sit cleanly over live text/images without wiping the base scene
        // and without dimming the window on right-click.
        let mut overlay: Option<Scene> = None;
        let modal_frame = glint::modal::ModalFrame::new(self.modal_progress);
        let mut dialog_card: Option<(Rect, f32)> = None;
        let show_tooltip = !overlay_open
            && !drawer_overlay
            && self.tooltip_alpha > 0.02
            && self.tooltip_hit.is_some();
        if drawer_overlay || overlay_open || show_tooltip {
            let mut ov = Scene::new([0.0; 4]);
            if drawer_overlay {
                let scrim = Rect {
                    x: 0.0,
                    y: top_h,
                    w,
                    h: (h - top_h).max(0.0),
                };
                let dim_t = (drawer_w / dp(SIDEBAR_W)).clamp(0.0, 1.0);
                rounded(&mut ov, scrim, 0.0, [0.0, 0.0, 0.0, 0.34 * dim_t]);
                regions.push((scrim, Hit::DrawerScrim));
                let drawer_rect = Rect {
                    x: 0.0,
                    y: top_h + dp(4.),
                    w: drawer_w.max(0.0),
                    h: (h - top_h - dp(8.) - chooser_h - dp(6.)).max(40.),
                };
                layout.sidebar = drawer_rect;
                sidebar_target = self.draw_sidebar(
                    &mut ov,
                    drawer_rect,
                    &mut regions,
                    look,
                    theme,
                    &mut layout,
                    true,
                    hover_anim,
                    press_anim,
                );
            }
            let dialog_ref = self.dialog.as_ref().or(self.dialog_closing.as_ref());
            if let Some(dialog) = dialog_ref {
                rounded(
                    &mut ov,
                    Rect {
                        x: 0.0,
                        y: 0.0,
                        w,
                        h,
                    },
                    0.0,
                    [0.0, 0.0, 0.0, 0.30 * modal_frame.scrim],
                );
                regions.push((
                    Rect {
                        x: 0.0,
                        y: 0.0,
                        w,
                        h,
                    },
                    Hit::ModalScrim,
                ));
                let regions_before = regions.len();
                let mut content = Scene::new([0.0; 4]);
                let (card, radius) = self.draw_dialog(
                    &mut content,
                    dialog,
                    w,
                    h,
                    &mut regions,
                    look,
                    theme,
                    1.0,
                    hover_anim,
                    press_anim,
                );
                modal_frame.paint(&mut ov, &content, card);
                dialog_card = Some((modal_frame.rect(card, card), radius * modal_frame.scale));
                if self.dialog.is_some() {
                    for (rect, _) in &mut regions[regions_before..] {
                        *rect = modal_frame.rect(*rect, card);
                    }
                } else {
                    regions.truncate(regions_before);
                }
            }
            // When the native popup surface is live the menu paints
            // there (compositor-flipped, frosted glass); the in-window
            // paint below is the fallback for when popup creation
            // failed.
            if !self.menu_popup_active {
                if let Some(menu) = &self.menu {
                    regions.push((
                        Rect {
                            x: 0.0,
                            y: 0.0,
                            w,
                            h,
                        },
                        Hit::MenuScrim,
                    ));
                    self.draw_menu(
                        &mut ov,
                        menu,
                        w,
                        h,
                        &mut regions,
                        look,
                        theme,
                        self.menu_alpha.clamp(0.0, 1.0),
                        hover_anim,
                        press_anim,
                    );
                }
            }
            if show_tooltip {
                if let Some(tip_hit) = &self.tooltip_hit {
                    if let (Some(text), Some(anchor_rect)) = (
                        self.tooltip_label_for(tip_hit),
                        regions
                            .iter()
                            .rev()
                            .find(|(_, rh)| rh == tip_hit)
                            .map(|(r, _)| *r),
                    ) {
                        let mut style = TooltipStyle::lucid(scale, scale);
                        style.alpha = self.tooltip_alpha.clamp(0.0, 1.0);
                        widgets::tooltip(
                            &mut ov,
                            Rect::new(0.0, 0.0, w, h),
                            TooltipAnchor::Below {
                                center_x: anchor_rect.cx(),
                                top_y: anchor_rect.bottom() + dp(6.),
                            },
                            text,
                            None,
                            theme,
                            style,
                        );
                    }
                }
            }
            overlay = Some(ov);
        }

        self.regions = regions;
        self.layout = layout;
        self.max_scroll = max_scroll_out;
        self.tab_pill_target = pill_target;
        self.sidebar_pill_target = sidebar_target;
        self.visible_items = visible_items;
        self.dirty = false;
        // Modal backdrop: the window stays sharp and opaque, dimmed
        // by the overlay scrim, with a frosted blur clipped tight to
        // the popup card so it never bleeds over the drop shadow.
        // Fade the frost with the card while keeping the blur radius steady.
        let scene = if let Some((card, card_radius)) = dialog_card {
            scene.frosted_clipped(
                dp(20.0),
                glint::render::BlurClip {
                    rect: [card.x, card.y, card.w, card.h],
                    radius: card_radius,
                    feather: 0.0,
                },
                modal_frame.alpha,
            )
        } else {
            scene
        };
        (scene, overlay)
    }
}
