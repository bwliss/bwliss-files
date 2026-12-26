// SPDX-License-Identifier: MPL-2.0
//! Filesystem helpers, preferences, previews and sidebar discovery for Files.

use std::{
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use glint::icons::IconAsset;
use serde_json::{json, Value};

use configure_system::preferences::Preferences;

#[derive(Clone)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub folder: bool,
    pub bytes: u64,
    pub size: String,
    pub modified: Option<SystemTime>,
    pub modified_text: String,
    pub symlink: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum SortKey {
    Name,
    Kind,
    Size,
    Modified,
}

impl SortKey {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Kind => "kind",
            Self::Size => "size",
            Self::Modified => "modified",
        }
    }

    pub fn from_str(value: &str) -> Self {
        match value {
            "kind" => Self::Kind,
            "size" => Self::Size,
            "modified" => Self::Modified,
            _ => Self::Name,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Category {
    Folder,
    Image,
    Video,
    Audio,
    Pdf,
    Text,
    Archive,
    Other,
}

pub fn extension_lower(path: &Path) -> String {
    path.extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

pub fn format_size(bytes: u64) -> String {
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024. && unit < 4 {
        size /= 1024.;
        unit += 1;
    }
    format!("{size:.1} {}", ["B", "KiB", "MiB", "GiB", "TiB"][unit])
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

pub fn format_modified(time: SystemTime) -> String {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        rem / 3_600,
        (rem % 3_600) / 60
    )
}

fn deletion_date_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        rem / 3_600,
        (rem % 3_600) / 60,
        rem % 60
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FolderError {
    PermissionDenied {
        path: PathBuf,
        owner: Option<String>,
        message: String,
    },
    Other(String),
}

impl std::fmt::Display for FolderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PermissionDenied { message, .. } | Self::Other(message) => f.write_str(message),
        }
    }
}

pub struct FolderLoadResult {
    pub entries: Result<Vec<Entry>, FolderError>,
    pub free_bytes: Option<u64>,
    pub as_admin: bool,
}

const ADMIN_LIST_LIMIT: usize = 50_000;

pub fn parse_passwd_owner(passwd: &str, uid: u32) -> Option<String> {
    let target = uid.to_string();
    for line in passwd.lines() {
        let mut fields = line.split(':');
        let name = fields.next()?;
        let _pw = fields.next();
        let line_uid = fields.next();
        if line_uid == Some(target.as_str()) && !name.is_empty() {
            return Some(name.to_owned());
        }
    }
    None
}

pub fn lookup_owner_name(path: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let uid = fs::metadata(path).ok()?.uid();
        if uid == 0 {
            return Some("root".to_owned());
        }
        let passwd = fs::read_to_string("/etc/passwd").ok()?;
        parse_passwd_owner(&passwd, uid).or_else(|| Some(format!("user {uid}")))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

pub fn read_folder_detailed(path: &Path) -> Result<Vec<Entry>, FolderError> {
    read_folder(path).map_err(|err| {
        if err.kind() == io::ErrorKind::PermissionDenied {
            FolderError::PermissionDenied {
                path: path.to_path_buf(),
                owner: lookup_owner_name(path),
                message: "An administrator's password opens this folder.".to_owned(),
            }
        } else {
            FolderError::Other(err.to_string())
        }
    })
}

pub fn free_disk_space(path: &Path) -> Option<u64> {
    let output = Command::new("df")
        .args(["-B1", "--output=avail", "--"])
        .arg(path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines().nth(1)?.trim().parse::<u64>().ok()
}

pub fn load_folder_worker(path: &Path) -> FolderLoadResult {
    // The Trash `files/` directory lists through the trash records so
    // names are originals and times are deletion times, not payload
    // bookkeeping.
    let entries = if is_trash_files_path(path) {
        match read_trash_entries() {
            Ok(entries) => Ok(entries),
            Err(err) => Err(FolderError::Other(err)),
        }
    } else {
        read_folder_detailed(path)
    };
    let free_bytes = if entries.is_ok() {
        free_disk_space(path)
    } else {
        None
    };
    FolderLoadResult {
        entries,
        free_bytes,
        // A root process lists (and later edits) as administrator; the
        // per-tab elevated listing helper is no longer used by the UI.
        as_admin: is_root_process(),
    }
}

pub fn entries_to_json(entries: &[Entry]) -> String {
    let items: Vec<Value> = entries
        .iter()
        .take(ADMIN_LIST_LIMIT)
        .map(|entry| {
            let secs = entry
                .modified
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
            let raw_name = entry
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| entry.name.clone());
            json!({
                "name": raw_name,
                "folder": entry.folder,
                "bytes": entry.bytes,
                "modified": secs,
                "symlink": entry.symlink,
            })
        })
        .collect();
    serde_json::to_string(&items).unwrap_or_else(|_| "[]".to_owned())
}

pub fn entries_from_json(parent: &Path, raw: &str) -> Result<Vec<Entry>, String> {
    let values: Vec<Value> = serde_json::from_str(raw).map_err(|err| err.to_string())?;
    let mut entries = Vec::with_capacity(values.len());
    for item in values.into_iter().take(ADMIN_LIST_LIMIT) {
        let Some(raw_name) = item.get("name").and_then(Value::as_str) else {
            continue;
        };
        if raw_name.is_empty() || raw_name.contains('/') {
            continue;
        }
        let folder = item.get("folder").and_then(Value::as_bool).unwrap_or(false);
        let bytes = item.get("bytes").and_then(Value::as_u64).unwrap_or(0);
        let symlink = item
            .get("symlink")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let modified = item
            .get("modified")
            .and_then(Value::as_u64)
            .map(|secs| UNIX_EPOCH + std::time::Duration::from_secs(secs));
        let modified_text = modified.map(format_modified).unwrap_or_default();
        let size = if folder {
            String::new()
        } else {
            format_size(bytes)
        };
        let display_name = raw_name.replace(char::is_control, " ");
        entries.push(Entry {
            path: parent.join(raw_name),
            name: display_name,
            folder,
            bytes,
            size,
            modified,
            modified_text,
            symlink,
        });
    }
    entries.sort_by_cached_key(|entry| (!entry.folder, entry.name.to_lowercase()));
    Ok(entries)
}

pub fn run_admin_list_cli(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("path must be absolute".to_owned());
    }
    let entries = read_folder(path).map_err(|err| err.to_string())?;
    println!("{}", entries_to_json(&entries));
    Ok(())
}

/// Friendly classification of a failed `pkexec` run.
///
/// `pkexec` exits 126 when the user dismisses the authentication dialog
/// and 127 when authorization could not be obtained. With the internal
/// textual agent disabled it can also fail by trying to open `/dev/tty`
/// (ENXIO, "No such device or address") in a GUI process that has no
/// controlling terminal; that raw stderr must never reach the error card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdminFailure {
    Cancelled,
    NoAgent,
    /// Carries the message to show: pkexec's stderr when it has one,
    /// otherwise a generic failure line.
    Failed(String),
}

impl AdminFailure {
    pub fn message(&self) -> &str {
        match self {
            Self::Cancelled => "Authentication was cancelled.",
            Self::NoAgent => "No authentication agent is available — start Bwliss and try again",
            Self::Failed(message) => message,
        }
    }
}

/// Pure classification of a pkexec exit code plus its stderr text.
pub fn classify_admin_failure(code: Option<i32>, stderr: &str) -> AdminFailure {
    // 126 takes precedence: the user dismissed the dialog, whatever
    // pkexec printed along the way.
    if code == Some(126) {
        return AdminFailure::Cancelled;
    }
    let trimmed = stderr.trim();
    // 127 means authorization could not be obtained (no agent answered,
    // or authentication failed) — never surface the raw stderr for it.
    let lower = stderr.to_ascii_lowercase();
    let missing_agent = code == Some(127)
        || lower.contains("/dev/tty")
        || lower.contains("no such device or address")
        || lower.contains("device not configured")
        || lower.contains("no authentication agent")
        || lower.contains("authentication agent is not available")
        || lower.contains("authentication agent not available");
    if missing_agent {
        return AdminFailure::NoAgent;
    }
    if trimmed.is_empty() {
        AdminFailure::Failed("Administrator authentication failed.".to_owned())
    } else {
        AdminFailure::Failed(trimmed.to_owned())
    }
}

/// Retained helper: elevated listing without a full root window. The UI
/// no longer calls this (administrator access is a root instance now),
/// but the classification tests keep it exercised.
#[allow(dead_code)]
pub fn admin_list_folder(path: &Path) -> FolderLoadResult {
    let owner = lookup_owner_name(path);
    let make_err = |message: String| FolderLoadResult {
        entries: Err(FolderError::PermissionDenied {
            path: path.to_path_buf(),
            owner: owner.clone(),
            message,
        }),
        free_bytes: None,
        as_admin: false,
    };
    if !path.is_absolute() {
        return make_err("Cannot elevate a relative folder path.".to_owned());
    }
    let exe = match env::current_exe() {
        Ok(exe) => exe,
        Err(err) => return make_err(format!("Could not locate helper executable: {err}")),
    };
    // --disable-internal-agent: never fall back to pkexec's textual
    // /dev/tty prompt (absent in this GUI process). The shell's graphical
    // agent answers instead; standalone, classify_admin_failure turns the
    // failure into a friendly message.
    let output = match Command::new("pkexec")
        .arg("--disable-internal-agent")
        .arg(&exe)
        .arg("--admin-list")
        .arg(path)
        .stdin(Stdio::null())
        .output()
    {
        Ok(output) => output,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return make_err("pkexec is not installed on this system.".to_owned());
        }
        Err(err) if err.raw_os_error() == Some(6) => {
            // ENXIO: no controlling terminal for a textual agent.
            return make_err(AdminFailure::NoAgent.message().to_owned());
        }
        Err(err) => return make_err(format!("Could not start polkit: {err}")),
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let message = classify_admin_failure(output.status.code(), &stderr)
            .message()
            .to_owned();
        return make_err(message);
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    match entries_from_json(path, &stdout) {
        Ok(entries) => FolderLoadResult {
            entries: Ok(entries),
            free_bytes: free_disk_space(path),
            as_admin: true,
        },
        Err(err) => make_err(format!("Could not read elevated directory listing: {err}")),
    }
}

/// Parses the effective uid (second field of the `Uid:` line) from
/// `/proc/self/status` contents. Pure so it can be tested without /proc.
pub fn parse_effective_uid(status: &str) -> Option<u32> {
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            return rest.split_whitespace().nth(1)?.parse().ok();
        }
    }
    None
}

pub fn effective_uid() -> Option<u32> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    parse_effective_uid(&status)
}

pub fn is_root_process() -> bool {
    effective_uid() == Some(0)
}

/// Environment variables carried across the pkexec boundary into the
/// administrator instance. pkexec strips the environment by default;
/// without these the root process would lose the Wayland display, the
/// session runtime dir and the user's own configuration (HOME), making
/// the window unusable or differently themed. Anything not listed here
/// (LD_* and friends) stays stripped, as polkit intends.
pub const ADMIN_PRESERVE_ENV: &[&str] = &[
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    "DISPLAY",
    "DBUS_SESSION_BUS_ADDRESS",
    "HOME",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "PATH",
    "LANG",
    "LC_ALL",
    "TERMINAL",
    "BWLISS_GLINT_LIBRARY",
    "BWLISS_REDUCED_MOTION",
    // Invoking user's home, synthesized below when HOME itself would be
    // reset to the target user's home by pkexec.
    "BWLISS_FILES_USER_HOME",
];

