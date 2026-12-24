// SPDX-License-Identifier: MPL-2.0
//! Standalone Vulkan Files client.

mod ops;
mod view;

use bwliss_core::ipc::{self, Command, Server};
use calloop::EventLoop;
use calloop_wayland_source::WaylandSource;
use configure_system::{look::LookConfig, preferences::Preferences};
use glint::render::Rect;
use glint::render::{self, RenderOutcome, Renderer, Scene, SurfaceTarget};
use glint::theme::ThemePalette;
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle,
};
use smithay_client_toolkit::{
    activation::{ActivationHandler, ActivationState, RequestData},
    compositor::{CompositorHandler, CompositorState},
    delegate_registry,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
        Capability, SeatHandler, SeatState,
    },
    shell::{
        xdg::{
            popup::{Popup, PopupConfigure, PopupHandler},
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
            XdgPositioner, XdgShell, XdgSurface as _,
        },
        WaylandSurface,
    },
};
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::{Child, Command as ProcessCommand, ExitCode, Stdio},
    ptr::NonNull,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{Duration, Instant},
};
use view::FilesWindow;
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_surface},
    Connection, Proxy, QueueHandle,
};
use wayland_protocols::xdg::shell::client::xdg_positioner;

const APP_ID: &str = "net.buwryy.Bwliss.Files";
const BTN_LEFT: u32 = 0x110;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Files: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let mut chooser_mode = false;
    let mut admin_mode = false;
    let mut folder_arg: Option<std::ffi::OsString> = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--help" || arg == "-h" {
            println!("usage: bwliss-files [--chooser] [--admin|--root] [directory]");
            return Ok(());
        }
        if arg == "--version" || arg == "-V" {
            println!("bwliss-files {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        if arg == "--admin-list" {
            let Some(path) = args.next() else {
                return Err("--admin-list requires a directory path".into());
            };
            ops::run_admin_list_cli(Path::new(&path))?;
            return Ok(());
        }
        if arg == "--chooser" {
            chooser_mode = true;
            continue;
        }
        if arg == "--admin" || arg == "--root" {
            admin_mode = true;
            continue;
        }
        if let Some(text) = arg.to_str() {
            if let Some(dir) = text.strip_prefix("--chooser=") {
                chooser_mode = true;
                if !dir.is_empty() {
                    if folder_arg.is_some() {
                        return Err("expected at most one directory".into());
                    }
                    folder_arg = Some(dir.into());
                }
                continue;
            }
        }
        if folder_arg.is_some() {
            return Err("expected at most one directory".into());
        }
        folder_arg = Some(arg);
    }
    // Administrator mode: `--admin` from a normal process re-executes this
    // binary through pkexec (polkit prompt only, no terminal password);
    // the elevated child — or any process already running as root — opens
    // its own window instead of joining the user's singleton instance.
    let admin_mode = admin_mode || ops::is_root_process();
    let folder = match folder_arg {
        Some(arg) => {
            let path = PathBuf::from(&arg);
            Some(fs::canonicalize(&path).unwrap_or_else(|_| {
                // An inaccessible target (e.g. under /root) cannot be
                // canonicalized as the invoking user; absolutize it and
                // let the elevated child resolve it.
                if path.is_absolute() {
                    path
                } else {
                    std::env::current_dir()
                        .unwrap_or_else(|_| PathBuf::from("/"))
                        .join(path)
                }
            }))
        }
        None => None,
    };
    if admin_mode && !ops::is_root_process() {
        ops::run_admin_reexec(folder.as_deref())?;
        return Ok(());
    }
    let ipc = if chooser_mode || admin_mode {
        None
    } else {
        match Server::bind_files() {
            Ok(server) => Some(server),
            Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
                match ipc::send_files(&Command::FilesOpen) {
                    Ok(()) => return Ok(()),
                    Err(_) if folder.is_some() => None,
                    Err(err) => return Err(err.into()),
                }
            }
            Err(err) => return Err(err.into()),
        }
    };
    let conn = Connection::connect_to_env()?;
    let (globals, queue) = registry_queue_init(&conn)?;
    let qh = queue.handle();
    let compositor_state = CompositorState::bind(&globals, &qh)?;
    let xdg_shell = XdgShell::bind(&globals, &qh)?;
    let seat_state = SeatState::new(&globals, &qh);
    let output = OutputState::new(&globals, &qh);
    let registry = RegistryState::new(&globals);
    let activation = ActivationState::bind(&globals, &qh).ok();
    let look = load_look();
    let mut app = App {
        files: None,
        menu_popup: None,
        conn: conn.clone(),
        qh,
        compositor_state,
        xdg_shell,
        seat_state,
        output,
        registry,
        activation,
        keyboard: None,
        pointer: None,
        renderer: Renderer::new()?,
        theme: ThemePalette::load(),
        corner_target: look.corner_scale,
        corner_reset_dt: false,
        reduced_motion: glint::motion::reduced_motion_requested(),
        look,
        initial_folder: folder,
        launched_children: Vec::new(),
        modifiers: Modifiers::default(),
        chooser_mode,
        admin: admin_mode,
        chooser_result: None,
        animating: true,
    };
    app.renderer.set_font_family(&app.look.font_family);
    app.renderer.set_mono_family(&app.look.mono_font);
    app.renderer.set_type_scale(app.look.type_scale);
    app.open_files()?;
    let mut event_loop = EventLoop::try_new()?;
    WaylandSource::new(conn, queue).insert(event_loop.handle())?;
    let mut checked = Instant::now();
    let mut last_tick = Instant::now();
    let mut next_frame = Instant::now();
    let frame_interval = Duration::from_millis(16);
    while app.files.is_some() {
        let now = Instant::now();
        // A dirty window means input just started a transition while the
        // loop was idle; schedule the next frame instead of waiting the
        // full 50 ms idle sleep, so click-triggered animations start on
        // the next frame rather than with stale elapsed time.
        let active = app.animating || app.files.as_ref().is_some_and(|f| f.dirty);
        let wait = if active {
            next_frame
                .saturating_duration_since(now)
                .max(Duration::from_millis(1))
        } else {
            Duration::from_millis(50)
        };
        event_loop.dispatch(Some(wait), &mut app)?;
        if let Some(ipc) = &ipc {
            for command in ipc.drain()? {
                match command {
                    Command::FilesClose => {
                        app.files = None;
                        break;
                    }
                    Command::FilesOpen => {
                        app.focus();
                        if let Some(f) = &mut app.files {
                            f.dirty = true;
                        }
                    }
                    _ => {}
                }
            }
        }
        if checked.elapsed() >= Duration::from_millis(350) {
            checked = Instant::now();
            let theme = app.theme.refresh();
            let prefs_disk = Preferences::load().unwrap_or_default();
            let mut look = LookConfig::load_with_extra(&prefs_disk.extra);
            // Corner changes animate in files_tick (item 8), so compare
            // with the corner masked out: a corner-only change neither
            // resets the look nor forces a repaint here.
            let next_corner_target = look.corner_scale;
            if next_corner_target != app.corner_target {
                if app.look.corner_scale == app.corner_target {
                    app.corner_reset_dt = true;
                }
                app.corner_target = next_corner_target;
            }
            if theme != app.theme || !same_except_corner(&look, &app.look) {
                // Keep the in-flight animated corner; only the
                // preference target moves.
                look.corner_scale = app.look.corner_scale;
                app.theme = theme;
                app.renderer.set_font_family(&look.font_family);
                app.renderer.set_mono_family(&look.mono_font);
                app.renderer.set_type_scale(look.type_scale);
                app.look = look;
                if let Some(f) = &mut app.files {
                    f.dirty = true;
                }
            }
            let files_prefs = ops::FilesPrefs::from_preferences(&prefs_disk);
            if let Some(f) = &mut app.files {
                f.sync_external_prefs(files_prefs);
            }
        }
        app.launched_children
            .retain_mut(|child| matches!(child.try_wait(), Ok(None)));
        let now = Instant::now();
        if now >= next_frame {
            let dt = (now - last_tick).as_secs_f32().clamp(0.0001, 0.033);
            last_tick = now;
            app.animating = app.files_tick(dt);
            next_frame = Instant::now() + frame_interval;
        }
    }
    if let Some(path) = app.chooser_result {
        println!("{}", path.display());
        let _ = std::io::Write::flush(&mut std::io::stdout());
    }
    Ok(())
}

