// SPDX-License-Identifier: MPL-2.0
//! Standalone Vulkan Files client.

mod chooser;
mod ops;
mod portal;
mod view;

use bwliss_core::ipc::{self, Command, Server};
use calloop::EventLoop;
use calloop_wayland_source::WaylandSource;
use configure_system::{look::LookConfig, preferences::Preferences};
use glint::render::Rect;
use glint::render::{
    self, icon_vcenter, text_vcenter, FontFamily, RenderOutcome, Renderer, Scene, SurfaceTarget,
    TextAnchor,
};
use glint::theme::ThemePalette;
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle,
};
use smithay_client_toolkit::{
    activation::{ActivationHandler, ActivationState, RequestData},
    compositor::{CompositorHandler, CompositorState},
    data_device_manager::{
        data_device::{DataDevice, DataDeviceHandler},
        data_offer::{DataOfferHandler, DragOffer},
        data_source::{DataSourceHandler, DragSource},
        DataDeviceManagerState, WritePipe,
    },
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
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::{Child, Command as ProcessCommand, ExitCode, Stdio},
    ptr::NonNull,
    sync::mpsc::{Receiver, TryRecvError},
    time::{Duration, Instant},
};
use view::{FilesWindow, Outcome, TransferKind};
use wayland_client::{
    globals::registry_queue_init,
    protocol::{
        wl_data_device::WlDataDevice, wl_data_device_manager::DndAction,
        wl_data_source::WlDataSource, wl_keyboard, wl_output, wl_pointer, wl_seat, wl_surface,
    },
    Connection, Proxy, QueueHandle,
};
use wayland_protocols::xdg::shell::client::xdg_positioner;

