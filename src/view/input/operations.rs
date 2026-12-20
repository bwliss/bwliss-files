// SPDX-License-Identifier: LicenseRef-Unknown
//! FilesWindow file operations, undo/transfer/conflict handling and context menus.

use super::*;

impl FilesWindow {
    pub fn show_snackbar(&mut self, message: String, action: Option<&str>) {
        self.snack = Some(Snack {
            message,
            action: action.map(str::to_owned),
            has_undo: action.is_some(),
            expires: Instant::now() + Duration::from_millis(if action.is_some() { 6500 } else { 3800 }),
            opacity: 0.0,
            closing: false,
        });
        self.dirty = true;
    }

    pub fn show_error(&mut self, message: impl Into<String>) {
        self.show_snackbar(message.into(), None);
    }

    pub fn push_undo(&mut self, entry: UndoEntry) {
        self.undo_stack.push(entry);
        if self.undo_stack.len() > 64 {
            self.undo_stack.remove(0);
        }
    }

    pub fn reload_dirs(&mut self, dirs: &BTreeSet<PathBuf>) {
        for index in 0..self.tabs.len() {
            if dirs.contains(self.tabs[index].path()) {
                self.load_tab(index, true);
            }
        }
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

    pub fn trash_selection(&mut self) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let mut trashed = Vec::new();
        let mut errors = Vec::new();
        let mut dirs = BTreeSet::new();
        for path in &paths {
            match ops::move_to_trash(path) {
                Ok(item) => {
                    if let Some(parent) = path.parent() {
                        dirs.insert(parent.to_path_buf());
                    }
                    trashed.push(item);
                }
                Err(err) => errors.push(format!("{}: {err}", path.to_string_lossy())),
            }
        }
        let count = trashed.len();
        if !trashed.is_empty() {
            self.push_undo(UndoEntry::Trash(trashed));
        }
        self.reload_dirs(&dirs);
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

    pub fn new_folder(&mut self) {
        let dir = self.current_path();
        let name = free_folder_name(&dir, "New folder");
        let target = dir.join(&name);
        match fs::create_dir(&target) {
            Ok(()) => {
                self.push_undo(UndoEntry::Create {
                    made: vec![target],
                });
                self.reload_active_with_select(Some(name));
                self.show_snackbar("Folder created".into(), Some("Undo"));
            }
            Err(err) => self.show_error(format!("Could not create folder: {err}")),
        }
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
        let parent = dest
            .parent()
            .map(path_title_or_path)
            .unwrap_or_default();
        let _ = src;
        self.dialog = Some(Dialog {
            kind: DialogKind::Conflict,
            title: format!("Replace “{name}”?"),
            text: format!(
                "“{name}” already exists in {parent}. Replace it, keep both copies, or skip this item."
            ),
            rows: Vec::new(),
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
        let mut items = vec![
            MenuItem::action("Open", "open_in_new", "Enter", MenuAction::Open),
        ];
        if folder {
            items.push(MenuItem::action(
                "Open in new tab",
                "tab",
                "",
                MenuAction::OpenTab,
            ));
        }
        items.push(MenuItem::sep());
        items.push(MenuItem::action("Cut", "content_cut", "Ctrl+X", MenuAction::Cut));
        items.push(MenuItem::action("Copy", "content_copy", "Ctrl+C", MenuAction::Copy));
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
            items.push(MenuItem::action("Rename…", "edit", "F2", MenuAction::Rename));
        }
        items.push(MenuItem::action(
            if selected.len() > 1 { "Copy paths" } else { "Copy path" },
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
        items.push(
            MenuItem::action("Move to Trash", "delete", "Delete", MenuAction::Trash).danger(),
        );
        self.open_menu(items, pos);
    }

    pub fn background_menu(&mut self, pos: (f32, f32)) {
        let has_selection = self.active_tab().is_some_and(|tab| !tab.selected.is_empty());
        let has_entries = self.active_tab().is_some_and(|tab| !tab.shown.is_empty());
        let mut items = vec![
            MenuItem::action(
                "New folder",
                "create_new_folder",
                "Ctrl+Shift+N",
                MenuAction::NewFolder,
            )
            .disabled(self.chooser),
            MenuItem::action("Paste", "content_paste", "Ctrl+V", MenuAction::Paste),
            MenuItem::action("Select all", "select_all", "Ctrl+A", MenuAction::SelectAll)
                .disabled(!has_entries),
            MenuItem::sep(),
        ];
        for key in [SortKey::Name, SortKey::Kind, SortKey::Size, SortKey::Modified] {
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
        items.push(
            MenuItem::action(
                if self.prefs.grid { "Show as list" } else { "Show as grid" },
                if self.prefs.grid { "view_list" } else { "grid_view" },
                if self.prefs.grid { "Ctrl+2" } else { "Ctrl+1" },
                MenuAction::ToggleGrid,
            ),
        );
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
            MenuItem::action(
                "Show sidebar",
                "menu",
                "Ctrl+B",
                MenuAction::ToggleSidebar,
            )
            .checked(self.prefs.sidebar),
        );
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

    pub fn open_menu(&mut self, items: Vec<MenuItem>, pos: (f32, f32)) {
        self.menu = Some(Menu {
            x: pos.0,
            y: pos.1,
            items,
            focus: None,
        });
        self.hover = None;
        self.pressed = None;
        self.dirty = true;
    }

    pub fn sort_menu(&mut self, pos: (f32, f32)) {
        let mut items = Vec::new();
        for key in [SortKey::Name, SortKey::Kind, SortKey::Size, SortKey::Modified] {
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
                if let Some(entry) = self.selected_entries().into_iter().find(|entry| entry.folder) {
                    self.new_tab(entry.path, true);
                }
            }
            MenuAction::Cut => self.copy_selection(true),
            MenuAction::Copy => self.copy_selection(false),
            MenuAction::PasteInto => {
                if let Some(path) = self.selected_entries().into_iter().find(|entry| entry.folder).map(|entry| entry.path) {
                    self.paste_into(path);
                }
            }
            MenuAction::Rename => self.start_rename(),
            MenuAction::CopyPath => {
                let paths = self.selected_paths();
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
            MenuAction::Properties => self.open_properties(),
            MenuAction::Trash => self.trash_selection(),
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
        std::thread::spawn(move || {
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
