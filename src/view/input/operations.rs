// SPDX-License-Identifier: MPL-2.0
//! FilesWindow file operations, undo/transfer/conflict handling and context menus.

use super::*;

/// Logical pixels kept clear around a popup card for its shadow falloff.
const POPUP_MARGIN: f32 = 24.0;

impl FilesWindow {
    pub fn show_snackbar(&mut self, message: String, action: Option<&str>) {
        self.snack = Some(Snack {
            message,
            action: action.map(str::to_owned),
            has_undo: action.is_some(),
            expires: Instant::now()
                + Duration::from_millis(if action.is_some() { 6500 } else { 3800 }),
            opacity: 0.0,
            closing: false,
        });
        self.dirty = true;
    }

    pub fn show_error(&mut self, message: impl Into<String>) {
        self.show_snackbar(message.into(), None);
    }

    /// Detached `pkexec` spawn of a new administrator Files instance at
    /// `path` (a file opens its parent with the file selected). Polkit
    /// asks once; the elevated child runs its own root window.
    pub fn open_as_root_outcome(path: &Path) -> Outcome {
        let (program, args, env) = ops::admin_launch_command(path);
        Outcome::Spawn {
            program,
            args,
            env,
            label: "Open as administrator".into(),
        }
    }

    pub fn push_undo(&mut self, entry: UndoEntry) {
        self.undo_stack.push(entry);
        if self.undo_stack.len() > 64 {
            self.undo_stack.remove(0);
        }
    }

    pub fn take_dnd_start(&mut self) -> Option<(u32, Vec<PathBuf>)> {
        let start = self.dnd_start.take()?;
        self.drag = None;
        self.drag_candidate = None;
        self.pressed = None;
        self.hover = None;
        self.dirty = true;
        Some(start)
    }

    pub fn dnd_cancelled(&mut self) {
        self.drag = None;
        self.drag_candidate = None;
        self.pressed = None;
        self.hover = None;
        self.dnd_hover = None;
        self.dirty = true;
    }

    pub fn set_dnd_hover(&mut self, pos: Option<(f32, f32)>) {
        self.dnd_hover = pos;
        if let Some((px, py)) = pos {
            self.pointer_pos = (px, py);
            self.hover = self
                .regions
                .iter()
                .rev()
                .find(|(rect, _)| rect.contains(px, py))
                .map(|(_, hit)| hit.clone());
        } else {
            self.hover = None;
        }
        self.dirty = true;
    }

    pub fn external_drop_target(&self) -> Option<PathBuf> {
        if let Some(target) = self
            .hover
            .as_ref()
            .and_then(|hit| self.drop_target_for_hit(Some(hit)))
        {
            return Some(target);
        }
        if self.in_trash_view() {
            return None;
        }
        Some(self.current_path().to_path_buf())
    }

    pub fn dnd_finished_reload(&mut self, paths: &[PathBuf]) {
        let mut dirs = BTreeSet::new();
        for path in paths {
            if let Some(parent) = path.parent() {
                dirs.insert(parent.to_path_buf());
            }
        }
        self.reload_dirs(&dirs);
        self.dnd_cancelled();
    }

    pub fn reload_dirs(&mut self, dirs: &BTreeSet<PathBuf>) {
        for index in 0..self.tabs.len() {
            if dirs.contains(self.tabs[index].path()) {
                self.load_tab(index, false);
            }
        }
    }

    /// Removes deleted/trashed items immediately so the list never flashes
    /// back to the top, spawns Lumen-style shrink-away ghosts, and glides
    /// remaining rows/cells smoothly into their vacated slots.
    fn optimistic_remove_paths(&mut self, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        let scale = self.layout_scale;
        let dur_short = (0.18 * self.motion_scale.max(0.1)).max(0.08);
        let grid = self.prefs.grid;
        let icon_px = self.display_icon_size * scale;
        let cell_w = self.layout.cell_w;
        let cell_h = self.layout.cell_h;
        let row_h = self.layout.row_h;
        let vp_w = self.layout.viewport.w;
        let scroll_y = self.active_tab().map_or(0.0, |t| t.scroll_y);
        let active = self.active;
        for (ti, tab) in self.tabs.iter_mut().enumerate() {
            let before = tab.entries.len();
            if ti == active {
                for entry in &tab.entries {
                    if paths.iter().any(|p| ops::same_path(&entry.path, p)) {
                        if let Some(anim) = self.item_anims.remove(&entry.path) {
                            if anim.placed {
                                let cat = category(entry);
                                let cat_color = [0.65, 0.72, 0.85, 1.0];
                                self.exiting_items.push(ExitingItem {
                                    name: entry.name.clone(),
                                    icon: glyph(cat),
                                    category_color: cat_color,
                                    x: anim.last_x + anim.slide_x.value,
                                    y: anim.last_y - scroll_y + anim.slide_y.value,
                                    w: if grid { cell_w } else { vp_w },
                                    h: if grid { cell_h } else { row_h },
                                    icon_px,
                                    elapsed: 0.0,
                                    duration: dur_short,
                                    grid,
                                });
                            }
                        }
                    }
                }
            }
            tab.entries.retain(|entry| !paths.iter().any(|p| ops::same_path(&entry.path, p)));
            if tab.entries.len() < before {
                apply_filter(tab, &self.prefs);
                tab.selected.clear();
                tab.focus = None;
                tab.anchor = None;
                tab.view_fade = tab.view_fade.min(0.88);
            }
        }
    }

    pub(super) fn trigger_view_switch(&mut self) {
        self.view_shift_y = glint::motion::Spring::spatial(
            14.0 * self.layout_scale,
            glint::motion::MotionScheme::Expressive,
            glint::motion::MotionRole::FastSpatial,
        );
        self.view_shift_y.retarget(0.0);
        if let Some(tab) = self.active_tab_mut() {
            tab.view_fade = 0.0;
        }
        self.cascading = true;
        self.cascade_elapsed = 0.0;
        self.item_anims.clear();
        self.exiting_items.clear();
        self.dirty = true;
    }

    pub fn undo_last(&mut self) {
        let Some(entry) = self.undo_stack.pop() else {
            self.show_snackbar("Nothing to undo".into(), None);
            return;
        };
        let mut dirs = BTreeSet::new();
        let result: Result<(), String> = match entry {
            UndoEntry::Trash(items) => {
                let mut errors = Vec::new();
                for item in &items {
                    if let Some(parent) = item.original.parent() {
                        dirs.insert(parent.to_path_buf());
                    }
                    if let Err(err) = ops::undo_trash(item) {
                        errors.push(err);
                    }
                }
                if errors.is_empty() {
                    Ok(())
                } else {
                    Err(errors.join("; "))
                }
            }
            UndoEntry::Move(pairs) => {
                let mut errors = Vec::new();
                for (original, moved) in pairs.into_iter().rev() {
                    if fs::symlink_metadata(&original).is_ok() {
                        errors.push(format!("{} already exists", original.to_string_lossy()));
                        continue;
                    }
                    if let Some(parent) = original.parent() {
                        dirs.insert(parent.to_path_buf());
                    }
                    if let Some(parent) = moved.parent() {
                        dirs.insert(parent.to_path_buf());
                    }
                    if let Err(err) = ops::move_path(&moved, &original) {
                        errors.push(err);
                    }
                }
                if errors.is_empty() {
                    Ok(())
                } else {
                    Err(errors.join("; "))
                }
            }
            UndoEntry::Rename { from, to } => {
                if let Some(parent) = from.parent() {
                    dirs.insert(parent.to_path_buf());
                }
                ops::move_path(&to, &from)
            }
            UndoEntry::Create { made } => {
                let mut errors = Vec::new();
                for path in made {
                    if let Some(parent) = path.parent() {
                        dirs.insert(parent.to_path_buf());
                    }
                    if let Err(err) = ops::remove_path(&path) {
                        errors.push(err);
                    }
                }
                if errors.is_empty() {
                    Ok(())
                } else {
                    Err(errors.join("; "))
                }
            }
        };
        self.reload_dirs(&dirs);
        match result {
            Ok(()) => self.show_snackbar("Undone".into(), None),
            Err(err) => self.show_error(format!("Undo failed: {err}")),
        }
        self.dirty = true;
    }