const APP_ID: &str = "net.buwryy.BwlissFiles";
const BTN_LEFT: u32 = 0x110;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            atomical::log_error!("files: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let mut chooser_mode = false;
    let mut chooser_cfg = chooser::ChooserConfig::default();
    let mut admin_mode = false;
    let mut preload_mode = false;
    let mut folder_arg: Option<std::ffi::OsString> = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--help" || arg == "-h" {
            println!(
                "usage: bwliss-files [--chooser] [--save|--save-files|--directory|--multiple] \
                 [--title TITLE] [--accept-label LABEL] [--current-name NAME] [--filter 'Label|*.ext;...'] \
                 [--json] [--portal-serve|--portal|--portal-off] [--admin|--root] [--preload] [directory]"
            );
            return Ok(());
        }
        if arg == "--version" || arg == "-V" {
            println!("bwliss-files {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        if arg == "--portal-serve" {
            return portal::serve_portal();
        }
        if arg == "--portal" || arg == "--portal-install" {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .ok_or("HOME is unset")?;
            let exe = std::env::current_exe()?;
            let created = portal::install_portal_in(&home, &exe)?;
            for p in &created {
                atomical::log_prod!("portal: installed {}", p.display());
            }
            return Ok(());
        }
        if arg == "--portal-off" || arg == "--portal-uninstall" {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .ok_or("HOME is unset")?;
            portal::uninstall_portal_in(&home)?;
            atomical::log_prod!("portal: uninstalled Bwliss FileChooser portal registration");
            return Ok(());
        }
        if arg == "--preload" || arg == "--hidden" {
            preload_mode = true;
            continue;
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
        if arg == "--multiple" {
            chooser_mode = true;
            if chooser_cfg.mode == chooser::ChooserMode::OpenFile {
                chooser_cfg.mode = chooser::ChooserMode::OpenMultiple;
            }
            continue;
        }
        if arg == "--directory" {
            chooser_mode = true;
            chooser_cfg.mode = chooser::ChooserMode::OpenDirectory;
            continue;
        }
        if arg == "--save" {
            chooser_mode = true;
            chooser_cfg.mode = chooser::ChooserMode::SaveFile;
            continue;
        }
        if arg == "--save-files" {
            chooser_mode = true;
            chooser_cfg.mode = chooser::ChooserMode::SaveFiles;
            continue;
        }
        if arg == "--json" {
            chooser_cfg.json_output = true;
            continue;
        }
        if arg == "--title" {
            let Some(val) = args.next() else {
                return Err("--title requires a value".into());
            };
            chooser_cfg.title = Some(val.to_string_lossy().into_owned());
            continue;
        }
        if arg == "--accept-label" {
            let Some(val) = args.next() else {
                return Err("--accept-label requires a value".into());
            };
            chooser_cfg.accept_label = Some(val.to_string_lossy().into_owned());
            continue;
        }
        if arg == "--current-name" {
            let Some(val) = args.next() else {
                return Err("--current-name requires a value".into());
            };
            chooser_mode = true;
            chooser_cfg.current_name = val.to_string_lossy().into_owned();
            continue;
        }
        if arg == "--save-name" {
            let Some(val) = args.next() else {
                return Err("--save-name requires a value".into());
            };
            chooser_mode = true;
            chooser_cfg.save_files.push(val.to_string_lossy().into_owned());
            continue;
        }
        if arg == "--filter" {
            let Some(val) = args.next() else {
                return Err("--filter requires a value".into());
            };
            chooser_mode = true;
            if let Some(f) = chooser::ChooserFilter::parse_cli(&val.to_string_lossy()) {
                chooser_cfg.filters.push(f);
            }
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
            if let Some(v) = text.strip_prefix("--title=") {
                chooser_cfg.title = Some(v.to_owned());
                continue;
            }
            if let Some(v) = text.strip_prefix("--accept-label=") {
                chooser_cfg.accept_label = Some(v.to_owned());
                continue;
            }
            if let Some(v) = text.strip_prefix("--current-name=") {
                chooser_mode = true;
                chooser_cfg.current_name = v.to_owned();
                continue;
            }
            if let Some(v) = text.strip_prefix("--filter=") {
                chooser_mode = true;
                if let Some(f) = chooser::ChooserFilter::parse_cli(v) {
                    chooser_cfg.filters.push(f);
                }
                continue;
            }
        }
        if folder_arg.is_some() {
            return Err("expected at most one directory".into());
        }
        folder_arg = Some(arg);
    }
    chooser_cfg.ensure_all_files_fallback();
    let chooser_config = chooser_mode.then_some(chooser_cfg);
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
                if preload_mode {
                    return Ok(());
                }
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
    let data_device_manager = DataDeviceManagerState::bind(&globals, &qh)?;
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
        data_device_manager,
        data_device: None,
        drag_sources: Vec::new(),
        dnd_drop_rx: None,
        dnd_pending_offer: None,
        press_serial: None,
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
        chooser_config,
        admin: admin_mode,
        chooser_result: None,
        animating: true,
    };
    app.renderer.set_font_family(&app.look.font_family);
    app.renderer.set_mono_family(&app.look.mono_font);
    app.renderer.set_type_scale(app.look.type_scale);
    let mut preload_waiting = preload_mode && !chooser_mode && !admin_mode && ipc.is_some();
    if !preload_waiting {
        app.open_files()?;
    }
    let mut event_loop = EventLoop::try_new()?;
    WaylandSource::new(conn, queue).insert(event_loop.handle())?;
    let mut prefs_timer = atomical::PeriodicTimer::every(Duration::from_millis(350));
    let mut pacer = atomical::FramePacer::new(Duration::from_millis(16));
    while preload_waiting || app.files.is_some() {
        // A dirty window means input just started a transition while the
        // loop was idle; schedule the next frame instead of waiting the
        // full 50 ms idle sleep, so click-triggered animations start on
        // the next frame rather than with stale elapsed time.
        let active = app.animating || app.files.as_ref().is_some_and(|f| f.dirty);
        let wait = if preload_waiting && app.files.is_none() {
            Duration::from_millis(80)
        } else {
            pacer.next_wait(active, Duration::from_millis(50))
        };
        event_loop.dispatch(Some(wait), &mut app)?;
        if let Some(ipc) = &ipc {
            for command in ipc.drain()? {
                match command {
                    Command::FilesClose => {
                        preload_waiting = false;
                        app.files = None;
                        break;
                    }
                    Command::FilesOpen => {
                        if app.files.is_none() {
                            app.open_files()?;
                        } else {
                            app.focus();
                        }
                        preload_waiting = false;
                        if let Some(f) = &mut app.files {
                            f.dirty = true;
                        }
                    }
                    _ => {}
                }
            }
        }
        if preload_waiting && app.files.is_none() {
            continue;
        }
        if prefs_timer.poll() {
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
        if let Some(dt) = pacer.step_dt(0.033) {
            app.animating = app.files_tick(dt);
        }
    }
    if let (Some(cfg), Some(paths)) = (app.chooser_config.as_ref(), app.chooser_result.as_ref()) {
        let out = cfg.format_output(paths);
        if !out.is_empty() {
            println!("{out}");
            let _ = std::io::Write::flush(&mut std::io::stdout());
        }
    }
    Ok(())
}