fn load_look() -> LookConfig {
    let prefs = Preferences::load().unwrap_or_default();
    LookConfig::load_with_extra(&prefs.extra)
}

/// Look equality with `corner_scale` masked out, for the 350ms poll:
/// corner changes are animated toward `corner_target` in `files_tick`
/// instead of applying (and repainting) instantly.
fn same_except_corner(a: &LookConfig, b: &LookConfig) -> bool {
    let mut a = a.clone();
    let mut b = b.clone();
    a.corner_scale = 0.0;
    b.corner_scale = 0.0;
    a == b
}

/// A native `xdg_popup` surface hosting the Files context menu.
struct PopupSurface {
    popup: Popup,
    target: Option<SurfaceTarget>,
    configured: bool,
    done: bool,
    dirty: bool,
    logical_w: u32,
    logical_h: u32,
}

struct App {
    files: Option<FilesWindow>,
    menu_popup: Option<PopupSurface>,
    conn: Connection,
    qh: QueueHandle<Self>,
    compositor_state: CompositorState,
    xdg_shell: XdgShell,
    seat_state: SeatState,
    output: OutputState,
    registry: RegistryState,
    activation: Option<ActivationState>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    renderer: Renderer,
    theme: ThemePalette,
    /// Preference corner scale; `look.corner_scale` animates toward it.
    corner_target: f32,
    /// Set when a settled corner animation is retargeted, so the first
    /// step does not consume time from before the poll observed it.
    corner_reset_dt: bool,
    /// `BWLISS_REDUCED_MOTION`, cached once at startup.
    reduced_motion: bool,
    look: LookConfig,
    initial_folder: Option<PathBuf>,
    launched_children: Vec<Child>,
    modifiers: Modifiers,
    chooser_mode: bool,
    /// Administrator instance (effective uid 0): own window, no IPC
    /// singleton join, root signalling in title and chrome.
    admin: bool,
    chooser_result: Option<PathBuf>,
    animating: bool,
}