    /// True when the active tab is showing the Trash (its entries are
    /// trash records whose paths point at payloads in `Trash/files/`).
    pub fn in_trash_view(&self) -> bool {
        self.active_tab()
            .is_some_and(|tab| ops::same_path(tab.path(), &self.trash_files))
    }

    /// Administrator (root) instance: deletions here are permanent
    /// after a confirmation modal, never a trip through the user's
    /// Trash (which a root process would litter with root-owned files
    /// under the preserved `XDG_DATA_HOME`).
    pub fn root_mode(&self) -> bool {
        self.admin
    }

    pub fn trash_selection(&mut self) {
        if self.in_trash_view() {
            // Delete inside the Trash means delete for good.
            self.delete_forever_selection();
            return;
        }
        if self.root_mode() {
            self.confirm_delete_selection();
            return;
        }
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let mut trashed = Vec::new();
        let mut trashed_paths = Vec::new();
        let mut errors = Vec::new();
        let mut dirs = BTreeSet::new();
        for path in &paths {
            match ops::move_to_trash(path) {
                Ok(item) => {
                    if let Some(parent) = path.parent() {
                        dirs.insert(parent.to_path_buf());
                    }
                    trashed_paths.push(path.clone());
                    trashed.push(item);
                }
                Err(err) => errors.push(format!("{}: {err}", path.to_string_lossy())),
            }
        }
        let count = trashed.len();
        if !trashed.is_empty() {
            self.push_undo(UndoEntry::Trash(trashed));
        }
        self.optimistic_remove_paths(&trashed_paths);
        self.reload_dirs(&dirs);
        self.refresh_trash_label();
        if !errors.is_empty() {
            self.show_error(errors.join("; "));
        } else {
            self.show_snackbar(
                if count == 1 {
                    "Moved 1 item to Trash".into()
                } else {
                    format!("Moved {count} items to Trash")
                },
                Some("Undo"),
            );
        }
        self.dirty = true;
    }

    /// Shift+Delete / "Delete Permanently": immediate permanent
    /// deletion in a normal instance. In root mode every deletion
    /// first goes through the confirmation modal instead.
    pub fn delete_forever_selection(&mut self) {
        if self.root_mode() {
            self.confirm_delete_selection();
            return;
        }
        self.delete_permanently_now();
    }

    fn delete_permanently_now(&mut self) {
        if self.in_trash_view() {
            let records = self.selected_trash_records();
            let mut deleted = 0usize;
            let mut deleted_paths = Vec::new();
            let mut errors = Vec::new();
            for record in &records {
                match ops::delete_trash_record(record) {
                    Ok(()) => {
                        deleted += 1;
                        deleted_paths.push(record.trashed.clone());
                    }
                    Err(err) => errors.push(err),
                }
            }
            self.optimistic_remove_paths(&deleted_paths);
            self.load_tab(self.active, false);
            if !errors.is_empty() {
                self.show_error(errors.join("; "));
            } else {
                self.show_snackbar(
                    if deleted == 1 {
                        "Deleted permanently".into()
                    } else {
                        format!("Deleted {deleted} items permanently")
                    },
                    None,
                );
            }
            self.dirty = true;
            return;
        }
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let mut dirs = BTreeSet::new();
        for path in &paths {
            if let Some(parent) = path.parent() {
                dirs.insert(parent.to_path_buf());
            }
        }
        let (deleted, errors) = ops::delete_permanently(&paths);
        if errors.is_empty() {
            self.optimistic_remove_paths(&paths);
        }
        self.reload_dirs(&dirs);
        if !errors.is_empty() {
            self.show_error(errors.join("; "));
        } else {
            self.show_snackbar(
                if deleted == 1 {
                    "Deleted permanently".into()
                } else {
                    format!("Deleted {deleted} items permanently")
                },
                None,
            );
        }
        self.dirty = true;
    }

    /// Trash records for the current selection (payload paths), in
    /// selection order. Entries that no longer resolve are skipped.
    pub fn selected_trash_records(&self) -> Vec<ops::TrashRecord> {
        let mut records = Vec::new();
        for path in self.selected_paths() {
            if let Some(record) = ops::trash_record_for_payload(&path) {
                if !records
                    .iter()
                    .any(|r: &ops::TrashRecord| r.trashed == record.trashed)
                {
                    records.push(record);
                }
            }
        }
        records
    }