fn load_look() -> LookConfig {
    let prefs = Preferences::load().unwrap_or_default();
    LookConfig::load_with_extra(&prefs.extra)
}

pub(crate) fn run_warm_chooser(
    rx: Receiver<portal::WarmChooserRequest>,
) -> Result<(), Box<dyn Error>> {
    let conn = Connection::connect_to_env()?;
    let (globals, queue) = registry_queue_init(&conn)?;
    let qh = queue.handle();
    let compositor_state = CompositorState::bind(&globals, &qh)?;
    let xdg_shell = XdgShell::bind(&globals, &qh)?;
    let seat_state = SeatState::new(&globals, &qh);
    let data_device_manager = DataDeviceManagerState::bind(&globals, &qh)?;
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
        data_device_manager,
        data_device: None,
        drag_sources: Vec::new(),
        dnd_drop_rx: None,
        dnd_pending_offer: None,
        press_serial: None,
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
        initial_folder: None,
        launched_children: Vec::new(),
        modifiers: Modifiers::default(),
        chooser_config: None,
        admin: false,
        chooser_result: None,
        animating: true,
    };
    app.renderer.set_font_family(&app.look.font_family);
    app.renderer.set_mono_family(&app.look.mono_font);
    app.renderer.set_type_scale(app.look.type_scale);
    let mut event_loop = EventLoop::try_new()?;
    WaylandSource::new(conn.clone(), queue).insert(event_loop.handle())?;
    let mut pacer = atomical::FramePacer::new(Duration::from_millis(16));
    let mut prefs_timer = atomical::PeriodicTimer::every(Duration::from_millis(350));
    atomical::log_prod!("portal: warm chooser ready");

    while let Ok(req) = rx.recv() {
        if req.cancelled.load(std::sync::atomic::Ordering::SeqCst) {
            let _ = req.reply.send(None);
            continue;
        }
        let theme = app.theme.refresh();
        let look = load_look();
        app.theme = theme;
        app.renderer.set_font_family(&look.font_family);
        app.renderer.set_mono_family(&look.mono_font);
        app.renderer.set_type_scale(look.type_scale);
        app.corner_target = look.corner_scale;
        app.look = look;
        app.menu_popup = None;
        app.files = None;
        app.chooser_config = Some(req.config);
        app.initial_folder = req.initial_folder;
        app.chooser_result = None;
        app.animating = true;
        if let Err(err) = app.open_files() {
            atomical::log_error!("portal: warm chooser failed to open window: {err}");
            let _ = req.reply.send(None);
            continue;
        }
        while app.files.is_some() {
            if req.cancelled.load(std::sync::atomic::Ordering::SeqCst) {
                app.chooser_result = None;
                break;
            }
            let active = app.animating || app.files.as_ref().is_some_and(|f| f.dirty);
            let wait = pacer.next_wait(active, Duration::from_millis(25));
            if let Err(err) = event_loop.dispatch(Some(wait), &mut app) {
                atomical::log_error!("portal: warm chooser dispatch error: {err}");
                break;
            }
            if prefs_timer.poll() {
                let theme = app.theme.refresh();
                let prefs_disk = Preferences::load().unwrap_or_default();
                let mut next_look = LookConfig::load_with_extra(&prefs_disk.extra);
                let next_corner_target = next_look.corner_scale;
                if next_corner_target != app.corner_target {
                    if app.look.corner_scale == app.corner_target {
                        app.corner_reset_dt = true;
                    }
                    app.corner_target = next_corner_target;
                }
                if theme != app.theme || !same_except_corner(&next_look, &app.look) {
                    next_look.corner_scale = app.look.corner_scale;
                    app.theme = theme;
                    app.renderer.set_font_family(&next_look.font_family);
                    app.renderer.set_mono_family(&next_look.mono_font);
                    app.renderer.set_type_scale(next_look.type_scale);
                    app.look = next_look;
                    if let Some(f) = &mut app.files {
                        f.dirty = true;
                    }
                }
            }
            app.launched_children
                .retain_mut(|child| matches!(child.try_wait(), Ok(None)));
            if let Some(dt) = pacer.step_dt(0.033) {
                app.animating = app.files_tick(dt);
            }
        }
        let filter_idx = app.chooser_config.as_ref().map(|c| c.active_filter);
        let result = app.chooser_result.take().map(|paths| (paths, filter_idx));
        app.menu_popup = None;
        app.files = None;
        app.chooser_config = None;
        let _ = conn.flush();
        let _ = req.reply.send(result);
    }
    Ok(())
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
struct FileDragSource {
    source: DragSource,
    paths: Vec<PathBuf>,
    action: DndAction,
    dropped: bool,
    _icon_surface: Option<wl_surface::WlSurface>,
    _icon_target: Option<SurfaceTarget>,
}

