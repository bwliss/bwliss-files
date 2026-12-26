// SPDX-License-Identifier: MPL-2.0
//! Native Rust XDG Desktop Portal `org.freedesktop.impl.portal.FileChooser`
//! backend served directly by `bwliss-files --portal-serve`, plus installer
//! helpers (`--portal`, `--portal-off`).

use std::collections::HashMap;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use zbus::blocking::Connection;
use zbus::interface;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use crate::chooser::{path_to_file_uri, ChooserConfig, ChooserFilter, ChooserMode};

pub const PORTAL_BUS_NAME: &str = "org.freedesktop.impl.portal.desktop.bwliss";
pub const PORTAL_OBJECT_PATH: &str = "/org/freedesktop/portal/desktop";

/// Request handed to the persistent warm chooser thread inside `--portal-serve`.
pub(crate) struct WarmChooserRequest {
    pub config: ChooserConfig,
    pub initial_folder: Option<PathBuf>,
    pub cancelled: Arc<AtomicBool>,
    pub reply: Sender<Option<(Vec<PathBuf>, Option<usize>)>>,
}

struct BusyGuard(Arc<AtomicBool>);
impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Active child chooser process tracked so `Request::Close` cancels it cleanly.
#[derive(Clone, Default)]
struct ActiveRequest {
    child: Arc<Mutex<Option<Child>>>,
    cancelled: Arc<AtomicBool>,
}

struct PortalRequest {
    active: ActiveRequest,
}

#[interface(name = "org.freedesktop.impl.portal.Request")]
impl PortalRequest {
    fn close(&self) {
        self.active.cancelled.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.active.child.lock() {
            if let Some(child) = guard.as_mut() {
                let _ = child.kill();
            }
        }
    }
}

struct FileChooserPortal {
    conn: Connection,
    exe: PathBuf,
    warm_tx: Mutex<Option<Sender<WarmChooserRequest>>>,
    warm_busy: Arc<AtomicBool>,
}

impl FileChooserPortal {
    fn finish_results(
        paths: Vec<PathBuf>,
        filter_idx: Option<usize>,
        filters_raw: &[(String, Vec<(u32, String)>)],
    ) -> (u32, HashMap<String, OwnedValue>) {
        let mut results: HashMap<String, OwnedValue> = HashMap::new();
        let uris: Vec<String> = paths.iter().map(|p| path_to_file_uri(p)).collect();
        if uris.is_empty() {
            return (1, results);
        }
        if let Ok(val) = OwnedValue::try_from(Value::from(uris)) {
            results.insert("uris".to_owned(), val);
        }
        if let Some(idx) = filter_idx {
            if let Some(f) = filters_raw.get(idx) {
                if let Ok(val) = OwnedValue::try_from(Value::from(f.clone())) {
                    results.insert("current_filter".to_owned(), val);
                }
            }
        }
        (0, results)
    }

