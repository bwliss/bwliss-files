// SPDX-License-Identifier: MPL-2.0
//! FilesWindow preview, dialogs, animation tick, pointer and.

use super::*;

impl FilesWindow {
    pub fn open_properties(&mut self) {
        let selected = self.selected_entries();
        let (title, text, rows) = if selected.len() == 1 {
            let entry = &selected[0];
            let mut rows = metadata_rows(&entry.path);
            if let Some((w, h)) = self.preview_dimensions_for(&entry.path) {
                rows.push(("Dimensions".into(), format!("{w} × {h}")));
            }
            if self.in_trash_view() {
                if let Some(record) = ops::trash_record_for_payload(&entry.path) {
                    rows.push((
                        "Original path".into(),
                        if record.has_info {
                            record.original.to_string_lossy().into_owned()
                        } else {
                            "Unknown — no Trash record".into()
                        },
                    ));
                    if let Some(deleted) = record.deleted {
                        rows.push(("Deleted".into(), format_modified(deleted)));
                    }
                }
            }
            (
                entry.name.clone(),
                entry.path.to_string_lossy().into_owned(),
                rows,
            )
        } else if selected.len() > 1 {
            let files = selected.iter().filter(|entry| !entry.folder).count();
            let folders = selected.len() - files;
            let bytes: u64 = selected.iter().map(|entry| entry.bytes).sum();
            let rows = vec![
                ("Kind".into(), "Selection".into()),
                ("Items".into(), format!("{files} files, {folders} folders")),
                ("Size".into(), format_size(bytes)),
                (
                    "Folder".into(),
                    self.current_path().to_string_lossy().into_owned(),
                ),
            ];
            (
                format!("{} items", selected.len()),
                self.current_path().to_string_lossy().into_owned(),
                rows,
            )
        } else {
            let path = self.current_path();
            let mut rows = metadata_rows(&path);
            for entry in self.active_tab().into_iter().flat_map(|tab| &tab.entries) {
                let _ = entry;
            }
            if let Some(tab) = self.active_tab() {
                if let Some(data) = &self.preview.data {
                    if data.is_dir {
                        if let Some((files, dirs, more)) = data.folder_counts {
                            rows.retain(|(label, _)| label != "Contains");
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
                            rows.insert(2, ("Contains".into(), text));
                        }
                    }
                }
                let _ = tab;
            }
            (
                path_title(&path, &self.home),
                path.to_string_lossy().into_owned(),
                rows,
            )
        };
        self.dialog = Some(Dialog {
            kind: DialogKind::Properties,
            title,
            text,
            rows,
            open_with: None,
            name_input: None,
            delete_paths: Vec::new(),
            delete_infos: Vec::new(),
            empty_trash: false,
            buttons: vec![DialogButton {
                label: "Close".into(),
                choice: DialogChoice::Close,
                primary: true,
                danger: false,
            }],
        });
        self.hover = None;
        self.pressed = None;
        self.dirty = true;
    }

    pub fn preview_dimensions_for(&self, path: &Path) -> Option<(u32, u32)> {
        if matches!(&self.preview.subject, Some(PreviewSubject::One(subject)) if subject == path) {
            if let Some(data) = &self.preview.data {
                return data.image_dims;
            }
        }
        self.preview
            .cache
            .get(path)
            .and_then(|data| data.image_dims)
    }

    pub fn preview_subject(&self) -> Option<PreviewSubject> {
        let w = self.target.logical_w as f32;
        let scale = self.scene_scale();
        let narrow = w < 700.0 * scale;
        if !self.prefs.preview || narrow || w < 900.0 * scale {
            return None;
        }
        let tab = self.active_tab()?;
        if tab.selected.len() == 1 {
            let index = *tab.selected.iter().next()?;
            let entry = tab
                .shown
                .get(index)
                .and_then(|&item| tab.entries.get(item))?;
            Some(PreviewSubject::One(entry.path.clone()))
        } else if tab.selected.len() > 1 {
            let paths = self.selected_paths();
            Some(PreviewSubject::Many(paths))
        } else if !tab.path().as_os_str().is_empty() {
            Some(PreviewSubject::Folder(tab.path().to_path_buf()))
        } else {
            None
        }
    }

    pub fn tick_preview(&mut self) -> bool {
        let mut animating = false;
        let subject = self.preview_subject();
        if subject != self.preview.subject {
            self.preview.subject = subject.clone();
            self.preview.data = None;
            self.preview.pending = None;
            self.preview.pending_for = None;
            self.preview.wanted = None;
            if let Some(PreviewSubject::One(path)) | Some(PreviewSubject::Folder(path)) = &subject {
                if let Some(data) = self.preview.cache.get(path) {
                    self.preview.data = Some(data.clone());
                } else {
                    self.preview.wanted = subject.clone().map(|subject| (subject, Instant::now()));
                }
            }
            self.dirty = true;
        }
        if let Some(receiver) = &self.preview.pending {
            match receiver.try_recv() {
                Ok(data) => {
                    if let Some(path) = self.preview.pending_for.take() {
                        if self.preview.cache.len() > 24 {
                            self.preview.cache.clear();
                        }
                        self.preview.cache.insert(path, data.clone());
                    }
                    self.preview.data = Some(data);
                    self.preview.pending = None;
                    self.dirty = true;
                }
                Err(TryRecvError::Empty) => {
                    animating = true;
                }
                Err(TryRecvError::Disconnected) => {
                    self.preview.pending = None;
                    self.preview.pending_for = None;
                }
            }
        }
        if self.preview.pending.is_none() {
            if let Some((subject, at)) = self.preview.wanted.clone() {
                if at.elapsed() >= Duration::from_millis(80) {
                    let is_dir = matches!(&subject, PreviewSubject::Folder(_));
                    match subject {
                        PreviewSubject::One(path) | PreviewSubject::Folder(path) => {
                            if let Some(data) = self.preview.cache.get(&path) {
                                self.preview.data = Some(data.clone());
                                self.preview.wanted = None;
                                self.dirty = true;
                            } else {
                                let thread_path = path.clone();
                                self.preview.pending = Some(atomical::io_pool().submit_result(move || {
                                    ops::load_preview(&thread_path, is_dir)
                                }));
                                self.preview.pending_for = Some(path);
                                self.preview.wanted = None;
                            }
                        }
                        PreviewSubject::Many(_) => {
                            self.preview.wanted = None;
                        }
                    }
                } else {
                    animating = true;
                }
            }
        }
        animating
    }