const DRAG_ICON_W: u32 = 76;
const DRAG_ICON_H: u32 = 76;

fn drag_icon_scene(theme: &ThemePalette, look: &LookConfig, paths: &[PathBuf]) -> Scene {
    let mut scene = Scene::new([0.0; 4]);
    let rgb = |c: [u8; 3]| {
        [
            c[0] as f32 / 255.0,
            c[1] as f32 / 255.0,
            c[2] as f32 / 255.0,
            1.0,
        ]
    };
    let mut surface_high = rgb(theme.surface_container_high);
    surface_high[3] = 0.94;
    let mut outline = rgb(theme.outline_variant);
    outline[3] = 0.55;
    let accent = rgb(theme.primary);
    let on_accent = rgb(theme.on_primary);
    let radius = 22.0 * look.corner_scale.max(0.5);
    let card = (4.0, 4.0, 68.0, 68.0);
    scene.soft_shadow_round_rect(
        card.0,
        card.1 + 4.0,
        card.2,
        card.3,
        radius,
        8.0,
        [0.0, 0.0, 0.0, 0.28],
    );
    scene.round_rect(card.0, card.1, card.2, card.3, radius, surface_high);
    scene.outlined_round_rect(
        card.0, card.1, card.2, card.3, radius, 1.5, [0.0; 4], outline,
    );
    let glyph = if paths.len() > 1 {
        "description"
    } else if let Some(path) = paths.first() {
        if path.is_dir() {
            ops::glyph(ops::Category::Folder)
        } else {
            ops::glyph(ops::category_for_path(path))
        }
    } else {
        "description"
    };
    scene.text_anchored(
        card.0 + card.2 * 0.5,
        icon_vcenter(card.1 + card.3 * 0.5, 38.0),
        glyph,
        38.0,
        400,
        accent,
        FontFamily::Icons,
        TextAnchor::Center,
    );
    scene.icon_fill(1.0);
    if paths.len() > 1 {
        let count = format!("{}", paths.len().min(99));
        let badge = 22.0;
        let bx = card.0 + card.2 - badge + 2.0;
        let by = card.1 + card.3 - badge + 2.0;
        scene.round_rect(bx, by, badge, badge, badge * 0.5, accent);
        scene.text_anchored(
            bx + badge * 0.5,
            text_vcenter(by + badge * 0.5, 11.0),
            &count,
            11.0,
            700,
            on_accent,
            FontFamily::Sans,
            TextAnchor::Center,
        );
    }
    scene
}

