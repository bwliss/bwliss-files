// SPDX-License-Identifier: LicenseRef-Unknown
//! Standalone Vulkan Files client.

mod ops;
mod view;

use bwliss_core::ipc::{self, Command, Server};
use configure_system::{look::LookConfig, preferences::Preferences};
use glint::render::{self, RenderOutcome, Renderer, Scene, SurfaceTarget};
use glint::theme::ThemePalette;
use calloop::EventLoop;
use calloop_wayland_source::WaylandSource;
use raw_window_handle::{RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle};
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
    shell::{xdg::{window::{Window, WindowConfigure, WindowDecorations, WindowHandler}, XdgShell}, WaylandSurface},
};
use std::{
    error::Error, fs, path::{Path, PathBuf}, process::{Child, Command as ProcessCommand, ExitCode, Stdio},
    ptr::NonNull, sync::mpsc::{self, Receiver, TryRecvError}, thread, time::{Duration, Instant},
};
use wayland_client::{globals::registry_queue_init, protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_surface}, Connection, Proxy, QueueHandle};
use view::FilesWindow;
use glint::render::Rect;

const APP_ID: &str = "net.buwryy.Bwliss.Files";
const BTN_LEFT: u32 = 0x110;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => { eprintln!("Files: {err}"); ExitCode::FAILURE }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let mut chooser_mode = false;
    let mut folder_arg: Option<std::ffi::OsString> = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--help" || arg == "-h" {
            println!("usage: bwliss-files [--chooser] [directory]");
            return Ok(());
        }
        if arg == "--version" || arg == "-V" {
            println!("bwliss-files {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        if arg == "--chooser" {
            chooser_mode = true;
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
    let folder = match folder_arg {
        Some(arg) => Some(fs::canonicalize(arg)?),
        None => None,
    };
    let ipc = if chooser_mode {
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
        files: None, conn: conn.clone(), qh, compositor_state, xdg_shell, seat_state,
        output, registry, activation, keyboard: None, pointer: None,
        renderer: Renderer::new()?, theme: ThemePalette::load(), look, initial_folder: folder,
        launched_children: Vec::new(), modifiers: Modifiers::default(),
        chooser_mode, chooser_result: None, animating: true,
    };
    app.renderer.set_font_family(&app.look.font_family);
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
        let wait = if app.animating {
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
                    Command::FilesClose => { app.files = None; break; }
                    Command::FilesOpen => {
                        app.focus();
                        if let Some(f) = &mut app.files { f.dirty = true; }
                    }
                    _ => {}
                }
            }
        }
        if checked.elapsed() >= Duration::from_millis(350) {
            checked = Instant::now();
            let theme = app.theme.refresh();
            let prefs_disk = Preferences::load().unwrap_or_default();
            let look = LookConfig::load_with_extra(&prefs_disk.extra);
            if theme != app.theme || look != app.look {
                app.theme = theme;
                app.renderer.set_font_family(&look.font_family);
                app.renderer.set_type_scale(look.type_scale);
                app.look = look;
                if let Some(f) = &mut app.files { f.dirty = true; }
            }
            let files_prefs = ops::FilesPrefs::from_preferences(&prefs_disk);
            if let Some(f) = &mut app.files {
                f.sync_external_prefs(files_prefs);
            }
        }
        app.launched_children.retain_mut(|child| matches!(child.try_wait(), Ok(None)));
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

struct App {
    files: Option<FilesWindow>,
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
    look: LookConfig,
    initial_folder: Option<PathBuf>,
    launched_children: Vec<Child>,
    modifiers: Modifiers,
    chooser_mode: bool,
    chooser_result: Option<PathBuf>,
    animating: bool,
}

impl App {
    fn focus(&self) {
        if let (Some(activation), Some(files)) = (&self.activation, &self.files) {
            activation.request_token(&self.qh, RequestData {
                app_id: Some(APP_ID.into()), seat_and_serial: None,
                surface: Some(files.window.wl_surface().clone()), udata: (),
            });
        }
    }
}

fn raw_handles(conn: &Connection, surface: &wl_surface::WlSurface) -> (RawDisplayHandle, RawWindowHandle) {
    let display = NonNull::new(conn.backend().display_ptr().cast()).expect("Wayland display");
    let window = NonNull::new(surface.id().as_ptr().cast()).expect("Wayland surface");
    (RawDisplayHandle::Wayland(WaylandDisplayHandle::new(display)),
     RawWindowHandle::Wayland(WaylandWindowHandle::new(window)))
}

impl WindowHandler for App {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) { self.files = None; }
    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window, configure: WindowConfigure, _: u32) {
        if let Some(f) = &mut self.files {
            let (w, h) = configure.new_size;
            f.target.resize(self.renderer.device(), w.map_or(f.target.logical_w, |n| n.get()),
                h.map_or(f.target.logical_h, |n| n.get()), f.target.scale);
            f.configured = true;
            f.dirty = true;
        }
    }
}

impl CompositorHandler for App {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, surface: &wl_surface::WlSurface, scale: i32) {
        if let Some(f) = &mut self.files {
            let scale = scale.max(1);
            surface.set_buffer_scale(scale);
            f.target.resize(self.renderer.device(), f.target.logical_w, f.target.logical_h, f64::from(scale));
            f.dirty = true;
        }
    }
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState { &mut self.output }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState { &mut self.seat_state }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, capability: Capability) {
        match capability {
            Capability::Keyboard if self.keyboard.is_none() => self.keyboard = self.seat_state.get_keyboard(qh, &seat, None).ok(),
            Capability::Pointer if self.pointer.is_none() => self.pointer = self.seat_state.get_pointer(qh, &seat).ok(),
            _ => {}
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, capability: Capability) {
        match capability {
            Capability::Keyboard => { if let Some(k) = self.keyboard.take() { k.release(); } }
            Capability::Pointer => { if let Some(p) = self.pointer.take() { p.release(); } }
            _ => {}
        }
    }
}

impl KeyboardHandler for App {
    fn enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32, _: &[u32], _: &[Keysym]) {}
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32) {}
    fn press_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, event: KeyEvent) {
        self.files_key(&event, self.modifiers);
    }
    fn repeat_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, event: KeyEvent) {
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
    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {}
    fn update_modifiers(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, modifiers: Modifiers, _: RawModifiers, _: u32) {
        self.modifiers = modifiers;
    }
}

impl PointerHandler for App {
    fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        for event in events {
            if self.files.as_ref().is_some_and(|f| f.window.wl_surface() == &event.surface) {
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
    fn registry(&mut self) -> &mut RegistryState { &mut self.registry }
    registry_handlers![OutputState, SeatState];
}
smithay_client_toolkit::delegate_dispatch2!(App);