impl App {
    /// Thirteen lines of lifecycle glue: keep a native popup surface
    /// in step with `files.menu` — created (cursor-anchored, flipped
    /// by the compositor) when a menu opens, destroyed when it
    /// closes or the compositor dismisses it.
    fn sync_menu_popup(&mut self) {
        if self.menu_popup.as_ref().is_some_and(|p| p.done) {
            self.menu_popup = None;
            if let Some(f) = &mut self.files {
                f.close_menu();
                f.set_menu_popup_active(false);
            }
            return;
        }
        let want = self.files.as_ref().is_some_and(|f| f.menu_is_open());
        if !want {
            if self.menu_popup.take().is_some() {
                if let Some(f) = &mut self.files {
                    f.set_menu_popup_active(false);
                }
            }
            return;
        }
        if self.menu_popup.is_some() {
            return;
        }
        self.create_menu_popup();
    }

    fn create_menu_popup(&mut self) {
        let Some(files) = self.files.as_ref() else {
            return;
        };
        let Some(((ax, ay), (mw, mh))) = files.popup_measure(&self.look) else {
            return;
        };
        let parent = files.window.xdg_surface().clone();
        let positioner = match XdgPositioner::new(&self.xdg_shell) {
            Ok(positioner) => positioner,
            Err(err) => {
                eprintln!("Files: popup positioner: {err}");
                return;
            }
        };
        let (mw_i, mh_i) = (mw.round().max(1.0) as i32, mh.round().max(1.0) as i32);
        let m_i = files.popup_margin(&self.look).round() as i32;
        positioner.set_size(mw_i, mh_i);
        positioner.set_anchor_rect(ax.round() as i32, ay.round() as i32, 1, 1);
        positioner.set_offset(-m_i, -m_i);
        positioner.set_anchor(xdg_positioner::Anchor::TopLeft);
        positioner.set_gravity(xdg_positioner::Gravity::BottomRight);
        positioner.set_constraint_adjustment(
            xdg_positioner::ConstraintAdjustment::SlideX
                | xdg_positioner::ConstraintAdjustment::SlideY
                | xdg_positioner::ConstraintAdjustment::FlipX
                | xdg_positioner::ConstraintAdjustment::FlipY,
        );
        match Popup::new(
            &parent,
            &positioner,
            &self.qh,
            &self.compositor_state,
            &self.xdg_shell,
        ) {
            Ok(popup) => {
                self.menu_popup = Some(PopupSurface {
                    popup,
                    target: None,
                    configured: false,
                    done: false,
                    dirty: true,
                    logical_w: mw_i as u32,
                    logical_h: mh_i as u32,
                });
                if let Some(f) = &mut self.files {
                    f.set_menu_popup_active(true);
                }
            }
            Err(err) => {
                eprintln!("Files: popup create failed ({err}); using in-window menu");
            }
        }
    }

