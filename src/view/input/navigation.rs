// SPDX-License-Identifier: MPL-2.0
//! FilesWindow navigation, tabs, selection and bookmarks.

use super::*;

impl FilesWindow {
    pub fn prefs_changed(&mut self) {
        if let Err(err) = self.prefs.save() {
            self.prefs_error = Some(err);
        }
    }

    pub fn load_tab(&mut self, index: usize, fresh: bool) {
        let Some(path) = self.tabs.get(index).map(|tab| tab.path().to_path_buf()) else {
            return;
        };
        // Folder previews carry a count that changes when files are created,
        // moved or trashed, so refresh them whenever a listing is reloaded.
        self.preview.subject = None;
        self.preview.wanted = None;
        self.preview.pending = None;
        self.preview.pending_for = None;
        self.preview.data = None;
        self.preview.cache.retain(|_, data| !data.is_dir);
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        tab.pending = Some(atomical::io_pool().submit_result(move || ops::load_folder_worker(&path)));
        tab.loading_since = Some(Instant::now());
        tab.error = None;
        // In an administrator instance every tab is admin from the start;
        // the load result confirms it (its worker runs as root too).
        tab.as_admin = self.admin;
        tab.soft_reload = !fresh;
        if fresh {
            tab.entries.clear();
            tab.shown.clear();
            tab.free_bytes = None;
            tab.query.clear();
            tab.selected.clear();
            tab.focus = None;
            tab.anchor = None;
            tab.scroll_y = 0.0;
            tab.scroll_target = 0.0;
            tab.scroll_anim = None;
            tab.pad_velocity = 0.0;
            tab.coasting = false;
        }
        self.dirty = true;
    }

