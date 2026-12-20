// SPDX-License-Identifier: LicenseRef-Unknown
//! Theme helpers and the App integration impl.

use super::*;
use crate::App;

pub fn theme_primary(theme: &ThemePalette) -> [f32; 4] {
    [
        theme.primary[0] as f32 / 255.,
        theme.primary[1] as f32 / 255.,
        theme.primary[2] as f32 / 255.,
        1.0,
    ]
}

pub fn highest_fill_or(high: [f32; 4], alpha: f32) -> [f32; 4] {
    with_alpha(high, (alpha * 0.9).clamp(0.35, 1.0))
}

// ---------------------------------------------------------------------------
// App integration
// ---------------------------------------------------------------------------

impl App {
    pub fn open_files(&mut self) -> Result<(), String> {
        if self.files.is_some() {
            return Ok(());
        }
        let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME is unset")?);
        if !home.is_absolute() {
            return Err("HOME must be absolute".into());
        }
        let mut places = vec![("Home".to_owned(), "home", home.clone())];
        for (name, icon) in [
            ("Desktop", "desktop_windows"),
            ("Downloads", "download"),
            ("Documents", "description"),
            ("Pictures", "image"),
            ("Music", "music_note"),
            ("Videos", "movie"),
        ] {
            let path = home.join(name);
            if path.is_dir() {
                places.push((name.to_owned(), icon, path));
            }
        }
        places.push(("File system".to_owned(), "hard_drive", PathBuf::from("/")));
        let bookmarks = ops::load_bookmarks(&home);
        let (mounts, network) = ops::load_mounts();
        let prefs_disk = Preferences::load().unwrap_or_default();
        let prefs = FilesPrefs::from_preferences(&prefs_disk);
        let mut initial = self.initial_folder.clone().unwrap_or_else(|| home.clone());
        let mut pending_select = None;
        if initial.is_file() {
            pending_select = initial
                .file_name()
                .map(|name| name.to_string_lossy().into_owned());
            initial = initial
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| home.clone());
        }
        if !initial.is_dir() {
            initial = home.clone();
        }
        let initial = fs::canonicalize(&initial).unwrap_or(initial);
        let wl = self.compositor_state.create_surface(&self.qh);
        let window = self
            .xdg_shell
            .create_window(wl, WindowDecorations::ServerDefault, &self.qh);
        window.set_title(if self.chooser_mode {
            "Choose a file"
        } else {
            "Files"
        });
        window.set_app_id(APP_ID);
        window.set_min_size(Some((540, 340)));
        window.commit();
        let (display, handle) = raw_handles(&self.conn, window.wl_surface());
        let surface = self
            .renderer
            .create_surface(display, handle)
            .map_err(|e| e.to_string())?;
        self.renderer
            .ensure_adapter_for_surface(&surface)
            .map_err(|e| e.to_string())?;
        let target = self
            .renderer
            .create_target(surface, true, 1024, 660, 1.)
            .map_err(|e| e.to_string())?;
        let mut files = FilesWindow {
            target,
            window,
            dirty: true,
            configured: false,
            presented: false,
            home,
            places,
            bookmarks,
            mounts,
            network,
            sections_open: [true, true, true, true],
            sidebar_scroll: 0.0,
            sidebar_scroll_target: 0.0,
            tabs: vec![Tab::new(initial)],
            active: 0,
            closed_tabs: Vec::new(),
            prefs,
            prefs_error: None,
            narrow: false,
            drawer_open: false,
            dock_w: 0.0,
            preview_w: 0.0,
            bar_edit: None,
            rename: None,
            hover: None,
            pressed: None,
            pressed_at: (0.0, 0.0),
            pointer_pos: (0.0, 0.0),
            pointer_down: false,
            current_modifiers: Modifiers::default(),
            layout_scale: 1.0,
            click_record: None,
            drag_candidate: None,
            drag: None,
            band: None,
            hover_anim: HashMap::new(),
            press_anim: HashMap::new(),
            select_anim: HashMap::new(),
            tab_pill: zero_rect(),
            tab_pill_target: None,
            tab_pill_init: false,
            modal_alpha: 0.0,
            snack: None,
            undo_stack: Vec::new(),
            clipboard: None,
            pending_transfer: None,
            dialog: None,
            menu: None,
            preview: PreviewState::default(),
            chooser: self.chooser_mode,
            layout_init: false,
            regions: Vec::new(),
            layout: LayoutInfo::default(),
            visible_items: Vec::new(),
            max_scroll: 0.0,
            last_sidebar_refresh: Instant::now(),
        };
        if let Some(tab) = files.tabs.first_mut() {
            tab.pending_select = pending_select;
        }
        files.load_tab(0, true);
        self.files = Some(files);
        Ok(())
    }

    pub fn files_tick(&mut self, dt: f32) -> bool {
        let Some(f) = &mut self.files else {
            return false;
        };
        let animating = f.tick(dt, &self.look);
        if !f.configured || !f.dirty {
            return animating;
        }
        let scene = f.scene(&self.theme, &self.look);
        let outcome = self.renderer.render(&mut f.target, &scene);
        match outcome {
            Ok(RenderOutcome::Presented) => {
                f.dirty = false;
                if !f.presented && f.active_tab().is_some_and(|tab| tab.pending.is_none()) {
                    f.presented = true;
                    let count = f.active_tab().map_or(0, |tab| tab.shown.len());
                    eprintln!("Bwliss: Files presented {count} entries");
                }
                animating
            }
            Ok(RenderOutcome::Deferred) => true,
            Err(err) => {
                f.dirty = false;
                eprintln!("Bwliss: Files: {err}");
                animating
            }
        }
    }

    pub fn apply_outcome(&mut self, mut files: FilesWindow, outcome: Outcome) {
        match outcome {
            Outcome::None => {
                self.files = Some(files);
            }
            Outcome::Open(paths) => {
                let mut errors = Vec::new();
                for path in paths {
                    match ProcessCommand::new("xdg-open")
                        .arg(&path)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                    {
                        Ok(child) => self.launched_children.push(child),
                        Err(err) => errors.push(err.to_string()),
                    }
                }
                if !errors.is_empty() {
                    files.show_error(errors.join("; "));
                }
                self.files = Some(files);
            }
            Outcome::Close => {
                self.files = None;
            }
            Outcome::Choose(path) => {
                self.chooser_result = Some(path);
                self.files = None;
            }
        }
    }

    pub fn files_pointer(
        &mut self,
        kind: &PointerEventKind,
        pos: (f64, f64),
        modifiers: Modifiers,
    ) {
        let Some(mut files) = self.files.take() else {
            return;
        };
        let mut outcome = Outcome::None;
        files.handle_pointer(kind, pos, modifiers, &mut outcome);
        self.apply_outcome(files, outcome);
    }

    pub fn files_key(&mut self, event: &KeyEvent, modifiers: Modifiers) {
        let Some(mut files) = self.files.take() else {
            return;
        };
        let mut outcome = Outcome::None;
        files.handle_key(event, modifiers, &mut outcome);
        self.apply_outcome(files, outcome);
    }
}