    /// Renders the popup surface; returns true while it wants frames.
    fn render_menu_popup(&mut self, dt: f32) -> bool {
        self.sync_menu_popup();
        let Some(mut popup) = self.menu_popup.take() else {
            return false;
        };
        if !popup.configured {
            self.menu_popup = Some(popup);
            return false;
        }
        let Some(mut files) = self.files.take() else {
            self.menu_popup = Some(popup);
            return false;
        };
        let theme = self.theme.with_accent_punch(self.look.accent_punch);
        let scene = files.popup_scene(&theme, &self.look, dt);
        let animating = files.popup_animating();
        self.files = Some(files);
        let Some(scene) = scene else {
            self.menu_popup = Some(popup);
            return animating;
        };
        if popup.target.is_none() {
            let scale = self.files.as_ref().map_or(1.0, |f| f.target.scale.max(1.0));
            let (display, handle) = raw_handles(&self.conn, popup.popup.wl_surface());
            match self.renderer.create_surface(display, handle) {
                Ok(surface) => {
                    let _ = self.renderer.ensure_adapter_for_surface(&surface);
                    match self.renderer.create_target(
                        surface,
                        true,
                        popup.logical_w,
                        popup.logical_h,
                        scale,
                    ) {
                        Ok(target) => popup.target = Some(target),
                        Err(err) => eprintln!("Files: popup target: {err}"),
                    }
                }
                Err(err) => eprintln!("Files: popup surface: {err}"),
            }
        }
        let mut want_more = animating;
        if let Some(target) = &mut popup.target {
            if target.logical_w != popup.logical_w || target.logical_h != popup.logical_h {
                target.resize(
                    self.renderer.device(),
                    popup.logical_w,
                    popup.logical_h,
                    target.scale,
                );
            }
            match self.renderer.render(target, &scene) {
                Ok(RenderOutcome::Presented) => {}
                Ok(RenderOutcome::Deferred) => want_more = true,
                Err(err) => eprintln!("Files: popup render: {err}"),
            }
        }
        self.menu_popup = Some(popup);
        want_more
    }

    fn focus(&self) {
        if let (Some(activation), Some(files)) = (&self.activation, &self.files) {
            activation.request_token(
                &self.qh,
                RequestData {
                    app_id: Some(APP_ID.into()),
                    seat_and_serial: None,
                    surface: Some(files.window.wl_surface().clone()),
                    udata: (),
                },
            );
        }
    }
}