    pub fn reload_active_with_select(&mut self, select: Option<String>) {
        let index = self.active;
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.pending_select = select;
        }
        self.load_tab(index, true);
    }

    fn reset_path_scroll(&mut self) {
        self.path_scroll = 0.0;
        self.path_scroll_follow_end = true;
        self.path_scroll_drag = None;
    }

    pub fn navigate(&mut self, path: PathBuf, out: &mut Outcome) {
        let target = fs::canonicalize(&path).unwrap_or(path);
        if !target.is_dir() {
            self.show_snackbar(
                format!("Folder not found: {}", target.to_string_lossy()),
                None,
            );
            return;
        }
        if self.narrow {
            self.drawer_open = false;
        }
        let index = self.active;
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        let push_dir = if tab.path() != target {
            if tab.path().starts_with(&target) {
                -1.0
            } else {
                1.0
            }
        } else {
            0.0
        };
        let path_changed = tab.path() != target;
        if path_changed {
            tab.history.truncate(tab.current + 1);
            tab.history.push(target);
            if tab.history.len() > 60 {
                let overflow = tab.history.len() - 60;
                tab.history.drain(..overflow);
                tab.current = tab.history.len().saturating_sub(1);
            } else {
                tab.current += 1;
            }
            tab.pending_select = None;
            tab.view_push = push_dir * 44.0 * self.layout_scale;
            tab.view_fade = 0.35;
        }
        if path_changed {
            self.cascading = true;
            self.cascade_elapsed = 0.0;
            self.item_anims.clear();
            self.exiting_items.clear();
            self.reset_path_scroll();
            self.load_tab(index, true);
        }
        let _ = out;
    }

    pub fn go_back(&mut self) {
        let index = self.active;
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        if tab.current > 0 {
            tab.current -= 1;
            tab.pending_select = None;
            tab.view_push = -44.0 * self.layout_scale;
            tab.view_fade = 0.35;
            self.cascading = true;
            self.cascade_elapsed = 0.0;
            self.item_anims.clear();
            self.exiting_items.clear();
            self.reset_path_scroll();
            self.load_tab(index, true);
        }
    }

    pub fn go_forward(&mut self) {
        let index = self.active;
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        if tab.current + 1 < tab.history.len() {
            tab.current += 1;
            tab.pending_select = None;
            tab.view_push = 44.0 * self.layout_scale;
            tab.view_fade = 0.35;
            self.cascading = true;
            self.cascade_elapsed = 0.0;
            self.item_anims.clear();
            self.exiting_items.clear();
            self.reset_path_scroll();
            self.load_tab(index, true);
        }
    }

    pub fn go_up(&mut self, out: &mut Outcome) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let current = tab.path().to_path_buf();
        if let Some(parent) = current.parent() {
            let parent = parent.to_path_buf();
            if parent != current {
                self.navigate(parent, out);
            }
        }
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active)
    }

    pub fn current_path(&self) -> PathBuf {
        self.active_tab()
            .map(|tab| tab.path().to_path_buf())
            .unwrap_or_else(|| self.home.clone())
    }

    pub fn selected_paths(&self) -> Vec<PathBuf> {
        let Some(tab) = self.active_tab() else {
            return Vec::new();
        };
        tab.selected
            .iter()
            .filter_map(|&index| {
                tab.shown
                    .get(index)
                    .and_then(|&entry| tab.entries.get(entry))
                    .map(|entry| entry.path.clone())
            })
            .collect()
    }

    pub fn selected_entries(&self) -> Vec<Entry> {
        let Some(tab) = self.active_tab() else {
            return Vec::new();
        };
        tab.selected
            .iter()
            .filter_map(|&index| {
                tab.shown
                    .get(index)
                    .and_then(|&entry| tab.entries.get(entry))
                    .cloned()
            })
            .collect()
    }

    pub fn selection_anim_targets(&self) -> BTreeSet<PathBuf> {
        let Some(tab) = self.active_tab() else {
            return BTreeSet::new();
        };
        tab.selected
            .iter()
            .filter_map(|&index| {
                tab.shown
                    .get(index)
                    .and_then(|&entry| tab.entries.get(entry))
                    .map(|entry| entry.path.clone())
            })
            .collect()
    }

    pub fn select_only(&mut self, index: usize) {
        let Some(tab) = self.active_tab_mut() else {
            return;
        };
        tab.selected.clear();
        tab.selected.insert(index);
        tab.focus = Some(index);
        tab.anchor = Some(index);
        self.dirty = true;
    }

    pub fn toggle_select(&mut self, index: usize) {
        let Some(tab) = self.active_tab_mut() else {
            return;
        };
        if !tab.selected.remove(&index) {
            tab.selected.insert(index);
        }
        tab.focus = Some(index);
        tab.anchor = Some(index);
        self.dirty = true;
    }

    pub fn select_range(&mut self, index: usize) {
        let Some(tab) = self.active_tab_mut() else {
            return;
        };
        if tab.shown.is_empty() {
            return;
        }
        let anchor = tab
            .anchor
            .or(tab.focus)
            .unwrap_or(index)
            .min(tab.shown.len() - 1);
        let (from, to) = if anchor <= index {
            (anchor, index.min(tab.shown.len() - 1))
        } else {
            (index, anchor)
        };
        tab.selected.clear();
        for item in from..=to {
            tab.selected.insert(item);
        }
        tab.focus = Some(index);
        self.dirty = true;
    }

    pub fn select_all(&mut self) {
        let Some(tab) = self.active_tab_mut() else {
            return;
        };
        tab.selected = (0..tab.shown.len()).collect();
        tab.focus = tab.shown.len().checked_sub(1);
        tab.anchor = Some(0);
        self.dirty = true;
    }

    pub fn refilter_all(&mut self) {
        for tab in &mut self.tabs {
            let filter = self.chooser.as_ref().and_then(|c| c.current_filter()).cloned();
            let dirs_only = self.chooser.as_ref().is_some_and(|c| c.is_directory());
            apply_filter_with_chooser(tab, &self.prefs, filter.as_ref(), dirs_only);
        }
        self.dirty = true;
    }

    pub fn reset_tab_scroll(&mut self) {
        if let Some(tab) = self.active_tab_mut() {
            tab.scroll_y = 0.0;
            tab.scroll_target = 0.0;
            tab.scroll_anim = None;
            tab.pad_velocity = 0.0;
            tab.coasting = false;
        }
        self.dirty = true;
    }

    pub fn toggle_sidebar(&mut self) {
        if self.narrow {
            self.drawer_open = !self.drawer_open;
        } else {
            self.prefs.sidebar = !self.prefs.sidebar;
            self.prefs_changed();
        }
        self.dirty = true;
    }

    pub fn new_tab(&mut self, path: PathBuf, activate: bool) {
        if !path.is_dir() {
            return;
        }
        let target = fs::canonicalize(&path).unwrap_or(path);
        let tab = Tab::new(target);
        let new_id = tab.id;
        self.tab_anims.insert(new_id, TabChipAnim { enter: 0.0 });
        self.tabs.push(tab);
        let index = self.tabs.len() - 1;
        if activate {
            self.active = index;
            self.reset_path_scroll();
        }
        self.load_tab(index, true);
        self.bar_edit = None;
        self.rename = None;
        self.dirty = true;
    }

    pub fn switch_tab(&mut self, index: usize) {
        if index < self.tabs.len() && index != self.active {
            let dir = if index > self.active { 1.0 } else { -1.0 };
            self.active = index;
            self.reset_path_scroll();
            if let Some(tab) = self.tabs.get_mut(index) {
                tab.view_push = dir * 20.0 * self.layout_scale;
                tab.view_fade = 0.4;
            }
            self.bar_edit = None;
            self.rename = None;
            self.menu = None;
            self.click_record = None;
            self.hover = None;
            self.pressed = None;
            self.dirty = true;
        }
    }

    pub fn close_tab(&mut self, index: usize, out: &mut Outcome) {
        if index >= self.tabs.len() {
            return;
        }
        let chip_rect = self.layout.tabs.get(index).copied();
        let removed = self.tabs.remove(index);
        self.tab_anims.remove(&removed.id);
        let path = removed.path().to_path_buf();
        if !self.tabs.is_empty() {
            if let Some(rect) = chip_rect {
                let icon = if path == Path::new("/") {
                    "hard_drive"
                } else if path == self.home {
                    "home"
                } else {
                    "folder"
                };
                self.closing_tabs.push(ClosingTab {
                    icon,
                    x: rect.x,
                    w: rect.w,
                    keep: 1.0,
                });
            }
        }
        self.closed_tabs.push(path);
        if self.closed_tabs.len() > 20 {
            self.closed_tabs.remove(0);
        }
        if self.tabs.is_empty() {
            *out = Outcome::Close;
            return;
        }
        if index < self.active {
            self.active -= 1;
            self.reset_path_scroll();
        } else if index == self.active {
            self.active = self.active.min(self.tabs.len() - 1);
            self.reset_path_scroll();
        }
        self.bar_edit = None;
        self.rename = None;
        self.hover = None;
        self.pressed = None;
        self.dirty = true;
    }

    pub fn reopen_tab(&mut self) {
        let Some(path) = self.closed_tabs.pop() else {
            self.show_snackbar("No closed tabs".into(), None);
            return;
        };
        self.new_tab(path, true);
    }

    pub fn open_selection(&mut self, new_tab: bool, out: &mut Outcome) {
        let index = self
            .active_tab()
            .and_then(|tab| tab.focus.or_else(|| tab.selected.iter().next().copied()));
        let Some(index) = index else {
            return;
        };
        self.open_index(index, new_tab, out);
    }

    pub fn open_index(&mut self, index: usize, new_tab: bool, out: &mut Outcome) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let Some(entry) = tab
            .shown
            .get(index)
            .and_then(|&entry| tab.entries.get(entry))
            .cloned()
        else {
            return;
        };
        if self.in_trash_view() && self.restore_and_open(&entry.path, entry.folder, new_tab, out) {
            return;
        }
        if entry.folder {
            if new_tab {
                self.new_tab(entry.path, true);
            } else {
                self.navigate(entry.path, out);
            }
        } else if let Some(cfg) = self.chooser.as_ref() {
            if cfg.is_save_single() {
                self.chooser_name = entry.name.clone();
                self.chooser_name_cursor = self.chooser_name.len();
                self.chooser_name_anchor = self.chooser_name.len();
                self.confirm_chooser_accept(out);
            } else if !cfg.is_directory() {
                *out = Outcome::Choose(vec![entry.path]);
            }
        } else {
            *out = Outcome::Open(vec![entry.path]);
        }
    }

    pub fn activate_row_click(&mut self, index: usize, out: &mut Outcome) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let Some(entry) = tab
            .shown
            .get(index)
            .and_then(|&entry| tab.entries.get(entry))
            .cloned()
        else {
            return;
        };
        if !entry.folder && self.chooser.as_ref().is_some_and(|c| c.is_save_single()) {
            self.chooser_name = entry.name.clone();
            self.chooser_name_cursor = self.chooser_name.len();
            self.chooser_name_anchor = self.chooser_name.len();
            self.dirty = true;
        }
        let double = self
            .click_record
            .take()
            .is_some_and(|(old, at)| old == index && at.elapsed() < Duration::from_millis(450));
        if double || self.prefs.single_click {
            self.click_record = None;
            if self.in_trash_view() && self.restore_and_open(&entry.path, entry.folder, false, out)
            {
                return;
            }
            if entry.folder {
                self.navigate(entry.path, out);
            } else if let Some(cfg) = self.chooser.as_ref() {
                if cfg.is_save_single() {
                    self.chooser_name = entry.name.clone();
                    self.chooser_name_cursor = self.chooser_name.len();
                    self.chooser_name_anchor = self.chooser_name.len();
                    self.confirm_chooser_accept(out);
                } else if !cfg.is_directory() {
                    *out = Outcome::Choose(vec![entry.path]);
                }
            } else {
                *out = Outcome::Open(vec![entry.path]);
            }
        } else {
            self.click_record = Some((index, Instant::now()));
        }
    }

    pub fn add_bookmark_current(&mut self) {
        let path = self.current_path();
        let label = path_title(&path, &self.home);
        if self.bookmarks.iter().any(|(_, existing)| existing == &path) {
            self.show_snackbar("Already in bookmarks".into(), None);
            return;
        }
        self.bookmarks.push((label.clone(), path.clone()));
        let bookmarks_file = self.home.join(".config/gtk-3.0/bookmarks");
        if let Some(parent) = bookmarks_file.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let line = format!(
            "{} {}\n",
            path_to_uri(&path),
            label.replace(['\n', '\r'], " ")
        );
        use std::io::Write as _;
        if let Ok(mut file) = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&bookmarks_file)
        {
            let _ = file.write_all(line.as_bytes());
        }
        self.show_snackbar(format!("Added “{label}” to bookmarks"), None);
        self.dirty = true;
    }

    /// Removes a bookmark (sidebar right-click): drops it from the
    /// list and from both GTK bookmark files.
    pub fn remove_bookmark(&mut self, path: &Path) {
        let Some(pos) = self.bookmarks.iter().position(|(_, p)| p == path) else {
            return;
        };
        let (label, _) = self.bookmarks.remove(pos);
        ops::remove_bookmark(&self.home, path);
        self.show_snackbar(format!("Removed “{label}” from bookmarks"), None);
        self.dirty = true;
    }

    /// Rebuilds the sidebar Trash label with the live item count.
    pub fn refresh_trash_label(&mut self) {
        let count = ops::trash_count();
        let label = if count > 0 {
            format!("Trash ({count})")
        } else {
            "Trash".to_owned()
        };
        for place in &mut self.places {
            if place.2 == self.trash_files {
                place.0 = label.clone();
            }
        }
    }

    pub fn sync_external_prefs(&mut self, incoming: FilesPrefs) {
        if incoming == self.prefs {
            return;
        }
        let layout_changed = incoming.grid != self.prefs.grid
            || incoming.sort_key != self.prefs.sort_key
            || incoming.sort_desc != self.prefs.sort_desc
            || incoming.hidden != self.prefs.hidden;
        self.prefs = incoming;
        if layout_changed {
            self.refilter_all();
        }
        self.dirty = true;
    }
}