fn decode_uri_path(raw: &str) -> PathBuf {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| match b {
                b'0'..=b'9' => Some(b - b'0'),
                b'a'..=b'f' => Some(b - b'a' + 10),
                b'A'..=b'F' => Some(b - b'A' + 10),
                _ => None,
            };
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(hi * 16 + lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    PathBuf::from(String::from_utf8_lossy(&out).into_owned())
}

fn parse_uri_list(text: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let path = if let Some(rest) = line.strip_prefix("file://") {
            let rest = rest.strip_prefix("localhost").unwrap_or(rest);
            Some(decode_uri_path(rest))
        } else if line.starts_with('/') {
            Some(PathBuf::from(line))
        } else {
            None
        };
        if let Some(path) = path {
            if path.is_absolute() {
                paths.push(path);
            }
        }
        if paths.len() >= 256 {
            break;
        }
    }
    paths
}

fn file_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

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
    data_device_manager: DataDeviceManagerState,
    data_device: Option<DataDevice>,
    drag_sources: Vec<FileDragSource>,
    dnd_drop_rx: Option<(Receiver<String>, PathBuf, bool)>,
    dnd_pending_offer: Option<DragOffer>,
    press_serial: Option<u32>,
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
    chooser_config: Option<chooser::ChooserConfig>,
    /// Administrator instance (effective uid 0): own window, no IPC
    /// singleton join, root signalling in title and chrome.
    admin: bool,
    chooser_result: Option<Vec<PathBuf>>,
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
                atomical::log_warn_ii!("files: popup positioner: {err}");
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
                atomical::log_warn_ii!("files: popup create failed ({err}); using in-window menu");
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
                        Err(err) => atomical::log_error!("files: popup target: {err}"),
                    }
                }
                Err(err) => atomical::log_error!("files: popup surface: {err}"),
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
                Err(err) => atomical::log_error!("files: popup render: {err}"),
            }
        }
        self.menu_popup = Some(popup);
        want_more
    }

    fn create_drag_icon(&mut self) -> Option<(wl_surface::WlSurface, SurfaceTarget)> {
        let paths = self.files.as_ref()?.selected_paths();
        if paths.is_empty() {
            return None;
        }
        let surface = self.compositor_state.create_surface(&self.qh);
        let (display, handle) = raw_handles(&self.conn, &surface);
        let wgpu_surface = self.renderer.create_surface(display, handle).ok()?;
        let _ = self.renderer.ensure_adapter_for_surface(&wgpu_surface);
        let mut target = self
            .renderer
            .create_target(wgpu_surface, true, DRAG_ICON_W, DRAG_ICON_H, 1.0)
            .ok()?;
        let theme = self.theme.with_accent_punch(self.look.accent_punch);
        let scene = drag_icon_scene(&theme, &self.look, &paths);
        match self.renderer.render(&mut target, &scene) {
            Ok(RenderOutcome::Presented) => {}
            Ok(RenderOutcome::Deferred) => {
                let _ = self.renderer.render(&mut target, &scene);
            }
            Err(err) => atomical::log_warn_i!("files: drag icon render: {err}"),
        }
        Some((surface, target))
    }

    fn start_file_drag(&mut self, serial: u32, paths: Vec<PathBuf>) {
        let Some(origin) = self
            .files
            .as_ref()
            .map(|files| files.window.wl_surface().clone())
        else {
            return;
        };
        let icon = self.create_drag_icon();
        let source = self.data_device_manager.create_drag_and_drop_source(
            &self.qh,
            ["text/uri-list", "text/plain;charset=utf-8", "text/plain"],
            DndAction::Copy | DndAction::Move,
        );
        let Some(device) = self.data_device.as_ref() else {
            return;
        };
        source.start_drag(
            device,
            &origin,
            icon.as_ref().map(|(surface, _)| surface),
            serial,
        );
        let (icon_surface, icon_target) = match icon {
            Some((surface, target)) => (Some(surface), Some(target)),
            None => (None, None),
        };
        self.drag_sources.push(FileDragSource {
            source,
            paths,
            action: DndAction::empty(),
            dropped: false,
            _icon_surface: icon_surface,
            _icon_target: icon_target,
        });
    }

    fn poll_file_drag_start(&mut self) {
        let request = self.files.as_mut().and_then(|files| files.take_dnd_start());
        if let Some((serial, paths)) = request {
            self.start_file_drag(serial, paths);
        }
    }

    fn finish_file_drag(&mut self, source: &WlDataSource, finished: bool) {
        let Some(index) = self
            .drag_sources
            .iter()
            .position(|drag| drag.source.inner() == source)
        else {
            return;
        };
        let drag = self.drag_sources.remove(index);
        if finished && drag.action == DndAction::Move {
            if let Some(files) = self.files.as_mut() {
                files.dnd_finished_reload(&drag.paths);
            }
        } else if let Some(files) = self.files.as_mut() {
            files.dnd_cancelled();
        }
    }

    fn poll_file_drop(&mut self) {
        let Some((rx, ..)) = self.dnd_drop_rx.as_ref() else {
            return;
        };
        let text = match rx.try_recv() {
            Ok(text) => Some(text),
            Err(TryRecvError::Disconnected) => Some(String::new()),
            Err(TryRecvError::Empty) => None,
        };
        let Some(text) = text else {
            return;
        };
        let Some((_, dest, move_mode)) = self.dnd_drop_rx.take() else {
            return;
        };
        let paths = parse_uri_list(&text);
        if let Some(mut files) = self.files.take() {
            files.set_dnd_hover(None);
            if !paths.is_empty() {
                let kind = if move_mode {
                    TransferKind::Move
                } else {
                    TransferKind::Copy
                };
                files.start_transfer(kind, paths, dest, false);
            }
            self.apply_outcome(files, Outcome::None);
        }
        if let Some(offer) = self.dnd_pending_offer.take() {
            offer.finish();
        }
    }

    fn accept_file_offer(&mut self, offer: &DragOffer, point: Option<(f32, f32)>) {
        let Some(mime) = offer.with_mime_types(|mimes| {
            ["text/uri-list", "text/plain;charset=utf-8", "text/plain"]
                .iter()
                .find(|wanted| mimes.iter().any(|mime| mime == *wanted))
                .map(|wanted| (*wanted).to_owned())
        }) else {
            if let Some(files) = self.files.as_mut() {
                files.set_dnd_hover(point);
            }
            return;
        };
        let source = offer.source_actions;
        let can_copy = source.contains(DndAction::Copy);
        let can_move = source.contains(DndAction::Move);
        let preferred = if self.modifiers.ctrl {
            if can_copy {
                DndAction::Copy
            } else {
                DndAction::Move
            }
        } else if can_move {
            DndAction::Move
        } else {
            DndAction::Copy
        };
        let mut allowed = source & (DndAction::Copy | DndAction::Move);
        if allowed.is_empty() {
            allowed = DndAction::Copy | DndAction::Move;
        }
        offer.set_actions(allowed, preferred);
        offer.accept_mime_type(offer.serial, Some(mime));
        if let Some(files) = self.files.as_mut() {
            files.set_dnd_hover(point);
        }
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
    fn new_seat(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        if self.data_device.is_none() {
            self.data_device = Some(self.data_device_manager.get_data_device(qh, &seat));
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {
        self.data_device = None;
    }
    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if self.data_device.is_none() {
            self.data_device = Some(self.data_device_manager.get_data_device(qh, &seat));
        }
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
            if let PointerEventKind::Press { button, serial, .. } = &event.kind {
                if *button == BTN_LEFT {
                    self.press_serial = Some(*serial);
                }
            }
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
                self.poll_file_drag_start();
            }
        }
    }
}

