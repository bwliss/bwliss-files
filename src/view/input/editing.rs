// SPDX-License-Identifier: MPL-2.0
//! FilesWindow rename, path editing, scroll/zoom and keyboard.

use super::*;

fn key_text_len(key: &glint::text_input::TextInputKey) -> usize {
    match key {
        glint::text_input::TextInputKey::Insert(text) => text.len(),
        _ => 0,
    }
}

impl FilesWindow {
    pub fn start_rename(&mut self) {
        if self.in_trash_view() {
            self.show_error("Items in the Trash cannot be renamed — restore one first");
            return;
        }
        let Some(tab) = self.active_tab() else {
            return;
        };
        let selected: Vec<usize> = tab.selected.iter().copied().collect();
        if selected.len() != 1 {
            return;
        }
        let index = selected[0];
        let Some(entry) = tab
            .shown
            .get(index)
            .and_then(|&entry| tab.entries.get(entry))
        else {
            return;
        };
        let original = entry.name.clone();
        let mut cursor = original.len();
        let mut sel_start = None;
        if !entry.folder {
            if let Some(dot) = original.rfind('.') {
                if dot > 0 {
                    cursor = dot;
                    sel_start = Some(0);
                }
            }
        } else {
            sel_start = Some(0);
        }
        self.rename = Some(RenameEdit {
            index,
            path: entry.path.clone(),
            original: original.clone(),
            text: original,
            cursor,
            sel_start,
        });
        self.bar_edit = None;
        self.dirty = true;
    }

    pub fn commit_rename(&mut self) {
        let Some(edit) = self.rename.take() else {
            return;
        };
        let name = edit.text.trim().to_owned();
        if name.is_empty() || name == edit.original {
            self.dirty = true;
            return;
        }
        if name.contains('/') || name == "." || name == ".." {
            self.show_error("That name is not allowed");
            self.rename = Some(edit);
            return;
        }
        let Some(parent) = edit.path.parent() else {
            self.show_error("Cannot rename this item");
            return;
        };
        let target = parent.join(&name);
        if fs::symlink_metadata(&target).is_ok() {
            self.show_error("Something here already has that name");
            self.rename = Some(edit);
            return;
        }
        match fs::rename(&edit.path, &target) {
            Ok(()) => {
                self.push_undo(UndoEntry::Rename {
                    from: edit.path.clone(),
                    to: target,
                });
                self.reload_active_with_select(Some(name));
                self.show_snackbar("Renamed".into(), Some("Undo"));
            }
            Err(err) => {
                self.show_error(format!("Could not rename: {err}"));
            }
        }
        self.dirty = true;
        let _ = edit.index;
    }

    pub fn start_bar_edit(&mut self, mode: EditMode) {
        let tab = self.active_tab();
        let text = match mode {
            EditMode::Path => tab
                .map(|tab| contract_home(tab.path(), &self.home))
                .unwrap_or_else(|| "~".into()),
            EditMode::Filter => tab.map(|tab| tab.query.clone()).unwrap_or_default(),
        };
        self.bar_edit = Some(BarEdit {
            mode,
            text,
            suggestions: Vec::new(),
            suggestion_pick: 0,
        });
        self.rename = None;
        self.menu = None;
        if mode == EditMode::Path {
            self.refresh_bar_suggestions();
        }
        self.dirty = true;
    }

    pub fn refresh_bar_suggestions(&mut self) {
        let Some(edit) = &self.bar_edit else {
            return;
        };
        if edit.mode != EditMode::Path {
            self.suggestions_open.retarget(0.0);
            return;
        }
        let text = edit.text.clone();
        let current = self.current_path();
        let suggestions = ops::path_suggestions(&text, &self.home, &current, 7);
        let changed = self.suggestions_cache.len() != suggestions.len()
            || self
                .suggestions_cache
                .iter()
                .zip(suggestions.iter())
                .any(|(a, b)| a.path != b.path || a.label != b.label);
        let was_open = !self.suggestions_cache.is_empty() && self.suggestions_open.target() > 0.5;
        if let Some(edit) = &mut self.bar_edit {
            edit.suggestions = suggestions.clone();
            edit.suggestion_pick = edit.suggestion_pick.min(
                edit.suggestions.len().saturating_sub(1),
            );
            if edit.suggestions.is_empty() {
                edit.suggestion_pick = 0;
            }
            self.suggestions_pick_cache = edit.suggestion_pick;
        }
        if suggestions.is_empty() {
            self.suggestions_open.retarget(0.0);
        } else {
            let count = suggestions.len().min(7) as f32;
            self.suggestions_cache = suggestions;
            if !was_open {
                self.suggestions_rows.retarget(count);
                self.suggestions_rows.snap();
                self.suggestions_pick_y
                    .retarget(self.suggestions_pick_cache as f32);
                self.suggestions_pick_y.snap();
                self.suggestions_swap = 1.0;
            } else {
                self.suggestions_rows.retarget(count);
                self.suggestions_pick_y.retarget(self.suggestions_pick_cache as f32);
                if changed {
                    self.suggestions_swap = 0.25;
                }
            }
            self.suggestions_open.retarget(1.0);
        }
        self.dirty = true;
    }