/// Builds the `pkexec` launch for a new administrator Files instance at
/// `path`: `(program, args, env)`. Shared by the CLI `--admin` re-exec
/// (which waits for it) and the in-window "Open as root" menu actions
/// (which spawn it detached). The child re-enters this binary with
/// `--admin`; once its effective uid is 0 it runs directly instead of
/// elevating again.
///
/// The session environment is carried via an `env` wrapper
/// (`pkexec … env VAR=val … exe`), NOT `--preserve-env=LIST`: the
/// polkit build on this system rejects the `=LIST` form outright
/// (exit 127, treated as the program name), which made every launch
/// fail silently behind a dialog that never appeared.
pub fn admin_launch_command(path: &Path) -> (String, Vec<String>, Vec<(String, String)>) {
    let exe = env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "bwliss-files".to_owned());
    let mut env_pairs: Vec<(String, String)> = ADMIN_PRESERVE_ENV
        .iter()
        .filter_map(|name| env::var(name).ok().map(|value| ((*name).to_owned(), value)))
        .collect();
    // pkexec resets HOME to the target user's (/root), which would lose
    // the invoking user's theme cache, preferences and places in the
    // administrator window. Synthesize the XDG dirs from HOME and carry
    // the invoking home under BWLISS_FILES_USER_HOME instead.
    if let Some(home) = env::var("HOME").ok().filter(|h| Path::new(h).is_absolute()) {
        let base = PathBuf::from(&home);
        let synthesize = |pairs: &mut Vec<(String, String)>, name: &str, sub: &str| {
            if !pairs.iter().any(|(key, _)| key == name) {
                pairs.push((
                    name.to_owned(),
                    base.join(sub).to_string_lossy().into_owned(),
                ));
            }
        };
        synthesize(&mut env_pairs, "XDG_CONFIG_HOME", ".config");
        synthesize(&mut env_pairs, "XDG_CACHE_HOME", ".cache");
        synthesize(&mut env_pairs, "XDG_DATA_HOME", ".local/share");
        if !env_pairs
            .iter()
            .any(|(key, _)| key == "BWLISS_FILES_USER_HOME")
        {
            env_pairs.push(("BWLISS_FILES_USER_HOME".to_owned(), home));
        }
    }
    // Carry the environment as explicit `env VAR=value` assignments in
    // argv (see the `--preserve-env=LIST` note above).
    let mut args = vec!["--disable-internal-agent".to_owned(), "env".to_owned()];
    for (key, value) in &env_pairs {
        args.push(format!("{key}={value}"));
    }
    args.push(exe);
    args.push("--admin".to_owned());
    if !path.as_os_str().is_empty() {
        args.push(path.to_string_lossy().into_owned());
    }
    ("pkexec".to_owned(), args, env_pairs)
}

/// Waits for the pkexec-elevated instance. Used by the standalone
/// `--admin` CLI form; the GUI menu spawns the same command detached.
pub fn run_admin_reexec(path: Option<&Path>) -> Result<(), String> {
    let (program, args, env_pairs) = admin_launch_command(path.unwrap_or(Path::new("")));
    let mut command = Command::new(&program);
    command.args(&args).envs(env_pairs);
    let status = command
        .status()
        .map_err(|err| format!("Could not start polkit: {err}"))?;
    match status.code() {
        Some(0) | None => Ok(()),
        Some(126) => Err(AdminFailure::Cancelled.message().to_owned()),
        Some(127) => Err(AdminFailure::NoAgent.message().to_owned()),
        _ => Err("Administrator authentication failed.".to_owned()),
    }
}

pub fn is_media_path(path: &Path) -> bool {
    matches!(
        extension_lower(path).as_str(),
        "mp4"
            | "avi"
            | "mkv"
            | "mov"
            | "wmv"
            | "flv"
            | "webm"
            | "m4v"
            | "mpg"
            | "mpeg"
            | "m2ts"
            | "ts"
            | "3gp"
            | "ogv"
            | "rm"
            | "rmvb"
            | "vob"
            | "mp3"
            | "wav"
            | "flac"
            | "aac"
            | "ogg"
            | "oga"
            | "wma"
            | "m4a"
            | "opus"
            | "aiff"
            | "aif"
            | "ape"
            | "mka"
    )
}

fn is_executable_file(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path)
            .is_ok_and(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

pub fn which_in_path(program: &str) -> Option<PathBuf> {
    let paths = env::var_os("PATH")?;
    for dir in env::split_paths(&paths) {
        let candidate = dir.join(program);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

pub fn resolve_terminal_command(target: &Path) -> Result<(String, Vec<String>), String> {
    let dir = if target.is_dir() {
        target.to_path_buf()
    } else {
        target
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .or_else(|| env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("/"))
    };
    let dir_str = dir.to_string_lossy().into_owned();
    if which_in_path("ghostty").is_some() {
        return Ok((
            "ghostty".to_owned(),
            vec![
                "+new-window".to_owned(),
                format!("--working-directory={dir_str}"),
            ],
        ));
    }
    if which_in_path("xdg-terminal-exec").is_some() {
        return Ok((
            "xdg-terminal-exec".to_owned(),
            vec![format!("--dir={dir_str}")],
        ));
    }
    if let Ok(terminal) = env::var("TERMINAL") {
        let trimmed = terminal.trim();
        if !trimmed.is_empty() {
            if trimmed.contains("{}") {
                return Ok((
                    "sh".to_owned(),
                    vec![
                        "-c".to_owned(),
                        trimmed.replace("{}", "\"$1\""),
                        "terminal".to_owned(),
                        dir_str,
                    ],
                ));
            }
            return Ok((trimmed.to_owned(), Vec::new()));
        }
    }
    Err("No terminal found".to_owned())
}

pub fn resolve_zed_command(paths: &[PathBuf]) -> Result<(String, Vec<String>), String> {
    let args: Vec<String> = if paths.is_empty() {
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        vec![home.to_string_lossy().into_owned()]
    } else {
        paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect()
    };
    if let Some(zed) = which_in_path("zed").or_else(|| which_in_path("zeditor")) {
        return Ok((zed.to_string_lossy().into_owned(), args));
    }
    if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
        let local_zed = home.join(".local/bin/zed");
        if is_executable_file(&local_zed) {
            return Ok((local_zed.to_string_lossy().into_owned(), args));
        }
    }
    if which_in_path("flatpak").is_some() {
        let mut flatpak_args = vec!["run".to_owned(), "dev.zed.Zed".to_owned()];
        flatpak_args.extend(args);
        return Ok(("flatpak".to_owned(), flatpak_args));
    }
    Err("Zed is not installed".to_owned())
}

/// A parsed `.desktop` application that can open files.
#[derive(Clone, Debug)]
pub struct DesktopApp {
    /// Desktop file id (file name, e.g. `org.gnome.Cheese.desktop`).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Raw `Exec=` value.
    pub exec: String,
    /// `Icon=` value (theme name or absolute path).
    pub icon_name: Option<String>,
    /// Whether the app runs in a terminal.
    pub terminal: bool,
    /// Mime types from `MimeType=`.
    pub mimes: Vec<String>,
    /// Desktop file path.
    pub path: PathBuf,
}

/// MIME type guessed from a file name's extension (Lumen's daemon uses
/// the name's type when the file itself is empty, so a new `.pdf`
/// offers PDF apps).
pub fn mime_for_path(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    let mime = match ext.as_str() {
        "txt" | "text" | "md" | "log" | "csv" | "tsv" => "text/plain",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "xml" => "application/xml",
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        "tif" | "tiff" => "image/tiff",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/opus",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "mov" => "video/quicktime",
        "zip" => "application/zip",
        "tar" => "application/x-tar",
        "gz" | "tgz" => "application/gzip",
        "xz" => "application/x-xz",
        "bz2" => "application/x-bzip2",
        "7z" => "application/x-7z-compressed",
        "rar" => "application/vnd.rar",
        "deb" => "application/vnd.debian.binary-package",
        "rpm" => "application/x-rpm",
        "iso" => "application/x-iso9660-image",
        "exe" | "msi" => "application/x-msdownload",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "woff" | "woff2" => "font/woff2",
        "c" | "h" => "text/x-csrc",
        "cpp" | "cc" | "cxx" | "hpp" => "text/x-c++src",
        "rs" => "text/rust",
        "py" => "text/x-python",
        "js" => "text/javascript",
        "ts" => "video/mp2t",
        "sh" => "application/x-shellscript",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "odp" => "application/vnd.oasis.opendocument.presentation",
        _ => return None,
    };
    Some(mime)
}

fn desktop_applications_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/applications"));
    }
    for entry in env::var_os("XDG_DATA_HOME")
        .map(|v| vec![PathBuf::from(v)])
        .unwrap_or_default()
    {
        dirs.push(entry.join("applications"));
    }
    let data_dirs =
        env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    for base in data_dirs.split(':').filter(|d| !d.is_empty()) {
        dirs.push(PathBuf::from(base).join("applications"));
    }
    dirs
}

fn parse_desktop_app(path: &Path) -> Option<DesktopApp> {
    let meta = fs::metadata(path).ok()?;
    if meta.len() > 256 * 1024 {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    let mut name = String::new();
    let mut exec = String::new();
    let mut icon_name = None;
    let mut terminal = false;
    let mut mimes = Vec::new();
    let mut in_entry = false;
    let mut is_application = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "Type" => is_application = value == "Application",
            "Name" if name.is_empty() => name = value.to_owned(),
            "Exec" if exec.is_empty() => exec = value.to_owned(),
            "Icon" => icon_name = Some(value.to_owned()),
            "Terminal" => terminal = value.eq_ignore_ascii_case("true"),
            "NoDisplay" | "Hidden" => {
                if value.eq_ignore_ascii_case("true") {
                    return None;
                }
            }
            "MimeType" => {
                mimes = value
                    .split(';')
                    .map(|m| m.trim().to_lowercase())
                    .filter(|m| !m.is_empty())
                    .collect();
            }
            _ => {}
        }
    }
    if !is_application || name.is_empty() || exec.is_empty() {
        return None;
    }
    let id = path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    Some(DesktopApp {
        id,
        name,
        exec,
        icon_name,
        terminal,
        mimes,
        path: path.to_path_buf(),
    })
}

/// Every launchable desktop application, higher-precedence dirs first.
pub fn scan_desktop_apps() -> Vec<DesktopApp> {
    let mut seen = std::collections::HashSet::new();
    let mut apps = Vec::new();
    for dir in desktop_applications_dirs() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "desktop"))
            .collect();
        paths.sort();
        for path in paths {
            let Some(app) = parse_desktop_app(&path) else {
                continue;
            };
            if seen.insert(app.id.clone()) {
                apps.push(app);
            }
        }
    }
    apps
}

/// Default desktop id for `mime` from mimeapps.list files, if any.
pub fn default_app_for_mime(mime: &str) -> Option<String> {
    let mut files = Vec::new();
    if let Some(home) = env::var_os("HOME") {
        files.push(PathBuf::from(home).join(".config/mimeapps.list"));
    }
    if let Some(data_home) = env::var_os("XDG_DATA_HOME") {
        files.push(PathBuf::from(data_home).join("applications/mimeapps.list"));
    }
    files.push(PathBuf::from("/etc/xdg/mimeapps.list"));
    files.push(PathBuf::from("/usr/share/applications/mimeapps.list"));
    for file in files {
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        let mut section = "";
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                section = line;
                continue;
            }
            if section != "[Default Applications]" {
                continue;
            }
            if let Some((key, value)) = line.split_once('=') {
                if key.trim() == mime {
                    if let Some(id) = value
                        .split(';')
                        .next()
                        .map(|v| v.trim())
                        .filter(|v| !v.is_empty())
                    {
                        return Some(id.to_owned());
                    }
                }
            }
        }
    }
    None
}

/// Apps that can open `path`'s type: the current default first, then
/// the rest by name, capped at eight (Lumen's daemon lists at most 8).
pub fn apps_for_path(path: &Path) -> (Option<String>, Vec<(DesktopApp, bool)>) {
    let Some(mime) = mime_for_path(path) else {
        return (None, Vec::new());
    };
    let default_id = default_app_for_mime(mime);
    let mut apps: Vec<(DesktopApp, bool)> = scan_desktop_apps()
        .into_iter()
        .filter(|app| {
            app.mimes.iter().any(|m| {
                m == mime || m == "*" || (m.ends_with("/*") && mime.starts_with(&m[..m.len() - 1]))
            })
        })
        .map(|app| {
            let is_default = default_id.as_deref() == Some(app.id.as_str());
            (app, is_default)
        })
        .collect();
    apps.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.name.to_lowercase().cmp(&b.0.name.to_lowercase()))
    });
    apps.truncate(8);
    (Some(mime.to_owned()), apps)
}