fn raw_handles(
    conn: &Connection,
    surface: &wl_surface::WlSurface,
) -> (RawDisplayHandle, RawWindowHandle) {
    let display = NonNull::new(conn.backend().display_ptr().cast()).expect("Wayland display");
    let window = NonNull::new(surface.id().as_ptr().cast()).expect("Wayland surface");
    (
        RawDisplayHandle::Wayland(WaylandDisplayHandle::new(display)),
        RawWindowHandle::Wayland(WaylandWindowHandle::new(window)),
    )
}

impl WindowHandler for App {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        self.files = None;
    }
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &Window,
        configure: WindowConfigure,
        _: u32,
    ) {
        if let Some(f) = &mut self.files {
            let (w, h) = configure.new_size;
            f.target.resize(
                self.renderer.device(),
                w.map_or(f.target.logical_w, |n| n.get()),
                h.map_or(f.target.logical_h, |n| n.get()),
                f.target.scale,
            );
            f.configured = true;
            f.dirty = true;
        }
    }
}

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        scale: i32,
    ) {
        if let Some(f) = &mut self.files {
            let scale = scale.max(1);
            surface.set_buffer_scale(scale);
            f.target.resize(
                self.renderer.device(),
                f.target.logical_w,
                f.target.logical_h,
                f64::from(scale),
            );
            f.dirty = true;
        }
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        match capability {
            Capability::Keyboard if self.keyboard.is_none() => {
                self.keyboard = self.seat_state.get_keyboard(qh, &seat, None).ok()
            }
            Capability::Pointer if self.pointer.is_none() => {
                self.pointer = self.seat_state.get_pointer(qh, &seat).ok()
            }
            _ => {}
        }
    }
    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        capability: Capability,
    ) {
        match capability {
            Capability::Keyboard => {
                if let Some(k) = self.keyboard.take() {
                    k.release();
                }
            }
            Capability::Pointer => {
                if let Some(p) = self.pointer.take() {
                    p.release();
                }
            }
            _ => {}
        }
    }
}

impl KeyboardHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }
    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
    }
    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.files_key(&event, self.modifiers);
    }
    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        if matches!(
            event.keysym,
            Keysym::Up
                | Keysym::Down
                | Keysym::Left
                | Keysym::Right
                | Keysym::Page_Up
                | Keysym::Page_Down
                | Keysym::Home
                | Keysym::End
                | Keysym::BackSpace
        ) {
            self.files_key(&event, self.modifiers);
        }
    }
    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }
    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        self.modifiers = modifiers;
    }
}

impl PopupHandler for App {
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        popup: &Popup,
        config: PopupConfigure,
    ) {
        // SCTK's popup dispatch already acks this serial; acking again is a
        // fatal wrong-configure-serial protocol error.
        if let Some(surface) = &mut self.menu_popup {
            if &surface.popup != popup {
                return;
            }
            if config.width > 0 && config.height > 0 {
                surface.logical_w = config.width as u32;
                surface.logical_h = config.height as u32;
            }
            surface.configured = true;
            surface.dirty = true;
        }
    }

    fn done(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Popup) {
        if let Some(surface) = &mut self.menu_popup {
            surface.done = true;
        }
    }
}

impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            if self
                .menu_popup
                .as_ref()
                .is_some_and(|p| p.popup.wl_surface() == &event.surface)
            {
                self.files_popup_pointer(&event.kind, event.position);
            } else if self
                .files
                .as_ref()
                .is_some_and(|f| f.window.wl_surface() == &event.surface)
            {
                self.files_pointer(&event.kind, event.position, self.modifiers);
            }
        }
    }
}

impl ActivationHandler for App {
    type RequestUdata = ();
    fn new_token(&mut self, token: String, data: &RequestData<()>) {
        if let (Some(a), Some(f)) = (&self.activation, &self.files) {
            if data.surface.as_ref() == Some(f.window.wl_surface()) {
                a.activate::<App>(f.window.wl_surface(), token);
            }
        }
    }
}

delegate_registry!(App);
impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}
smithay_client_toolkit::delegate_dispatch2!(App);