    fn run_chooser(
        &self,
        handle: OwnedObjectPath,
        config: ChooserConfig,
        initial_folder: Option<PathBuf>,
        args: Vec<String>,
        filters_raw: Vec<(String, Vec<(u32, String)>)>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        if self
            .warm_busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            let _guard = BusyGuard(self.warm_busy.clone());
            let tx_opt = self.warm_tx.lock().ok().and_then(|g| g.clone());
            if let Some(tx) = tx_opt {
                let active = ActiveRequest::default();
                let req_iface = PortalRequest {
                    active: active.clone(),
                };
                let registered = self
                    .conn
                    .object_server()
                    .at(handle.clone(), req_iface)
                    .is_ok();
                let (reply_tx, reply_rx): (
                    Sender<Option<(Vec<PathBuf>, Option<usize>)>>,
                    Receiver<Option<(Vec<PathBuf>, Option<usize>)>>,
                ) = mpsc::channel();
                let send_ok = tx
                    .send(WarmChooserRequest {
                        config,
                        initial_folder,
                        cancelled: active.cancelled.clone(),
                        reply: reply_tx,
                    })
                    .is_ok();
                if send_ok {
                    let reply = reply_rx.recv().ok().flatten();
                    if registered {
                        let _ = self
                            .conn
                            .object_server()
                            .remove::<PortalRequest, _>(handle);
                    }
                    return match reply {
                        Some((paths, idx)) => Self::finish_results(paths, idx, &filters_raw),
                        None if active.cancelled.load(Ordering::SeqCst) => (2, HashMap::new()),
                        None => (1, HashMap::new()),
                    };
                }
                if registered {
                    let _ = self
                        .conn
                        .object_server()
                        .remove::<PortalRequest, _>(&handle);
                }
                // Warm thread exited; drop sender so future calls fall back immediately.
                if let Ok(mut guard) = self.warm_tx.lock() {
                    *guard = None;
                }
            }
        }
        self.spawn_chooser(handle, args, filters_raw)
    }

    fn spawn_chooser(
        &self,
        handle: OwnedObjectPath,
        args: Vec<String>,
        filters_raw: Vec<(String, Vec<(u32, String)>)>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let active = ActiveRequest::default();
        let req_iface = PortalRequest {
            active: active.clone(),
        };
        let registered = self
            .conn
            .object_server()
            .at(handle.clone(), req_iface)
            .is_ok();

        let child_res = Command::new(&self.exe)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn();

        let mut response_code = 1u32;
        let mut results: HashMap<String, OwnedValue> = HashMap::new();

        match child_res {
            Ok(child) => {
                if let Ok(mut guard) = active.child.lock() {
                    *guard = Some(child);
                }
                // Wait for child output off the lock so Request::Close can kill it.
                let output = loop {
                    if active.cancelled.load(std::sync::atomic::Ordering::SeqCst) {
                        if let Ok(mut guard) = active.child.lock() {
                            if let Some(mut c) = guard.take() {
                                let _ = c.kill();
                                let _ = c.wait();
                            }
                        }
                        response_code = 2;
                        break None;
                    }
                    let done = {
                        let Ok(mut guard) = active.child.lock() else {
                            break None;
                        };
                        match guard.as_mut().and_then(|c| c.try_wait().ok().flatten()) {
                            Some(_) => guard.take().and_then(|c| c.wait_with_output().ok()),
                            None => None,
                        }
                    };
                    if let Some(out) = done {
                        break Some(out);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(25));
                };

                if let Some(out) = output {
                    if out.status.success() {
                        let stdout = String::from_utf8_lossy(&out.stdout);
                        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(stdout.trim())
                        {
                            let uris: Vec<String> = parsed
                                .get("paths")
                                .and_then(|v| v.as_array())
                                .into_iter()
                                .flatten()
                                .filter_map(|v| v.as_str())
                                .map(|p| path_to_file_uri(Path::new(p)))
                                .collect();
                            if !uris.is_empty() {
                                response_code = 0;
                                if let Ok(val) = OwnedValue::try_from(Value::from(uris)) {
                                    results.insert("uris".to_owned(), val);
                                }
                                if let Some(idx) =
                                    parsed.get("filter_index").and_then(|v| v.as_u64())
                                {
                                    if let Some(f) = filters_raw.get(idx as usize) {
                                        if let Ok(val) =
                                            OwnedValue::try_from(Value::from(f.clone()))
                                        {
                                            results.insert("current_filter".to_owned(), val);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Err(err) => {
                atomical::log_error!("portal: failed to launch bwliss-files chooser: {err}");
                response_code = 2;
            }
        }

        if registered {
            let _ = self
                .conn
                .object_server()
                .remove::<PortalRequest, _>(handle);
        }
        (response_code, results)
    }
}

fn opt_str(options: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    options
        .get(key)
        .and_then(|v| <&str>::try_from(v).ok())
        .map(str::to_owned)
}

fn opt_bool(options: &HashMap<String, OwnedValue>, key: &str) -> bool {
    options
        .get(key)
        .and_then(|v| bool::try_from(v).ok())
        .unwrap_or(false)
}

fn opt_byte_path(options: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    let val = options.get(key)?;
    let bytes: Vec<u8> = Vec::<u8>::try_from(val.try_clone().ok()?).ok()?;
    let trimmed = match bytes.iter().position(|&b| b == 0) {
        Some(pos) => &bytes[..pos],
        None => &bytes[..],
    };
    let s = String::from_utf8_lossy(trimmed).trim().to_owned();
    (!s.is_empty()).then_some(s)
}

fn opt_filters(options: &HashMap<String, OwnedValue>) -> Vec<(String, Vec<(u32, String)>)> {
    let Some(val) = options.get("filters").and_then(|v| v.try_clone().ok()) else {
        return Vec::new();
    };
    Vec::<(String, Vec<(u32, String)>)>::try_from(val).unwrap_or_default()
}

fn portal_filter_to_cli(label: &str, rules: &[(u32, String)]) -> Option<String> {
    let patterns: Vec<String> = rules
        .iter()
        .map(|(_, pat)| pat.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    if patterns.is_empty() {
        return None;
    }
    let clean_label = label.replace('|', " ");
    let spec = format!("{clean_label}|{}", patterns.join(";"));
    // Validate via ChooserFilter so malformed strings are skipped cleanly.
    ChooserFilter::parse_cli(&spec).map(|_| spec)
}

fn build_common(
    args: &mut Vec<String>,
    title: &str,
    options: &HashMap<String, OwnedValue>,
) -> (ChooserConfig, Vec<(String, Vec<(u32, String)>)>) {
    let mut cfg = ChooserConfig {
        json_output: true,
        ..ChooserConfig::default()
    };
    args.push("--chooser".to_owned());
    args.push("--json".to_owned());
    if !title.trim().is_empty() {
        cfg.title = Some(title.to_owned());
        args.push("--title".to_owned());
        args.push(title.to_owned());
    }
    if let Some(label) = opt_str(options, "accept_label") {
        cfg.accept_label = Some(label.clone());
        args.push("--accept-label".to_owned());
        args.push(label);
    }
    let filters = opt_filters(options);
    for (label, rules) in &filters {
        if let Some(spec) = portal_filter_to_cli(label, rules) {
            if let Some(parsed) = ChooserFilter::parse_cli(&spec) {
                cfg.filters.push(parsed);
            }
            args.push("--filter".to_owned());
            args.push(spec);
        }
    }
    (cfg, filters)
}

#[interface(name = "org.freedesktop.impl.portal.FileChooser")]
impl FileChooserPortal {
    #[zbus(property)]
    fn version(&self) -> u32 {
        4
    }

    fn open_file(
        &self,
        handle: OwnedObjectPath,
        app_id: String,
        _parent_window: String,
        title: String,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        atomical::log_prod!("portal: OpenFile app={app_id} title={title:?}");
        let mut args = Vec::new();
        let (mut cfg, filters) = build_common(&mut args, &title, &options);
        if opt_bool(&options, "multiple") {
            cfg.mode = ChooserMode::OpenMultiple;
            args.push("--multiple".to_owned());
        }
        if opt_bool(&options, "directory") {
            cfg.mode = ChooserMode::OpenDirectory;
            args.push("--directory".to_owned());
        }
        let initial_folder = opt_byte_path(&options, "current_folder").map(|folder| {
            args.push(folder.clone());
            PathBuf::from(folder)
        });
        self.run_chooser(handle, cfg, initial_folder, args, filters)
    }

    fn save_file(
        &self,
        handle: OwnedObjectPath,
        app_id: String,
        _parent_window: String,
        title: String,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        atomical::log_prod!("portal: SaveFile app={app_id} title={title:?}");
        let mut args = Vec::new();
        let (mut cfg, filters) = build_common(&mut args, &title, &options);
        cfg.mode = ChooserMode::SaveFile;
        args.push("--save".to_owned());
        let mut initial_folder: Option<PathBuf> = None;
        if let Some(name) = opt_str(&options, "current_name") {
            cfg.current_name = name.clone();
            args.push("--current-name".to_owned());
            args.push(name);
        } else if let Some(file) = opt_byte_path(&options, "current_file") {
            let p = PathBuf::from(&file);
            if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                cfg.current_name = name.to_owned();
                args.push("--current-name".to_owned());
                args.push(name.to_owned());
            }
            if let Some(parent) = p.parent().and_then(|d| d.to_str()) {
                initial_folder = Some(PathBuf::from(parent));
                args.push(parent.to_owned());
            }
        }
        if let Some(folder) = opt_byte_path(&options, "current_folder") {
            if initial_folder.is_none() {
                initial_folder = Some(PathBuf::from(&folder));
                args.push(folder);
            }
        }
        self.run_chooser(handle, cfg, initial_folder, args, filters)
    }

    fn save_files(
        &self,
        handle: OwnedObjectPath,
        app_id: String,
        _parent_window: String,
        title: String,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        atomical::log_prod!("portal: SaveFiles app={app_id} title={title:?}");
        let mut args = Vec::new();
        let (mut cfg, filters) = build_common(&mut args, &title, &options);
        cfg.mode = ChooserMode::SaveFiles;
        args.push("--save-files".to_owned());
        if let Some(val) = options.get("files").and_then(|v| v.try_clone().ok()) {
            if let Ok(files) = Vec::<Vec<u8>>::try_from(val) {
                for raw in files {
                    let trimmed = match raw.iter().position(|&b| b == 0) {
                        Some(pos) => &raw[..pos],
                        None => &raw[..],
                    };
                    let name = String::from_utf8_lossy(trimmed).trim().to_owned();
                    if !name.is_empty() {
                        cfg.save_files.push(name.clone());
                        args.push("--save-name".to_owned());
                        args.push(name);
                    }
                }
            }
        }
        let initial_folder = opt_byte_path(&options, "current_folder").map(|folder| {
            args.push(folder.clone());
            PathBuf::from(folder)
        });
        self.run_chooser(handle, cfg, initial_folder, args, filters)
    }
}

/// Runs the blocking XDG Desktop Portal `FileChooser` D-Bus service.
pub fn serve_portal() -> Result<(), Box<dyn Error>> {
    let exe = std::env::current_exe()?;
    let (warm_tx, warm_rx) = mpsc::channel();
    let _ = atomical::spawn_named("bwliss-portal-chooser".to_owned(), move || {
        if let Err(err) = crate::run_warm_chooser(warm_rx) {
            atomical::log_error!("portal: warm chooser unavailable, using subprocess fallback: {err}");
        }
    });
    let conn = Connection::session()?;
    let iface = FileChooserPortal {
        conn: conn.clone(),
        exe,
        warm_tx: Mutex::new(Some(warm_tx)),
        warm_busy: Arc::new(AtomicBool::new(false)),
    };
    conn.object_server().at(PORTAL_OBJECT_PATH, iface)?;
    conn.request_name(PORTAL_BUS_NAME)?;
    atomical::log_prod!(
        "portal: serving {PORTAL_BUS_NAME} at {PORTAL_OBJECT_PATH} (FileChooser v4)"
    );
    loop {
        std::thread::park();
    }
}

/// Installs user D-Bus service, `.portal` descriptor, and `portals.conf` routing.
pub fn install_portal_in(home: &Path, exe: &Path) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let dbus_dir = home.join(".local/share/dbus-1/services");
    let portal_dir = home.join(".local/share/xdg-desktop-portal/portals");
    let conf_dir = home.join(".config/xdg-desktop-portal");
    fs::create_dir_all(&dbus_dir)?;
    fs::create_dir_all(&portal_dir)?;
    fs::create_dir_all(&conf_dir)?;

    let service_path = dbus_dir.join(format!("{PORTAL_BUS_NAME}.service"));
    let service_body = format!(
        "[D-BUS Service]\nName={PORTAL_BUS_NAME}\nExec={} --portal-serve\n",
        exe.display()
    );
    fs::write(&service_path, service_body)?;

    let portal_path = portal_dir.join("bwliss.portal");
    let portal_body = format!(
        "[portal]\nDBusName={PORTAL_BUS_NAME}\nInterfaces=org.freedesktop.impl.portal.FileChooser;\nUseIn=Kit;kit;Bwliss;bwliss;wlroots;Hyprland;sway;\n"
    );
    fs::write(&portal_path, portal_body)?;

    let conf_path = conf_dir.join("portals.conf");
    let updated_conf = update_portals_conf(
        &fs::read_to_string(&conf_path).unwrap_or_default(),
        true,
    );
    fs::write(&conf_path, updated_conf)?;

    Ok(vec![service_path, portal_path, conf_path])
}

/// Removes the Bwliss file-chooser portal registration from `home`.
pub fn uninstall_portal_in(home: &Path) -> Result<(), Box<dyn Error>> {
    let service_path = home
        .join(".local/share/dbus-1/services")
        .join(format!("{PORTAL_BUS_NAME}.service"));
    let portal_path = home.join(".local/share/xdg-desktop-portal/portals/bwliss.portal");
    let _ = fs::remove_file(&service_path);
    let _ = fs::remove_file(&portal_path);

    let conf_path = home.join(".config/xdg-desktop-portal/portals.conf");
    if let Ok(existing) = fs::read_to_string(&conf_path) {
        let updated = update_portals_conf(&existing, false);
        fs::write(&conf_path, updated)?;
    }
    Ok(())
}

fn update_portals_conf(existing: &str, enable: bool) -> String {
    let key = "org.freedesktop.impl.portal.FileChooser";
    let desired = format!("{key}=bwliss");
    let mut lines: Vec<String> = existing.lines().map(str::to_owned).collect();
    let mut in_preferred = false;
    let mut saw_preferred = false;
    let mut replaced = false;
    let mut out: Vec<String> = Vec::with_capacity(lines.len() + 4);

    for line in lines.drain(..) {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_preferred && enable && !replaced {
                out.push(desired.clone());
                replaced = true;
            }
            in_preferred = trimmed == "[preferred]";
            if in_preferred {
                saw_preferred = true;
            }
            out.push(line);
            continue;
        }
        if in_preferred && trimmed.starts_with(&format!("{key}=")) {
            if enable {
                out.push(desired.clone());
                replaced = true;
            }
            // When disabling, drop the bwliss override line so default portal takes over.
            continue;
        }
        out.push(line);
    }

    if enable && !replaced {
        if !saw_preferred {
            if !out.is_empty() && !out.last().is_some_and(|l| l.is_empty()) {
                out.push(String::new());
            }
            out.push("[preferred]".to_owned());
            out.push("default=gtk".to_owned());
        }
        out.push(desired);
    }
    let mut joined = out.join("\n");
    if !joined.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_install_and_uninstall_roundtrip() {
        let root = std::env::temp_dir().join(format!("bwliss-portal-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let exe = PathBuf::from("/usr/local/bin/bwliss-files");
        let created = install_portal_in(&root, &exe).unwrap();
        assert_eq!(created.len(), 3);
        let svc = fs::read_to_string(&created[0]).unwrap();
        assert!(svc.contains("Exec=/usr/local/bin/bwliss-files --portal-serve"));
        let portal = fs::read_to_string(&created[1]).unwrap();
        assert!(portal.contains("org.freedesktop.impl.portal.FileChooser;"));
        let conf = fs::read_to_string(&created[2]).unwrap();
        assert!(conf.contains("org.freedesktop.impl.portal.FileChooser=bwliss"));

        uninstall_portal_in(&root).unwrap();
        assert!(!created[0].exists());
        assert!(!created[1].exists());
        let conf_after = fs::read_to_string(&created[2]).unwrap();
        assert!(!conf_after.contains("FileChooser=bwliss"));
        let _ = fs::remove_dir_all(&root);
    }
}