fn split_exec_tokens(exec: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut chars = exec.chars().peekable();
    let mut quote: Option<char> = None;
    let mut has_token = false;
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else if c == '\\' {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                } else {
                    current.push(c);
                }
            }
            None => match c {
                '"' | '\'' => {
                    quote = Some(c);
                    has_token = true;
                }
                '\\' => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                        has_token = true;
                    }
                }
                c if c.is_whitespace() => {
                    if has_token || !current.is_empty() {
                        tokens.push(std::mem::take(&mut current));
                        has_token = false;
                    }
                }
                _ => {
                    current.push(c);
                    has_token = true;
                }
            },
        }
    }
    if has_token || !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn shell_join_argv(argv: &[String]) -> String {
    argv.iter()
        .map(|arg| {
            if arg.is_empty() {
                "''".to_owned()
            } else if arg
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_/.:=@%".contains(c))
            {
                arg.clone()
            } else {
                format!("'{}'", arg.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Builds the spawn command for launching `app` on `paths`, expanding
/// desktop-entry field codes. Terminal apps run through the user's
/// terminal emulator.
pub fn desktop_app_command(
    app: &DesktopApp,
    paths: &[PathBuf],
) -> (String, Vec<String>, Vec<(String, String)>) {
    let uris: Vec<String> = paths.iter().map(|p| path_to_uri(p)).collect();
    let mut argv: Vec<String> = Vec::new();
    for token in split_exec_tokens(&app.exec) {
        match token.as_str() {
            "%f" => {
                if let Some(first) = paths.first() {
                    argv.push(first.to_string_lossy().into_owned());
                }
            }
            "%F" => argv.extend(paths.iter().map(|p| p.to_string_lossy().into_owned())),
            "%u" => {
                if let Some(first) = uris.first() {
                    argv.push(first.clone());
                }
            }
            "%U" => argv.extend(uris.iter().cloned()),
            "%i" => {
                if let Some(icon) = &app.icon_name {
                    argv.push("--icon".to_owned());
                    argv.push(icon.clone());
                }
            }
            "%c" => argv.push(app.name.clone()),
            "%k" => argv.push(app.path.to_string_lossy().into_owned()),
            _ => {
                let mut out = token.clone();
                if let Some(first) = paths.first() {
                    out = out.replace("%f", &first.to_string_lossy());
                }
                if let Some(first) = uris.first() {
                    out = out.replace("%u", first);
                }
                out = out.replace("%%", "\u{1}");
                out = out.replace('\u{1}', "%");
                argv.push(out);
            }
        }
    }
    let saw_field_code = app.exec.contains('%');
    if !saw_field_code {
        argv.extend(paths.iter().map(|p| p.to_string_lossy().into_owned()));
    }
    if argv.is_empty() {
        return ("true".to_owned(), Vec::new(), Vec::new());
    }
    let env_pairs = vec![("PATH".to_owned(), env::var("PATH").unwrap_or_default())];
    if app.terminal {
        let target = paths.first().cloned().unwrap_or_else(|| PathBuf::from("/"));
        if let Ok((program, mut args)) = resolve_terminal_command(&target) {
            let joined = shell_join_argv(&argv);
            if program == "ghostty" {
                args.push("-e".to_owned());
                args.push("sh".to_owned());
                args.push("-c".to_owned());
                args.push(joined);
            } else if program == "xdg-terminal-exec" {
                args.push("--".to_owned());
                args.push("sh".to_owned());
                args.push("-c".to_owned());
                args.push(joined);
            } else {
                args.push(joined);
            }
            return (program, args, env_pairs);
        }
    }
    let program = argv.remove(0);
    (program, argv, env_pairs)
}

/// Records `desktop_id` as the default app for `mime` in
/// `~/.config/mimeapps.list`, preserving the rest of the file.
pub fn set_default_app(mime: &str, desktop_id: &str) -> std::io::Result<()> {
    let Some(home) = env::var_os("HOME") else {
        return Ok(());
    };
    let config_dir = PathBuf::from(home).join(".config");
    fs::create_dir_all(&config_dir)?;
    let file = config_dir.join("mimeapps.list");
    let existing = fs::read_to_string(&file).unwrap_or_default();
    let mut lines: Vec<String> = existing.lines().map(str::to_owned).collect();
    let mut section_at = None;
    let mut key_at = None;
    let mut current_section = "";
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            current_section = trimmed;
            if trimmed == "[Default Applications]" {
                section_at = Some(index);
            }
            continue;
        }
        if current_section == "[Default Applications]" {
            if let Some((key, _)) = trimmed.split_once('=') {
                if key.trim() == mime {
                    key_at = Some(index);
                }
            }
        }
    }
    let entry = format!("{mime}={desktop_id};");
    match (section_at, key_at) {
        (_, Some(index)) => lines[index] = entry,
        (Some(index), None) => lines.insert(index + 1, entry),
        (None, None) => {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            lines.push("[Default Applications]".to_owned());
            lines.push(entry);
        }
    }
    let mut text = lines.join("\n");
    if !text.ends_with('\n') {
        text.push('\n');
    }
    fs::write(&file, text)
}

pub fn resolve_convert_media_command(
    dir: &Path,
    paths: &[PathBuf],
) -> Result<(String, Vec<String>, Vec<(String, String)>), String> {
    let media: Vec<PathBuf> = paths
        .iter()
        .filter(|p| p.is_file() && is_media_path(p))
        .cloned()
        .collect();
    if media.is_empty() {
        return Err("No media files in selection".to_owned());
    }
    let home_helper = env::var_os("HOME")
        .map(PathBuf::from)
        .map(|h| h.join(".local/bin/ski-convert-media"));
    let helper = home_helper
        .filter(|p| is_executable_file(p))
        .or_else(|| which_in_path("ski-convert-media"))
        .ok_or_else(|| "Convert media helper not found".to_owned())?;
    let args: Vec<String> = media
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let selected_env = args.join("\n");
    let envs = vec![
        (
            "SKI_CURRENT_DIR".to_owned(),
            dir.to_string_lossy().into_owned(),
        ),
        ("SKI_SELECTED_FILES".to_owned(), selected_env),
    ];
    Ok((helper.to_string_lossy().into_owned(), args, envs))
}

pub fn read_folder(path: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for item in fs::read_dir(path)? {
        let item = item?;
        let path = item.path();
        let link_meta = fs::symlink_metadata(&path).ok();
        let symlink = link_meta
            .as_ref()
            .is_some_and(|meta| meta.file_type().is_symlink());
        let meta = fs::metadata(&path).ok();
        let folder = meta.as_ref().is_some_and(|meta| meta.is_dir());
        let bytes = meta
            .as_ref()
            .filter(|meta| meta.is_file())
            .map_or(0, |meta| meta.len());
        let size = match meta.as_ref() {
            Some(meta) if meta.is_file() => format_size(meta.len()),
            _ => String::new(),
        };
        let modified = meta.as_ref().and_then(|meta| meta.modified().ok());
        let modified_text = modified.map(format_modified).unwrap_or_default();
        let name = item
            .file_name()
            .to_string_lossy()
            .replace(char::is_control, " ");
        entries.push(Entry {
            path,
            name,
            folder,
            bytes,
            size,
            modified,
            modified_text,
            symlink,
        });
    }
    entries.sort_by_cached_key(|entry| (!entry.folder, entry.name.to_lowercase()));
    Ok(entries)
}

pub fn sort_shown(shown: &mut [usize], entries: &[Entry], key: SortKey, desc: bool) {
    shown.sort_by(|&a, &b| {
        let (ea, eb) = (&entries[a], &entries[b]);
        let folder_cmp = (!ea.folder).cmp(&(!eb.folder));
        if folder_cmp != std::cmp::Ordering::Equal {
            return folder_cmp;
        }
        let ord = match key {
            SortKey::Name => ea
                .name
                .to_lowercase()
                .cmp(&eb.name.to_lowercase())
                .then_with(|| ea.name.cmp(&eb.name)),
            SortKey::Size => ea
                .bytes
                .cmp(&eb.bytes)
                .then_with(|| ea.name.to_lowercase().cmp(&eb.name.to_lowercase())),
            SortKey::Kind => extension_lower(&ea.path)
                .cmp(&extension_lower(&eb.path))
                .then_with(|| ea.name.to_lowercase().cmp(&eb.name.to_lowercase())),
            SortKey::Modified => ea
                .modified
                .cmp(&eb.modified)
                .then_with(|| ea.name.to_lowercase().cmp(&eb.name.to_lowercase())),
        };
        if desc {
            ord.reverse()
        } else {
            ord
        }
    });
}

pub fn category(entry: &Entry) -> Category {
    if entry.folder {
        return Category::Folder;
    }
    match extension_lower(&entry.path).as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "svg" | "tiff" | "tif" | "heic"
        | "avif" | "ico" => Category::Image,
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" => Category::Video,
        "wav" | "flac" | "mp3" | "ogg" | "m4a" | "aac" | "opus" => Category::Audio,
        "pdf" => Category::Pdf,
        "txt" | "md" | "markdown" | "rst" | "rs" | "toml" | "json" | "yaml" | "yml" | "js"
        | "ts" | "tsx" | "jsx" | "py" | "c" | "h" | "cc" | "cpp" | "hpp" | "sh" | "zsh"
        | "bash" | "conf" | "cfg" | "ini" | "log" | "csv" | "xml" | "html" | "htm" | "css"
        | "qml" | "svelte" | "vue" | "lock" | "service" | "desktop" | "lua" | "go" | "java"
        | "rb" | "php" | "sql" | "diff" | "patch" => Category::Text,
        "zip" | "gz" | "xz" | "bz2" | "zst" | "tar" | "7z" | "rar" => Category::Archive,
        _ => Category::Other,
    }
}

pub fn category_for_path(path: &Path) -> Category {
    match extension_lower(path).as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "svg" | "tiff" | "tif" | "heic"
        | "avif" | "ico" => Category::Image,
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" => Category::Video,
        "wav" | "flac" | "mp3" | "ogg" | "m4a" | "aac" | "opus" => Category::Audio,
        "pdf" => Category::Pdf,
        "zip" | "gz" | "xz" | "bz2" | "zst" | "tar" | "7z" | "rar" => Category::Archive,
        _ => Category::Other,
    }
}

pub fn glyph(cat: Category) -> &'static str {
    match cat {
        Category::Folder => "folder",
        Category::Image => "image",
        Category::Video => "movie",
        Category::Audio => "music_note",
        Category::Pdf | Category::Text => "description",
        Category::Archive => "folder_zip",
        Category::Other => "description",
    }
}

pub fn kind_label(cat: Category) -> &'static str {
    match cat {
        Category::Folder => "Folder",
        Category::Image => "Image",
        Category::Video => "Video",
        Category::Audio => "Audio",
        Category::Pdf => "PDF",
        Category::Text => "Text",
        Category::Archive => "Archive",
        Category::Other => "File",
    }
}

pub fn path_title(path: &Path, home: &Path) -> String {
    if path == home {
        return "Home".into();
    }
    if path.ends_with("Trash/files") {
        return "Trash".into();
    }
    if path == Path::new("/") {
        return "File system".into();
    }
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

pub fn contract_home(path: &Path, home: &Path) -> String {
    if path == home {
        "~".into()
    } else if let Ok(rest) = path.strip_prefix(home) {
        let text = rest.to_string_lossy();
        if text.is_empty() {
            "~".into()
        } else {
            format!("~/{text}")
        }
    } else {
        path.to_string_lossy().into_owned()
    }
}

pub fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
            {
                out.push(high * 16 + low);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub fn percent_encode_path(path: &Path) -> String {
    let mut out = String::new();
    for &byte in path.to_string_lossy().as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub fn path_to_uri(path: &Path) -> String {
    format!("file://{}", percent_encode_path(path))
}

pub fn uri_to_path(text: &str) -> Option<PathBuf> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if let Some(rest) = text.strip_prefix("file://") {
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        return Some(PathBuf::from(percent_decode(rest)));
    }
    if text.starts_with('/') || text == "~" || text.starts_with("~/") {
        return Some(PathBuf::from(text));
    }
    None
}

pub fn parse_uri_list(text: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(path) = uri_to_path(line) {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    paths
}

pub fn resolve_typed_path(text: &str, home: &Path, current: &Path) -> Option<PathBuf> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = if trimmed == "~" {
        home.to_path_buf()
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        home.join(rest)
    } else if trimmed.starts_with('/') {
        PathBuf::from(trimmed)
    } else if trimmed == "."
        || trimmed == ".."
        || trimmed.starts_with("./")
        || trimmed.starts_with("../")
    {
        current.join(trimmed)
    } else if let Some(rest) = trimmed.strip_prefix("file://") {
        PathBuf::from(percent_decode(rest))
    } else {
        let under_current = current.join(trimmed);
        if under_current.exists() {
            under_current
        } else {
            home.join(trimmed)
        }
    };
    Some(fs::canonicalize(&path).unwrap_or(path))
}

pub fn looks_like_path(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed.starts_with('/')
        || trimmed.starts_with('~')
        || trimmed.starts_with("file://")
        || trimmed == "."
        || trimmed == ".."
        || trimmed.starts_with("./")
        || trimmed.starts_with("../")
}

pub struct TrashedItem {
    pub original: PathBuf,
    pub trashed: PathBuf,
    pub info: PathBuf,
}

pub fn trash_base_dir() -> Result<PathBuf, String> {
    let data = env::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".local/share"))
        })
        .ok_or_else(|| "no data directory for Trash".to_owned())?;
    Ok(data)
}