    pub fn activate_typed_path(&mut self, path: PathBuf, out: &mut Outcome) {
        if path.is_file() {
            let parent = path.parent().map(Path::to_path_buf);
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned());
            if let Some(parent) = parent {
                self.navigate(parent, out);
                let index = self.active;
                if let Some(tab) = self.tabs.get_mut(index) {
                    tab.pending_select = name;
                }
            }
        } else if path.is_dir() {
            self.navigate(path, out);
        } else {
            self.show_error("Invalid path");
        }
        self.dirty = true;
    }

    pub fn accept_bar_edit(&mut self, out: &mut Outcome) {
        let Some(edit) = self.bar_edit.take() else {
            return;
        };
        self.suggestions_open.retarget(0.0);
        match edit.mode {
            EditMode::Path => {
                let text = edit.text.trim();
                if text.is_empty() {
                    self.dirty = true;
                    return;
                }
                let path = edit
                    .suggestions
                    .get(edit.suggestion_pick)
                    .map(|suggestion| suggestion.path.clone())
                    .or_else(|| {
                        let current = self.current_path();
                        resolve_typed_path(text, &self.home, &current)
                    });
                if let Some(path) = path {
                    self.activate_typed_path(path, out);
                } else {
                    self.show_error("Invalid path");
                }
            }
            EditMode::Filter => {
                let text = edit.text.trim();
                if !text.is_empty() && !looks_like_path(text) {
                    let hit = self.active_tab().and_then(|tab| {
                        tab.entries
                            .iter()
                            .find(|entry| {
                                entry.folder
                                    && !tab.path().starts_with(&entry.path)
                                    && entry.name == text
                            })
                            .map(|entry| entry.path.clone())
                    });
                    if let Some(path) = hit {
                        let prefs = self.prefs.clone();
                        if let Some(tab) = self.active_tab_mut() {
                            tab.query.clear();
                            apply_filter(tab, &prefs);
                        }
                        self.navigate(path, out);
                    } else {
                        self.refilter_active();
                    }
                } else if looks_like_path(text) {
                    let current = self.current_path();
                    if let Some(path) = resolve_typed_path(text, &self.home, &current) {
                        self.activate_typed_path(path, out);
                    }
                } else {
                    self.refilter_active();
                }
            }
        }
        self.dirty = true;
    }

    pub fn cancel_bar_edit(&mut self) {
        let Some(edit) = self.bar_edit.take() else {
            return;
        };
        self.suggestions_open.retarget(0.0);
        if edit.mode == EditMode::Filter {
            let prefs = self.prefs.clone();
            if let Some(tab) = self.tabs.get_mut(self.active) {
                let had = !tab.query.is_empty();
                tab.query.clear();
                if had {
                    apply_filter(tab, &prefs);
                }
            }
        }
        self.dirty = true;
    }

    pub fn refilter_active(&mut self) {
        let prefs = self.prefs.clone();
        let filter = self
            .chooser
            .as_ref()
            .and_then(|c| c.current_filter())
            .cloned();
        let dirs_only = self.chooser.as_ref().is_some_and(|c| c.is_directory());
        if let Some(tab) = self.active_tab_mut() {
            apply_filter_with_chooser(tab, &prefs, filter.as_ref(), dirs_only);
        }
        self.dirty = true;
    }

    pub fn handle_axis(
        &mut self,
        horizontal: &AxisScroll,
        vertical: &AxisScroll,
        source: Option<AxisSource>,
    ) {
        if self.dialog.as_ref().is_some_and(|d| d.open_with.is_some()) {
            let steps = if vertical.value120 != 0 {
                vertical.value120 as f32 / 120.0
            } else if vertical.discrete != 0 {
                vertical.discrete as f32
            } else if vertical.absolute != 0.0 {
                vertical.absolute as f32 / 15.0
            } else {
                0.0
            };
            if steps != 0.0 {
                if let Some(data) = self.dialog.as_mut().and_then(|d| d.open_with.as_mut()) {
                    let max = data.apps.len().saturating_sub(4) as f32;
                    data.scroll_target = (data.scroll_target + steps).clamp(0.0, max);
                }
                self.dirty = true;
            }
            return;
        }
        if self.dialog.is_some() || self.menu.is_some() {
            return;
        }
        if self.current_modifiers.ctrl {
            if vertical.value120 != 0 || vertical.absolute != 0.0 || vertical.discrete != 0 {
                let direction =
                    if vertical.value120 > 0 || vertical.absolute > 0.0 || vertical.discrete > 0 {
                        -1.0
                    } else {
                        1.0
                    };
                self.zoom_icon_size(direction);
            }
            return;
        }
        if vertical.stop {
            if let Some(tab) = self.active_tab_mut() {
                tab.coasting = tab.pad_velocity.abs() > 40.0 && tab.scroll_y > 0.0;
                tab.scroll_anim = None;
            }
            self.dirty = true;
            return;
        }
        let touchpad = matches!(source, Some(AxisSource::Finger | AxisSource::Continuous));
        let (px, py) = self.pointer_pos;
        if self.layout.path_max_scroll > 0.0 && self.layout.path_bar.contains(px, py) {
            let delta = if touchpad {
                (horizontal.absolute + vertical.absolute) as f32 * 2.0
            } else {
                let steps = if horizontal.value120 != 0 {
                    horizontal.value120 as f32 / 120.0
                } else if horizontal.discrete != 0 {
                    horizontal.discrete as f32
                } else if horizontal.absolute != 0.0 {
                    horizontal.absolute as f32 / 15.0
                } else if vertical.value120 != 0 {
                    vertical.value120 as f32 / 120.0
                } else if vertical.discrete != 0 {
                    vertical.discrete as f32
                } else if vertical.absolute != 0.0 {
                    vertical.absolute as f32 / 15.0
                } else {
                    0.0
                };
                steps * ROW_H * 1.8 * self.scene_scale()
            };
            if delta != 0.0 {
                let current = if self.path_scroll_follow_end {
                    self.layout.path_max_scroll
                } else {
                    self.path_scroll.clamp(0.0, self.layout.path_max_scroll)
                };
                self.path_scroll = (current + delta).clamp(0.0, self.layout.path_max_scroll);
                self.path_scroll_follow_end = false;
                self.dirty = true;
            }
            return;
        }
        if self.layout.sidebar.w > 1.0 && self.layout.sidebar.contains(px, py) {
            let delta = if touchpad {
                if vertical.stop {
                    return;
                }
                vertical.absolute as f32 * 2.0
            } else {
                let steps = if vertical.value120 != 0 {
                    vertical.value120 as f32 / 120.0
                } else if vertical.discrete != 0 {
                    vertical.discrete as f32
                } else if vertical.absolute != 0.0 {
                    vertical.absolute as f32 / 15.0
                } else {
                    0.0
                };
                steps * ROW_H * 2.4 * self.scene_scale()
            };
            let max_s = (self.layout.sidebar_content_h - self.layout.sidebar.h).max(0.0);
            self.sidebar_scroll_target = (self.sidebar_scroll_target + delta).clamp(0.0, max_s);
            self.dirty = true;
            return;
        }
        let max_scroll = self.max_scroll;
        if touchpad {
            let pixels = vertical.absolute;
            if pixels == 0.0 {
                return;
            }
            let scaled = pixels as f32 * 2.0;
            if let Some(tab) = self.active_tab_mut() {
                tab.scroll_anim = None;
                tab.scroll_target = (tab.scroll_target + scaled).clamp(0.0, max_scroll);
                tab.scroll_y = (tab.scroll_y + scaled).clamp(0.0, max_scroll);
                tab.pad_velocity = if tab.pad_velocity.signum() != scaled.signum() {
                    scaled
                } else {
                    tab.pad_velocity * 0.5 + scaled * 0.5
                };
            }
        } else {
            let steps = if vertical.value120 != 0 {
                vertical.value120 as f32 / 120.0
            } else if vertical.discrete != 0 {
                vertical.discrete as f32
            } else if vertical.absolute != 0.0 {
                vertical.absolute as f32 / 15.0
            } else {
                0.0
            };
            if steps == 0.0 {
                return;
            }
            let step = (ROW_H * 3.0).max(96.0);
            let delta = steps * step * self.scene_scale();
            let (motion_scale, reduced_motion) = (self.motion_scale, self.reduced_motion);
            if let Some(tab) = self.active_tab_mut() {
                tab.coasting = false;
                tab.pad_velocity = 0.0;
                let base = tab.scroll_anim.map_or(tab.scroll_target, |anim| anim.to);
                let target = (base + delta).clamp(0.0, max_scroll);
                tab.scroll_target = target;
                let duration = scroll_duration(0.16, motion_scale, reduced_motion);
                if duration <= 0.0 {
                    tab.scroll_y = target;
                    tab.scroll_anim = None;
                } else {
                    tab.scroll_anim = Some(ScrollAnim {
                        from: tab.scroll_y,
                        to: target,
                        elapsed: 0.0,
                        duration,
                    });
                }
            }
        }
        self.dirty = true;
    }

    pub fn zoom_icon_size(&mut self, direction: f32) {
        let steps = [
            32.0, 40.0, 48.0, 56.0, 64.0, 72.0, 80.0, 96.0, 112.0, 128.0, 160.0, 192.0,
        ];
        let current = self.prefs.icon_size;
        let next = if direction > 0.0 {
            steps
                .iter()
                .copied()
                .find(|&step| step > current + 0.5)
                .unwrap_or(*steps.last().unwrap())
        } else {
            steps
                .iter()
                .rev()
                .copied()
                .find(|&step| step < current - 0.5)
                .unwrap_or(steps[0])
        };
        if (next - current).abs() > 0.1 {
            self.prefs.icon_size = next;
            self.prefs_changed();
            self.dirty = true;
        }
    }

    pub fn scene_scale(&self) -> f32 {
        self.layout_scale.max(0.5)
    }

    pub fn handle_key(&mut self, event: &KeyEvent, modifiers: Modifiers, out: &mut Outcome) {
        self.current_modifiers = modifiers;
        let ctrl = modifiers.ctrl;
        let shift = modifiers.shift;
        let alt = modifiers.alt;
        if self.chooser_name_focused
            && self.dialog.is_none()
            && self.bar_edit.is_none()
            && self.rename.is_none()
        {
            match event.keysym {
                Keysym::Escape => {
                    if self.chooser_filter_open {
                        self.chooser_filter_open = false;
                    } else {
                        self.chooser_name_focused = false;
                    }
                    self.dirty = true;
                    return;
                }
                Keysym::Return | Keysym::KP_Enter => {
                    self.confirm_chooser_accept(out);
                    return;
                }
                _ => {
                    let key = match event.keysym {
                        Keysym::BackSpace => Some(glint::text_input::TextInputKey::Backspace),
                        Keysym::Delete => Some(glint::text_input::TextInputKey::Delete),
                        Keysym::Left => Some(glint::text_input::TextInputKey::Left),
                        Keysym::Right => Some(glint::text_input::TextInputKey::Right),
                        Keysym::Home => Some(glint::text_input::TextInputKey::Home),
                        Keysym::End => Some(glint::text_input::TextInputKey::End),
                        _ if !alt => event
                            .utf8
                            .as_deref()
                            .filter(|t| !t.is_empty() && (ctrl || !t.chars().any(char::is_control)))
                            .map(|t| glint::text_input::TextInputKey::Insert(t.to_owned())),
                        _ => None,
                    };
                    if let Some(key) = key {
                        let within_limit = ctrl
                            || !matches!(key, glint::text_input::TextInputKey::Insert(_))
                            || self.chooser_name.len() + key_text_len(&key) <= 255;
                        if within_limit {
                            let mut edit = glint::text_input::TextEdit::from_parts(
                                self.chooser_name.clone(),
                                self.chooser_name_cursor.min(self.chooser_name.len()),
                                self.chooser_name_anchor.min(self.chooser_name.len()),
                            );
                            let outcome = edit.apply_key(&key, shift, ctrl);
                            if outcome.handled {
                                let (t, c, a) = edit.into_parts();
                                self.chooser_name = t;
                                self.chooser_name_cursor = c;
                                self.chooser_name_anchor = a;
                                self.caret_elapsed = 0.0;
                                self.dirty = true;
                                return;
                            }
                        } else {
                            return;
                        }
                    }
                }
            }
        }
        if self.dialog.is_some() {
            enum DialogAct {
                None,
                Cancel,
                Confirm,
            }
            let mut act = DialogAct::None;
            let is_name_folder = self.dialog.as_ref().is_some_and(|d| d.name_input.is_some());
            let is_open_with = self.dialog.as_ref().is_some_and(|d| d.open_with.is_some());
            if is_name_folder {
                match event.keysym {
                    Keysym::Escape => act = DialogAct::Cancel,
                    Keysym::Return | Keysym::KP_Enter => act = DialogAct::Confirm,
                    _ => self.handle_name_folder_key(event, modifiers),
                }
            } else if is_open_with {
                match event.keysym {
                    Keysym::Escape => act = DialogAct::Cancel,
                    Keysym::Return | Keysym::KP_Enter => act = DialogAct::Confirm,
                    Keysym::Up => self.open_with_move(-1),
                    Keysym::Down => self.open_with_move(1),
                    Keysym::Home => self.open_with_pick(0),
                    Keysym::End => {
                        let last = self
                            .dialog
                            .as_ref()
                            .and_then(|d| d.open_with.as_ref())
                            .map(|data| data.apps.len().saturating_sub(1))
                            .unwrap_or(0);
                        self.open_with_pick(last);
                    }
                    Keysym::space => {
                        if let Some(data) = self.dialog.as_mut().and_then(|d| d.open_with.as_mut())
                        {
                            data.always = !data.always;
                        }
                    }
                    _ => {
                        if let Some(text) = event.utf8.as_deref() {
                            if let Some(c) = text.chars().next() {
                                if !c.is_control() {
                                    self.open_with_type_ahead(c);
                                }
                            }
                        }
                    }
                }
            } else {
                match event.keysym {
                    Keysym::Escape => act = DialogAct::Cancel,
                    Keysym::Return | Keysym::KP_Enter => act = DialogAct::Confirm,
                    _ => {}
                }
            }
            match act {
                DialogAct::Cancel => {
                    if let Some(dialog) = self.dialog.as_ref() {
                        let choice = dialog.cancel_choice();
                        self.resolve_dialog_choice(choice, out);
                    }
                }
                DialogAct::Confirm => {
                    if let Some(dialog) = self.dialog.as_ref() {
                        let choice = dialog.primary_choice();
                        self.resolve_dialog_choice(choice, out);
                    }
                }
                DialogAct::None => {}
            }
            self.dirty = true;
            return;
        }
        if self.menu.is_some() {
            match event.keysym {
                Keysym::Escape => {
                    self.menu = None;
                    self.hover = None;
                }
                Keysym::Down => {
                    if let Some(menu) = &mut self.menu {
                        let selectable: Vec<usize> = menu
                            .items
                            .iter()
                            .enumerate()
                            .filter(|(_, item)| {
                                !item.sep && !item.disabled && item.action.is_some()
                            })
                            .map(|(index, _)| index)
                            .collect();
                        if !selectable.is_empty() {
                            let current = menu.focus.and_then(|focus| {
                                selectable.iter().position(|&index| index == focus)
                            });
                            let next = match current {
                                Some(pos) => selectable[(pos + 1) % selectable.len()],
                                None => selectable[0],
                            };
                            menu.focus = Some(next);
                        }
                    }
                }
                Keysym::Up => {
                    if let Some(menu) = &mut self.menu {
                        let selectable: Vec<usize> = menu
                            .items
                            .iter()
                            .enumerate()
                            .filter(|(_, item)| {
                                !item.sep && !item.disabled && item.action.is_some()
                            })
                            .map(|(index, _)| index)
                            .collect();
                        if !selectable.is_empty() {
                            let current = menu.focus.and_then(|focus| {
                                selectable.iter().position(|&index| index == focus)
                            });
                            let next = match current {
                                Some(pos) => {
                                    selectable[(pos + selectable.len() - 1) % selectable.len()]
                                }
                                None => selectable[selectable.len() - 1],
                            };
                            menu.focus = Some(next);
                        }
                    }
                }
                Keysym::Return | Keysym::KP_Enter => {
                    if let Some(menu) = self.menu.take() {
                        let action = menu
                            .focus
                            .and_then(|index| menu.items.get(index))
                            .and_then(|item| item.action);
                        if let Some(action) = action {
                            self.run_menu_action(action, out);
                        } else {
                            self.menu = Some(menu);
                        }
                    }
                }
                _ => {}
            }
            self.dirty = true;
            return;
        }
        if self.rename.is_some() {
            self.handle_rename_key(event);
            return;
        }
        if self.bar_edit.is_some() {
            self.handle_bar_edit_key(event, ctrl, out);
            return;
        }
        let lower = event.keysym.key_char().map(|ch| ch.to_ascii_lowercase());
        if ctrl {
            match lower {
                Some('l') => {
                    self.start_bar_edit(EditMode::Path);
                    return;
                }
                Some('f') => {
                    self.start_bar_edit(EditMode::Filter);
                    return;
                }
                Some('t') if shift => {
                    self.reopen_tab();
                    return;
                }
                Some('t') => {
                    let path = self.current_path();
                    self.new_tab(path, true);
                    return;
                }
                Some('w') => {
                    self.close_tab(self.active, out);
                    return;
                }
                Some('a') => {
                    self.select_all();
                    return;
                }
                Some('c') => {
                    self.copy_selection(false);
                    return;
                }
                Some('x') => {
                    self.copy_selection(true);
                    return;
                }
                Some('v') => {
                    let dest = self.current_path();
                    self.paste_into(dest);
                    return;
                }
                Some('z') => {
                    self.undo_last();
                    return;
                }
                Some('h') => {
                    self.prefs.hidden = !self.prefs.hidden;
                    self.prefs_changed();
                    self.refilter_all();
                    return;
                }
                Some('1') => {
                    if !self.prefs.grid {
                        self.prefs.grid = true;
                        self.prefs_changed();
                        self.reset_tab_scroll();
                        self.trigger_view_switch();
                    }
                    return;
                }
                Some('2') => {
                    if self.prefs.grid {
                        self.prefs.grid = false;
                        self.prefs_changed();
                        self.reset_tab_scroll();
                        self.trigger_view_switch();
                    }
                    return;
                }
                Some('i') => {
                    self.open_properties();
                    return;
                }
                Some('b') => {
                    self.toggle_sidebar();
                    return;
                }
                Some('n') if shift => {
                    self.new_folder();
                    return;
                }
                Some('r') => {
                    self.load_tab(self.active, true);
                    return;
                }
                Some('=') | Some('+') => {
                    self.zoom_icon_size(1.0);
                    return;
                }
                Some('-') => {
                    self.zoom_icon_size(-1.0);
                    return;
                }
                Some('0') => {
                    self.prefs.icon_size = 64.0;
                    self.prefs_changed();
                    self.dirty = true;
                    return;
                }
                Some('d') => {
                    self.add_bookmark_current();
                    return;
                }
                Some('q') => {
                    *out = Outcome::Close;
                    return;
                }
                _ => {}
            }
        }
        if alt {
            match event.keysym {
                Keysym::p => {
                    self.prefs.preview = !self.prefs.preview;
                    self.prefs_changed();
                    self.dirty = true;
                    return;
                }
                Keysym::Return => {
                    self.open_properties();
                    return;
                }
                Keysym::Left => {
                    self.go_back();
                    return;
                }
                Keysym::Right => {
                    self.go_forward();
                    return;
                }
                Keysym::Up => {
                    self.go_up(out);
                    return;
                }
                Keysym::d => {
                    self.start_bar_edit(EditMode::Path);
                    return;
                }
                Keysym::Home => {
                    let home = self.home.clone();
                    self.navigate(home, out);
                    return;
                }
                _ => {}
            }
        }
        match event.keysym {
            Keysym::Escape => {
                if self.band.is_some() {
                    self.band = None;
                    return;
                }
                if self.chooser_filter_open {
                    self.chooser_filter_open = false;
                    self.dirty = true;
                } else if self.active_tab().is_some_and(|tab| !tab.query.is_empty()) {
                    if let Some(tab) = self.active_tab_mut() {
                        tab.query.clear();
                    }
                    self.refilter_active();
                } else if self.is_chooser() {
                    *out = Outcome::Close;
                } else if self
                    .active_tab()
                    .is_some_and(|tab| !tab.selected.is_empty())
                {
                    if let Some(tab) = self.active_tab_mut() {
                        tab.selected.clear();
                        tab.focus = None;
                        tab.anchor = None;
                    }
                    self.dirty = true;
                } else if self.narrow && self.drawer_open {
                    self.drawer_open = false;
                    self.dirty = true;
                } else {
                    *out = Outcome::Close;
                }
            }
            Keysym::Tab if ctrl => {
                if !self.tabs.is_empty() {
                    let next = if shift {
                        (self.active + self.tabs.len() - 1) % self.tabs.len()
                    } else {
                        (self.active + 1) % self.tabs.len()
                    };
                    self.switch_tab(next);
                }
            }
            Keysym::Page_Down if ctrl => {
                if !self.tabs.is_empty() {
                    self.switch_tab((self.active + 1) % self.tabs.len());
                }
            }
            Keysym::Page_Up if ctrl => {
                if !self.tabs.is_empty() {
                    self.switch_tab((self.active + self.tabs.len() - 1) % self.tabs.len());
                }
            }
            Keysym::F5 => self.load_tab(self.active, true),
            Keysym::F9 => self.toggle_sidebar(),
            Keysym::F2 => self.start_rename(),
            Keysym::Menu => {
                self.background_or_item_menu_key();
            }
            Keysym::Delete if shift => self.delete_forever_selection(),
            Keysym::Delete => self.trash_selection(),
            Keysym::BackSpace => {
                let has_query = self.active_tab().is_some_and(|tab| !tab.query.is_empty());
                if has_query {
                    let prefs = self.prefs.clone();
                    if let Some(tab) = self.active_tab_mut() {
                        tab.query.pop();
                        let query = tab.query.clone();
                        let _ = query;
                        apply_filter(tab, &prefs);
                    }
                    self.dirty = true;
                } else {
                    self.go_up(out);
                }
            }
            Keysym::Left if !alt => {
                if self.prefs.grid {
                    self.move_cursor(-1, shift, ctrl);
                } else {
                    self.go_back();
                }
            }
            Keysym::Right if !alt => {
                if self.prefs.grid {
                    self.move_cursor(1, shift, ctrl);
                } else {
                    self.go_forward();
                }
            }
            Keysym::Up if !alt => {
                let step = if self.prefs.grid && self.layout.grid_cols > 0 {
                    self.layout.grid_cols as isize
                } else {
                    1
                };
                self.move_cursor(-step, shift, ctrl);
            }
            Keysym::Down if !alt => {
                let step = if self.prefs.grid && self.layout.grid_cols > 0 {
                    self.layout.grid_cols as isize
                } else {
                    1
                };
                self.move_cursor(step, shift, ctrl);
            }
            Keysym::Home => self.move_cursor(isize::MIN / 2, shift, ctrl),
            Keysym::End => self.move_cursor(isize::MAX / 2, shift, ctrl),
            Keysym::Page_Down => {
                let page = if self.layout.row_h > 0.0 {
                    (self.layout.viewport.h / self.layout.row_h)
                        .floor()
                        .max(1.0) as isize
                } else {
                    8
                };
                self.move_cursor(page, shift, ctrl);
            }
            Keysym::Page_Up => {
                let page = if self.layout.row_h > 0.0 {
                    (self.layout.viewport.h / self.layout.row_h)
                        .floor()
                        .max(1.0) as isize
                } else {
                    8
                };
                self.move_cursor(-page, shift, ctrl);
            }
            Keysym::Return | Keysym::KP_Enter => {
                if self.is_chooser() {
                    if let Some(index) = self
                        .active_tab()
                        .and_then(|tab| tab.focus.or_else(|| tab.selected.iter().next().copied()))
                    {
                        let is_folder = self
                            .active_tab()
                            .and_then(|tab| tab.shown.get(index))
                            .and_then(|&entry| {
                                self.active_tab().and_then(|tab| tab.entries.get(entry))
                            })
                            .is_some_and(|entry| entry.folder);
                        if is_folder && !self.chooser.as_ref().is_some_and(|c| c.is_directory()) {
                            if ctrl {
                                self.open_selection(true, out);
                            } else {
                                self.open_index(index, false, out);
                            }
                        } else {
                            self.confirm_chooser_accept(out);
                        }
                    } else {
                        self.confirm_chooser_accept(out);
                    }
                } else {
                    self.open_selection(ctrl, out);
                }
            }
            _ => {
                if !ctrl && !alt {
                    if let Some(text) = event.utf8.as_deref() {
                        if !text.is_empty() && !text.chars().any(char::is_control) {
                            if self
                                .active_tab()
                                .is_some_and(|tab| tab.query.len() + text.len() <= 256)
                            {
                                let prefs = self.prefs.clone();
                                if let Some(tab) = self.active_tab_mut() {
                                    tab.query.push_str(text);
                                }
                                if let Some(tab) = self.active_tab_mut() {
                                    apply_filter(tab, &prefs);
                                }
                                self.bar_edit = Some(BarEdit {
                                    mode: EditMode::Filter,
                                    text: self
                                        .active_tab()
                                        .map(|tab| tab.query.clone())
                                        .unwrap_or_default(),
                                    suggestions: Vec::new(),
                                    suggestion_pick: 0,
                                });
                                self.dirty = true;
                            }
                        }
                    }
                }
            }
        }
        self.dirty = true;
    }

    pub fn background_or_item_menu_key(&mut self) {
        let has_selection = self
            .active_tab()
            .is_some_and(|tab| !tab.selected.is_empty());
        let w = self.target.logical_w as f32;
        let h = self.target.logical_h as f32;
        if has_selection {
            self.item_menu((w * 0.5, h * 0.5));
        } else {
            self.background_menu((w * 0.5, h * 0.5));
        }
    }

    pub fn open_with_ensure_visible(&mut self) {
        if let Some(data) = self.dialog.as_mut().and_then(|d| d.open_with.as_mut()) {
            let first = data.scroll_target.floor();
            if (data.picked as f32) < first {
                data.scroll_target = data.picked as f32;
            } else if (data.picked as f32) >= first + 4.0 {
                data.scroll_target = (data.picked as f32 - 3.0).max(0.0);
            }
        }
    }

    pub fn open_with_move(&mut self, delta: i32) {
        if let Some(data) = self.dialog.as_mut().and_then(|d| d.open_with.as_mut()) {
            if !data.apps.is_empty() {
                let count = data.apps.len() as i64;
                data.picked = (data.picked as i64 + i64::from(delta)).rem_euclid(count) as usize;
            }
        }
        self.open_with_ensure_visible();
        self.dirty = true;
    }

    pub fn open_with_pick(&mut self, index: usize) {
        if let Some(data) = self.dialog.as_mut().and_then(|d| d.open_with.as_mut()) {
            if index < data.apps.len() {
                data.picked = index;
            }
        }
        self.open_with_ensure_visible();
        self.dirty = true;
    }

    pub fn open_with_type_ahead(&mut self, c: char) {
        let needle = c.to_lowercase().next().unwrap_or(c);
        let next = self.dialog.as_ref().and_then(|d| {
            let data = d.open_with.as_ref()?;
            let count = data.apps.len();
            if count == 0 {
                return None;
            }
            (1..=count).find_map(|step| {
                let index = (data.picked + step) % count;
                data.apps[index]
                    .app
                    .name
                    .trim_start()
                    .to_lowercase()
                    .starts_with(needle)
                    .then_some(index)
            })
        });
        if let Some(index) = next {
            self.open_with_pick(index);
        }
    }

    pub fn handle_name_folder_key(&mut self, event: &KeyEvent, modifiers: Modifiers) {
        let ctrl = modifiers.ctrl;
        if ctrl {
            if let Some(c) = event.utf8.as_deref().and_then(|t| t.chars().next()) {
                if c.eq_ignore_ascii_case(&'a') {
                    if let Some(input) = self.dialog.as_mut().and_then(|d| d.name_input.as_mut()) {
                        input.anchor = 0;
                        input.cursor = input.text.len();
                    }
                    self.dirty = true;
                    return;
                }
            }
        }
        let shift = modifiers.shift;
        let key = match event.keysym {
            Keysym::BackSpace => Some(glint::text_input::TextInputKey::Backspace),
            Keysym::Delete => Some(glint::text_input::TextInputKey::Delete),
            Keysym::Left => Some(glint::text_input::TextInputKey::Left),
            Keysym::Right => Some(glint::text_input::TextInputKey::Right),
            Keysym::Home => Some(glint::text_input::TextInputKey::Home),
            Keysym::End => Some(glint::text_input::TextInputKey::End),
            _ => event
                .utf8
                .as_deref()
                .filter(|t| !t.is_empty() && !t.chars().any(char::is_control))
                .map(|t| glint::text_input::TextInputKey::Insert(t.to_owned())),
        };
        let Some(key) = key else {
            return;
        };
        if let Some(input) = self.dialog.as_mut().and_then(|d| d.name_input.as_mut()) {
            if input.text.len() + key_text_len(&key) > 255
                && matches!(key, glint::text_input::TextInputKey::Insert(_))
            {
                return;
            }
            let mut edit = glint::text_input::TextEdit::from_parts(
                input.text.clone(),
                input.cursor,
                input.anchor,
            );
            let _ = edit.apply_key(&key, shift, ctrl);
            input.text = edit.text().to_owned();
            input.cursor = edit.cursor();
            input.anchor = edit.anchor();
        }
        self.dirty = true;
    }

    pub fn handle_rename_key(&mut self, event: &KeyEvent) {
        let Some(edit) = &mut self.rename else {
            return;
        };
        match event.keysym {
            Keysym::Escape => {
                self.rename = None;
            }
            Keysym::Return | Keysym::KP_Enter => {
                self.commit_rename();
            }
            Keysym::BackSpace => {
                if let Some(start) = edit.sel_start.take() {
                    let end = edit.cursor.min(edit.text.len());
                    let start = start.min(end);
                    edit.text.replace_range(start..end, "");
                    edit.cursor = start;
                } else if edit.cursor > 0 {
                    let mut prev = edit.cursor - 1;
                    while prev > 0 && !edit.text.is_char_boundary(prev) {
                        prev -= 1;
                    }
                    edit.text.replace_range(prev..edit.cursor, "");
                    edit.cursor = prev;
                }
            }
            Keysym::Left => {
                if edit.sel_start.take().is_none() {
                    let mut prev = edit.cursor.saturating_sub(1);
                    while prev > 0 && !edit.text.is_char_boundary(prev) {
                        prev -= 1;
                    }
                    edit.cursor = prev;
                }
            }
            Keysym::Right => {
                let had_selection = edit.sel_start.take().is_some();
                if !had_selection && edit.cursor < edit.text.len() {
                    let mut next = edit.cursor + 1;
                    while next < edit.text.len() && !edit.text.is_char_boundary(next) {
                        next += 1;
                    }
                    edit.cursor = next;
                }
            }
            Keysym::Delete => {
                if edit.sel_start.take().is_some() {

                } else if edit.cursor < edit.text.len() {
                    let mut next = edit.cursor + 1;
                    while next < edit.text.len() && !edit.text.is_char_boundary(next) {
                        next += 1;
                    }
                    edit.text.replace_range(edit.cursor..next, "");
                }
            }
            _ => {
                if let Some(text) = event.utf8.as_deref() {
                    if !text.is_empty()
                        && !text.chars().any(char::is_control)
                        && edit.text.len() < 255
                    {
                        if let Some(start) = edit.sel_start.take() {
                            let end = edit.cursor.min(edit.text.len());
                            let start = start.min(end);
                            edit.text.replace_range(start..end, "");
                            edit.cursor = start;
                        }
                        if edit.cursor <= edit.text.len() {
                            edit.text.insert_str(edit.cursor, text);
                            edit.cursor += text.len();
                        }
                    }
                }
            }
        }
        self.dirty = true;
    }

    pub fn handle_bar_edit_key(&mut self, event: &KeyEvent, ctrl: bool, out: &mut Outcome) {
        let path_mode = self
            .bar_edit
            .as_ref()
            .is_some_and(|edit| edit.mode == EditMode::Path);
        match event.keysym {
            Keysym::Escape => self.cancel_bar_edit(),
            Keysym::Return | Keysym::KP_Enter => self.accept_bar_edit(out),
            Keysym::Up if path_mode => {
                if let Some(edit) = &mut self.bar_edit {
                    if !edit.suggestions.is_empty() {
                        edit.suggestion_pick = if edit.suggestion_pick == 0 {
                            edit.suggestions.len() - 1
                        } else {
                            edit.suggestion_pick - 1
                        };
                        self.suggestions_pick_cache = edit.suggestion_pick;
                        self.suggestions_pick_y.retarget(edit.suggestion_pick as f32);
                    }
                }
                self.dirty = true;
                return;
            }
            Keysym::Down if path_mode => {
                if let Some(edit) = &mut self.bar_edit {
                    if !edit.suggestions.is_empty() {
                        edit.suggestion_pick = (edit.suggestion_pick + 1) % edit.suggestions.len();
                        self.suggestions_pick_cache = edit.suggestion_pick;
                        self.suggestions_pick_y.retarget(edit.suggestion_pick as f32);
                    }
                }
                self.dirty = true;
                return;
            }
            Keysym::Tab | Keysym::Right if path_mode => {
                let completion = self
                    .bar_edit
                    .as_ref()
                    .and_then(|edit| edit.suggestions.get(edit.suggestion_pick))
                    .map(|suggestion| {
                        let mut text = suggestion.accept_text.clone();
                        if suggestion.folder && !text.ends_with('/') {
                            text.push('/');
                        }
                        text
                    });
                if let Some(text) = completion {
                    if let Some(edit) = &mut self.bar_edit {
                        edit.text = text;
                        edit.suggestion_pick = 0;
                    }
                    self.refresh_bar_suggestions();
                    return;
                }
            }
            Keysym::BackSpace => {
                let update_filter = self
                    .bar_edit
                    .as_ref()
                    .is_some_and(|edit| edit.mode == EditMode::Filter);
                if ctrl {
                    let clear = self
                        .bar_edit
                        .as_mut()
                        .map(|edit| {
                            edit.text.clear();
                            true
                        })
                        .unwrap_or(false);
                    let _ = clear;
                } else if let Some(edit) = &mut self.bar_edit {
                    if let Some(ch) = edit.text.pop() {
                        let _ = ch;
                    }
                }
                if update_filter {
                    let prefs = self.prefs.clone();
                    let text = self
                        .bar_edit
                        .as_ref()
                        .map(|edit| edit.text.clone())
                        .unwrap_or_default();
                    if let Some(tab) = self.active_tab_mut() {
                        tab.query = text;
                        apply_filter(tab, &prefs);
                    }
                } else {
                    self.refresh_bar_suggestions();
                }
                self.dirty = true;
            }
            Keysym::u if ctrl => {
                if let Some(edit) = &mut self.bar_edit {
                    edit.text.clear();
                }
                self.sync_filter_from_edit();
            }
            _ => {
                if ctrl {
                    return;
                }
                if let Some(text) = event.utf8.as_deref() {
                    if !text.is_empty() && !text.chars().any(char::is_control) {
                        let mut updated = false;
                        if let Some(edit) = &mut self.bar_edit {
                            if edit.text.len() + text.len() <= 512 {
                                edit.text.push_str(text);
                                updated = true;
                            }
                        }
                        if updated {
                            self.sync_filter_from_edit();
                        }
                    }
                }
            }
        }
    }

    pub fn sync_filter_from_edit(&mut self) {
        let filter_mode = self
            .bar_edit
            .as_ref()
            .is_some_and(|edit| edit.mode == EditMode::Filter);
        if !filter_mode {
            if self
                .bar_edit
                .as_ref()
                .is_some_and(|edit| edit.mode == EditMode::Path)
            {
                self.refresh_bar_suggestions();
            } else {
                self.dirty = true;
            }
            return;
        }
        let prefs = self.prefs.clone();
        let text = self
            .bar_edit
            .as_ref()
            .map(|edit| edit.text.clone())
            .unwrap_or_default();
        if let Some(tab) = self.active_tab_mut() {
            tab.query = text;
            apply_filter(tab, &prefs);
        }
        self.dirty = true;
    }

    pub fn move_cursor(&mut self, delta: isize, shift: bool, ctrl: bool) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let count = tab.shown.len();
        if count == 0 {
            return;
        }
        let current = tab
            .focus
            .or_else(|| tab.selected.iter().next().copied())
            .unwrap_or(0);
        let next = if delta == isize::MIN / 2 {
            0
        } else if delta == isize::MAX / 2 {
            count - 1
        } else if tab.focus.is_none() && delta > 0 {
            (delta - 1).clamp(0, count as isize - 1) as usize
        } else {
            (current as isize + delta).clamp(0, count as isize - 1) as usize
        };
        if shift {
            self.select_range(next);
        } else if ctrl {
            let Some(tab) = self.active_tab_mut() else {
                return;
            };
            tab.focus = Some(next);
            if tab.anchor.is_none() {
                tab.anchor = Some(next);
            }
        } else {
            self.select_only(next);
            if let Some(tab) = self.active_tab_mut() {
                tab.anchor = Some(next);
            }
        }
        self.ensure_visible(next);
        self.dirty = true;
    }

    pub fn ensure_visible(&mut self, index: usize) {
        let grid = self.prefs.grid;
        let cols = self.layout.grid_cols.max(1);
        let cell_h = self.layout.cell_h.max(1.0);
        let row_h = self.layout.row_h.max(1.0);
        let view_h = self.layout.viewport.h.max(1.0);
        let max_scroll = self.max_scroll;
        let (motion_scale, reduced_motion) = (self.motion_scale, self.reduced_motion);
        let Some(tab) = self.active_tab_mut() else {
            return;
        };
        if grid {
            let row = (index / cols) as f32;
            let top = row * cell_h;
            let bottom = top + cell_h;
            if top < tab.scroll_target {
                tab.scroll_target = top.clamp(0.0, max_scroll);
            } else if bottom > tab.scroll_target + view_h {
                tab.scroll_target = (bottom - view_h).clamp(0.0, max_scroll);
            }
        } else {
            let top = index as f32 * row_h;
            let bottom = top + row_h;
            if top < tab.scroll_target {
                tab.scroll_target = top.clamp(0.0, max_scroll);
            } else if bottom > tab.scroll_target + view_h {
                tab.scroll_target = (bottom - view_h).clamp(0.0, max_scroll);
            }
        }
        if (tab.scroll_y - tab.scroll_target).abs() > 0.5 && tab.scroll_anim.is_none() {
            let duration = scroll_duration(0.14, motion_scale, reduced_motion);
            if duration <= 0.0 {
                tab.scroll_y = tab.scroll_target;
            } else {
                tab.scroll_anim = Some(ScrollAnim {
                    from: tab.scroll_y,
                    to: tab.scroll_target,
                    elapsed: 0.0,
                    duration,
                });
            }
        } else if let Some(anim) = &mut tab.scroll_anim {
            anim.to = tab.scroll_target;
        } else {
            tab.scroll_y = tab.scroll_target;
        }
    }
}