    pub fn resolve_dialog_choice(&mut self, choice: DialogChoice, out: &mut Outcome) {
        match choice {
            DialogChoice::Close => {
                if let Some(dialog) = self.dialog.take() {
                    self.dialog_closing = Some(dialog);
                }
            }
            DialogChoice::Conflict(resolution) => self.resolve_conflict(resolution),
            DialogChoice::DeleteForever => self.resolve_delete_forever(),
            DialogChoice::ConfirmOverwrite => {
                if let Some(dialog) = self.dialog.take() {
                    self.dialog_closing = Some(dialog);
                }
                if let Some(path) = self.pending_overwrite.take() {
                    *out = Outcome::Choose(vec![path]);
                }
            }
            DialogChoice::OpenWith => {
                let Some(data) = self
                    .dialog
                    .as_ref()
                    .and_then(|dialog| dialog.open_with.as_ref())
                else {
                    return;
                };
                let Some(app) = data.apps.get(data.picked) else {
                    return;
                };
                let picked_app = app.app.clone();
                let paths = data.paths.clone();
                let mime = data.mime.clone();
                let always = data.always;
                if always {
                    let _ = ops::set_default_app(&mime, &picked_app.id);
                }
                let (program, args, env) = ops::desktop_app_command(&picked_app, &paths);
                *out = Outcome::Spawn {
                    program,
                    args,
                    env,
                    label: picked_app.name.clone(),
                };
                if let Some(dialog) = self.dialog.take() {
                    self.dialog_closing = Some(dialog);
                }
            }
            DialogChoice::CreateFolder => {
                let taken: Vec<String> = self
                    .active_tab()
                    .map(|tab| {
                        tab.entries
                            .iter()
                            .map(|e| e.name.clone())
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let problem = self
                    .dialog
                    .as_ref()
                    .map(|dialog| dialog.name_problem(&taken))
                    .unwrap_or_default();
                if !problem.is_empty() && problem.trim() != problem {

                    self.dirty = true;
                    return;
                }
                if !problem.is_empty() {
                    self.dirty = true;
                    return;
                }
                let closing = self.dialog.clone();
                self.create_folder_from_input();
                self.dialog_closing = closing;
            }
        }
        self.dirty = true;
    }

    pub fn tick(&mut self, dt: f32, look: &LookConfig) -> bool {
        self.dirty |= self.thumbnails.poll();
        let mut animating = self.thumbnails.is_pending();

        self.motion_scale = look.motion_scale;
        let snap_motion = motion_snap(look.motion_scale, self.reduced_motion);
        let dt_m = motion_dt(dt, look.motion_scale, self.reduced_motion);

        let prefs = self.prefs.clone();
        let mut any_loading = false;
        let mut any_searching = false;
        for index in 0..self.tabs.len() {
            let loaded = poll_tab(&mut self.tabs[index], &prefs);
            let searched = poll_search(&mut self.tabs[index], &prefs);
            if loaded || searched {
                if let Some(cfg) = self.chooser.as_ref() {
                    let filter = cfg.current_filter();
                    let dirs_only = cfg.is_directory();
                    if filter.is_some() || dirs_only {
                        apply_filter_with_chooser(&mut self.tabs[index], &prefs, filter, dirs_only);
                    }
                }
                self.dirty = true;
                if index == self.active {
                    animating = true;
                }
            }
            any_searching |= self.tabs[index].searching();
            if index == self.active && self.tabs[index].pending.is_some() {
                any_loading = true;
            }
        }
        if any_searching {
            animating = true;
        }
        if any_loading {
            self.loading_phase += dt / 0.65;
            self.dirty = true;
            animating = true;
        }

        if self.bar_edit.is_some() || self.rename.is_some() || self.chooser_name_focused {
            let prev = widgets::caret_blink_visible(self.caret_elapsed);
            self.caret_elapsed += dt;
            if widgets::caret_blink_visible(self.caret_elapsed) != prev {
                self.dirty = true;
            }
            animating = true;
        } else {
            self.caret_elapsed = 0.0;
        }

        if let Some(tab) = self.tabs.get_mut(self.active) {
            let next_push = approach(tab.view_push, 0.0, dt_m, 14.0);
            if (next_push - tab.view_push).abs() > 0.05 {
                tab.view_push = next_push;
                self.dirty = true;
                animating = true;
            } else if tab.view_push != 0.0 {
                tab.view_push = 0.0;
                self.dirty = true;
            }
            let next_settle_y = approach(tab.view_settle_y, 0.0, dt_m, 16.0);
            if (next_settle_y - tab.view_settle_y).abs() > 0.05 {
                tab.view_settle_y = next_settle_y;
                self.dirty = true;
                animating = true;
            } else if tab.view_settle_y != 0.0 {
                tab.view_settle_y = 0.0;
                self.dirty = true;
            }
            let next_fade = approach(tab.view_fade, 1.0, dt_m, 15.0);
            if (next_fade - tab.view_fade).abs() > 0.004 {
                tab.view_fade = next_fade;
                self.dirty = true;
                animating = true;
            } else if tab.view_fade != 1.0 {
                tab.view_fade = 1.0;
                self.dirty = true;
            }
        }

        let w = self.target.logical_w as f32;
        let scale = (look.dp(100.) / 100.).clamp(0.7, 1.5).min(w / 540.0);
        self.layout_scale = scale;
        let narrow = w < 700.0 * scale;
        if self.narrow != narrow {
            self.narrow = narrow;
            if narrow {
                self.drawer_open = false;
            }
        }
        let dock_target = if narrow {
            if self.drawer_open {
                (SIDEBAR_W * scale).min(w * 0.78)
            } else {
                0.0
            }
        } else if self.prefs.sidebar {
            SIDEBAR_W * scale
        } else {
            0.0
        };
        let preview_target = if self.prefs.preview && w >= 900.0 * scale && !narrow {
            PREVIEW_W * scale
        } else {
            0.0
        };
        if !self.layout_init {
            self.layout_init = true;
            self.dock_w = dock_target;
            self.preview_w = preview_target;
            self.dirty = true;
        }
        let next_dock = approach(self.dock_w, dock_target, dt_m, 18.0);
        if (next_dock - self.dock_w).abs() > 0.01 {
            self.dock_w = next_dock;
            self.dirty = true;
            animating = true;
        } else {
            self.dock_w = dock_target;
        }
        let next_preview = approach(self.preview_w, preview_target, dt_m, 18.0);
        if (next_preview - self.preview_w).abs() > 0.01 {
            self.preview_w = next_preview;
            self.dirty = true;
            animating = true;
        } else {
            self.preview_w = preview_target;
        }

        let max_scroll = self.max_scroll.max(0.0);
        let mut scroll_dirty = false;
        let mut scroll_animating = false;
        if let Some(tab) = self.active_tab_mut() {
            if let Some(anim) = &mut tab.scroll_anim {
                if snap_motion {
                    let to = anim.to.clamp(0.0, max_scroll);
                    tab.scroll_y = to;
                    tab.scroll_target = to;
                    tab.scroll_anim = None;
                } else {

                    anim.elapsed += dt;
                    let t = (anim.elapsed / anim.duration.max(0.001)).clamp(0.0, 1.0);
                    let value = anim.from + (anim.to - anim.from) * ease_out_cubic(t);
                    tab.scroll_y = value.clamp(0.0, max_scroll);
                    tab.scroll_target = anim.to.clamp(0.0, max_scroll);
                    if t >= 1.0 {
                        tab.scroll_y = anim.to.clamp(0.0, max_scroll);
                        tab.scroll_target = tab.scroll_y;
                        tab.scroll_anim = None;
                    }
                }
                scroll_dirty = true;
                scroll_animating = true;
            } else if tab.coasting && snap_motion {
                tab.scroll_y = tab.scroll_target.clamp(0.0, max_scroll);
                tab.pad_velocity = 0.0;
                tab.coasting = false;
                scroll_dirty = true;
                scroll_animating = true;
            } else if tab.coasting {
                let velocity = tab.pad_velocity;
                tab.scroll_y = (tab.scroll_y + velocity * dt).clamp(0.0, max_scroll);
                tab.scroll_target = tab.scroll_y;
                tab.pad_velocity *= (-dt_m * 7.0).exp();
                if tab.scroll_y <= 0.0 || tab.scroll_y >= max_scroll || tab.pad_velocity.abs() < 8.0
                {
                    tab.pad_velocity = 0.0;
                    tab.coasting = false;
                }
                scroll_dirty = true;
                scroll_animating = true;
            } else if (tab.scroll_y - tab.scroll_target).abs() > 0.5 {
                tab.scroll_y = approach(
                    tab.scroll_y,
                    tab.scroll_target.clamp(0.0, max_scroll),
                    dt_m,
                    16.0,
                );
                scroll_dirty = true;
                scroll_animating = true;
            } else if tab.scroll_y > max_scroll {
                tab.scroll_y = max_scroll;
                tab.scroll_target = max_scroll;
                scroll_dirty = true;
            }
            if matches!(tab.scroll_anim, Some(anim) if anim.elapsed < anim.duration) {
                scroll_animating = true;
            }
        }
        if scroll_dirty {
            self.dirty = true;
        }
        if scroll_animating {
            animating = true;
        }
        let path_max = self.layout.path_max_scroll.max(0.0);
        if self.path_scroll_follow_end {
            if (self.path_scroll - path_max).abs() > 0.01 {
                self.path_scroll = path_max;
                self.dirty = true;
            }
        } else if self.path_scroll > path_max {
            self.path_scroll = path_max;
            self.dirty = true;
        }

        self.sidebar_scroll_target = self.sidebar_scroll_target.clamp(
            0.0,
            (self.layout.sidebar_content_h - self.layout.sidebar.h).max(0.0),
        );
        if (self.sidebar_scroll_target - self.sidebar_scroll).abs() > 0.1 {
            self.sidebar_scroll =
                approach(self.sidebar_scroll, self.sidebar_scroll_target, dt_m, 18.0);
            if (self.sidebar_scroll_target - self.sidebar_scroll).abs() <= 0.1 {
                self.sidebar_scroll = self.sidebar_scroll_target;
            }
            self.dirty = true;
            animating = true;
        }

        let hover = self.hover.clone();
        let pressed = self.pressed.clone();
        let mut changed = retarget_hit_anim(&mut self.hover_anim, hover.as_ref(), dt_m, 20.0);
        changed |= retarget_hit_anim(&mut self.press_anim, pressed.as_ref(), dt_m, 26.0);
        if !self.ripples.is_empty() {
            for (_, _, tween) in &mut self.ripples {
                changed |= tween.advance(dt_m);
            }
            self.ripples.retain(|(_, _, tween)| tween.is_active());
        }
        let select_targets = self.selection_anim_targets();
        changed |= retarget_path_anim(&mut self.select_anim, &select_targets, dt_m, 17.0);

        let target_icon = self.prefs.icon_size.clamp(32.0, 192.0);
        let next_icon = approach(self.display_icon_size, target_icon, dt_m, 14.0);
        if (next_icon - self.display_icon_size).abs() > 0.05 {
            self.display_icon_size = next_icon;
            changed = true;
        } else if (self.display_icon_size - target_icon).abs() > 0.0 {
            self.display_icon_size = target_icon;
            changed = true;
        }

        if snap_motion {
            self.view_shift_y.retarget(0.0);
            self.view_shift_y.snap();
        } else if !self.view_shift_y.is_settled() {
            self.view_shift_y.step(dt_m);
            changed = true;
        }

        if self.cascading {
            self.cascade_elapsed += dt_m;
            if self.cascade_elapsed >= 0.9 {
                self.cascading = false;
            } else {
                changed = true;
            }
        }
        let dur_short = (0.18 * self.motion_scale.max(0.05)).max(0.001);
        for anim in self.item_anims.values_mut() {
            if snap_motion {
                anim.slide_x.retarget(0.0);
                anim.slide_x.snap();
                anim.slide_y.retarget(0.0);
                anim.slide_y.snap();
                anim.enter = 1.0;
                anim.enter_delay = 0.0;
                anim.pop.retarget(1.0);
                anim.pop.snap();
                continue;
            }
            if !anim.slide_x.is_settled() {
                anim.slide_x.step(dt_m);
                changed = true;
            }
            if !anim.slide_y.is_settled() {
                anim.slide_y.step(dt_m);
                changed = true;
            }
            if anim.enter_delay > 0.0 {
                anim.enter_delay = (anim.enter_delay - dt).max(0.0);
                changed = true;
            } else {
                if anim.enter < 1.0 {
                    anim.enter = (anim.enter + dt / dur_short).min(1.0);
                    changed = true;
                }
                if !anim.pop.is_settled() {
                    anim.pop.step(dt_m);
                    changed = true;
                }
            }
        }

        if !self.exiting_items.is_empty() {
            for ghost in &mut self.exiting_items {
                ghost.elapsed += dt;
            }
            self.exiting_items.retain(|g| g.elapsed < g.duration);
            changed = true;
        }
        let sb_hover = self.hover == Some(Hit::ContentScrollbar) || self.scrollbar_drag.is_some();
        let sb_press = self.scrollbar_drag.is_some();
        self.scrollbar_motion.hover.retarget(if sb_hover { 1.0 } else { 0.0 });
        self.scrollbar_motion.press.retarget(if sb_press { 1.0 } else { 0.0 });
        if !self.scrollbar_motion.hover.is_settled() {
            self.scrollbar_motion.hover.step(dt_m);
            changed = true;
        }
        if !self.scrollbar_motion.press.is_settled() {
            self.scrollbar_motion.press.step(dt_m);
            changed = true;
        }
        if changed {
            self.dirty = true;
            animating = true;
        }

        let mut live_ids = BTreeSet::new();
        for tab in &self.tabs {
            live_ids.insert(tab.id);
            let entry = self.tab_anims.entry(tab.id).or_default();
            let next_enter = approach(entry.enter, 1.0, dt_m, 18.0);
            if (next_enter - entry.enter).abs() > 0.003 {
                entry.enter = next_enter;
                self.dirty = true;
                animating = true;
            } else {
                entry.enter = 1.0;
            }
        }
        self.tab_anims.retain(|id, _| live_ids.contains(id));
        for closing in &mut self.closing_tabs {
            let next_keep = approach(closing.keep, 0.0, dt_m, 20.0);
            if (next_keep - closing.keep).abs() > 0.003 {
                closing.keep = next_keep;
                self.dirty = true;
                animating = true;
            } else {
                closing.keep = 0.0;
            }
        }
        self.closing_tabs.retain(|c| c.keep > 0.03);

        if let Some(target) = self.tab_pill_target {
            if !self.tab_pill_init {
                self.tab_pill = target;
                self.tab_pill_init = true;
                self.dirty = true;
            } else {
                let moving_right = target.x > self.tab_pill.x;
                let left_rate = if moving_right { 12.5 } else { 26.0 };
                let right_rate = if moving_right { 26.0 } else { 12.5 };
                let cur_left = self.tab_pill.x;
                let cur_right = self.tab_pill.x + self.tab_pill.w;
                let next_left = approach(cur_left, target.x, dt_m, left_rate);
                let next_right = approach(cur_right, target.right(), dt_m, right_rate);
                let next_y = approach(self.tab_pill.y, target.y, dt_m, 22.0);
                let next_h = approach(self.tab_pill.h, target.h, dt_m, 22.0);
                let moving = (next_left - target.x).abs() > 0.15
                    || (next_right - target.right()).abs() > 0.15
                    || (next_y - target.y).abs() > 0.15
                    || (next_h - target.h).abs() > 0.15;
                if moving {
                    self.dirty = true;
                    animating = true;
                }

                if snap_motion
                    && (next_left != cur_left
                        || next_right != cur_right
                        || next_y != self.tab_pill.y
                        || next_h != self.tab_pill.h)
                {
                    self.dirty = true;
                    animating = true;
                }
                self.tab_pill = Rect {
                    x: next_left,
                    y: next_y,
                    w: (next_right - next_left).max(0.0),
                    h: next_h,
                };
            }
        }

        if let Some((target_top, target_bottom)) = self.sidebar_pill_target {
            if !self.sidebar_pill_init || self.sidebar_pill_alpha < 0.05 {
                self.sidebar_pill_top = target_top;
                self.sidebar_pill_bottom = target_bottom;
                self.sidebar_pill_init = true;
                self.dirty = true;
            } else {
                let moving_down = target_top > self.sidebar_pill_top;
                let top_rate = if moving_down { 11.5 } else { 24.0 };
                let bottom_rate = if moving_down { 24.0 } else { 11.5 };
                let next_top = approach(self.sidebar_pill_top, target_top, dt_m, top_rate);
                let next_bottom =
                    approach(self.sidebar_pill_bottom, target_bottom, dt_m, bottom_rate);
                if (next_top - target_top).abs() > 0.15
                    || (next_bottom - target_bottom).abs() > 0.15
                {
                    self.dirty = true;
                    animating = true;
                }
                if snap_motion
                    && (next_top != self.sidebar_pill_top
                        || next_bottom != self.sidebar_pill_bottom)
                {
                    self.dirty = true;
                    animating = true;
                }
                self.sidebar_pill_top = next_top;
                self.sidebar_pill_bottom = next_bottom;
            }
            let next_a = approach(self.sidebar_pill_alpha, 1.0, dt_m, 20.0);
            if (next_a - self.sidebar_pill_alpha).abs() > 0.004 {
                self.sidebar_pill_alpha = next_a;
                self.dirty = true;
                animating = true;
            } else {
                self.sidebar_pill_alpha = 1.0;
            }
        } else {
            let next_a = approach(self.sidebar_pill_alpha, 0.0, dt_m, 20.0);
            if (next_a - self.sidebar_pill_alpha).abs() > 0.004 {
                self.sidebar_pill_alpha = next_a;
                self.dirty = true;
                animating = true;
            } else {
                self.sidebar_pill_alpha = 0.0;
            }
        }
        let modal_open = self.dialog.is_some();
        let next_modal = glint::modal::advance_modal(self.modal_progress, modal_open, dt_m);
        if next_modal != self.modal_progress {
            self.modal_progress = next_modal;
            self.dirty = true;
        }
        animating |= next_modal != if modal_open { 1.0 } else { 0.0 };
        if !modal_open && next_modal == 0.0 {
            self.dialog_closing = None;
        }

        let open_with_anim = self
            .dialog
            .as_mut()
            .and_then(|dialog| dialog.open_with.as_mut())
            .map(|data| {
                let moved = (data.pick_pos - data.picked as f32).abs() > 0.001
                    || (data.always_t - f32::from(data.always)).abs() > 0.001
                    || (data.scroll_rows - data.scroll_target).abs() > 0.001;
                data.pick_pos = approach(data.pick_pos, data.picked as f32, dt_m, 18.0);
                data.always_t = approach(data.always_t, f32::from(data.always), dt_m, 18.0);
                let max_scroll = (data.apps.len().saturating_sub(4)) as f32;
                data.scroll_target = data.scroll_target.clamp(0.0, max_scroll);
                data.scroll_rows = approach(data.scroll_rows, data.scroll_target, dt_m, 18.0);
                if (data.pick_pos - data.picked as f32).abs() <= 0.001 {
                    data.pick_pos = data.picked as f32;
                }

                if (data.scroll_rows - data.scroll_target).abs() <= 0.0015 {
                    data.scroll_rows = data.scroll_target;
                }
                moved
            })
            .unwrap_or(false);
        if open_with_anim {
            self.dirty = true;
            animating = true;
        }
        if self.menu.is_some() {
            self.menu_enter.scale = look.motion_scale.max(0.01);
            self.menu_enter.reduced_motion = snap_motion;
            if self.menu_enter.advance(dt) {
                self.dirty = true;
                animating = true;
            }
            self.menu_alpha = self.menu_enter.transform().0;
        } else {
            self.menu_alpha = 0.0;
        }

        let sug_scale = if look.motion_scale.is_finite() {
            look.motion_scale.max(0.01)
        } else {
            1.0
        };
        let sug_active = self
            .bar_edit
            .as_ref()
            .is_some_and(|edit| edit.mode == EditMode::Path && !edit.suggestions.is_empty());
        self.suggestions_open.retarget(if sug_active { 1.0 } else { 0.0 });
        if snap_motion {
            self.suggestions_open.snap();
            self.suggestions_rows.snap();
            self.suggestions_pick_y.snap();
            self.suggestions_swap = 1.0;
        } else {
            let sug_dt = dt / sug_scale;
            if !self.suggestions_open.is_settled() {
                self.suggestions_open.step(sug_dt);
                self.dirty = true;
                animating = true;
            }
            if !self.suggestions_rows.is_settled() {
                self.suggestions_rows.step(sug_dt);
                self.dirty = true;
                animating = true;
            }
            if !self.suggestions_pick_y.is_settled() {
                self.suggestions_pick_y.step(sug_dt);
                self.dirty = true;
                animating = true;
            }
            if self.suggestions_swap < 0.999 {
                let next_swap = approach(self.suggestions_swap, 1.0, dt_m, 18.0);
                if (next_swap - self.suggestions_swap).abs() > 0.002 {
                    self.suggestions_swap = next_swap;
                    self.dirty = true;
                    animating = true;
                } else {
                    self.suggestions_swap = 1.0;
                    self.dirty = true;
                }
            }
        }
        if !sug_active && self.suggestions_open.value <= 0.004 && !self.suggestions_cache.is_empty()
        {
            self.suggestions_open.retarget(0.0);
            self.suggestions_open.snap();
            self.suggestions_cache.clear();
            self.suggestions_rows.retarget(0.0);
            self.suggestions_rows.snap();
            self.dirty = true;
        }

        let fold_scale = if look.motion_scale.is_finite() {
            look.motion_scale.max(0.01)
        } else {
            1.0
        };
        for section in &mut self.sections_open {
            section.scale = fold_scale;
            section.reduced_motion = snap_motion;
            if section.advance(dt) {
                self.dirty = true;
                animating = true;
            }
        }

        let want_tip = if self.dialog.is_none() && self.menu.is_none() && self.drag.is_none() {
            self.hover
                .as_ref()
                .filter(|h| {
                    matches!(
                        h,
                        Hit::SidebarToggle
                            | Hit::Back
                            | Hit::Forward
                            | Hit::Up
                            | Hit::Preview
                            | Hit::ViewMode
                            | Hit::SortButton
                            | Hit::HeaderMore
                            | Hit::NewTab
                    )
                })
                .cloned()
        } else {
            None
        };
        if want_tip != self.tooltip_hit {
            self.tooltip_hit = want_tip;
            self.tooltip_delay = 0.0;
            self.tooltip_alpha = 0.0;
            self.dirty = true;
        }
        if self.tooltip_hit.is_some() {
            if self.tooltip_delay < 0.45 {
                self.tooltip_delay += dt;
                animating = true;
            } else {
                let next_a = approach(self.tooltip_alpha, 1.0, dt_m, 22.0);
                if (next_a - self.tooltip_alpha).abs() > 0.004 {
                    self.tooltip_alpha = next_a;
                    self.dirty = true;
                    animating = true;
                } else {
                    self.tooltip_alpha = 1.0;
                }
            }
        }

        let now = Instant::now();
        let mut remove_snack = false;
        if let Some(snack) = &mut self.snack {
            if !snack.closing && now >= snack.expires {
                snack.closing = true;
            }
            let target = if snack.closing { 0.0 } else { 1.0 };
            let next = approach(snack.opacity, target, dt_m, 16.0);
            if (next - snack.opacity).abs() > 0.002 {
                snack.opacity = next;
                self.dirty = true;
                animating = true;
            } else {
                snack.opacity = target;
            }
            if snack.closing && snack.opacity <= 0.03 {
                remove_snack = true;
            }
        }
        if remove_snack {
            self.snack = None;
            self.dirty = true;
        }

        if self.last_sidebar_refresh.elapsed() >= Duration::from_secs(4) {
            self.last_sidebar_refresh = Instant::now();
            let (mounts, network) = ops::load_mounts();
            if mounts != self.mounts || network != self.network {
                self.mounts = mounts;
                self.network = network;
                self.dirty = true;
            }
        }

        if self.tick_preview() {
            animating = true;
        }
        if self.dirty && !self.configured {
            animating = true;
        }
        animating || self.dirty
    }

    pub fn handle_pointer(
        &mut self,
        kind: &PointerEventKind,
        pos: (f64, f64),
        modifiers: Modifiers,
        out: &mut Outcome,
    ) {
        self.current_modifiers = modifiers;
        self.dirty = true;
        let (px, py) = (pos.0 as f32, pos.1 as f32);
        self.pointer_pos = (px, py);
        let hit = self
            .regions
            .iter()
            .rev()
            .find(|(rect, _)| rect.contains(px, py))
            .map(|(_, hit)| hit.clone());
        match kind {
            PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                if self.pointer_down {
                    if self.pressed == Some(Hit::OpenWithScrollbar) {
                        let track = self
                            .regions
                            .iter()
                            .rev()
                            .find(|(_, hit)| *hit == Hit::OpenWithScrollbar)
                            .map(|(rect, _)| *rect);
                        if let Some(track) = track {
                            let frac = ((py - track.y) / track.h.max(1.0)).clamp(0.0, 1.0);
                            if let Some(data) =
                                self.dialog.as_mut().and_then(|d| d.open_with.as_mut())
                            {
                                let max = data.apps.len().saturating_sub(4) as f32;
                                data.scroll_target = frac * max;
                            }
                            self.dirty = true;
                            return;
                        }
                    }
                    if let Some(grab_x) = self.path_scroll_drag {
                        if let Some(metrics) = self.layout.path_scroll_metrics {
                            let target = widgets::scrollbar_offset_at_h(
                                metrics,
                                px - grab_x,
                                self.layout.path_max_scroll,
                            );
                            self.path_scroll = target;
                            self.path_scroll_follow_end = false;
                            self.dirty = true;
                            return;
                        }
                    }
                    if let Some(grab_y) = self.scrollbar_drag {
                        if let Some(metrics) = self.layout.scrollbar_metrics {
                            let target =
                                widgets::scrollbar_offset_at(metrics, py - grab_y, self.max_scroll);
                            if let Some(tab) = self.active_tab_mut() {
                                tab.scroll_anim = None;
                                tab.coasting = false;
                                tab.pad_velocity = 0.0;
                                tab.scroll_y = target;
                                tab.scroll_target = target;
                            }
                            self.dirty = true;
                            return;
                        }
                    }
                    if self.band.is_some() {
                        let band = {
                            let band = self.band.as_mut().expect("band");
                            band.to = (px, py);
                            band.clone()
                        };
                        let selection = band_selection(&self.visible_items, &band);
                        if let Some(tab) = self.active_tab_mut() {
                            tab.selected = selection;
                        }
                        self.dirty = true;
                        return;
                    }
                    if self.drag.is_none() {
                        if let Some(candidate) = &self.drag_candidate {
                            let distance =
                                (px - candidate.start.0).abs() + (py - candidate.start.1).abs();
                            if distance >= 8.0 * self.scene_scale() {
                                let paths = candidate.paths.clone();
                                self.drag_candidate = None;
                                self.drag = Some(DragState {
                                    paths: paths.clone(),
                                });
                                if let Some(serial) = self.press_serial.take() {
                                    self.dnd_start = Some((serial, paths));
                                }
                                self.dirty = true;
                            }
                        }
                    }
                    if self.drag.is_some() {
                        self.hover = hit;
                        self.dirty = true;
                        return;
                    }
                }
                if self.hover != hit {
                    self.hover = hit;
                    self.dirty = true;
                }
            }
            PointerEventKind::Leave { .. } => {
                if self.hover.is_some() {
                    self.hover = None;
                    self.dirty = true;
                }
                if self.drag.is_none() && self.band.is_none() {
                    self.pressed = None;
                }
            }
            PointerEventKind::Press { button, serial, .. } => {
                if *button == BTN_LEFT {
                    self.press_serial = Some(*serial);
                }
                let hit_click = hit.clone();
                if *button == BTN_RIGHT {
                    if matches!(hit_click, Some(Hit::MenuScrim)) {
                        self.menu = None;
                        self.hover = None;
                        self.pressed = None;
                        self.dirty = true;
                        return;
                    }
                    if matches!(hit_click, Some(Hit::ModalScrim)) {
                        if let Some(dialog) = self.dialog.as_ref() {
                            let choice = dialog.cancel_choice();
                            self.resolve_dialog_choice(choice, out);
                        }
                        self.hover = None;
                        self.pressed = None;
                        self.dirty = true;
                        return;
                    }
                    if let Some(Hit::Place(path)) = hit_click.clone() {
                        if path == self.trash_files {
                            self.sidebar_trash_menu((px, py));
                            self.pressed = None;
                            return;
                        }
                        let is_bookmark = self.bookmarks.iter().any(|(_, p)| p == &path)
                            && !self.places.iter().any(|(_, _, p)| p == &path);
                        if is_bookmark {
                            self.sidebar_bookmark_menu((px, py), &path);
                            self.pressed = None;
                            return;
                        }
                    }
                    if let Some(Hit::Row(index)) = hit_click {
                        let selected = self
                            .active_tab()
                            .is_some_and(|tab| tab.selected.contains(&index));
                        if !selected {
                            self.select_only(index);
                        }
                        self.item_menu((px, py));
                        self.pressed = None;
                        return;
                    }
                    if matches!(hit_click, Some(Hit::Background)) {
                        if let Some(tab) = self.active_tab_mut() {
                            tab.selected.clear();
                            tab.focus = None;
                        }
                        self.background_menu((px, py));
                        self.pressed = None;
                        self.dirty = true;
                        return;
                    }
                }
                if self.menu.is_some()
                    && !matches!(hit_click, Some(Hit::MenuCard | Hit::MenuRow(_)))
                {
                    self.close_menu();
                    self.dirty = true;
                    return;
                }
                if *button == BTN_MIDDLE {
                    if let Some(Hit::Tab(index)) = hit_click {
                        self.close_tab(index, out);
                    } else if let Some(Hit::Row(index)) = hit_click {
                        let is_folder = self
                            .active_tab()
                            .and_then(|tab| tab.shown.get(index))
                            .and_then(|&entry| {
                                self.active_tab().and_then(|tab| tab.entries.get(entry))
                            })
                            .is_some_and(|entry| entry.folder);
                        if is_folder {
                            self.open_index(index, true, out);
                        }
                    }
                    return;
                }
                if *button != BTN_LEFT {
                    return;
                }
                self.pointer_down = true;
                self.pressed_at = (px, py);
                if let Some(ref ripple_hit) = hit_click {
                    if matches!(
                        ripple_hit,
                        Hit::ChooserAccept
                            | Hit::ChooserFolder
                            | Hit::ChooserCancel
                            | Hit::ChooserFilterButton
                            | Hit::ChooserFilterOption(_)
                            | Hit::PreviewOpen
                            | Hit::PreviewProperties
                            | Hit::Sort(_)
                            | Hit::Row(_)
                            | Hit::Suggestion(_)
                    ) {
                        let mut tween = glint::widgets::RippleTween::new();
                        tween.start();
                        self.ripples.push((ripple_hit.clone(), (px, py), tween));
                        self.dirty = true;
                    }
                }
                if self.dialog.is_some() || self.menu.is_some() {
                    self.pressed = hit_click;
                    self.dirty = true;
                    return;
                }
                if self.bar_edit.is_some()
                    && !matches!(
                        hit_click,
                        Some(
                            Hit::PathBar
                                | Hit::EditClear
                                | Hit::PathScrollbar
                                | Hit::Suggestion(_)
                                | Hit::SuggestionPanel
                        )
                    )
                {
                    self.cancel_bar_edit();
                }
                if matches!(hit_click, Some(Hit::SuggestionPanel)) {
                    self.pressed = None;
                    return;
                }
                if let Some(hit_click) = hit_click.clone() {
                    match hit_click {
                        Hit::Row(index) => {
                            let was_selected = self
                                .active_tab()
                                .is_some_and(|tab| tab.selected.contains(&index));
                            if modifiers.shift {
                                self.select_range(index);
                            } else if modifiers.ctrl {
                                self.toggle_select(index);
                            } else {
                                if !was_selected {
                                    self.select_only(index);
                                } else if let Some(tab) = self.active_tab_mut() {
                                    tab.focus = Some(index);
                                }
                            }
                            let paths = if modifiers.shift || modifiers.ctrl {
                                Vec::new()
                            } else if self
                                .active_tab()
                                .is_some_and(|tab| tab.selected.contains(&index))
                            {
                                self.selected_paths()
                            } else {
                                Vec::new()
                            };
                            if !paths.is_empty() {
                                self.drag_candidate = Some(DragCandidate {
                                    start: (px, py),
                                    paths,
                                });
                            }
                            self.pressed = Some(Hit::Row(index));
                            self.dirty = true;
                            return;
                        }
                        Hit::ContentScrollbar => {
                            if let Some(metrics) = self.layout.scrollbar_metrics {
                                let grab = if py >= metrics.thumb.y && py <= metrics.thumb.bottom()
                                {
                                    py - metrics.thumb.y
                                } else {
                                    let target = widgets::scrollbar_offset_at(
                                        metrics,
                                        py - metrics.thumb.h * 0.5,
                                        self.max_scroll,
                                    );
                                    if let Some(tab) = self.active_tab_mut() {
                                        tab.scroll_anim = None;
                                        tab.scroll_y = target;
                                        tab.scroll_target = target;
                                    }
                                    metrics.thumb.h * 0.5
                                };
                                self.scrollbar_drag = Some(grab);
                                self.pressed = Some(Hit::ContentScrollbar);
                                self.dirty = true;
                                return;
                            }
                        }
                        Hit::PathScrollbar => {
                            if let Some(metrics) = self.layout.path_scroll_metrics {
                                let max_scroll = self.layout.path_max_scroll.max(0.0);
                                let grab = if px >= metrics.thumb.x
                                    && px <= metrics.thumb.x + metrics.thumb.w
                                {
                                    px - metrics.thumb.x
                                } else {
                                    let target = widgets::scrollbar_offset_at_h(
                                        metrics,
                                        px - metrics.thumb.w * 0.5,
                                        max_scroll,
                                    );
                                    self.path_scroll = target;
                                    self.path_scroll_follow_end = false;
                                    metrics.thumb.w * 0.5
                                };
                                self.path_scroll_drag = Some(grab);
                                self.pressed = Some(Hit::PathScrollbar);
                                self.dirty = true;
                                return;
                            }
                        }
                        Hit::Background => {
                            self.band_candidate_begin(px, py, modifiers);
                            self.pressed = None;
                            return;
                        }
                        Hit::SidebarBackground | Hit::DialogCard | Hit::MenuCard => {
                            self.pressed = None;
                            return;
                        }
                        other => {
                            self.pressed = Some(other);
                        }
                    }
                } else {
                    self.pressed = None;
                }
                self.dirty = true;
            }
            PointerEventKind::Release { button, .. } => {
                if *button == BTN_LEFT {
                    self.press_serial = None;
                }
                if *button == BTN_RIGHT {
                    self.pressed = None;
                    return;
                }
                if *button == BTN_MIDDLE {
                    return;
                }
                if *button != BTN_LEFT {
                    return;
                }
                self.pointer_down = false;
                if self.path_scroll_drag.take().is_some() {
                    self.pressed = None;
                    self.dirty = true;
                    return;
                }
                if self.scrollbar_drag.take().is_some() {
                    self.pressed = None;
                    self.dirty = true;
                    return;
                }
                if self.band.is_some() {
                    self.band = None;
                    self.dirty = true;
                    return;
                }
                if let Some(drag) = self.drag.take() {
                    self.drag_candidate = None;
                    self.pressed = None;
                    if let Some(target) = self.drop_target_for_hit(hit.as_ref()) {
                        let kind = if modifiers.ctrl {
                            TransferKind::Copy
                        } else {
                            TransferKind::Move
                        };
                        self.start_transfer(kind, drag.paths, target, false);
                    }
                    self.hover = hit;
                    self.dirty = true;
                    return;
                }
                self.drag_candidate = None;
                let pressed = self.pressed.take();
                let Some(hit) = hit else {
                    self.dirty = true;
                    return;
                };
                let activate = pressed.as_ref().map_or(false, |pressed_hit| {
                    if matches!(pressed_hit, Hit::Row(_)) && matches!(hit, Hit::Row(_)) {
                        pressed_hit == &hit
                    } else {
                        pressed_hit == &hit
                    }
                });
                if activate {
                    self.activate_hit(hit, false, modifiers, out);
                }
                self.dirty = true;
            }
            PointerEventKind::Axis {
                horizontal,
                vertical,
                source,
                ..
            } => {
                self.current_modifiers = modifiers;
                self.handle_axis(horizontal, vertical, *source);
            }
        }
    }

    pub fn band_candidate_begin(&mut self, px: f32, py: f32, modifiers: Modifiers) {
        let base = if modifiers.ctrl || modifiers.shift {
            self.active_tab()
                .map(|tab| tab.selected.clone())
                .unwrap_or_default()
        } else {
            if let Some(tab) = self.active_tab_mut() {
                tab.selected.clear();
                tab.focus = None;
                tab.anchor = None;
            }
            BTreeSet::new()
        };
        self.band = Some(BandState {
            from: (px, py),
            to: (px, py),
            base,
        });
        self.dirty = true;
    }

    pub fn drop_target_for_hit(&self, hit: Option<&Hit>) -> Option<PathBuf> {
        let path = match hit? {
            Hit::Row(index) => {
                let tab = self.active_tab()?;
                let entry = tab
                    .shown
                    .get(*index)
                    .and_then(|&entry| tab.entries.get(entry))?;
                entry.folder.then(|| entry.path.clone())
            }
            Hit::Place(path) | Hit::Crumb(path) => Some(path.clone()),
            Hit::Tab(index) => self.tabs.get(*index).map(|tab| tab.path().to_path_buf()),
            _ => None,
        }?;
        path.is_dir().then_some(path)
    }

    pub fn activate_hit(
        &mut self,
        hit: Hit,
        keyboard: bool,
        modifiers: Modifiers,
        out: &mut Outcome,
    ) {
        let _ = keyboard;
        self.dirty = true;
        match hit {
            Hit::SidebarToggle => self.toggle_sidebar(),
            Hit::Back => self.go_back(),
            Hit::Forward => self.go_forward(),
            Hit::Up => self.go_up(out),
            Hit::ViewMode => {
                self.prefs.grid = !self.prefs.grid;
                self.prefs_changed();
                self.reset_tab_scroll();
                self.trigger_view_switch();
            }
            Hit::Preview => {
                self.prefs.preview = !self.prefs.preview;
                self.prefs_changed();
            }
            Hit::SortButton => {
                let pos = self
                    .region_pos(&Hit::SortButton)
                    .unwrap_or(self.pointer_pos);
                self.sort_menu(pos);
            }
            Hit::Sort(key) => {
                if self.prefs.sort_key == key {
                    self.prefs.sort_desc = !self.prefs.sort_desc;
                } else {
                    self.prefs.sort_key = key;
                    self.prefs.sort_desc = false;
                }
                self.prefs_changed();
                self.refilter_all();
            }
            Hit::HeaderMore => {
                let target_hit = hit.clone();
                let rect = self.region_rect(&target_hit);
                let pos = rect
                    .map(|rect| {
                        (
                            (rect.right() - 220.0 * self.scene_scale()).max(8.0),
                            rect.bottom() + 4.0,
                        )
                    })
                    .unwrap_or(self.pointer_pos);
                self.header_more_menu(pos);
            }
            Hit::UnlockFolder => {

                let path = self.current_path();
                if !self.admin {
                    *out = Self::open_as_root_outcome(&path);
                }
            }
            Hit::RetryFolder => self.load_tab(self.active, true),
            Hit::ContentScrollbar | Hit::PathScrollbar => {}
            Hit::Crumb(path) | Hit::Place(path) => self.navigate(path, out),
            Hit::Section(index) => {
                if let Some(open) = self.sections_open.get_mut(index) {
                    open.scale = if self.motion_scale.is_finite() {
                        self.motion_scale.max(0.01)
                    } else {
                        1.0
                    };
                    open.reduced_motion = motion_snap(self.motion_scale, self.reduced_motion);
                    open.toggle();
                    self.dirty = true;
                }
            }
            Hit::Tab(index) => self.switch_tab(index),
            Hit::TabClose(index) => self.close_tab(index, out),
            Hit::NewTab => {
                let path = self.current_path();
                self.new_tab(path, true);
            }
            Hit::Row(index) => {
                if !modifiers.shift && !modifiers.ctrl {
                    self.select_only(index);
                    self.activate_row_click(index, out);
                }
            }
            Hit::PathBar => self.start_bar_edit(EditMode::Path),
            Hit::Suggestion(index) => {
                let suggestion = self
                    .bar_edit
                    .as_ref()
                    .and_then(|edit| edit.suggestions.get(index))
                    .cloned();
                if let Some(suggestion) = suggestion {
                    self.bar_edit = None;
                    self.suggestions_open.retarget(0.0);
                    self.activate_typed_path(suggestion.path, out);
                }
            }
            Hit::SuggestionPanel => {}
            Hit::EditClear => {
                if let Some(edit) = &mut self.bar_edit {
                    edit.text.clear();
                    let filter = edit.mode == EditMode::Filter;
                    if filter {
                        self.sync_filter_from_edit();
                    } else {
                        self.refresh_bar_suggestions();
                    }
                } else {
                    if let Some(tab) = self.active_tab_mut() {
                        tab.query.clear();
                    }
                    self.refilter_active();
                }
                self.dirty = true;
            }
            Hit::DrawerScrim => {
                self.drawer_open = false;
                self.dirty = true;
            }
            Hit::ModalScrim => {
                if let Some(dialog) = self.dialog.as_ref() {
                    let choice = dialog.cancel_choice();
                    self.resolve_dialog_choice(choice, out);
                }
            }
            Hit::DialogChoice(index) => {
                if let Some(dialog) = self.dialog.as_ref() {
                    if let Some(button) = dialog.buttons.get(index) {
                        let choice = button.choice;
                        self.resolve_dialog_choice(choice, out);
                    }
                }
            }
            Hit::OpenWithRow(index) => {
                let already = self
                    .dialog
                    .as_ref()
                    .and_then(|d| d.open_with.as_ref())
                    .is_some_and(|data| data.picked == index);
                if already {
                    self.resolve_dialog_choice(DialogChoice::OpenWith, out);
                } else if let Some(data) = self.dialog.as_mut().and_then(|d| d.open_with.as_mut()) {
                    data.picked = index;
                }
                self.open_with_ensure_visible();
            }
            Hit::OpenWithScrollbar => {}
            Hit::OpenWithAlways => {
                if let Some(data) = self.dialog.as_mut().and_then(|d| d.open_with.as_mut()) {
                    data.always = !data.always;
                }
            }
            Hit::DialogInput => {
                let rect = self
                    .regions
                    .iter()
                    .rev()
                    .find(|(_, hit)| *hit == Hit::DialogInput)
                    .map(|(rect, _)| *rect);
                let scale = self.scene_scale();
                if let (Some(rect), Some(dialog)) = (rect, self.dialog.as_mut()) {
                    if let Some(input) = dialog.name_input.as_mut() {
                        let font_size = (rect.h * 0.31).max(8.0);
                        let text_x = rect.x + 16.0 * scale;
                        let mut edit = glint::text_input::TextEdit::from_parts(
                            input.text.clone(),
                            input.cursor,
                            input.anchor,
                        );
                        edit.place_cursor_at_x(self.pointer_pos.0 - text_x, false, |s| {
                            text_width_estimate(s, font_size)
                        });
                        input.cursor = edit.cursor();
                        input.anchor = edit.anchor();
                        input.cursor = input.cursor.min(input.text.len());
                        input.anchor = input.anchor.min(input.text.len());
                    }
                }
            }
            Hit::MenuScrim => {
                self.menu = None;
                self.hover = None;
                self.dirty = true;
            }
            Hit::MenuRow(index) => {
                if let Some(menu) = self.menu.as_ref() {
                    if let Some(item) = menu.items.get(index) {
                        if let Some(action) = item.action {
                            if !item.disabled {
                                self.run_menu_action(action, out);
                            }
                        }
                    }
                }
            }
            Hit::MenuCard => {}
            Hit::SnackAction => {
                if self.snack.as_ref().is_some_and(|snack| snack.has_undo) {
                    self.snack = None;
                    self.undo_last();
                }
            }
            Hit::PreviewOpen => {
                if self
                    .active_tab()
                    .is_some_and(|tab| !tab.selected.is_empty())
                {
                    self.open_selection(false, out);
                }
            }
            Hit::PreviewProperties => self.open_properties(),
            Hit::ChooserCancel => *out = Outcome::Close,
            Hit::ChooserFolder => *out = Outcome::Choose(vec![self.current_path()]),
            Hit::ChooserNameInput => {
                self.chooser_name_focused = true;
                self.chooser_filter_open = false;
                self.caret_elapsed = 0.0;
                self.dirty = true;
            }
            Hit::ChooserFilterButton => {
                self.chooser_filter_open = !self.chooser_filter_open;
                self.chooser_name_focused = false;
                self.dirty = true;
            }
            Hit::ChooserFilterOption(idx) => {
                if let Some(cfg) = self.chooser.as_mut() {
                    if idx < cfg.filters.len() {
                        cfg.active_filter = idx;
                    }
                }
                self.chooser_filter_open = false;
                self.refilter_active();
            }
            Hit::ChooserAccept => self.confirm_chooser_accept(out),
            Hit::SidebarBackground | Hit::Background | Hit::DialogCard => {
                if self.chooser_filter_open {
                    self.chooser_filter_open = false;
                    self.dirty = true;
                }
                if self.chooser_name_focused {
                    self.chooser_name_focused = false;
                    self.dirty = true;
                }
            }
        }
    }

    pub fn is_chooser(&self) -> bool {
        self.chooser.is_some()
    }

    pub fn confirm_chooser_accept(&mut self, out: &mut Outcome) {
        let Some(cfg) = self.chooser.clone() else {
            return;
        };
        self.chooser_filter_open = false;
        let selected = self.selected_paths();
        match cfg.mode {
            crate::chooser::ChooserMode::SaveFile => {
                let raw = self.chooser_name.trim();
                if raw.is_empty() {
                    self.chooser_name_focused = true;
                    self.show_snackbar("Enter a file name to save".into(), None);
                    return;
                }
                if raw.contains('/') || raw == "." || raw == ".." {
                    self.show_snackbar("File name cannot contain '/'".into(), None);
                    return;
                }
                let target = self.current_path().join(raw);
                if target.exists() {
                    self.open_confirm_overwrite_dialog(target);
                } else {
                    *out = Outcome::Choose(vec![target]);
                }
            }
            crate::chooser::ChooserMode::SaveFiles => {
                let dir = if selected.len() == 1 && selected[0].is_dir() {
                    selected[0].clone()
                } else {
                    self.current_path()
                };
                if cfg.save_files.is_empty() {
                    *out = Outcome::Choose(vec![dir]);
                } else {
                    let paths = cfg.save_files.iter().map(|n| dir.join(n)).collect();
                    *out = Outcome::Choose(paths);
                }
            }
            crate::chooser::ChooserMode::OpenDirectory => {
                let dir = if selected.len() == 1 && selected[0].is_dir() {
                    selected[0].clone()
                } else {
                    self.current_path()
                };
                *out = Outcome::Choose(vec![dir]);
            }
            crate::chooser::ChooserMode::OpenMultiple => {
                let files: Vec<PathBuf> = selected
                    .iter()
                    .filter(|p| !p.is_dir())
                    .cloned()
                    .collect();
                if !files.is_empty() {
                    *out = Outcome::Choose(files);
                } else if selected.len() == 1 && selected[0].is_dir() {
                    self.navigate(selected[0].clone(), out);
                } else if !selected.is_empty() {
                    *out = Outcome::Choose(selected);
                } else {
                    *out = Outcome::Choose(vec![self.current_path()]);
                }
            }
            crate::chooser::ChooserMode::OpenFile => {
                if let Some(first) = selected.first() {
                    if first.is_dir() {
                        self.navigate(first.clone(), out);
                    } else {
                        *out = Outcome::Choose(vec![first.clone()]);
                    }
                } else {
                    *out = Outcome::Choose(vec![self.current_path()]);
                }
            }
        }
    }

    pub fn open_confirm_overwrite_dialog(&mut self, target: PathBuf) {
        let name = target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| target.display().to_string());
        self.pending_overwrite = Some(target);
        self.dialog = Some(Dialog {
            kind: DialogKind::ConfirmOverwrite,
            title: "Replace existing file?".into(),
            text: format!("“{name}” already exists in this folder. Replacing it will overwrite its contents."),
            rows: Vec::new(),
            open_with: None,
            name_input: None,
            delete_paths: Vec::new(),
            delete_infos: Vec::new(),
            empty_trash: false,
            buttons: vec![
                DialogButton {
                    label: "Cancel".into(),
                    choice: DialogChoice::Close,
                    primary: true,
                    danger: false,
                },
                DialogButton {
                    label: "Replace".into(),
                    choice: DialogChoice::ConfirmOverwrite,
                    primary: false,
                    danger: true,
                },
            ],
        });
        self.hover = None;
        self.pressed = None;
        self.dirty = true;
    }

    pub fn region_rect(&self, hit: &Hit) -> Option<Rect> {
        self.regions
            .iter()
            .rev()
            .find(|(_, region_hit)| region_hit == hit)
            .map(|(rect, _)| *rect)
    }

    pub fn region_pos(&self, hit: &Hit) -> Option<(f32, f32)> {
        self.region_rect(hit)
            .map(|rect| (rect.x, rect.bottom() + 4.0))
    }
}