pub fn move_to_trash(path: &Path) -> Result<TrashedItem, String> {
    move_to_trash_in(path, &trash_base_dir()?)
}

/// Lexically absolute form of `path` (no symlink resolution), so the
/// `Path=` written to a `.trashinfo` is absolute as the freedesktop
/// trash specification requires.
pub fn absolute_lexical(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(path)
    }
}

pub fn trash_files_dir() -> Result<PathBuf, String> {
    Ok(trash_base_dir()?.join("Trash/files"))
}

pub fn trash_info_dir() -> Result<PathBuf, String> {
    Ok(trash_base_dir()?.join("Trash/info"))
}

/// True when `a` and `b` name the same path, comparing canonical forms
/// when both exist and absolute lexical forms otherwise.
pub fn same_path(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => absolute_lexical(a) == absolute_lexical(b),
    }
}

/// True when `path` is the home Trash `files/` directory itself.
pub fn is_trash_files_path(path: &Path) -> bool {
    trash_files_dir().is_ok_and(|dir| same_path(path, &dir))
}

pub fn move_to_trash_in(path: &Path, data_dir: &Path) -> Result<TrashedItem, String> {
    let files_dir = data_dir.join("Trash/files");
    let info_dir = data_dir.join("Trash/info");
    let base = path
        .file_name()
        .ok_or_else(|| "missing filename".to_owned())?
        .to_string_lossy()
        .into_owned();
    let absolute = absolute_lexical(path);
    // Never trash the root, the Trash itself, or anything already in it:
    // restoring those would loop or destroy the trash bookkeeping.
    if absolute.parent().is_none() && absolute.as_os_str() == "/" {
        return Err("the file system root cannot be trashed".into());
    }
    let canonical_files = absolute_lexical(&files_dir);
    if absolute == canonical_files
        || absolute.strip_prefix(&canonical_files).is_ok()
        || fs::canonicalize(path).is_ok_and(|c| {
            c.strip_prefix(fs::canonicalize(&files_dir).unwrap_or(canonical_files.clone()))
                .is_ok()
        })
    {
        return Err("that is already in the Trash".into());
    }
    fs::create_dir_all(&files_dir).map_err(|err| err.to_string())?;
    fs::create_dir_all(&info_dir).map_err(|err| err.to_string())?;
    let mut name = base.clone();
    let mut counter = 2usize;
    let name_taken = |name: &str| {
        fs::symlink_metadata(files_dir.join(name)).is_ok()
            || fs::symlink_metadata(info_dir.join(format!("{name}.trashinfo"))).is_ok()
    };
    while name_taken(&name) {
        name = format!("{base}.{counter}");
        counter += 1;
        if counter > 10_000 {
            return Err("could not find a free trash name".into());
        }
    }
    let trashed = files_dir.join(&name);
    let info_path = info_dir.join(format!("{name}.trashinfo"));
    // The .trashinfo lands first (freedesktop order): if the payload
    // move fails, removing the info leaves no half-trashed item behind.
    let info = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        percent_encode_path(&absolute),
        deletion_date_now()
    );
    fs::write(&info_path, info).map_err(|err| err.to_string())?;
    if let Err(err) = move_path(path, &trashed) {
        let _ = fs::remove_file(&info_path);
        return Err(err);
    }
    Ok(TrashedItem {
        original: path.to_path_buf(),
        trashed,
        info: info_path,
    })
}

/// One item listed from the Trash: a payload in `Trash/files/` paired
/// with its `.trashinfo` record when it has one.
#[derive(Clone, Debug)]
pub struct TrashRecord {
    /// Payload basename inside `Trash/files/`.
    pub name: String,
    /// Where the item came from (`Path=` in the info file); the payload
    /// path itself when the info record is missing or unusable.
    pub original: PathBuf,
    /// Payload path inside `Trash/files/`.
    pub trashed: PathBuf,
    /// The `.trashinfo` path, when one exists.
    pub info: Option<PathBuf>,
    /// Deletion time from the info record.
    pub deleted: Option<SystemTime>,
    /// Whether a usable `.trashinfo` record backs this item. Orphans
    /// can be deleted but not restored (their origin is unknown).
    pub has_info: bool,
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Parses a `DeletionDate=` value (`YYYY-MM-DDTHH:MM:SS`, the same
/// clock [`format_modified`] renders) back into a `SystemTime`.
pub fn parse_deletion_date(text: &str) -> Option<SystemTime> {
    let text = text.trim();
    let (date, time) = text.split_once('T')?;
    let mut d = date.split('-');
    let year: i64 = d.next()?.parse().ok()?;
    let month: u32 = d.next()?.parse().ok()?;
    let day: u32 = d.next()?.parse().ok()?;
    if d.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let mut t = time.split(':');
    let hour: i64 = t.next()?.parse().ok()?;
    let min: i64 = t.next()?.parse().ok()?;
    let sec: i64 = t.next()?.parse().ok()?;
    if t.next().is_some()
        || !(0..24).contains(&hour)
        || !(0..60).contains(&min)
        || !(0..60).contains(&sec)
    {
        return None;
    }
    let secs = days_from_civil(year, month, day) * 86_400 + hour * 3_600 + min * 60 + sec;
    if secs < 0 {
        return Some(UNIX_EPOCH);
    }
    Some(UNIX_EPOCH + std::time::Duration::from_secs(secs as u64))
}

/// Parses one `.trashinfo` body into `(original path, deletion time)`.
/// The path is percent-decoded; a relative path resolves against the
/// data dir's grandparent (home-trash records written by other tools
/// are absolute, so this is only a fallback).
pub fn parse_trash_info(text: &str, data_dir: &Path) -> Option<(PathBuf, Option<SystemTime>)> {
    let mut original: Option<PathBuf> = None;
    let mut deleted: Option<SystemTime> = None;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("Path=") {
            let decoded = percent_decode(value.trim());
            if !decoded.is_empty() {
                let path = PathBuf::from(&decoded);
                original = Some(if path.is_absolute() {
                    path
                } else {
                    data_dir
                        .parent()
                        .and_then(Path::parent)
                        .map(|base| base.join(&path))
                        .unwrap_or_else(|| data_dir.join(&path))
                });
            }
        } else if let Some(value) = line.strip_prefix("DeletionDate=") {
            deleted = parse_deletion_date(value);
        }
    }
    original.map(|path| (path, deleted))
}

/// Lists the home Trash under `data_dir`: every payload in
/// `Trash/files/` paired with its info record when present. Payloads
/// whose info record points back inside the Trash are treated as
/// orphans so a tampered record can never make restore loop.
pub fn list_trash_in(data_dir: &Path) -> Vec<TrashRecord> {
    let files_dir = data_dir.join("Trash/files");
    let info_dir = data_dir.join("Trash/info");
    let mut records: Vec<TrashRecord> = Vec::new();
    let Ok(payloads) = fs::read_dir(&files_dir) else {
        return records;
    };
    for item in payloads.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        let trashed = item.path();
        let info_path = info_dir.join(format!("{name}.trashinfo"));
        let mut record = TrashRecord {
            name,
            original: trashed.clone(),
            trashed,
            info: None,
            deleted: None,
            has_info: false,
        };
        if let Ok(text) = fs::read_to_string(&info_path) {
            if let Some((original, deleted)) = parse_trash_info(&text, data_dir) {
                let inside = absolute_lexical(&original)
                    .strip_prefix(absolute_lexical(&files_dir))
                    .is_ok();
                record.info = Some(info_path);
                record.deleted = deleted;
                if !inside {
                    record.original = original;
                    record.has_info = true;
                }
            }
        }
        records.push(record);
    }
    records
}

pub fn list_trash() -> Result<Vec<TrashRecord>, String> {
    Ok(list_trash_in(&trash_base_dir()?))
}

/// Number of items currently in the home Trash (payloads, with or
/// without an info record).
pub fn trash_count_in(data_dir: &Path) -> usize {
    list_trash_in(data_dir).len()
}

pub fn trash_count() -> usize {
    trash_base_dir().map_or(0, |data| trash_count_in(&data))
}

fn check_record_in_trash(record: &TrashRecord, data_dir: &Path) -> Result<(), String> {
    let files_dir = data_dir.join("Trash/files");
    match record.trashed.parent() {
        Some(parent) if same_path(parent, &files_dir) => Ok(()),
        _ => Err("that item is not in the Trash".into()),
    }
}

/// Restores one trashed item to its original path. Refuses when the
/// destination already exists (never overwrites), when the item has no
/// usable info record, or when the record points back into the Trash.
pub fn restore_trash_record_in(record: &TrashRecord, data_dir: &Path) -> Result<PathBuf, String> {
    check_record_in_trash(record, data_dir)?;
    if !record.has_info {
        return Err("the original location of this item is unknown".into());
    }
    if fs::symlink_metadata(&record.trashed).is_err() {
        return Err("the trashed item is missing".into());
    }
    let files_dir = data_dir.join("Trash/files");
    if same_path(&record.original, &record.trashed)
        || absolute_lexical(&record.original)
            .strip_prefix(absolute_lexical(&files_dir))
            .is_ok()
    {
        return Err("the original location is inside the Trash".into());
    }
    if fs::symlink_metadata(&record.original).is_ok() {
        return Err(format!(
            "{} already exists",
            record.original.to_string_lossy()
        ));
    }
    if let Some(parent) = record.original.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    move_path(&record.trashed, &record.original)?;
    if let Some(info) = &record.info {
        let _ = fs::remove_file(info);
    }
    Ok(record.original.clone())
}

pub fn restore_trash_record(record: &TrashRecord) -> Result<PathBuf, String> {
    restore_trash_record_in(record, &trash_base_dir()?)
}

/// Deletes one trashed item for good: payload plus its info record.
/// Symlinks are unlinked, never followed (see [`remove_path`]).
pub fn delete_trash_record_in(record: &TrashRecord, data_dir: &Path) -> Result<(), String> {
    check_record_in_trash(record, data_dir)?;
    remove_path(&record.trashed)?;
    if let Some(info) = &record.info {
        let _ = fs::remove_file(info);
    }
    Ok(())
}

pub fn delete_trash_record(record: &TrashRecord) -> Result<(), String> {
    delete_trash_record_in(record, &trash_base_dir()?)
}

/// Empties the home Trash under `data_dir`, returning how many items
/// were removed. Attempts every item; reports the first failure.
pub fn empty_trash_in(data_dir: &Path) -> Result<usize, String> {
    let mut removed = 0usize;
    let mut first_error: Option<String> = None;
    for record in list_trash_in(data_dir) {
        match delete_trash_record_in(&record, data_dir) {
            Ok(()) => removed += 1,
            Err(err) => {
                if first_error.is_none() {
                    first_error = Some(err);
                }
            }
        }
    }
    match first_error {
        Some(err) if removed == 0 => Err(err),
        Some(err) => Err(format!("emptied {removed} items; {err}")),
        None => Ok(removed),
    }
}

pub fn empty_trash() -> Result<usize, String> {
    empty_trash_in(&trash_base_dir()?)
}

/// Finds the trash record for a payload path currently listed in the
/// Trash (the UI keeps entry paths pointing at payloads).
pub fn trash_record_for_payload(trashed: &Path) -> Option<TrashRecord> {
    let data = trash_base_dir().ok()?;
    list_trash_in(&data)
        .into_iter()
        .find(|record| same_path(&record.trashed, trashed))
}