impl DataSourceHandler for App {
    fn accept_mime(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlDataSource,
        _: Option<String>,
    ) {
    }

    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        source: &WlDataSource,
        mime: String,
        mut fd: WritePipe,
    ) {
        let Some(drag) = self
            .drag_sources
            .iter()
            .find(|drag| drag.source.inner() == source)
        else {
            return;
        };
        let payload = if mime.starts_with("text/uri-list") {
            drag.paths
                .iter()
                .map(|path| file_uri(path))
                .collect::<Vec<_>>()
                .join("\r\n")
                + "\r\n"
        } else {
            drag.paths
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("\n")
                + "\n"
        };
        let _ = fd.write_all(payload.as_bytes());
        let _ = fd.flush();
    }

    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource) {
        self.finish_file_drag(source, false);
    }

    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource) {
        if let Some(drag) = self
            .drag_sources
            .iter_mut()
            .find(|drag| drag.source.inner() == source)
        {
            drag.dropped = true;
        }
    }

    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource) {
        self.finish_file_drag(source, true);
    }

    fn action(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        source: &WlDataSource,
        action: DndAction,
    ) {
        if let Some(drag) = self
            .drag_sources
            .iter_mut()
            .find(|drag| drag.source.inner() == source)
        {
            drag.action = action;
        }
    }
}