    /// Restores the selected trashed items to their original paths.
    /// Items whose original location is unknown, or whose destination
    /// now exists, stay in the Trash with an error note.
    pub fn restore_selection(&mut self) {
        if !self.in_trash_view() {
            return;
        }
        let records = self.selected_trash_records();
        if records.is_empty() {
            return;
        }
        let mut restored = 0usize;
        let mut errors = Vec::new();
        for record in &records {
            match ops::restore_trash_record(record) {
                Ok(_) => restored += 1,
                Err(err) => errors.push(format!(
                    "{}: {err}",
                    record
                        .original
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| record.name.clone())
                )),
            }
        }
        self.load_tab(self.active, true);
        if !errors.is_empty() {
            self.show_error(errors.join("; "));
        } else {
            self.show_snackbar(
                if restored == 1 {
                    "Restored 1 item".into()
                } else {
                    format!("Restored {restored} items")
                },
                None,
            );
        }
        self.dirty = true;
    }

    /// Restores one payload then opens the restored item (folder:
    /// navigate, file: open). Used when a trashed entry is activated.
    /// Returns true when the activation was handled here.
    pub fn restore_and_open(
        &mut self,
        payload: &Path,
        folder: bool,
        new_tab: bool,
        out: &mut Outcome,
    ) -> bool {
        let Some(record) = ops::trash_record_for_payload(payload) else {
            return false;
        };
        match ops::restore_trash_record(&record) {
            Ok(original) => {
                self.load_tab(self.active, true);
                if folder {
                    if new_tab {
                        self.new_tab(original, true);
                    } else {
                        self.navigate(original, out);
                    }
                } else if self.is_chooser() {
                    *out = Outcome::Choose(vec![original]);
                } else {
                    *out = Outcome::Open(vec![original]);
                }
                true
            }
            Err(err) => {
                self.show_error(format!("Could not restore: {err}"));
                self.load_tab(self.active, true);
                true
            }
        }
    }

    /// Root-mode (and trash-view menu) confirmation modal before a
    /// permanent delete. Cancel is the primary button, so Enter/Esc
    /// can never delete by accident.
    pub fn confirm_delete_selection(&mut self) {
        if self.in_trash_view() {
            let records = self.selected_trash_records();
            if records.is_empty() {
                return;
            }
            let paths: Vec<PathBuf> = records.iter().map(|r| r.trashed.clone()).collect();
            let infos: Vec<PathBuf> = records.iter().filter_map(|r| r.info.clone()).collect();
            self.open_confirm_delete_dialog(paths, infos, false, records.len());
            return;
        }
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let count = paths.len();
        self.open_confirm_delete_dialog(paths, Vec::new(), false, count);
    }

    /// "Empty Trash…" confirmation modal (always confirmed, in every
    /// mode: emptying is irreversible by definition).
    pub fn confirm_empty_trash(&mut self) {
        let Ok(records) = ops::list_trash() else {
            return;
        };
        if records.is_empty() {
            self.show_snackbar("The Trash is empty".into(), None);
            return;
        }
        let count = records.len();
        let paths: Vec<PathBuf> = records.iter().map(|r| r.trashed.clone()).collect();
        let infos: Vec<PathBuf> = records.iter().filter_map(|r| r.info.clone()).collect();
        self.open_confirm_delete_dialog(paths, infos, true, count);
    }

    fn open_confirm_delete_dialog(
        &mut self,
        paths: Vec<PathBuf>,
        infos: Vec<PathBuf>,
        empty_trash: bool,
        count: usize,
    ) {
        let one_name = if count == 1 {
            paths
                .first()
                .and_then(|p| {
                    ops::trash_record_for_payload(p)
                        .and_then(|r| {
                            r.original
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                        })
                        .or_else(|| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                })
                .unwrap_or_default()
        } else {
            String::new()
        };
        let (title, text, confirm_label) = if empty_trash {
            (
                "Empty Trash?".to_owned(),
                format!(
                    "All {count} items in the Trash will be deleted for good. This cannot be undone."
                ),
                "Empty Trash".to_owned(),
            )
        } else if self.root_mode() && !self.in_trash_view() {
            (
                "Delete permanently?".to_owned(),
                if count == 1 {
                    format!(
                        "\u{201c}{one_name}\u{201d} will be deleted for good instead of moved to Trash, because this window is running as administrator. This cannot be undone."
                    )
                } else {
                    format!(
                        "{count} items will be deleted for good instead of moved to Trash, because this window is running as administrator. This cannot be undone."
                    )
                },
                "Delete Permanently".to_owned(),
            )
        } else if count == 1 {
            (
                "Delete permanently?".to_owned(),
                format!("“{one_name}” will be deleted for good. This cannot be undone."),
                "Delete Permanently".to_owned(),
            )
        } else {
            (
                "Delete permanently?".to_owned(),
                format!("{count} items will be deleted for good. This cannot be undone."),
                "Delete Permanently".to_owned(),
            )
        };
        self.dialog = Some(Dialog {
            kind: DialogKind::ConfirmDelete,
            title,
            text,
            rows: Vec::new(),
            open_with: None,
            name_input: None,
            delete_paths: paths,
            delete_infos: infos,
            empty_trash,
            buttons: vec![
                DialogButton {
                    label: "Cancel".into(),
                    choice: DialogChoice::Close,
                    primary: true,
                    danger: false,
                },
                DialogButton {
                    label: confirm_label,
                    choice: DialogChoice::DeleteForever,
                    primary: false,
                    danger: true,
                },
            ],
        });
        self.hover = None;
        self.pressed = None;
        self.dirty = true;
    }

    /// Runs a confirmed permanent delete (root mode, trash-view menu,
    /// or Empty Trash). No undo entry: the items are gone for good.
    pub fn resolve_delete_forever(&mut self) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        let empty_trash = dialog.empty_trash;
        let mut deleted = 0usize;
        let mut errors = Vec::new();
        if empty_trash {
            match ops::empty_trash() {
                Ok(count) => deleted = count,
                Err(err) => errors.push(err),
            }
        } else {
            for path in &dialog.delete_paths {
                match ops::remove_path(path) {
                    Ok(()) => deleted += 1,
                    Err(err) => errors.push(format!("{}: {err}", path.to_string_lossy())),
                }
            }
            for info in &dialog.delete_infos {
                let _ = fs::remove_file(info);
            }
        }
        let mut dirs = BTreeSet::new();
        for path in &dialog.delete_paths {
            if let Some(parent) = path.parent() {
                dirs.insert(parent.to_path_buf());
            }
        }
        if self.in_trash_view() {
            dirs.insert(self.trash_files.clone());
        }
        self.reload_dirs(&dirs);
        if empty_trash {
            self.refresh_trash_label();
        }
        if !errors.is_empty() {
            self.show_error(errors.join("; "));
        } else if empty_trash {
            self.show_snackbar(
                if deleted == 1 {
                    "Trash emptied".into()
                } else {
                    format!("Trash emptied ({deleted} items deleted)")
                },
                None,
            );
        } else {
            self.show_snackbar(
                if deleted == 1 {
                    "Deleted permanently".into()
                } else {
                    format!("Deleted {deleted} items permanently")
                },
                None,
            );
        }
        self.dirty = true;
    }

    pub fn new_folder(&mut self) {
        if self.in_trash_view() {
            self.show_error("Folders cannot be created in the Trash");
            return;
        }
        let dir = self.current_path();
        let name = free_folder_name(&dir, "New Folder");
        self.dialog = Some(Dialog {
            kind: DialogKind::NameFolder,
            title: "New folder".to_owned(),
            text: String::new(),
            rows: Vec::new(),
            open_with: None,
            name_input: Some(NameInputData {
                dest: dir,
                cursor: name.len(),
                anchor: 0,
                text: name,
            }),
            delete_paths: Vec::new(),
            delete_infos: Vec::new(),
            empty_trash: false,
            buttons: vec![
                DialogButton {
                    label: "Cancel".into(),
                    choice: DialogChoice::Close,
                    primary: false,
                    danger: false,
                },
                DialogButton {
                    label: "Create".into(),
                    choice: DialogChoice::CreateFolder,
                    primary: true,
                    danger: false,
                },
            ],
        });
        self.hover = None;
        self.pressed = None;
        self.dirty = true;
    }

    pub fn create_folder_from_input(&mut self) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        let Some(input) = dialog.name_input else {
            self.dialog = Some(dialog);
            return;
        };
        let name = input.text.trim().to_owned();
        let target = input.dest.join(&name);
        match fs::create_dir(&target) {
            Ok(()) => {
                self.push_undo(UndoEntry::Create { made: vec![target] });
                self.reload_active_with_select(Some(name));
                self.show_snackbar("Folder created".into(), Some("Undo"));
            }
            Err(err) => self.show_error(format!("Could not create folder: {err}")),
        }
        self.dirty = true;
    }

    pub fn open_with(&mut self) {
        let paths = self.selected_paths();
        let Some(first) = paths.first() else {
            return;
        };
        let (mime, candidates) = ops::apps_for_path(first);
        let Some(mime) = mime else {
            self.show_snackbar("No app opens this kind of file".into(), None);
            return;
        };
        if candidates.is_empty() {
            self.show_snackbar("No app opens this kind of file".into(), None);
            return;
        }
        let target_glyph = glyph(crate::ops::category_for_path(first));
        let mut icon_cache = glint::icons::IconCache::new(vec![]);
        let mut apps = Vec::with_capacity(candidates.len());
        for (app, default) in candidates {
            let icon = app
                .icon_name
                .as_deref()
                .and_then(|name| icon_cache.load(name, 96));
            apps.push(OpenWithDialogApp {
                glyph: target_glyph,
                app,
                icon,
                default,
            });
        }
        let text = if paths.len() == 1 {
            format!(
                "\u{201c}{}\u{201d}",
                first
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            )
        } else {
            format!("{} items", paths.len())
        };
        self.dialog = Some(Dialog {
            kind: DialogKind::OpenWith,
            title: "Open with".to_owned(),
            text,
            rows: Vec::new(),
            open_with: Some(OpenWithData {
                apps,
                mime,
                paths,
                picked: 0,
                always: false,
                pick_pos: 0.0,
                always_t: 0.0,
                scroll_rows: 0.0,
                scroll_target: 0.0,
            }),
            name_input: None,
            delete_paths: Vec::new(),
            delete_infos: Vec::new(),
            empty_trash: false,
            buttons: vec![
                DialogButton {
                    label: "Cancel".into(),
                    choice: DialogChoice::Close,
                    primary: false,
                    danger: false,
                },
                DialogButton {
                    label: "Open".into(),
                    choice: DialogChoice::OpenWith,
                    primary: true,
                    danger: false,
                },
            ],
        });
        self.hover = None;
        self.pressed = None;
        self.dirty = true;
    }

    pub fn copy_selection(&mut self, cut: bool) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        self.clipboard = Some(Clipboard {
            paths: paths.clone(),
            cut,
        });
        ops::write_system_clipboard(&paths, cut);
        let count = paths.len();
        let message = if count == 1 {
            if cut {
                "1 item ready to move".into()
            } else {
                "1 item copied".into()
            }
        } else if cut {
            format!("{count} items ready to move")
        } else {
            format!("{count} items copied")
        };
        self.show_snackbar(message, None);
        self.dirty = true;
    }

    pub fn paste_into(&mut self, dest: PathBuf) {
        if !dest.is_dir() {
            self.show_error("Destination is not a folder");
            return;
        }
        if self.in_trash_view() {
            // Pasting into the Trash would strand payloads without
            // info records; trashing is the menu/keyboard delete path.
            self.show_error("Items cannot be pasted into the Trash — use Move to Trash instead");
            return;
        }
        let (paths, cut) = match &self.clipboard {
            Some(clipboard) if !clipboard.paths.is_empty() => {
                (clipboard.paths.clone(), clipboard.cut)
            }
            _ => {
                let paths = ops::read_system_clipboard();
                self.clipboard = Some(Clipboard {
                    paths: paths.clone(),
                    cut: false,
                });
                (paths, false)
            }
        };
        if paths.is_empty() {
            self.show_snackbar("Nothing to paste".into(), None);
            return;
        }
        let kind = if cut {
            TransferKind::Move
        } else {
            TransferKind::Copy
        };
        self.start_transfer(kind, paths, dest, cut);
    }

    pub fn start_transfer(
        &mut self,
        kind: TransferKind,
        items: Vec<PathBuf>,
        dest_dir: PathBuf,
        clear_cut: bool,
    ) {
        let dest_norm = fs::canonicalize(&dest_dir).unwrap_or(dest_dir.clone());
        let filtered: Vec<PathBuf> = items
            .into_iter()
            .filter(|path| {
                let source = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
                if source == dest_norm || dest_norm.starts_with(&source) {
                    return false;
                }
                if kind == TransferKind::Move {
                    let parent = source
                        .parent()
                        .map(|parent| parent.to_path_buf())
                        .or_else(|| path.parent().map(Path::to_path_buf));
                    parent.as_deref() != Some(dest_norm.as_path())
                } else {
                    true
                }
            })
            .collect();
        if filtered.is_empty() {
            if kind == TransferKind::Move {
                self.show_snackbar("Already in this folder".into(), None);
                if clear_cut {
                    self.clipboard = None;
                }
            }
            return;
        }
        self.pending_transfer = Some(PendingTransfer {
            kind,
            items: VecDeque::from(filtered),
            current: None,
            dest_dir,
            moved: Vec::new(),
            completed: 0,
            affected: BTreeSet::new(),
            errors: Vec::new(),
            clear_cut,
        });
        self.process_transfer();
    }

    pub fn process_transfer(&mut self) {
        loop {
            let conflict = {
                let Some(state) = self.pending_transfer.as_mut() else {
                    return;
                };
                if state.current.is_none() {
                    let Some(src) = state.items.pop_front() else {
                        let state = self.pending_transfer.take().expect("transfer present");
                        self.finish_transfer(state);
                        return;
                    };
                    let Some(name) = src.file_name() else {
                        state.errors.push("missing filename".into());
                        continue;
                    };
                    let dest = state.dest_dir.join(name);
                    state.current = Some((src, dest));
                }
                let (src, dest) = state.current.clone().expect("current transfer item");
                if fs::symlink_metadata(&src).is_err() {
                    state
                        .errors
                        .push(format!("{} no longer exists", src.to_string_lossy()));
                    state.current = None;
                    continue;
                }
                let same = src == dest
                    || match (fs::canonicalize(&src), fs::canonicalize(&dest)) {
                        (Ok(a), Ok(b)) => a == b,
                        _ => false,
                    };
                if same {
                    if state.kind == TransferKind::Move {
                        state.current = None;
                        continue;
                    }
                    let name = src
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let unique = ops::unique_destination(&state.dest_dir, &name);
                    state.current = Some((src, unique));
                    continue;
                }
                if fs::symlink_metadata(&dest).is_ok() {
                    Some((src, dest))
                } else {
                    let result = match state.kind {
                        TransferKind::Copy => ops::copy_recursive(&src, &dest),
                        TransferKind::Move => ops::move_path(&src, &dest),
                    };
                    match result {
                        Ok(()) => {
                            if let Some(parent) = src.parent() {
                                state.affected.insert(parent.to_path_buf());
                            }
                            state.affected.insert(state.dest_dir.clone());
                            state.completed += 1;
                            if state.kind == TransferKind::Move {
                                state.moved.push((src, dest));
                            }
                            state.current = None;
                        }
                        Err(err) => {
                            state
                                .errors
                                .push(format!("{}: {err}", src.to_string_lossy()));
                            state.current = None;
                        }
                    }
                    None
                }
            };
            if let Some((src, dest)) = conflict {
                self.open_conflict_dialog(&src, &dest);
                return;
            }
        }
    }

    pub fn open_conflict_dialog(&mut self, src: &Path, dest: &Path) {
        let name = dest
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| dest.to_string_lossy().into_owned());
        let parent = dest.parent().map(path_title_or_path).unwrap_or_default();
        let _ = src;
        self.dialog = Some(Dialog {
            kind: DialogKind::Conflict,
            title: format!("Replace “{name}”?"),
            text: format!(
                "“{name}” already exists in {parent}. Replace it, keep both copies, or skip this item."
            ),
            rows: Vec::new(),
            open_with: None,
            name_input: None,
            delete_paths: Vec::new(),
            delete_infos: Vec::new(),
            empty_trash: false,
            buttons: vec![
                DialogButton {
                    label: "Cancel".into(),
                    choice: DialogChoice::Conflict(ConflictResolution::Cancel),
                    primary: false,
                    danger: false,
                },
                DialogButton {
                    label: "Skip".into(),
                    choice: DialogChoice::Conflict(ConflictResolution::Skip),
                    primary: false,
                    danger: false,
                },
                DialogButton {
                    label: "Keep both".into(),
                    choice: DialogChoice::Conflict(ConflictResolution::KeepBoth),
                    primary: false,
                    danger: false,
                },
                DialogButton {
                    label: "Replace".into(),
                    choice: DialogChoice::Conflict(ConflictResolution::Replace),
                    primary: true,
                    danger: true,
                },
            ],
        });
        self.hover = None;
        self.pressed = None;
        self.dirty = true;
    }

    pub fn resolve_conflict(&mut self, resolution: ConflictResolution) {
        self.dialog = None;
        let Some(mut state) = self.pending_transfer.take() else {
            return;
        };
        let Some((src, dest)) = state.current.take() else {
            self.pending_transfer = Some(state);
            self.process_transfer();
            return;
        };
        match resolution {
            ConflictResolution::Cancel => {
                state.items.clear();
                state.current = None;
                self.finish_transfer(state);
            }
            ConflictResolution::Skip => {
                self.pending_transfer = Some(state);
                self.process_transfer();
            }
            ConflictResolution::KeepBoth => {
                let name = src
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let unique = ops::unique_destination(&state.dest_dir, &name);
                let result = match state.kind {
                    TransferKind::Copy => ops::copy_recursive(&src, &unique),
                    TransferKind::Move => ops::move_path(&src, &unique),
                };
                match result {
                    Ok(()) => {
                        if let Some(parent) = src.parent() {
                            state.affected.insert(parent.to_path_buf());
                        }
                        state.affected.insert(state.dest_dir.clone());
                        state.completed += 1;
                        if state.kind == TransferKind::Move {
                            state.moved.push((src, unique));
                        }
                    }
                    Err(err) => state
                        .errors
                        .push(format!("{}: {err}", src.to_string_lossy())),
                }
                self.pending_transfer = Some(state);
                self.process_transfer();
            }
            ConflictResolution::Replace => {
                let result = ops::remove_path(&dest).and_then(|()| match state.kind {
                    TransferKind::Copy => ops::copy_recursive(&src, &dest),
                    TransferKind::Move => ops::move_path(&src, &dest),
                });
                match result {
                    Ok(()) => {
                        if let Some(parent) = src.parent() {
                            state.affected.insert(parent.to_path_buf());
                        }
                        state.affected.insert(state.dest_dir.clone());
                        state.completed += 1;
                        if state.kind == TransferKind::Move {
                            state.moved.push((src, dest));
                        }
                    }
                    Err(err) => state
                        .errors
                        .push(format!("{}: {err}", src.to_string_lossy())),
                }
                self.pending_transfer = Some(state);
                self.process_transfer();
            }
        }
        self.dirty = true;
    }

    pub fn finish_transfer(&mut self, state: PendingTransfer) {
        if state.kind == TransferKind::Move && !state.moved.is_empty() {
            if let Some(clipboard) = &self.clipboard {
                if state.clear_cut && clipboard.cut {
                    self.clipboard = None;
                }
            }
            self.push_undo(UndoEntry::Move(state.moved.clone()));
        } else if state.kind == TransferKind::Move && state.clear_cut {
            if let Some(clipboard) = &self.clipboard {
                if clipboard.cut {
                    self.clipboard = None;
                }
            }
        }
        self.reload_dirs(&state.affected);
        if !state.errors.is_empty() {
            self.show_error(state.errors.join("; "));
        } else if state.completed == 0 {
            // All items were skipped or the operation was cancelled.
        } else if state.kind == TransferKind::Move {
            let count = state.completed;
            self.show_snackbar(
                if count == 1 {
                    "Moved 1 item".into()
                } else {
                    format!("Moved {count} items")
                },
                Some("Undo"),
            );
        } else {
            let count = state.completed;
            self.show_snackbar(
                if count == 1 {
                    "Copied 1 item".into()
                } else {
                    format!("Copied {count} items")
                },
                None,
            );
        }
        self.dirty = true;
    }

    pub fn item_menu(&mut self, pos: (f32, f32)) {
        let selected = self.selected_entries();
        if selected.is_empty() {
            self.background_menu(pos);
            return;
        }
        let one = (selected.len() == 1).then(|| selected[0].clone());
        let folder = one.as_ref().is_some_and(|entry| entry.folder);
        let has_media = selected
            .iter()
            .any(|entry| !entry.folder && ops::is_media_path(&entry.path));
        if self.in_trash_view() {
            self.trash_item_menu(pos, &selected);
            return;
        }
        let mut items = vec![MenuItem::action(
            "Open",
            "open_in_new",
            "Enter",
            MenuAction::Open,
        )];
        if folder {
            items.push(MenuItem::action(
                "Open in new tab",
                "tab",
                "",
                MenuAction::OpenTab,
            ));
            if !ops::is_root_process() {
                items.push(MenuItem::action(
                    "Open as root",
                    "admin_panel_settings",
                    "",
                    MenuAction::OpenAsRoot,
                ));
            }
        }
        if selected.iter().any(|entry| !entry.folder) {
            items.push(MenuItem::action(
                "Open with…",
                "apps",
                "",
                MenuAction::OpenWith,
            ));
        }
        items.push(MenuItem::sep());
        items.push(MenuItem::action(
            "Cut",
            "content_cut",
            "Ctrl+X",
            MenuAction::Cut,
        ));
        items.push(MenuItem::action(
            "Copy",
            "content_copy",
            "Ctrl+C",
            MenuAction::Copy,
        ));
        if folder {
            items.push(MenuItem::action(
                "Paste into folder",
                "content_paste",
                "",
                MenuAction::PasteInto,
            ));
        }
        items.push(MenuItem::sep());
        if one.is_some() {
            items.push(MenuItem::action(
                "Rename…",
                "edit",
                "F2",
                MenuAction::Rename,
            ));
        }
        items.push(MenuItem::action(
            "Open in terminal",
            "terminal",
            "",
            MenuAction::OpenInTerminal,
        ));
        items.push(MenuItem::action(
            "Open in Zed",
            "code",
            "",
            MenuAction::OpenInZed,
        ));
        if has_media {
            items.push(MenuItem::action(
                "Convert media",
                "movie",
                "",
                MenuAction::ConvertMedia,
            ));
        }
        items.push(MenuItem::sep());
        items.push(MenuItem::action(
            if selected.len() > 1 {
                "Copy paths"
            } else {
                "Copy path"
            },
            "content_copy",
            "",
            MenuAction::CopyPath,
        ));
        items.push(MenuItem::action(
            "Properties",
            "info",
            "Ctrl+I",
            MenuAction::Properties,
        ));
        items.push(MenuItem::sep());
        if self.root_mode() {
            items.push(
                MenuItem::action(
                    "Delete Permanently…",
                    "delete",
                    "Delete",
                    MenuAction::DeleteForever,
                )
                .danger(),
            );
        } else {
            items.push(
                MenuItem::action("Move to Trash", "delete", "Delete", MenuAction::Trash).danger(),
            );
            items.push(
                MenuItem::action(
                    "Delete Permanently",
                    "delete_forever",
                    "Shift+Delete",
                    MenuAction::DeleteForever,
                )
                .danger(),
            );
        }
        self.open_menu(items, pos);
    }

    /// Context menu inside the Trash: restore or delete for good.
    /// Opening an item (menu or double-click) restores it first.
    pub fn trash_item_menu(&mut self, pos: (f32, f32), selected: &[Entry]) {
        let records = self.selected_trash_records();
        let restorable = records.iter().any(|record| record.has_info);
        let mut items = vec![
            MenuItem::action("Open", "open_in_new", "Enter", MenuAction::Open),
            MenuItem::action(
                "Restore",
                "settings_backup_restore",
                "",
                MenuAction::Restore,
            )
            .disabled(!restorable),
            MenuItem::sep(),
            MenuItem::action(
                if selected.len() > 1 {
                    "Copy paths"
                } else {
                    "Copy path"
                },
                "content_copy",
                "",
                MenuAction::CopyPath,
            ),
            MenuItem::action("Properties", "info", "Ctrl+I", MenuAction::Properties),
            MenuItem::sep(),
            MenuItem::action(
                "Delete Permanently…",
                "delete_forever",
                "Shift+Delete",
                MenuAction::DeleteForever,
            )
            .danger(),
        ];
        let _ = &mut items;
        self.open_menu(items, pos);
    }

    /// Background menu inside the Trash: empty it (confirmed), sort,
    /// refresh. No creation/paste — the Trash is not a folder to write
    /// into.
    pub fn trash_background_menu(&mut self, pos: (f32, f32), has_entries: bool) {
        let count = self.active_tab().map(|tab| tab.shown.len()).unwrap_or(0);
        let mut items = vec![
            MenuItem::action("Empty Trash…", "delete_forever", "", MenuAction::EmptyTrash)
                .disabled(count == 0),
            MenuItem::action("Select all", "select_all", "Ctrl+A", MenuAction::SelectAll)
                .disabled(!has_entries),
            MenuItem::sep(),
        ];
        for key in [
            SortKey::Name,
            SortKey::Kind,
            SortKey::Size,
            SortKey::Modified,
        ] {
            let label = match key {
                SortKey::Name => "Name",
                SortKey::Kind => "Kind",
                SortKey::Size => "Size",
                SortKey::Modified => "Modified",
            };
            items.push(
                MenuItem::action(
                    &format!("Sort by {label}"),
                    "sort",
                    "",
                    MenuAction::Sort(key),
                )
                .checked(self.prefs.sort_key == key),
            );
        }
        items.push(
            MenuItem::action(
                "Reverse sort order",
                "swap_vert",
                "",
                MenuAction::SortReverse,
            )
            .checked(self.prefs.sort_desc),
        );
        items.push(MenuItem::sep());
        items.push(MenuItem::action(
            "Refresh",
            "refresh",
            "F5",
            MenuAction::Refresh,
        ));
        items.push(MenuItem::action(
            "Properties",
            "info",
            "Ctrl+I",
            MenuAction::Properties,
        ));
        self.open_menu(items, pos);
    }

    pub fn background_menu(&mut self, pos: (f32, f32)) {
        let has_selection = self
            .active_tab()
            .is_some_and(|tab| !tab.selected.is_empty());
        let has_entries = self.active_tab().is_some_and(|tab| !tab.shown.is_empty());
        if self.in_trash_view() {
            self.trash_background_menu(pos, has_entries);
            return;
        }
        let mut items = vec![
            MenuItem::action(
                "New folder",
                "create_new_folder",
                "Ctrl+Shift+N",
                MenuAction::NewFolder,
            )
            .disabled(self.chooser.as_ref().is_some_and(|c| !c.is_save() && !c.is_directory())),
            MenuItem::action("Paste", "content_paste", "Ctrl+V", MenuAction::Paste),
            MenuItem::action("Select all", "select_all", "Ctrl+A", MenuAction::SelectAll)
                .disabled(!has_entries),
            MenuItem::sep(),
        ];
        for key in [
            SortKey::Name,
            SortKey::Kind,
            SortKey::Size,
            SortKey::Modified,
        ] {
            let label = match key {
                SortKey::Name => "Name",
                SortKey::Kind => "Kind",
                SortKey::Size => "Size",
                SortKey::Modified => "Modified",
            };
            items.push(
                MenuItem::action(
                    &format!("Sort by {label}"),
                    "sort",
                    "",
                    MenuAction::Sort(key),
                )
                .checked(self.prefs.sort_key == key),
            );
        }
        items.push(
            MenuItem::action(
                "Reverse sort order",
                "swap_vert",
                "",
                MenuAction::SortReverse,
            )
            .checked(self.prefs.sort_desc),
        );
        items.push(MenuItem::sep());
        items.push(MenuItem::action(
            if self.prefs.grid {
                "Show as list"
            } else {
                "Show as grid"
            },
            if self.prefs.grid {
                "view_list"
            } else {
                "grid_view"
            },
            if self.prefs.grid { "Ctrl+2" } else { "Ctrl+1" },
            MenuAction::ToggleGrid,
        ));
        items.push(
            MenuItem::action(
                "Show hidden files",
                "visibility",
                "Ctrl+H",
                MenuAction::ToggleHidden,
            )
            .checked(self.prefs.hidden),
        );
        items.push(
            MenuItem::action(
                "Show preview pane",
                "preview",
                "Alt+P",
                MenuAction::TogglePreview,
            )
            .checked(self.prefs.preview),
        );
        items.push(
            MenuItem::action("Show sidebar", "menu", "Ctrl+B", MenuAction::ToggleSidebar)
                .checked(self.prefs.sidebar),
        );
        items.push(MenuItem::sep());
        items.push(MenuItem::action(
            "Open in terminal",
            "terminal",
            "",
            MenuAction::OpenInTerminalHere,
        ));
        items.push(MenuItem::action(
            "Open in Zed",
            "code",
            "",
            MenuAction::OpenInZedHere,
        ));
        if !ops::is_root_process() {
            items.push(MenuItem::action(
                "Open as root",
                "admin_panel_settings",
                "",
                MenuAction::OpenAsRootHere,
            ));
        }
        items.push(MenuItem::action(
            "Add to bookmarks",
            "bookmark_add",
            "Ctrl+D",
            MenuAction::BookmarkCurrent,
        ));
        items.push(MenuItem::sep());
        items.push(MenuItem::action(
            "Refresh",
            "refresh",
            "F5",
            MenuAction::Refresh,
        ));
        if !has_selection {
            items.push(MenuItem::action(
                "Properties",
                "info",
                "Ctrl+I",
                MenuAction::Properties,
            ));
        }
        self.open_menu(items, pos);
    }

    pub fn header_more_menu(&mut self, pos: (f32, f32)) {
        let has_selection = self
            .active_tab()
            .is_some_and(|tab| !tab.selected.is_empty());
        let has_entries = self.active_tab().is_some_and(|tab| !tab.shown.is_empty());
        let has_media = self
            .selected_entries()
            .iter()
            .any(|entry| !entry.folder && ops::is_media_path(&entry.path));
        let mut items = vec![
            MenuItem::action(
                "New folder",
                "create_new_folder",
                "Ctrl+Shift+N",
                MenuAction::NewFolder,
            )
            .disabled(self.chooser.as_ref().is_some_and(|c| !c.is_save() && !c.is_directory())),
            MenuItem::action("Paste", "content_paste", "Ctrl+V", MenuAction::Paste),
            MenuItem::action("Select all", "select_all", "Ctrl+A", MenuAction::SelectAll)
                .disabled(!has_entries),
            MenuItem::sep(),
            MenuItem::action(
                "Show hidden files",
                "visibility",
                "Ctrl+H",
                MenuAction::ToggleHidden,
            )
            .checked(self.prefs.hidden),
            MenuItem::action(
                "Show preview pane",
                "preview",
                "Alt+P",
                MenuAction::TogglePreview,
            )
            .checked(self.prefs.preview),
            MenuItem::action("Show sidebar", "menu", "Ctrl+B", MenuAction::ToggleSidebar)
                .checked(self.prefs.sidebar),
            MenuItem::sep(),
            MenuItem::action(
                "Open in terminal",
                "terminal",
                "",
                MenuAction::OpenInTerminalHere,
            ),
            MenuItem::action("Open in Zed", "code", "", MenuAction::OpenInZedHere),
        ];
        if has_media {
            items.push(MenuItem::action(
                "Convert media",
                "movie",
                "",
                MenuAction::ConvertMedia,
            ));
        }
        items.push(MenuItem::action(
            "Add to bookmarks",
            "bookmark_add",
            "Ctrl+D",
            MenuAction::BookmarkCurrent,
        ));
        items.push(MenuItem::sep());
        items.push(MenuItem::action(
            "Refresh",
            "refresh",
            "F5",
            MenuAction::Refresh,
        ));
        if has_selection && self.root_mode() {
            items.push(
                MenuItem::action(
                    "Delete Permanently…",
                    "delete",
                    "Delete",
                    MenuAction::DeleteForever,
                )
                .danger(),
            );
        } else if has_selection {
            items.push(
                MenuItem::action("Move to Trash", "delete", "Delete", MenuAction::Trash).danger(),
            );
            items.push(
                MenuItem::action(
                    "Delete Permanently",
                    "delete_forever",
                    "Shift+Delete",
                    MenuAction::DeleteForever,
                )
                .danger(),
            );
        }
        items.push(MenuItem::action(
            "Properties",
            "info",
            "Ctrl+I",
            MenuAction::Properties,
        ));
        self.open_menu(items, pos);
    }

    pub fn menu_is_open(&self) -> bool {
        self.menu.is_some()
    }

    pub fn set_menu_popup_active(&mut self, active: bool) {
        self.menu_popup_active = active;
    }

    /// Closes the menu (compositor dismissed the popup).
    pub fn close_menu(&mut self) {
        self.menu = None;
        self.popup_pressed = None;
        self.hover = None;
        self.dirty = true;
    }

    /// Right-click on a sidebar bookmark row: open it or remove the
    /// bookmark (libglint `ContextMenu` popup via `open_menu`).
    pub fn sidebar_bookmark_menu(&mut self, pos: (f32, f32), path: &Path) {
        self.sidebar_menu_path = Some(path.to_path_buf());
        let label = self
            .bookmarks
            .iter()
            .find(|(_, p)| p == path)
            .map(|(label, _)| label.clone())
            .unwrap_or_else(|| path_title(path, &self.home));
        let items = vec![
            MenuItem::action("Open", "open_in_new", "", MenuAction::OpenPlace),
            MenuItem::sep(),
            MenuItem::action(
                &format!("Remove “{label}”"),
                "bookmark_remove",
                "",
                MenuAction::RemoveBookmark,
            )
            .danger(),
        ];
        self.open_menu(items, pos);
    }

    /// Right-click on the sidebar Trash row: open it or empty it.
    pub fn sidebar_trash_menu(&mut self, pos: (f32, f32)) {
        self.sidebar_menu_path = Some(self.trash_files.clone());
        let empty = ops::trash_count();
        let items = vec![
            MenuItem::action("Open Trash", "delete", "", MenuAction::OpenPlace),
            MenuItem::sep(),
            MenuItem::action("Empty Trash…", "delete_forever", "", MenuAction::EmptyTrash)
                .danger()
                .disabled(empty == 0 || self.admin),
        ];
        self.open_menu(items, pos);
    }

    pub fn open_menu(&mut self, items: Vec<MenuItem>, pos: (f32, f32)) {
        self.menu = Some(Menu {
            x: pos.0,
            y: pos.1,
            items,
            focus: None,
        });
        self.menu_alpha = 0.0;
        self.menu_enter.open();
        self.hover = None;
        self.pressed = None;
        self.popup_pressed = None;
        self.sync_popup_menu();
        self.dirty = true;
    }

    /// Popup scale matching the window's paint scale (without the
    /// narrow-window cap, which does not apply to a popup surface).
    pub fn popup_scale(&self, look: &LookConfig) -> f32 {
        (look.dp(100.) / 100.).clamp(0.7, 1.5)
    }

    pub fn popup_metrics(&self) -> glint::menu::MenuMetrics {
        glint::menu::MenuMetrics {
            pad: 6.0,
            row_h: 36.0,
            sep_h: 9.0,
            heading_h: 26.0,
            radius: 16.0,
            icon_size: 18.0,
            font_size: 14.0,
            hint_size: 12.0,
            min_w: 212.0,
            max_w: 330.0,
        }
    }

    /// libglint entries for the current menu (ids are row indices).
    pub fn popup_entries(&self) -> Vec<glint::menu::MenuEntry> {
        let Some(menu) = &self.menu else {
            return Vec::new();
        };
        let mut entries = Vec::with_capacity(menu.items.len());
        for (index, item) in menu.items.iter().enumerate() {
            if item.sep {
                entries.push(glint::menu::MenuEntry::separator());
            } else {
                entries.push(
                    glint::menu::MenuEntry::item_icon(index.to_string(), &item.label, item.icon)
                        .hint(item.hint)
                        .checked(item.checked)
                        .disabled(item.disabled || item.action.is_none())
                        .danger(item.danger),
                );
            }
        }
        entries
    }

    /// (anchor, size) for creating the native popup surface, if a
    /// menu is open.
    pub fn popup_margin(&self, look: &LookConfig) -> f32 {
        POPUP_MARGIN * self.popup_scale(look)
    }

    pub fn popup_measure(&self, look: &LookConfig) -> Option<((f32, f32), (f32, f32))> {
        let menu = self.menu.as_ref()?;
        let entries = self.popup_entries();
        let probe = glint::context_menu::ContextMenu::new(entries);
        let (w, h) = probe.measure(self.popup_scale(look), &self.popup_metrics());
        // Inset the card inside a larger surface so its shadow,
        // and the rounded corners it falls off, are not clipped
        // square by the surface edge.
        let m = POPUP_MARGIN * self.popup_scale(look);
        Some(((menu.x, menu.y), (w + 2.0 * m, h + 2.0 * m)))
    }

    fn sync_popup_menu(&mut self) {
        let entries = self.popup_entries();
        self.popup_menu = Some(glint::context_menu::ContextMenu::new(entries));
    }

    /// Entry index -> menu row index (entries insert separators).
    fn popup_row_for_entry(&self, entry_index: usize) -> Option<usize> {
        let menu = self.menu.as_ref()?;
        let mut entry = 0usize;
        for (row, item) in menu.items.iter().enumerate() {
            if item.sep {
                entry += 1;
                continue;
            }
            if entry == entry_index {
                return Some(row);
            }
            entry += 1;
        }
        None
    }

    /// Menu row -> entry index.
    fn popup_entry_for_row(&self, row_index: usize) -> Option<usize> {
        let menu = self.menu.as_ref()?;
        let mut entry = 0usize;
        for (row, item) in menu.items.iter().enumerate() {
            if item.sep {
                entry += 1;
                continue;
            }
            if row == row_index {
                return Some(entry);
            }
            entry += 1;
        }
        None
    }

    /// Paints the popup menu scene at its measured size (popup-surface
    /// coordinates, origin top-left). Drives the enter tween.
    pub fn popup_scene(
        &mut self,
        theme: &ThemePalette,
        look: &LookConfig,
        dt: f32,
    ) -> Option<Scene> {
        if self.menu.is_none() {
            return None;
        }
        if self.popup_menu.is_none() {
            self.sync_popup_menu();
        }
        let scale = self.popup_scale(look);
        let metrics = self.popup_metrics();
        // Focus/hover mirror the window menu state (keyboard nav in
        // the main window drives `menu.focus`) — resolved before the
        // popup borrow below.
        let focus_entry = self
            .menu
            .as_ref()
            .and_then(|m| m.focus)
            .and_then(|row| self.popup_entry_for_row(row));
        let hover_entry = match &self.hover {
            Some(Hit::MenuRow(row)) => self.popup_entry_for_row(*row),
            _ => focus_entry,
        };
        let popup = self.popup_menu.as_mut()?;
        popup.set_reduced_motion(self.reduced_motion);
        if !popup.is_open() {
            let (w, h) = popup.measure(scale, &metrics);
            let m = POPUP_MARGIN * scale;
            popup.open_at(
                (m, m),
                Rect::new(0.0, 0.0, w + 2.0 * m, h + 2.0 * m),
                scale,
                &metrics,
            );
        }
        popup.advance(motion_dt(dt, self.motion_scale, self.reduced_motion));
        if let Some(entry) = hover_entry.or(focus_entry) {
            popup.set_focus(entry);
        }
        let mut scene = Scene::new([0.0; 4]);
        let glass = look.files_background_alpha().clamp(0.72, 0.94);
        popup.paint(&mut scene, scale, &metrics, theme, glass);
        Some(scene)
    }

    /// True while the popup enter tween is still running.
    pub fn popup_animating(&self) -> bool {
        self.popup_menu.as_ref().is_some_and(|m| m.is_animating())
    }

    /// Pointer input on the native popup surface (popup coordinates).
    pub fn handle_popup_pointer(
        &mut self,
        kind: &PointerEventKind,
        pos: (f64, f64),
        out: &mut Outcome,
    ) {
        let scale = self.layout_scale.max(0.01);
        let metrics = self.popup_metrics();
        let row = self.popup_menu.as_ref().and_then(|popup| {
            popup
                .hit_at(pos.0 as f32, pos.1 as f32, scale, &metrics)
                .and_then(|entry| self.popup_row_for_entry(entry))
        });
        match kind {
            PointerEventKind::Motion { .. } | PointerEventKind::Enter { .. } => {
                self.hover = row.map(Hit::MenuRow);
                if let Some(row) = row {
                    if let Some(menu) = &mut self.menu {
                        menu.focus = Some(row);
                    }
                }
                self.dirty = true;
            }
            PointerEventKind::Press { button, .. } if *button == BTN_RIGHT => {
                self.close_menu();
            }
            PointerEventKind::Press { button, .. } if *button == BTN_LEFT => {
                if row.is_none() {
                    self.close_menu();
                } else {
                    self.popup_pressed = row;
                }
            }
            PointerEventKind::Release { button, .. } if *button == BTN_LEFT => {
                if row.is_some() && row == self.popup_pressed {
                    if let Some(menu) = self.menu.as_ref() {
                        if let Some(item) = menu.items.get(row.unwrap()) {
                            if let Some(action) = item.action {
                                if !item.disabled {
                                    self.run_menu_action(action, out);
                                }
                            }
                        }
                    }
                }
                self.popup_pressed = None;
            }
            PointerEventKind::Leave { .. } => {
                self.hover = None;
                self.dirty = true;
            }
            _ => {}
        }
    }

    pub fn sort_menu(&mut self, pos: (f32, f32)) {
        let mut items = Vec::new();
        for key in [
            SortKey::Name,
            SortKey::Kind,
            SortKey::Size,
            SortKey::Modified,
        ] {
            let label = match key {
                SortKey::Name => "Name",
                SortKey::Kind => "Kind",
                SortKey::Size => "Size",
                SortKey::Modified => "Modified",
            };
            items.push(
                MenuItem::action(
                    &format!("Sort by {label}"),
                    "sort",
                    "",
                    MenuAction::Sort(key),
                )
                .checked(self.prefs.sort_key == key),
            );
        }
        items.push(
            MenuItem::action(
                "Reverse sort order",
                "swap_vert",
                "",
                MenuAction::SortReverse,
            )
            .checked(self.prefs.sort_desc),
        );
        self.open_menu(items, pos);
    }

    pub fn run_menu_action(&mut self, action: MenuAction, out: &mut Outcome) {
        self.menu = None;
        match action {
            MenuAction::Open => self.open_selection(false, out),
            MenuAction::OpenTab => {
                if let Some(entry) = self
                    .selected_entries()
                    .into_iter()
                    .find(|entry| entry.folder)
                {
                    self.new_tab(entry.path, true);
                }
            }
            MenuAction::OpenWith => self.open_with(),
            MenuAction::Cut => self.copy_selection(true),
            MenuAction::Copy => self.copy_selection(false),
            MenuAction::PasteInto => {
                if let Some(path) = self
                    .selected_entries()
                    .into_iter()
                    .find(|entry| entry.folder)
                    .map(|entry| entry.path)
                {
                    self.paste_into(path);
                }
            }
            MenuAction::Rename => self.start_rename(),
            MenuAction::CopyPath => {
                // In the Trash the useful path is the original one the
                // item restores to, not its payload bookkeeping path.
                let paths = if self.in_trash_view() {
                    self.selected_trash_records()
                        .iter()
                        .map(|record| record.original.clone())
                        .collect::<Vec<_>>()
                } else {
                    self.selected_paths()
                };
                if paths.is_empty() {
                    return;
                }
                let text = paths
                    .iter()
                    .map(|path| path.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("\n");
                let _ = self.write_clipboard_text(&text);
                self.show_snackbar("Copied path".into(), None);
            }
            MenuAction::OpenAsRoot => {
                let target = self
                    .selected_paths()
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| self.current_path());
                let (program, args, env) = ops::admin_launch_command(&target);
                *out = Outcome::Spawn {
                    program,
                    args,
                    env,
                    label: "Open as root".into(),
                };
            }
            MenuAction::OpenAsRootHere => {
                let target = self.current_path();
                let (program, args, env) = ops::admin_launch_command(&target);
                *out = Outcome::Spawn {
                    program,
                    args,
                    env,
                    label: "Open as root".into(),
                };
            }
            MenuAction::OpenInTerminal => {
                let target = self
                    .selected_paths()
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| self.current_path());
                match ops::resolve_terminal_command(&target) {
                    Ok((program, args)) => {
                        *out = Outcome::Spawn {
                            program,
                            args,
                            env: Vec::new(),
                            label: "Open in terminal".into(),
                        };
                    }
                    Err(err) => self.show_error(err),
                }
            }
            MenuAction::OpenInTerminalHere => {
                let target = self.current_path();
                match ops::resolve_terminal_command(&target) {
                    Ok((program, args)) => {
                        *out = Outcome::Spawn {
                            program,
                            args,
                            env: Vec::new(),
                            label: "Open in terminal".into(),
                        };
                    }
                    Err(err) => self.show_error(err),
                }
            }
            MenuAction::OpenInZed => {
                let paths = {
                    let sel = self.selected_paths();
                    if sel.is_empty() {
                        vec![self.current_path()]
                    } else {
                        sel
                    }
                };
                match ops::resolve_zed_command(&paths) {
                    Ok((program, args)) => {
                        *out = Outcome::Spawn {
                            program,
                            args,
                            env: Vec::new(),
                            label: "Open in Zed".into(),
                        };
                    }
                    Err(err) => self.show_error(err),
                }
            }
            MenuAction::OpenInZedHere => {
                let paths = vec![self.current_path()];
                match ops::resolve_zed_command(&paths) {
                    Ok((program, args)) => {
                        *out = Outcome::Spawn {
                            program,
                            args,
                            env: Vec::new(),
                            label: "Open in Zed".into(),
                        };
                    }
                    Err(err) => self.show_error(err),
                }
            }
            MenuAction::ConvertMedia => {
                let dir = self.current_path();
                let paths = self.selected_paths();
                match ops::resolve_convert_media_command(&dir, &paths) {
                    Ok((program, args, env)) => {
                        *out = Outcome::Spawn {
                            program,
                            args,
                            env,
                            label: "Convert media".into(),
                        };
                    }
                    Err(err) => self.show_error(err),
                }
            }
            MenuAction::BookmarkCurrent => self.add_bookmark_current(),
            MenuAction::RemoveBookmark => {
                if let Some(path) = self.sidebar_menu_path.take() {
                    self.remove_bookmark(&path);
                }
            }
            MenuAction::OpenPlace => {
                if let Some(path) = self.sidebar_menu_path.take() {
                    self.navigate(path, out);
                }
            }
            MenuAction::Properties => self.open_properties(),
            MenuAction::Trash => self.trash_selection(),
            MenuAction::DeleteForever => {
                // Menu clicks inside the Trash (and every root-mode
                // delete) confirm first; keyboard Shift+Delete in a
                // normal folder deletes immediately.
                if self.in_trash_view() {
                    self.confirm_delete_selection();
                } else {
                    self.delete_forever_selection();
                }
            }
            MenuAction::Restore => self.restore_selection(),
            MenuAction::EmptyTrash => self.confirm_empty_trash(),
            MenuAction::NewFolder => self.new_folder(),
            MenuAction::Paste => {
                let dest = self.current_path();
                self.paste_into(dest);
            }
            MenuAction::SelectAll => self.select_all(),
            MenuAction::Sort(key) => {
                if self.prefs.sort_key == key {
                    self.prefs.sort_desc = !self.prefs.sort_desc;
                } else {
                    self.prefs.sort_key = key;
                    self.prefs.sort_desc = false;
                }
                self.prefs_changed();
                self.refilter_all();
            }
            MenuAction::SortReverse => {
                self.prefs.sort_desc = !self.prefs.sort_desc;
                self.prefs_changed();
                self.refilter_all();
            }
            MenuAction::ToggleHidden => {
                self.prefs.hidden = !self.prefs.hidden;
                self.prefs_changed();
                self.refilter_all();
            }
            MenuAction::ToggleGrid => {
                self.prefs.grid = !self.prefs.grid;
                self.prefs_changed();
                self.reset_tab_scroll();
                self.trigger_view_switch();
            }
            MenuAction::TogglePreview => {
                self.prefs.preview = !self.prefs.preview;
                self.prefs_changed();
            }
            MenuAction::ToggleSidebar => {
                self.toggle_sidebar();
            }
            MenuAction::Refresh => self.load_tab(self.active, true),
        }
        self.dirty = true;
    }

    pub fn write_clipboard_text(&self, text: &str) -> bool {
        let text = text.to_owned();
        atomical::io_pool().submit(move || {
            let Ok(mut child) = ProcessCommand::new("wl-copy")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            else {
                return;
            };
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            let _ = child.wait();
        });
        true
    }
}