/// Trash contents as ordinary folder entries for the Files UI: the
/// display name is the original basename, `modified` is the deletion
/// time, and `path` stays the payload so previews/open work on the
/// real bytes. Payloads without an info record show their trash name.
pub fn read_trash_entries_in(data_dir: &Path) -> Vec<Entry> {
    let mut entries = Vec::new();
    for record in list_trash_in(data_dir) {
        let meta = fs::symlink_metadata(&record.trashed).ok();
        let symlink = meta.as_ref().is_some_and(|m| m.file_type().is_symlink());
        let folder = meta
            .as_ref()
            .is_some_and(|m| m.is_dir() && !m.file_type().is_symlink());
        // A symlink to a directory reads as a folder for display (the
        // payload link itself is what open/restore will move).
        let folder = folder || (symlink && fs::metadata(&record.trashed).is_ok_and(|m| m.is_dir()));
        let bytes = if folder {
            0
        } else {
            fs::metadata(&record.trashed)
                .ok()
                .filter(|m| m.is_file())
                .map_or(0, |m| m.len())
        };
        let name = record
            .original
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| record.name.clone())
            .replace(char::is_control, " ");
        let modified = record.deleted;
        entries.push(Entry {
            path: record.trashed.clone(),
            name,
            folder,
            bytes,
            size: if folder {
                String::new()
            } else {
                format_size(bytes)
            },
            modified,
            modified_text: modified.map(format_modified).unwrap_or_default(),
            symlink,
        });
    }
    entries.sort_by_cached_key(|entry| (!entry.folder, entry.name.to_lowercase()));
    entries
}

pub fn read_trash_entries() -> Result<Vec<Entry>, String> {
    Ok(read_trash_entries_in(&trash_base_dir()?))
}

/// Deletes paths permanently (no Trash round-trip, no undo). Refuses
/// the file-system root and the Trash directory itself. Returns how
/// many were deleted plus one error string per failure.
pub fn delete_permanently(paths: &[PathBuf]) -> (usize, Vec<String>) {
    let mut deleted = 0usize;
    let mut errors = Vec::new();
    for path in paths {
        if absolute_lexical(path).as_os_str() == "/" {
            errors.push("the file system root cannot be deleted".into());
            continue;
        }
        if is_trash_files_path(path) {
            errors.push("empty the Trash from inside the Trash view".into());
            continue;
        }
        match remove_path(path) {
            Ok(()) => deleted += 1,
            Err(err) => errors.push(format!("{}: {err}", path.to_string_lossy())),
        }
    }
    (deleted, errors)
}

pub fn undo_trash(item: &TrashedItem) -> Result<(), String> {
    if fs::symlink_metadata(&item.original).is_ok() {
        return Err(format!(
            "{} already exists",
            item.original.to_string_lossy()
        ));
    }
    if let Some(parent) = item.original.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    move_path(&item.trashed, &item.original)?;
    let _ = fs::remove_file(&item.info);
    Ok(())
}

pub fn copy_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(src).map_err(|err| err.to_string())?;
    if meta.file_type().is_symlink() {
        let target = fs::read_link(src).map_err(|err| err.to_string())?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, dst).map_err(|err| err.to_string())?;
        return Ok(());
    }
    if meta.is_dir() {
        fs::create_dir_all(dst).map_err(|err| err.to_string())?;
        for item in fs::read_dir(src).map_err(|err| err.to_string())? {
            let item = item.map_err(|err| err.to_string())?;
            copy_recursive(&item.path(), &dst.join(item.file_name()))?;
        }
        let _ = fs::set_permissions(dst, meta.permissions());
        Ok(())
    } else {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        fs::copy(src, dst).map_err(|err| err.to_string())?;
        let _ = fs::set_permissions(dst, meta.permissions());
        Ok(())
    }
}

pub fn remove_path(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path).map_err(|err| err.to_string()),
        Ok(_) => fs::remove_file(path).map_err(|err| err.to_string()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.to_string()),
    }
}

pub fn move_path(src: &Path, dst: &Path) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    match fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(err) if err.raw_os_error() == Some(18) => {
            copy_recursive(src, dst)?;
            if let Err(remove_err) = remove_path(src) {
                let _ = remove_path(dst);
                return Err(remove_err);
            }
            Ok(())
        }
        Err(err) => Err(err.to_string()),
    }
}

pub fn unique_destination(dir: &Path, name: &str) -> PathBuf {
    let direct = dir.join(name);
    if fs::symlink_metadata(&direct).is_err() {
        return direct;
    }
    let (stem, suffix) = match name.rfind('.') {
        Some(dot) if dot > 0 => (&name[..dot], &name[dot..]),
        _ => (name, ""),
    };
    let mut counter = 2usize;
    loop {
        let candidate = dir.join(format!("{stem} ({counter}){suffix}"));
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
        counter += 1;
        if counter > 10_000 {
            return candidate;
        }
    }
}

pub fn free_folder_name(dir: &Path, base: &str) -> String {
    if fs::symlink_metadata(dir.join(base)).is_err() {
        return base.to_owned();
    }
    let mut counter = 2usize;
    loop {
        let candidate = format!("{base} {counter}");
        if fs::symlink_metadata(dir.join(&candidate)).is_err() {
            return candidate;
        }
        counter += 1;
        if counter > 10_000 {
            return candidate;
        }
    }
}

pub fn metadata_rows(path: &Path) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    let link_meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) => {
            rows.push(("Error".into(), err.to_string()));
            return rows;
        }
    };
    let meta = fs::metadata(path).ok();
    let is_symlink = link_meta.file_type().is_symlink();
    let is_dir = meta.as_ref().is_some_and(|meta| meta.is_dir());
    rows.push((
        "Name".into(),
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned()),
    ));
    rows.push(("Path".into(), path.to_string_lossy().into_owned()));
    let kind = if is_dir {
        "Folder".to_owned()
    } else {
        let entry = Entry {
            path: path.to_path_buf(),
            name: String::new(),
            folder: false,
            bytes: 0,
            size: String::new(),
            modified: None,
            modified_text: String::new(),
            symlink: is_symlink,
        };
        kind_label(category(&entry)).to_owned()
    };
    rows.push(("Kind".into(), kind));
    if let Some(meta) = &meta {
        if is_dir {
            let mut files = 0usize;
            let mut dirs = 0usize;
            if let Ok(read) = fs::read_dir(path) {
                for item in read.take(4097).flatten() {
                    match item.file_type() {
                        Ok(kind) if kind.is_dir() => dirs += 1,
                        Ok(_) => files += 1,
                        Err(_) => {}
                    }
                }
            }
            let total = files + dirs;
            let mut text = if total == 0 {
                "Empty".to_owned()
            } else if files > 0 && dirs > 0 {
                format!("{dirs} folders, {files} files")
            } else if dirs > 0 {
                format!("{dirs} folder{}", if dirs == 1 { "" } else { "s" })
            } else {
                format!("{files} file{}", if files == 1 { "" } else { "s" })
            };
            if total > 4096 {
                text.push_str(" or more");
            }
            rows.push(("Contains".into(), text));
        } else {
            rows.push((
                "Size".into(),
                format!(
                    "{} ({bytes} bytes)",
                    format_size(meta.len()),
                    bytes = meta.len()
                ),
            ));
        }
        let modified = meta
            .modified()
            .ok()
            .map(format_modified)
            .unwrap_or_default();
        if !modified.is_empty() {
            rows.push(("Modified".into(), modified));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            rows.push((
                "Permissions".into(),
                format!("{:04o}", meta.permissions().mode() & 0o7777),
            ));
        }
    }
    if is_symlink {
        if let Ok(target) = fs::read_link(path) {
            rows.push(("Link target".into(), target.to_string_lossy().into_owned()));
        }
    }
    rows
}

#[derive(Clone)]
pub struct PreviewData {
    pub is_dir: bool,
    pub asset: Option<Arc<IconAsset>>,
    pub image_dims: Option<(u32, u32)>,
    pub text: Option<String>,
    pub folder_counts: Option<(usize, usize, bool)>,
    pub error: Option<String>,
}

impl Default for PreviewData {
    fn default() -> Self {
        Self {
            is_dir: false,
            asset: None,
            image_dims: None,
            text: None,
            folder_counts: None,
            error: None,
        }
    }
}

fn read_bounded(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn looks_like_text(bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.iter().take(4096).any(|&byte| byte == 0) {
        return false;
    }
    let sample = &bytes[..bytes.len().min(4096)];
    let printable = sample
        .iter()
        .filter(|&&byte| {
            byte == b'\n'
                || byte == b'\r'
                || byte == b'\t'
                || (0x20..0x7f).contains(&byte)
                || byte >= 0x80
        })
        .count();
    printable * 100 >= sample.len() * 90
}

pub fn load_preview(path: &Path, is_dir: bool) -> PreviewData {
    if is_dir {
        let mut files = 0usize;
        let mut dirs = 0usize;
        let mut more = false;
        match fs::read_dir(path) {
            Ok(read) => {
                for item in read {
                    if files + dirs >= 4096 {
                        more = true;
                        break;
                    }
                    match item.and_then(|item| item.file_type()) {
                        Ok(kind) if kind.is_dir() => dirs += 1,
                        Ok(_) => files += 1,
                        Err(_) => {}
                    }
                }
            }
            Err(err) => {
                return PreviewData {
                    is_dir: true,
                    error: Some(err.to_string()),
                    ..PreviewData::default()
                };
            }
        }
        return PreviewData {
            is_dir: true,
            folder_counts: Some((files, dirs, more)),
            ..PreviewData::default()
        };
    }
    let meta = match fs::metadata(path) {
        Ok(meta) => meta,
        Err(err) => {
            return PreviewData {
                error: Some(err.to_string()),
                ..PreviewData::default()
            };
        }
    };
    if !meta.is_file() {
        return PreviewData::default();
    }
    let ext = extension_lower(path);
    let entry_stub = Entry {
        path: path.to_path_buf(),
        name: String::new(),
        folder: false,
        bytes: meta.len(),
        size: String::new(),
        modified: None,
        modified_text: String::new(),
        symlink: false,
    };
    let cat = category(&entry_stub);
    if ext == "svg" {
        if meta.len() > 8 * 1024 * 1024 {
            return PreviewData {
                error: Some("SVG is too large to preview".into()),
                ..PreviewData::default()
            };
        }
        return match read_bounded(path, 8 * 1024 * 1024) {
            Ok(bytes) => match glint::icons::decode_svg_asset(&bytes, 512) {
                Some(asset) => PreviewData {
                    asset: Some(Arc::new(asset)),
                    ..PreviewData::default()
                },
                None => PreviewData {
                    error: Some("Could not render SVG preview".into()),
                    ..PreviewData::default()
                },
            },
            Err(err) => PreviewData {
                error: Some(err.to_string()),
                ..PreviewData::default()
            },
        };
    }
    if matches!(ext.as_str(), "png" | "jpg" | "jpeg") {
        if meta.len() > 16 * 1024 * 1024 {
            return PreviewData {
                error: Some("Image is too large to preview".into()),
                ..PreviewData::default()
            };
        }
        match read_bounded(path, 16 * 1024 * 1024) {
            Ok(bytes) => {
                let dims = image::ImageReader::new(std::io::Cursor::new(&bytes))
                    .with_guessed_format()
                    .ok()
                    .and_then(|reader| reader.into_dimensions().ok());
                match IconAsset::from_encoded_raster(&bytes, 512) {
                    Ok(asset) => PreviewData {
                        asset: Some(Arc::new(asset)),
                        image_dims: dims,
                        ..PreviewData::default()
                    },
                    Err(err) => PreviewData {
                        error: Some(err),
                        ..PreviewData::default()
                    },
                }
            }
            Err(err) => PreviewData {
                error: Some(err.to_string()),
                ..PreviewData::default()
            },
        }
    } else if cat == Category::Text {
        match read_bounded(path, 8192) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes).into_owned();
                PreviewData {
                    text: Some(text),
                    ..PreviewData::default()
                }
            }
            Err(err) => PreviewData {
                error: Some(err.to_string()),
                ..PreviewData::default()
            },
        }
    } else if cat == Category::Other {
        match read_bounded(path, 8192) {
            Ok(bytes) if looks_like_text(&bytes) => PreviewData {
                text: Some(String::from_utf8_lossy(&bytes).into_owned()),
                ..PreviewData::default()
            },
            _ => PreviewData::default(),
        }
    } else {
        PreviewData::default()
    }
}

pub fn parse_bookmarks(text: &str) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let Some(uri) = parts.next() else { continue };
        let Some(path) = uri_to_path(uri) else {
            continue;
        };
        let label = parts
            .next()
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        if !out.iter().any(|(_, existing)| existing == &path) {
            out.push((label, path));
        }
    }
    out
}