impl DataDeviceHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlDataDevice,
        x: f64,
        y: f64,
        surface: &wl_surface::WlSurface,
    ) {
        let over_files = self
            .files
            .as_ref()
            .is_some_and(|files| files.window.wl_surface() == surface);
        if !over_files {
            return;
        }
        let offer = self
            .data_device
            .as_ref()
            .and_then(|device| device.data().drag_offer());
        if let Some(offer) = offer {
            self.accept_file_offer(&offer, Some((x as f32, y as f32)));
        }
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {
        if let Some(files) = self.files.as_mut() {
            files.set_dnd_hover(None);
        }
    }

    fn motion(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice, x: f64, y: f64) {
        let offer = self
            .data_device
            .as_ref()
            .and_then(|device| device.data().drag_offer());
        if let Some(offer) = offer {
            self.accept_file_offer(&offer, Some((x as f32, y as f32)));
        }
    }

    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}

    fn drop_performed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {
        let Some(offer) = self
            .data_device
            .as_ref()
            .and_then(|device| device.data().drag_offer())
        else {
            return;
        };
        let Some(mime) = offer.with_mime_types(|mimes| {
            ["text/uri-list", "text/plain;charset=utf-8", "text/plain"]
                .iter()
                .find(|wanted| mimes.iter().any(|mime| mime == *wanted))
                .map(|wanted| (*wanted).to_owned())
        }) else {
            return;
        };
        let Some(dest) = self
            .files
            .as_ref()
            .and_then(|files| files.external_drop_target())
        else {
            return;
        };
        let preferred = if self.modifiers.ctrl {
            DndAction::Copy
        } else if offer.source_actions.contains(DndAction::Move) {
            DndAction::Move
        } else {
            DndAction::Copy
        };
        let selected = if offer.selected_action == DndAction::Copy
            || offer.selected_action == DndAction::Move
        {
            offer.selected_action
        } else {
            preferred
        };
        let move_mode = selected == DndAction::Move;
        match offer.receive(mime) {
            Ok(pipe) => {
                let rx = atomical::io_pool().submit_result(move || {
                    let fd: std::os::fd::OwnedFd = pipe.into();
                    let mut file = std::fs::File::from(fd);
                    let mut text = String::new();
                    let _ = file.read_to_string(&mut text);
                    text
                });
                self.dnd_pending_offer = Some(offer);
                self.dnd_drop_rx = Some((rx, dest, move_mode));
            }
            Err(err) => atomical::log_warn_i!("files: drop receive failed: {err}"),
        }
    }
}

impl DataOfferHandler for App {
    fn source_actions(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: DndAction,
    ) {
    }

    fn selected_action(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: DndAction,
    ) {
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
