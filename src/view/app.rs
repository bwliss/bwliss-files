// SPDX-License-Identifier: MPL-2.0
//! Theme helpers and the App integration impl.

use super::*;
use crate::App;

#[allow(dead_code)]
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
        // In an administrator instance HOME is /root (pkexec resets it);
        // the invoking user's home rides along so places, bookmarks and
        // titles still point at the real home. Falls back to HOME.
        let home_var = if self.admin {
            std::env::var_os("BWLISS_FILES_USER_HOME")
                .filter(|v| Path::new(v).is_absolute())
                .or_else(|| std::env::var_os("HOME"))
        } else {
            std::env::var_os("HOME")
        };
        let home = PathBuf::from(home_var.ok_or("HOME is unset")?);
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
        // Trash place. A normal instance creates the freedesktop
        // directories on demand; an administrator instance must not
        // create root-owned directories inside the user's data home,
        // so it only browses a Trash that already exists.
        let trash_files =
            ops::trash_files_dir().unwrap_or_else(|_| home.join(".local/share/Trash/files"));
        if !self.admin {
            let _ = fs::create_dir_all(&trash_files);
            if let Ok(info_dir) = ops::trash_info_dir() {
                let _ = fs::create_dir_all(info_dir);
            }
        }
        let trash_files = fs::canonicalize(&trash_files).unwrap_or(trash_files);
        let trash_label = {
            let count = ops::trash_count();
            if count > 0 {
                format!("Trash ({count})")
            } else {
                "Trash".to_owned()
            }
        };
        places.push((trash_label, "delete", trash_files.clone()));
        places.push(("File system".to_owned(), "hard_drive", PathBuf::from("/")));
        let bookmarks = ops::load_bookmarks(&home);
        let (mounts, network) = ops::load_mounts();
        let prefs_disk = Preferences::load().unwrap_or_default();
        let prefs = FilesPrefs::from_preferences(&prefs_disk);
        let initial_icon_size = prefs.icon_size.clamp(32.0, 192.0);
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
        let title_owned = if let Some(cfg) = self.chooser_config.as_ref() {
            cfg.effective_title().to_owned()
        } else if self.admin {
            "Files (Administrator)".to_owned()
        } else {
            "Files".to_owned()
        };
        window.set_title(&title_owned);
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
            thumbnails: Default::default(),
            target,
            window,
            dirty: true,
            configured: false,
            presented: false,
            home,
            trash_files,
            places,
            bookmarks,
            mounts,
            network,
            sections_open: [FoldTween::new(true); 4],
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
            sidebar_menu_path: None,
            click_record: None,
            drag_candidate: None,
            drag: None,
            dnd_start: None,
            press_serial: None,
            dnd_hover: None,
            band: None,
            hover_anim: HashMap::new(),
            press_anim: HashMap::new(),
            ripples: Vec::new(),
            select_anim: HashMap::new(),
            item_anims: HashMap::new(),
            exiting_items: Vec::new(),
            display_icon_size: initial_icon_size,
            view_shift_y: glint::motion::Spring::spatial(
                0.0,
                glint::motion::MotionScheme::Expressive,
                glint::motion::MotionRole::FastSpatial,
            ),
            cascading: true,
            cascade_elapsed: 0.0,
            scrollbar_motion: widgets::ScrollbarMotion::default(),
            tab_anims: HashMap::new(),
            closing_tabs: Vec::new(),
            tab_pill: zero_rect(),
            tab_pill_target: None,
            tab_pill_init: false,
            sidebar_pill_top: 0.0,
            sidebar_pill_bottom: 0.0,
            sidebar_pill_alpha: 0.0,
            sidebar_pill_target: None,
            sidebar_pill_init: false,
            loading_phase: 0.0,
            caret_elapsed: 0.0,
            tooltip_hit: None,
            tooltip_delay: 0.0,
            tooltip_alpha: 0.0,
            scrollbar_drag: None,
            path_scroll: 0.0,
            path_scroll_follow_end: true,
            path_scroll_drag: None,
            modal_progress: 0.0,
            menu_alpha: 0.0,
            menu_enter: MenuEnterTween::new(),
            popup_menu: None,
            popup_pressed: None,
            menu_popup_active: false,
            snack: None,
            undo_stack: Vec::new(),
            clipboard: None,
            pending_transfer: None,
            dialog: None,
            dialog_closing: None,
            menu: None,
            preview: PreviewState::default(),
            chooser_name: self
                .chooser_config
                .as_ref()
                .map(|c| c.current_name.clone())
                .unwrap_or_default(),
            chooser_name_cursor: self
                .chooser_config
                .as_ref()
                .map_or(0, |c| c.current_name.len()),
            chooser_name_anchor: self
                .chooser_config
                .as_ref()
                .map_or(0, |c| c.current_name.len()),
            chooser_name_focused: self
                .chooser_config
                .as_ref()
                .is_some_and(|c| c.is_save_single()),
            chooser_filter_open: false,
            pending_overwrite: None,
            chooser: self.chooser_config.clone(),
            admin: self.admin,
            layout_init: false,
            regions: Vec::new(),
            layout: LayoutInfo::default(),
            visible_items: Vec::new(),
            max_scroll: 0.0,
            last_sidebar_refresh: Instant::now(),
            motion_scale: self.look.motion_scale,
            reduced_motion: self.reduced_motion,
        };
        if let Some(tab) = files.tabs.first_mut() {
            tab.pending_select = pending_select;
        }
        files.load_tab(0, true);
        self.files = Some(files);
        Ok(())
    }

    pub fn files_tick(&mut self, dt: f32) -> bool {
        self.poll_file_drop();
        // Animate cornerScale toward the preference target (item 8):
        // paint paths read look.corner_scale, so stepping it here morphs
        // every radius. The stored theme stays unpunched and the accent
        // punch is applied fresh each frame (as the shell does), so a
        // live punch change applies on the next frame after the 350ms
        // poll without compounding.
        let corner_prev = self.look.corner_scale;
        let corner_dt = if self.corner_reset_dt {
            self.corner_reset_dt = false;
            0.0
        } else {
            dt
        };
        self.look.corner_scale = step_corner_scale(
            corner_prev,
            self.corner_target,
            corner_dt,
            self.look.motion_scale,
            self.reduced_motion,
        );
        let corner_animating = self.look.corner_scale != self.corner_target;
        // Native popup surface lifecycle + render (its own tween
        // drives frames independently of the window's dirty flag).
        let popup_animating = self.render_menu_popup(dt);
        let Some(f) = &mut self.files else {
            return corner_animating || popup_animating;
        };
        if self.look.corner_scale != corner_prev {
            f.dirty = true;
        }
        let mut animating = f.tick(dt, &self.look);
        animating |= corner_animating;
        animating |= popup_animating;
        if !f.configured || !f.dirty {
            return animating;
        }
        let theme = self.theme.with_accent_punch(self.look.accent_punch);
        let (base, overlay) = f.scenes(&theme, &self.look);
        let outcome = if let Some(overlay) = &overlay {
            self.renderer
                .render_layers(&mut f.target, &[&base, overlay])
        } else {
            self.renderer.render(&mut f.target, &base)
        };
        match outcome {
            Ok(RenderOutcome::Presented) => {
                f.dirty = false;
                if !f.presented && f.active_tab().is_some_and(|tab| tab.pending.is_none()) {
                    f.presented = true;
                    let count = f.active_tab().map_or(0, |tab| tab.shown.len());
                    atomical::log_prod!("Bwliss: Files presented {count} entries");
                }
                animating
            }
            Ok(RenderOutcome::Deferred) => true,
            Err(err) => {
                f.dirty = false;
                atomical::log_error!("files: render failed: {err}");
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
            Outcome::Spawn {
                program,
                args,
                env,
                label,
            } => {
                let mut cmd = ProcessCommand::new(&program);
                cmd.args(&args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                for (key, value) in env {
                    cmd.env(key, value);
                }
                match cmd.spawn() {
                    Ok(child) => self.launched_children.push(child),
                    Err(err) => files.show_error(format!("{label}: {err}")),
                }
                self.files = Some(files);
            }
            Outcome::Close => {
                self.files = None;
                self.menu_popup = None;
            }
            Outcome::Choose(paths) => {
                self.chooser_result = Some(paths);
                self.files = None;
                self.menu_popup = None;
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

    pub fn files_popup_pointer(&mut self, kind: &PointerEventKind, pos: (f64, f64)) {
        let Some(mut files) = self.files.take() else {
            return;
        };
        let mut outcome = Outcome::None;
        files.handle_popup_pointer(kind, pos, &mut outcome);
        self.apply_outcome(files, outcome);
        self.sync_menu_popup();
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