pub fn load_bookmarks(home: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for relative in [".config/gtk-3.0/bookmarks", ".config/gtk-4.0/bookmarks"] {
        if let Ok(text) = fs::read_to_string(home.join(relative)) {
            for (label, path) in parse_bookmarks(&text) {
                if path.exists() && !out.iter().any(|(_, existing)| existing == &path) {
                    out.push((label, path));
                }
            }
        }
    }
    out
}

/// Removes one bookmark from both GTK bookmark files, preserving
/// every other line verbatim. True when a line was dropped.
pub fn remove_bookmark(home: &Path, path: &Path) -> bool {
    let canonical = fs::canonicalize(path).ok();
    let same = |candidate: &Path| -> bool {
        candidate == path
            || (canonical.is_some()
                && fs::canonicalize(candidate).ok().as_ref() == canonical.as_ref())
    };
    let mut removed = false;
    for relative in [".config/gtk-3.0/bookmarks", ".config/gtk-4.0/bookmarks"] {
        let file = home.join(relative);
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        let mut kept: Vec<&str> = Vec::new();
        let mut dropped = false;
        for line in text.lines() {
            let uri = line.split_whitespace().next().unwrap_or("");
            match uri_to_path(uri) {
                Some(candidate) if same(&candidate) => {
                    dropped = true;
                }
                _ => kept.push(line),
            }
        }
        if dropped {
            removed = true;
            let mut out = kept.join("\n");
            if !out.is_empty() {
                out.push('\n');
            }
            let _ = fs::write(&file, out);
        }
    }
    removed
}

fn unescape_mount_field(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\' && index + 3 < bytes.len() {
            let digits = &bytes[index + 1..index + 4];
            if digits.iter().all(|byte| (b'0'..=b'7').contains(byte)) {
                if let Ok(value) = std::str::from_utf8(digits)
                    .ok()
                    .and_then(|digits| u8::from_str_radix(digits, 8).ok())
                    .ok_or(())
                {
                    out.push(value);
                    index += 4;
                    continue;
                }
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_physical_fs(fstype: &str) -> bool {
    matches!(
        fstype,
        "ext2"
            | "ext3"
            | "ext4"
            | "btrfs"
            | "xfs"
            | "vfat"
            | "exfat"
            | "ntfs"
            | "ntfs3"
            | "fuseblk"
            | "f2fs"
            | "zfs"
            | "hfsplus"
            | "ufs"
    )
}

fn is_network_fs(fstype: &str) -> bool {
    matches!(
        fstype,
        "nfs" | "nfs4" | "cifs" | "smb3" | "fuse.sshfs" | "fuse.rclone" | "9p"
    )
}

pub fn parse_mounts(text: &str) -> (Vec<(String, PathBuf)>, Vec<(String, PathBuf)>) {
    let mut local: Vec<(String, PathBuf)> = Vec::new();
    let mut remote: Vec<(String, PathBuf)> = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 3 {
            continue;
        }
        let device = unescape_mount_field(fields[0]);
        let mountpoint = PathBuf::from(unescape_mount_field(fields[1]));
        let fstype = fields[2];
        if is_network_fs(fstype) {
            let label = if device.starts_with('/') {
                path_title(&mountpoint, Path::new(""))
            } else {
                device.clone()
            };
            if !remote.iter().any(|(_, existing)| existing == &mountpoint) {
                remote.push((label, mountpoint));
            }
            continue;
        }
        if !is_physical_fs(fstype) || mountpoint == Path::new("/") {
            continue;
        }
        let text = mountpoint.to_string_lossy();
        let interesting = text.starts_with("/media")
            || text.starts_with("/mnt")
            || text.starts_with("/run/media")
            || text.starts_with("/boot");
        if !interesting {
            continue;
        }
        let label = mountpoint
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("Drive ({fstype})"));
        if !local.iter().any(|(_, existing)| existing == &mountpoint) {
            local.push((label, mountpoint));
        }
    }
    (local, remote)
}

pub fn load_mounts() -> (Vec<(String, PathBuf)>, Vec<(String, PathBuf)>) {
    let text = fs::read_to_string("/proc/mounts").unwrap_or_default();
    let (local, mut remote) = parse_mounts(&text);
    if let Some(runtime) = env::var_os("XDG_RUNTIME_DIR") {
        let gvfs = PathBuf::from(runtime).join("gvfs");
        if let Ok(read) = fs::read_dir(&gvfs) {
            for item in read.flatten() {
                let path = item.path();
                if path.is_dir() {
                    let name = item.file_name().to_string_lossy().into_owned();
                    let label = name
                        .split_once(':')
                        .map(|(_, rest)| rest.replace(',', " · "))
                        .filter(|label| !label.is_empty())
                        .unwrap_or(name);
                    if !remote.iter().any(|(_, existing)| existing == &path) {
                        remote.push((label, path));
                    }
                }
            }
        }
    }
    (local, remote)
}

fn char_width_factor(ch: char) -> f32 {
    // Tuned to the bundled Google Sans Flex (matches the shell's
    // `full_text_width` factors): the previous generic factors
    // under-measured by ~5%, visibly off-centring icon+label groups.
    match ch {
        ' ' => 0.28,
        'i' | 'l' | 'I' | '!' | '.' | ',' | ':' | ';' | '|' | '\'' | '`' => 0.28,
        'm' | 'w' | 'M' | 'W' => 0.82,
        'f' | 't' | 'r' | 'j' => 0.36,
        '°' => 0.36,
        c if c.is_ascii_digit() => 0.62,
        c if c.is_uppercase() => 0.67,
        c if c.is_ascii() => 0.54,
        _ => 0.72,
    }
}

pub fn ellipsize(text: &str, max_width: f32, size: f32) -> String {
    if max_width <= 0.0 {
        return String::new();
    }
    if text_width_estimate(text, size) <= max_width {
        return text.to_owned();
    }
    let ellipsis = '…';
    let ellipsis_width = text_width_estimate("…", size);
    let mut out = String::new();
    let mut width = 0.0;
    for ch in text.chars() {
        let width_ch = char_width_factor(ch) * size;
        if width + width_ch + ellipsis_width > max_width {
            break;
        }
        out.push(ch);
        width += width_ch;
    }
    if out.is_empty() && max_width >= ellipsis_width {
        out.push(ellipsis);
    } else if !out.is_empty() {
        out.push(ellipsis);
    }
    out
}

#[allow(dead_code)]
pub fn ellipsize_left(text: &str, max_width: f32, size: f32) -> String {
    if max_width <= 0.0 {
        return String::new();
    }
    if text_width_estimate(text, size) <= max_width {
        return text.to_owned();
    }
    let ellipsis_width = text_width_estimate("…", size);
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.remove(0);
        let candidate: String = chars.iter().collect();
        if ellipsis_width + text_width_estimate(&candidate, size) <= max_width {
            return format!("…{candidate}");
        }
    }
    "…".into()
}

pub fn text_width_estimate(text: &str, size: f32) -> f32 {
    text.chars().map(|ch| char_width_factor(ch) * size).sum()
}

pub fn wrap_text(text: &str, max_width: f32, size: f32, max_lines: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut current = String::new();
        for word in paragraph.split_whitespace() {
            let candidate = if current.is_empty() {
                word.to_owned()
            } else {
                format!("{current} {word}")
            };
            if text_width_estimate(&candidate, size) <= max_width {
                current = candidate;
            } else {
                if !current.is_empty() {
                    lines.push(std::mem::take(&mut current));
                    if lines.len() >= max_lines {
                        return lines;
                    }
                }
                current = ellipsize(word, max_width, size);
            }
        }
        if lines.len() < max_lines {
            lines.push(current);
        } else {
            break;
        }
    }
    lines
}

/// Monospace advance used for preview wrapping: every cell (after tab
/// expansion) is 0.6em wide, matching the drawn Mono face closely enough
/// that wrapped lines stay inside their budget.
pub const MONO_ADVANCE_EM: f32 = 0.6;

/// Columns a tab advances to in [`wrap_mono_text`].
pub const MONO_TAB_WIDTH: usize = 4;

/// Wrap text for the monospace preview: tabs expand to the next
/// [`MONO_TAB_WIDTH`]-column stop, then each source line wraps anywhere
/// (Lumen-style) so no emitted line exceeds `max_width` at
/// [`MONO_ADVANCE_EM`] per cell. Blank source lines stay blank. Output is
/// capped at `max_lines` lines with no ellipsis.
pub fn wrap_mono_text(text: &str, max_width: f32, size: f32, max_lines: usize) -> Vec<String> {
    if max_lines == 0 || max_width <= 0.0 || size <= 0.0 {
        return Vec::new();
    }
    let advance = MONO_ADVANCE_EM * size;
    let mut cols = ((max_width / advance).floor() as usize).min(1_000_000);
    // Correct float rounding at exact-fit boundaries.
    while cols > 0 && cols as f32 * advance > max_width {
        cols -= 1;
    }
    while cols < 1_000_000 && (cols + 1) as f32 * advance <= max_width {
        cols += 1;
    }
    if cols == 0 {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    for source in text.lines() {
        if out.len() >= max_lines {
            break;
        }
        // Expand tabs against the current column, then chunk the
        // expanded line into cells-wide pieces. An empty source line
        // yields one empty output line; an exactly-full final chunk
        // yields no trailing empty line.
        let mut current = String::new();
        let mut col = 0usize;
        let emit = |current: &mut String, out: &mut Vec<String>| {
            out.push(std::mem::take(current));
        };
        for ch in source.chars() {
            let width = if ch == '\t' {
                MONO_TAB_WIDTH - (col % MONO_TAB_WIDTH)
            } else {
                1
            };
            for _ in 0..width {
                if col >= cols {
                    emit(&mut current, &mut out);
                    col = 0;
                    if out.len() >= max_lines {
                        return out;
                    }
                }
                current.push(if ch == '\t' { ' ' } else { ch });
                col += 1;
            }
        }
        if current.is_empty() && col == 0 {
            out.push(String::new());
        } else if col > 0 {
            emit(&mut current, &mut out);
        }
    }
    out.truncate(max_lines);
    out
}

/// Centred icon+label pill geometry (the Unlock/Retry error-card button).
///
/// `content_w = icon_w + gap + text_w`; the pill is
/// `max(content_w + 2·pad, min_w)` wide, and the icon+label group is
/// centred in it: the icon is centred in its slot and the text starts
/// right after the gap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PillGeometry {
    /// Pill width.
    pub btn_w: f32,
    /// Icon + gap + text width.
    pub content_w: f32,
    /// Absolute x of the icon's centre (for a centre-anchored icon draw).
    pub icon_cx: f32,
    /// Absolute x where the label text starts.
    pub text_x: f32,
}

pub fn pill_geometry(
    cx: f32,
    icon_w: f32,
    gap: f32,
    text_w: f32,
    pad: f32,
    min_w: f32,
) -> PillGeometry {
    let icon_w = icon_w.max(0.0);
    let gap = gap.max(0.0);
    let text_w = text_w.max(0.0);
    let pad = pad.max(0.0);
    let min_w = min_w.max(0.0);
    let content_w = icon_w + gap + text_w;
    let btn_w = (content_w + 2.0 * pad).max(min_w);
    let group_x = cx - content_w * 0.5;
    PillGeometry {
        btn_w,
        content_w,
        icon_cx: group_x + icon_w * 0.5,
        text_x: group_x + icon_w + gap,
    }
}

pub fn write_system_clipboard(paths: &[PathBuf], cut: bool) {
    if paths.is_empty() {
        return;
    }
    let uri_list = paths
        .iter()
        .map(|path| path_to_uri(path))
        .collect::<Vec<_>>()
        .join("\r\n");
    let text = if cut { uri_list } else { uri_list.clone() };
    atomical::io_pool().submit(move || {
        let Ok(mut child) = Command::new("wl-copy")
            .arg("--type")
            .arg("text/uri-list")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            let _ = stdin.write_all(text.as_bytes());
        }
        let _ = child.wait();
    });
}

pub fn read_system_clipboard() -> Vec<PathBuf> {
    for args in [
        &[
            "--signal=KILL",
            "0.5",
            "wl-paste",
            "--no-newline",
            "--type",
            "text/uri-list",
        ][..],
        &["--signal=KILL", "0.5", "wl-paste", "--no-newline"][..],
    ] {
        let Ok(output) = Command::new("timeout")
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        else {
            break;
        };
        if !output.status.success() || output.stdout.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let paths = parse_uri_list(&text);
        if !paths.is_empty() {
            return paths;
        }
    }
    Vec::new()
}

