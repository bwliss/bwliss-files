// SPDX-License-Identifier: LicenseRef-Unknown
//! FilesWindow preview, dialogs, animation tick, pointer and hit-test interaction.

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
            (entry.name.clone(), entry.path.to_string_lossy().into_owned(), rows)
        } else if selected.len() > 1 {
            let files = selected.iter().filter(|entry| !entry.folder).count();
            let folders = selected.len() - files;
            let bytes: u64 = selected.iter().map(|entry| entry.bytes).sum();
            let rows = vec![
                ("Kind".into(), "Selection".into()),
                (
                    "Items".into(),
                    format!("{files} files, {folders} folders"),
                ),
                ("Size".into(), format_size(bytes)),
                ("Folder".into(), self.current_path().to_string_lossy().into_owned()),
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
        self.preview.cache.get(path).and_then(|data| data.image_dims)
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
            let entry = tab.shown.get(index).and_then(|&item| tab.entries.get(item))?;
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
            if let Some(PreviewSubject::One(path)) | Some(PreviewSubject::Folder(path)) = &subject
            {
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
                                let (tx, rx) = mpsc::channel();
                                let thread_path = path.clone();
                                thread::spawn(move || {
                                    let data = ops::load_preview(&thread_path, is_dir);
                                    let _ = tx.send(data);
                                });
                                self.preview.pending = Some(rx);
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

    pub fn resolve_dialog_choice(&mut self, choice: DialogChoice) {
        match choice {
            DialogChoice::Close => {
                self.dialog = None;
            }
            DialogChoice::Conflict(resolution) => self.resolve_conflict(resolution),
        }
        self.dirty = true;
    }

    pub fn tick(&mut self, dt: f32, look: &LookConfig) -> bool {
        let mut animating = false;
        // Poll directory readers for all tabs.
        let prefs = self.prefs.clone();
        for index in 0..self.tabs.len() {
            if poll_tab(&mut self.tabs[index], &prefs) {
                self.dirty = true;
                if index == self.active {
                    animating = true;
                }
            }
        }
        // Layout target animation for sidebar/preview.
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
        let next_dock = approach(self.dock_w, dock_target, dt, 18.0);
        if (next_dock - self.dock_w).abs() > 0.01 {
            self.dock_w = next_dock;
            self.dirty = true;
            animating = true;
        } else {
            self.dock_w = dock_target;
        }
        let next_preview = approach(self.preview_w, preview_target, dt, 18.0);
        if (next_preview - self.preview_w).abs() > 0.01 {
            self.preview_w = next_preview;
            self.dirty = true;
            animating = true;
        } else {
            self.preview_w = preview_target;
        }
        // Smooth scrolling for the active tab.
        let max_scroll = self.max_scroll.max(0.0);
        let mut scroll_dirty = false;
        let mut scroll_animating = false;
        if let Some(tab) = self.active_tab_mut() {
            if let Some(anim) = &mut tab.scroll_anim {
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
                scroll_dirty = true;
                scroll_animating = true;
            } else if tab.coasting {
                let velocity = tab.pad_velocity;
                tab.scroll_y = (tab.scroll_y + velocity * dt).clamp(0.0, max_scroll);
                tab.scroll_target = tab.scroll_y;
                tab.pad_velocity *= (-dt * 7.0).exp();
                if tab.scroll_y <= 0.0
                    || tab.scroll_y >= max_scroll
                    || tab.pad_velocity.abs() < 8.0
                {
                    tab.pad_velocity = 0.0;
                    tab.coasting = false;
                }
                scroll_dirty = true;
                scroll_animating = true;
            } else if (tab.scroll_y - tab.scroll_target).abs() > 0.5 {
                tab.scroll_y = approach(tab.scroll_y, tab.scroll_target.clamp(0.0, max_scroll), dt, 16.0);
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
        // Sidebar scroll.
        self.sidebar_scroll_target = self
            .sidebar_scroll_target
            .clamp(0.0, (self.layout.sidebar_content_h - self.layout.sidebar.h).max(0.0));
        if (self.sidebar_scroll_target - self.sidebar_scroll).abs() > 0.1 {
            self.sidebar_scroll = approach(self.sidebar_scroll, self.sidebar_scroll_target, dt, 18.0);
            if (self.sidebar_scroll_target - self.sidebar_scroll).abs() <= 0.1 {
                self.sidebar_scroll = self.sidebar_scroll_target;
            }
            self.dirty = true;
            animating = true;
        }
        // Hover / press / selection transitions.
        let hover = self.hover.clone();
        let pressed = self.pressed.clone();
        let mut changed = retarget_hit_anim(&mut self.hover_anim, hover.as_ref(), dt, 20.0);
        changed |= retarget_hit_anim(&mut self.press_anim, pressed.as_ref(), dt, 26.0);
        let select_targets = self.selection_anim_targets();
        changed |= retarget_path_anim(&mut self.select_anim, &select_targets, dt, 17.0);
        if changed {
            self.dirty = true;
            animating = true;
        }
        // Tab pill glide.
        if let Some(target) = self.tab_pill_target {
            if !self.tab_pill_init {
                self.tab_pill = target;
                self.tab_pill_init = true;
                self.dirty = true;
            } else {
                let next = Rect {
                    x: approach(self.tab_pill.x, target.x, dt, 22.0),
                    y: approach(self.tab_pill.y, target.y, dt, 22.0),
                    w: approach(self.tab_pill.w, target.w, dt, 22.0),
                    h: approach(self.tab_pill.h, target.h, dt, 22.0),
                };
                let moving = (next.x - target.x).abs() > 0.1
                    || (next.y - target.y).abs() > 0.1
                    || (next.w - target.w).abs() > 0.1
                    || (next.h - target.h).abs() > 0.1;
                if moving {
                    self.dirty = true;
                    animating = true;
                }
                self.tab_pill = next;
            }
        }
        // Modal scrim fade.
        let modal_target = if self.dialog.is_some() || self.menu.is_some() {
            1.0
        } else {
            0.0
        };
        let next_modal = approach(self.modal_alpha, modal_target, dt, 20.0);
        if (next_modal - self.modal_alpha).abs() > 0.002 {
            self.modal_alpha = next_modal;
            self.dirty = true;
            animating = true;
        } else {
            self.modal_alpha = modal_target;
        }
        // Snackbar lifetime and fade.
        let now = Instant::now();
        let mut remove_snack = false;
        if let Some(snack) = &mut self.snack {
            if !snack.closing && now >= snack.expires {
                snack.closing = true;
            }
            let target = if snack.closing { 0.0 } else { 1.0 };
            let next = approach(snack.opacity, target, dt, 16.0);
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
        // Refresh sidebar mount/network locations occasionally.
        if self.last_sidebar_refresh.elapsed() >= Duration::from_secs(4) {
            self.last_sidebar_refresh = Instant::now();
            let (mounts, network) = ops::load_mounts();
            if mounts != self.mounts || network != self.network {
                self.mounts = mounts;
                self.network = network;
                self.dirty = true;
            }
        }
        // Preview decode scheduling.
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
                                self.drag = Some(DragState { paths });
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
            PointerEventKind::Press { button, .. } => {
                let hit_click = hit.clone();
                if *button == BTN_RIGHT {
                    if matches!(hit_click, Some(Hit::MenuScrim | Hit::ModalScrim)) {
                        self.menu = None;
                        self.dialog = None;
                        self.hover = None;
                        self.pressed = None;
                        self.dirty = true;
                        return;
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
                if *button == BTN_MIDDLE {
                    if let Some(Hit::Tab(index)) = hit_click {
                        self.close_tab(index, out);
                    } else if let Some(Hit::Row(index)) = hit_click {
                        let is_folder = self
                            .active_tab()
                            .and_then(|tab| tab.shown.get(index))
                            .and_then(|&entry| self.active_tab().and_then(|tab| tab.entries.get(entry)))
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
                if self.dialog.is_some() || self.menu.is_some() {
                    self.pressed = hit_click;
                    self.dirty = true;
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
                vertical, source, ..
            } => {
                self.current_modifiers = modifiers;
                self.handle_axis(vertical, *source);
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
                let entry = tab.shown.get(*index).and_then(|&entry| tab.entries.get(entry))?;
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
            Hit::Refresh => self.load_tab(self.active, true),
            Hit::Hidden => {
                self.prefs.hidden = !self.prefs.hidden;
                self.prefs_changed();
                self.refilter_all();
            }
            Hit::ViewMode => {
                self.prefs.grid = !self.prefs.grid;
                self.prefs_changed();
                self.reset_tab_scroll();
            }
            Hit::Preview => {
                self.prefs.preview = !self.prefs.preview;
                self.prefs_changed();
            }
            Hit::SortButton => {
                let pos = self.region_pos(&Hit::SortButton).unwrap_or(self.pointer_pos);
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
            Hit::More => {
                let rect = self.region_rect(&Hit::More);
                let pos = rect
                    .map(|rect| (rect.x, rect.bottom() + 4.0))
                    .unwrap_or(self.pointer_pos);
                self.background_menu(pos);
            }
            Hit::NewFolder => self.new_folder(),
            Hit::TrashSelected => self.trash_selection(),
            Hit::Crumb(path) | Hit::Place(path) => self.navigate(path, out),
            Hit::Section(index) => {
                if let Some(open) = self.sections_open.get_mut(index) {
                    *open = !*open;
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
            Hit::EditClear => {
                if let Some(edit) = &mut self.bar_edit {
                    edit.text.clear();
                    let filter = edit.mode == EditMode::Filter;
                    if filter {
                        self.sync_filter_from_edit();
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
                if let Some(dialog) = self.dialog.take() {
                    self.resolve_dialog_choice(dialog.cancel_choice());
                }
            }
            Hit::DialogChoice(index) => {
                if let Some(dialog) = self.dialog.as_ref() {
                    if let Some(button) = dialog.buttons.get(index) {
                        let choice = button.choice;
                        self.resolve_dialog_choice(choice);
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
            Hit::ChooserFolder => *out = Outcome::Choose(self.current_path()),
            Hit::ChooserAccept => {
                let selected = self.selected_paths();
                if selected.len() == 1 {
                    *out = Outcome::Choose(selected[0].clone());
                } else if selected.len() > 1 {
                    *out = Outcome::Choose(selected[0].clone());
                } else {
                    *out = Outcome::Choose(self.current_path());
                }
            }
            Hit::SidebarBackground | Hit::Background | Hit::DialogCard => {}
        }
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