/// Files preferences persisted in Bwliss `preferences.json` under `files*` keys.
#[derive(Clone, Debug, PartialEq)]
pub struct FilesPrefs {
    pub grid: bool,
    pub icon_size: f32,
    pub sort_key: SortKey,
    pub sort_desc: bool,
    pub hidden: bool,
    pub sidebar: bool,
    pub preview: bool,
    pub single_click: bool,
}

impl Default for FilesPrefs {
    fn default() -> Self {
        Self {
            grid: false,
            icon_size: 64.0,
            sort_key: SortKey::Name,
            sort_desc: false,
            hidden: false,
            sidebar: true,
            preview: true,
            single_click: false,
        }
    }
}

impl FilesPrefs {
    pub fn from_preferences(prefs: &Preferences) -> Self {
        let extra = &prefs.extra;
        let mut out = Self::default();
        if let Some(Value::String(view)) = extra.get("filesView") {
            out.grid = view.eq_ignore_ascii_case("grid");
        } else if let Some(Value::Bool(grid)) = extra.get("filesGrid") {
            out.grid = *grid;
        }
        if let Some(Value::Number(size)) = extra.get("filesIconSize") {
            if let Some(size) = size.as_f64() {
                out.icon_size = (size as f32).clamp(32.0, 192.0);
            }
        }
        if let Some(Value::String(key)) = extra.get("filesSortKey") {
            out.sort_key = SortKey::from_str(key);
        }
        if let Some(Value::Bool(desc)) = extra.get("filesSortDesc") {
            out.sort_desc = *desc;
        }
        if let Some(Value::Bool(hidden)) = extra.get("filesHidden") {
            out.hidden = *hidden;
        }
        if let Some(Value::Bool(sidebar)) = extra.get("filesSidebar") {
            out.sidebar = *sidebar;
        }
        if let Some(Value::Bool(preview)) = extra.get("filesPreview") {
            out.preview = *preview;
        }
        if let Some(Value::Bool(single)) = extra.get("filesSingleClick") {
            out.single_click = *single;
        }
        out
    }

    pub fn save(&self) -> Result<(), String> {
        let mut prefs = Preferences::load().map_err(|err| err.to_string())?;
        prefs.extra.insert(
            "filesView".into(),
            json!(if self.grid { "grid" } else { "list" }),
        );
        prefs
            .extra
            .insert("filesIconSize".into(), json!(self.icon_size));
        prefs
            .extra
            .insert("filesSortKey".into(), json!(self.sort_key.as_str()));
        prefs
            .extra
            .insert("filesSortDesc".into(), json!(self.sort_desc));
        prefs.extra.insert("filesHidden".into(), json!(self.hidden));
        prefs
            .extra
            .insert("filesSidebar".into(), json!(self.sidebar));
        prefs
            .extra
            .insert("filesPreview".into(), json!(self.preview));
        prefs
            .extra
            .insert("filesSingleClick".into(), json!(self.single_click));
        prefs.save().map_err(|err| err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_dir(name: &str) -> PathBuf {
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "bwliss-files-ops-{name}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn lists_folders_first_without_losing_the_original_filename() {
        let root = temp_dir("list");
        fs::create_dir(root.join("Z")).unwrap();
        fs::write(root.join("a\nb"), b"example").unwrap();
        let entries = read_folder(&root).unwrap();
        fs::remove_dir_all(&root).unwrap();
        assert!(entries[0].folder);
        assert_eq!(entries[1].name, "a b");
        assert_eq!(entries[1].path, root.join("a\nb"));
        assert!(read_folder(&root).is_err());
    }

    #[test]
    fn sorting_and_filtering_keep_folders_first() {
        let root = temp_dir("sort");
        fs::create_dir(root.join("bdir")).unwrap();
        fs::write(root.join("z.txt"), b"12345").unwrap();
        fs::write(root.join("a.png"), b"1").unwrap();
        let entries = read_folder(&root).unwrap();
        let mut shown: Vec<usize> = (0..entries.len()).collect();
        sort_shown(&mut shown, &entries, SortKey::Size, false);
        assert!(entries[shown[0]].folder);
        assert_eq!(entries[shown[1]].name, "a.png");
        assert_eq!(entries[shown[2]].name, "z.txt");
        sort_shown(&mut shown, &entries, SortKey::Name, false);
        assert_eq!(entries[shown[1]].name, "a.png");
        assert_eq!(entries[shown[2]].name, "z.txt");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn trash_roundtrip_restores_the_original_path() {
        let root = temp_dir("trash");
        let data = root.join("data");
        let file = root.join("hello world.txt");
        fs::write(&file, b"hi").unwrap();
        let item = move_to_trash_in(&file, &data).unwrap();
        assert!(!file.exists());
        assert!(item.trashed.exists());
        assert!(item.info.exists());
        let info = fs::read_to_string(&item.info).unwrap();
        assert!(info.contains("Path="));
        assert!(info.contains("DeletionDate="));
        undo_trash(&item).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"hi");
        assert!(!item.trashed.exists());
        assert!(!item.info.exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn trash_listing_restore_delete_and_empty() {
        let root = temp_dir("trash-list");
        let data = root.join("data");
        let a = root.join("a.txt");
        let b = root.join("sub/b.txt");
        fs::create_dir_all(b.parent().unwrap()).unwrap();
        fs::write(&a, b"a").unwrap();
        fs::write(&b, b"b").unwrap();
        move_to_trash_in(&a, &data).unwrap();
        move_to_trash_in(&b, &data).unwrap();
        // a second file with the same name gets a distinct payload
        fs::write(&a, b"a2").unwrap();
        move_to_trash_in(&a, &data).unwrap();

        let records = list_trash_in(&data);
        assert_eq!(records.len(), 3);
        assert_eq!(trash_count_in(&data), 3);
        assert!(records.iter().all(|r| r.has_info));
        let entries = read_trash_entries_in(&data);
        assert_eq!(entries.len(), 3);
        assert!(entries
            .iter()
            .all(|e| e.name == "a.txt" || e.name == "b.txt"));
        assert!(entries.iter().all(|e| e.modified.is_some()));

        // restore refuses to overwrite an existing destination
        fs::write(&a, b"blocker").unwrap();
        let rec_a = records.iter().find(|r| r.original == a).unwrap().clone();
        assert!(restore_trash_record_in(&rec_a, &data).is_err());
        fs::remove_file(&a).unwrap();
        let restored = restore_trash_record_in(&rec_a, &data).unwrap();
        assert_eq!(restored, a);
        assert_eq!(fs::read(&a).unwrap(), b"a2");
        assert_eq!(trash_count_in(&data), 2);

        // permanent delete of one record, then empty the rest
        let rec_b = list_trash_in(&data)
            .into_iter()
            .find(|r| r.original == b)
            .unwrap();
        delete_trash_record_in(&rec_b, &data).unwrap();
        assert!(!rec_b.trashed.exists());
        assert_eq!(empty_trash_in(&data).unwrap(), 1);
        assert_eq!(trash_count_in(&data), 0);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn trash_orphans_and_tampered_records_are_safe() {
        let root = temp_dir("trash-orphan");
        let data = root.join("data");
        let files = data.join("Trash/files");
        let info = data.join("Trash/info");
        fs::create_dir_all(&files).unwrap();
        fs::create_dir_all(&info).unwrap();
        // payload with no info record: listed, deletable, not restorable
        fs::write(files.join("lonely.txt"), b"x").unwrap();
        // info record pointing back into the Trash: restore must refuse
        fs::write(files.join("loop"), b"y").unwrap();
        fs::write(
            info.join("loop.trashinfo"),
            format!(
                "[Trash Info]\nPath={}\nDeletionDate=2026-01-02T03:04:05\n",
                percent_encode_path(&files.join("loop"))
            ),
        )
        .unwrap();
        let records = list_trash_in(&data);
        assert_eq!(records.len(), 2);
        let lonely = records.iter().find(|r| r.name == "lonely.txt").unwrap();
        assert!(!lonely.has_info);
        assert!(restore_trash_record_in(lonely, &data).is_err());
        let looped = records.iter().find(|r| r.name == "loop").unwrap();
        assert!(!looped.has_info);
        assert!(restore_trash_record_in(looped, &data).is_err());
        // permanent delete still works for both
        assert_eq!(empty_trash_in(&data).unwrap(), 2);
        assert_eq!(trash_count_in(&data), 0);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn deletion_date_parses_and_roundtrips() {
        let now = parse_deletion_date("2026-12-24T15:04:05").unwrap();
        assert_eq!(format_modified(now), "2026-12-24 15:04");
        assert_eq!(
            parse_deletion_date(&format!(
                "{}:00",
                format_modified(now).replacen(' ', "T", 1)
            )),
            Some(now - std::time::Duration::from_secs(5))
        );
        assert!(parse_deletion_date("2026-13-01T00:00:00").is_none());
        assert!(parse_deletion_date("garbage").is_none());
        assert!(parse_deletion_date("2026-01-01").is_none());
    }

    #[test]
    fn permanent_delete_refuses_the_root() {
        let (deleted, errors) = delete_permanently(&[PathBuf::from("/")]);
        assert_eq!(deleted, 0);
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn copy_move_and_unique_names() {
        let root = temp_dir("transfer");
        let src_dir = root.join("src");
        let dst_dir = root.join("dst");
        fs::create_dir(&src_dir).unwrap();
        fs::create_dir(&dst_dir).unwrap();
        fs::write(src_dir.join("one.txt"), b"one").unwrap();
        fs::create_dir(src_dir.join("sub")).unwrap();
        fs::write(src_dir.join("sub/two.txt"), b"two").unwrap();
        copy_recursive(&src_dir, &dst_dir.join("copy")).unwrap();
        assert_eq!(fs::read(dst_dir.join("copy/sub/two.txt")).unwrap(), b"two");
        let unique = unique_destination(&dst_dir, "copy");
        assert_eq!(unique, dst_dir.join("copy (2)"));
        move_path(&src_dir.join("one.txt"), &dst_dir.join("one.txt")).unwrap();
        assert!(dst_dir.join("one.txt").exists());
        assert!(!src_dir.join("one.txt").exists());
        remove_path(&dst_dir.join("copy")).unwrap();
        assert!(!dst_dir.join("copy").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn paths_uris_times_and_ellipsis() {
        assert_eq!(percent_decode("/a/My%20File%2Fb"), "/a/My File/b");
        assert_eq!(
            path_to_uri(Path::new("/home/u/My File.txt")),
            "file:///home/u/My%20File.txt"
        );
        assert_eq!(
            parse_uri_list("file:///tmp/a%20b\n# comment\n/tmp/c\n"),
            vec![PathBuf::from("/tmp/a b"), PathBuf::from("/tmp/c")]
        );
        assert_eq!(
            format_modified(UNIX_EPOCH + std::time::Duration::from_secs(0)),
            "1970-01-01 00:00"
        );
        assert_eq!(format_size(0), "0.0 B");
        assert_eq!(format_size(2048), "2.0 KiB");
        let clipped = ellipsize("a long file name that will not fit", 60.0, 14.0);
        assert!(clipped.ends_with('…'));
        assert!(text_width_estimate(&clipped, 14.0) <= 62.0);
        let bookmarks = parse_bookmarks("file:///tmp/My%20Docs My Docs\n/tmp/raw Raw\n");
        assert_eq!(
            bookmarks[0],
            ("My Docs".into(), PathBuf::from("/tmp/My Docs"))
        );
        assert_eq!(bookmarks[1].0, "Raw");
        // Removing a bookmark drops only its line, in both GTK files.
        let root = std::env::temp_dir().join(format!("bwliss-bookmarks-{}", std::process::id()));
        let cfg = root.join(".config/gtk-3.0");
        fs::create_dir_all(&cfg).unwrap();
        let keep = "file:///tmp/keep Keep\n";
        fs::write(
            cfg.join("bookmarks"),
            "file:///tmp/My%20Docs My Docs\n/tmp/raw Raw\n",
        )
        .unwrap();
        let cfg4 = root.join(".config/gtk-4.0");
        fs::create_dir_all(&cfg4).unwrap();
        fs::write(cfg4.join("bookmarks"), "file:///tmp/keep Keep\n").unwrap();
        assert!(remove_bookmark(&root, Path::new("/tmp/raw")));
        assert_eq!(
            fs::read_to_string(cfg.join("bookmarks")).unwrap(),
            "file:///tmp/My%20Docs My Docs\n"
        );
        assert_eq!(fs::read_to_string(cfg4.join("bookmarks")).unwrap(), keep);
        assert!(!remove_bookmark(&root, Path::new("/tmp/raw")));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn prefixes_and_preferences_roundtrip_values() {
        let prefs = Preferences {
            extra: [
                ("filesView".to_owned(), json!("grid")),
                ("filesIconSize".to_owned(), json!(96)),
                ("filesSortKey".to_owned(), json!("size")),
                ("filesSortDesc".to_owned(), json!(true)),
                ("filesHidden".to_owned(), json!(true)),
                ("filesSidebar".to_owned(), json!(false)),
                ("filesPreview".to_owned(), json!(false)),
            ]
            .into_iter()
            .collect(),
            ..Preferences::default()
        };
        let parsed = FilesPrefs::from_preferences(&prefs);
        assert!(parsed.grid);
        assert_eq!(parsed.icon_size, 96.0);
        assert_eq!(parsed.sort_key, SortKey::Size);
        assert!(parsed.sort_desc);
        assert!(parsed.hidden);
        assert!(!parsed.sidebar);
        assert!(!parsed.preview);
    }

    #[test]
    fn mount_parsing_separates_local_and_network_shares() {
        let (local, remote) = parse_mounts(
            "/dev/sda1 / ext4 rw 0 0\n/dev/sdb1 /media/My\\040Drive vfat rw 0 0\nserver:/share /mnt/share nfs rw 0 0\nproc /proc proc rw 0 0\n",
        );
        assert_eq!(local.len(), 1);
        assert_eq!(local[0].1, PathBuf::from("/media/My Drive"));
        assert_eq!(remote.len(), 1);
        assert_eq!(remote[0].1, PathBuf::from("/mnt/share"));
    }

    #[test]
    fn passwd_owner_and_admin_json_roundtrip() {
        let sample =
            "root:x:0:0:root:/root:/bin/bash\nmiles:x:1000:1000:miles:/home/miles:/bin/zsh\n";
        assert_eq!(parse_passwd_owner(sample, 0).as_deref(), Some("root"));
        assert_eq!(parse_passwd_owner(sample, 1000).as_deref(), Some("miles"));
        assert_eq!(parse_passwd_owner(sample, 9999), None);

        let dir = Path::new("/root");
        let original = vec![
            Entry {
                path: dir.join("secret"),
                name: "secret".into(),
                folder: true,
                bytes: 0,
                size: String::new(),
                modified: Some(UNIX_EPOCH + std::time::Duration::from_secs(100)),
                modified_text: format_modified(UNIX_EPOCH + std::time::Duration::from_secs(100)),
                symlink: false,
            },
            Entry {
                path: dir.join("a\nb.txt"),
                name: "a b.txt".into(),
                folder: false,
                bytes: 2048,
                size: format_size(2048),
                modified: Some(UNIX_EPOCH + std::time::Duration::from_secs(200)),
                modified_text: format_modified(UNIX_EPOCH + std::time::Duration::from_secs(200)),
                symlink: true,
            },
        ];
        let encoded = entries_to_json(&original);
        let decoded = entries_from_json(dir, &encoded).unwrap();
        assert_eq!(decoded.len(), 2);
        assert!(decoded[0].folder);
        assert_eq!(decoded[0].path, dir.join("secret"));
        assert_eq!(decoded[1].name, "a b.txt");
        assert_eq!(decoded[1].path, dir.join("a\nb.txt"));
        assert_eq!(decoded[1].size, "2.0 KiB");
        assert!(decoded[1].symlink);
    }

    #[test]
    fn admin_failure_classifies_cancel_missing_agent_and_other() {
        // 126: user dismissed the dialog, whatever pkexec printed.
        assert_eq!(
            classify_admin_failure(Some(126), ""),
            AdminFailure::Cancelled
        );
        assert_eq!(
            classify_admin_failure(Some(126), "polkit-agent-helper: dismissed"),
            AdminFailure::Cancelled
        );
        assert_eq!(
            AdminFailure::Cancelled.message(),
            "Authentication was cancelled."
        );
        // 127: authorization could not be obtained — never raw stderr.
        assert_eq!(classify_admin_failure(Some(127), ""), AdminFailure::NoAgent);
        assert_eq!(
            classify_admin_failure(Some(127), "Authentication failed"),
            AdminFailure::NoAgent
        );
        // Textual fallback / ENXIO at any other code: friendly message,
        // and the raw /dev/tty text must not leak through.
        for stderr in [
            "Error opening terminal: /dev/tty: No such device or address",
            "polkit-agent-helper-1: /dev/tty: No such device or address",
            "No such device or address",
            "No authentication agent is available",
        ] {
            let failure = classify_admin_failure(Some(1), stderr);
            assert_eq!(failure, AdminFailure::NoAgent, "stderr: {stderr}");
            assert!(
                !failure.message().contains("/dev/tty"),
                "raw tty text leaked: {stderr}"
            );
            assert_eq!(
                failure.message(),
                "No authentication agent is available — start Bwliss and try again"
            );
        }
        // Unrelated failures keep their stderr; empty stderr is generic.
        assert_eq!(
            classify_admin_failure(Some(1), "  disk exploded  "),
            AdminFailure::Failed("disk exploded".to_owned())
        );
        assert_eq!(
            classify_admin_failure(None, ""),
            AdminFailure::Failed("Administrator authentication failed.".to_owned())
        );
        assert_eq!(
            classify_admin_failure(None, "  "),
            AdminFailure::Failed("Administrator authentication failed.".to_owned())
        );
    }

    #[test]
    fn pill_geometry_centres_the_icon_label_group() {
        // Minimum-width pill ("Unlock"-sized label): group still centred.
        let geom = pill_geometry(200.0, 18.0, 8.0, 44.0, 15.0, 116.0);
        assert_eq!(geom.content_w, 70.0);
        assert_eq!(geom.btn_w, 116.0);
        let group_left = geom.icon_cx - 18.0 * 0.5;
        let group_right = geom.text_x + 44.0;
        assert_eq!((group_left + group_right) * 0.5, 200.0);
        assert_eq!(geom.text_x, geom.icon_cx + 9.0 + 8.0);
        // Long label: pill grows past the minimum with symmetric padding.
        let geom = pill_geometry(200.0, 18.0, 8.0, 200.0, 15.0, 116.0);
        assert_eq!(geom.content_w, 226.0);
        assert_eq!(geom.btn_w, 256.0);
        let btn_left = 200.0 - geom.btn_w * 0.5;
        let group_left = geom.icon_cx - 18.0 * 0.5;
        let group_right = geom.text_x + 200.0;
        assert_eq!(group_left - btn_left, 15.0);
        assert_eq!(btn_left + geom.btn_w - group_right, 15.0);
        // Degenerate widths clamp instead of going negative.
        let geom = pill_geometry(50.0, -4.0, -1.0, -10.0, -2.0, -8.0);
        assert_eq!(geom.content_w, 0.0);
        assert_eq!(geom.btn_w, 0.0);
        assert_eq!(geom.icon_cx, 50.0);
    }

    #[test]
    fn mono_wrap_expands_tabs_and_respects_the_budget() {
        // 0.6em at size 10 = 6pt per cell; 60pt budget = 10 cells.
        let lines = wrap_mono_text("\ta\tb", 60.0, 10.0, 4);
        assert_eq!(lines, vec!["    a   b".to_owned()]);
        // Tab split across a wrap boundary.
        let lines = wrap_mono_text("ab\tcdefgh", 30.0, 10.0, 4);
        assert_eq!(lines, vec!["ab  c".to_owned(), "defgh".to_owned()]);
        // Exact fit: no trailing empty line; one cell over wraps anywhere.
        assert_eq!(
            wrap_mono_text("abcd", 24.0, 10.0, 4),
            vec!["abcd".to_owned()]
        );
        assert_eq!(
            wrap_mono_text("abcde", 24.0, 10.0, 4),
            vec!["abcd".to_owned(), "e".to_owned()]
        );
        // Blank source lines are preserved; wrapping resets per line.
        assert_eq!(
            wrap_mono_text("a\n\nbbbbb", 18.0, 10.0, 8),
            vec![
                "a".to_owned(),
                String::new(),
                "bbb".to_owned(),
                "bb".to_owned()
            ]
        );
        // Caps and degenerate inputs.
        assert_eq!(wrap_mono_text("abcdefgh", 24.0, 10.0, 1).len(), 1);
        assert!(wrap_mono_text("abc", 24.0, 10.0, 0).is_empty());
        assert!(wrap_mono_text("abc", 0.0, 10.0, 4).is_empty());
        assert!(wrap_mono_text("abc", 24.0, 0.0, 4).is_empty());
        assert!(wrap_mono_text("", 24.0, 10.0, 4).is_empty());
    }

    #[test]
    fn mono_wrap_xml_fixture_fits_the_hero_budget() {
        // A long XML line (the screenshot case): Sans-tuned ellipsizing
        // let this spill past the card; mono wrapping must not.
        let xml = "\t<application android:label=\"Bwliss Files \
                   android:icon=\"@mipmap/ic_launcher\" android:allowBackup=\"true\">";
        let (max_width, size, max_lines) = (264.0f32, 11.0f32, 6usize);
        let lines = wrap_mono_text(xml, max_width, size, max_lines);
        assert!(lines.len() > 1 && lines.len() <= max_lines);
        for line in &lines {
            assert!(!line.contains('\t'));
            assert!(
                line.chars().count() as f32 * MONO_ADVANCE_EM * size <= max_width + 0.001,
                "line over budget: {line:?}"
            );
        }
        // Content is preserved: unwrapped output is the tab-expanded line.
        let joined: String = lines.concat();
        let expected: String = xml
            .chars()
            .enumerate()
            .flat_map(|(index, ch)| {
                if ch == '\t' {
                    let spaces = MONO_TAB_WIDTH - (index % MONO_TAB_WIDTH);
                    vec![' '; spaces].into_iter().collect::<Vec<_>>()
                } else {
                    vec![ch]
                }
            })
            .collect();
        assert_eq!(joined, expected);
    }

    #[test]
    fn media_detection_and_permission_error_display() {
        assert!(is_media_path(Path::new("/tmp/clip.MP4")));
        assert!(is_media_path(Path::new("/tmp/track.flac")));
        assert!(!is_media_path(Path::new("/tmp/readme.md")));
        let err = FolderError::PermissionDenied {
            path: PathBuf::from("/root"),
            owner: Some("root".into()),
            message: "An administrator's password opens this folder.".into(),
        };
        assert_eq!(
            err.to_string(),
            "An administrator's password opens this folder."
        );
    }

    #[test]
    fn effective_uid_parses_proc_status() {
        let status = "Name:\tbwliss-files\nUid:\t1000\t0\t0\t0\nGid:\t1000\t1000\t1000\t1000\n";
        assert_eq!(parse_effective_uid(status), Some(0));
        let plain = "Uid:\t1000\t1000\t1000\t1000\n";
        assert_eq!(parse_effective_uid(plain), Some(1000));
        assert_eq!(parse_effective_uid("Name:\tx\n"), None);
        assert_eq!(parse_effective_uid("Uid:\t1000\n"), None);
    }

    #[test]
    fn admin_launch_command_elevates_this_binary_with_preserved_env() {
        let (program, args, env_pairs) = admin_launch_command(Path::new("/root"));
        assert_eq!(program, "pkexec");
        assert!(args.contains(&"--disable-internal-agent".to_string()));
        // Session env rides as `env VAR=value` argv assignments (the
        // `--preserve-env=LIST` form is rejected by this polkit build).
        assert!(args.contains(&"env".to_string()));
        for var in ["WAYLAND_DISPLAY=", "XDG_RUNTIME_DIR="] {
            assert!(
                args.iter().any(|arg| arg.starts_with(var)),
                "env wrapper must carry {var}: {args:?}"
            );
        }
        assert!(
            !args.iter().any(|arg| arg.starts_with("--preserve-env=")),
            "do not use the rejected --preserve-env= form: {args:?}"
        );
        assert!(args.contains(&"--admin".to_string()));
        assert_eq!(args.last().unwrap(), "/root");
        // Only allowlisted variables are forwarded, and only when set.
        for (key, _) in &env_pairs {
            assert!(
                ADMIN_PRESERVE_ENV.contains(&key.as_str()),
                "unexpected env forwarded: {key}"
            );
        }
    }
}
