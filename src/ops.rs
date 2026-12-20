// SPDX-License-Identifier: LicenseRef-Unknown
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
            SortKey::Size => ea.bytes.cmp(&eb.bytes).then_with(|| {
                ea.name.to_lowercase().cmp(&eb.name.to_lowercase())
            }),
            SortKey::Kind => extension_lower(&ea.path)
                .cmp(&extension_lower(&eb.path))
                .then_with(|| ea.name.to_lowercase().cmp(&eb.name.to_lowercase())),
            SortKey::Modified => ea.modified.cmp(&eb.modified).then_with(|| {
                ea.name.to_lowercase().cmp(&eb.name.to_lowercase())
            }),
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
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "svg" | "tiff" | "tif"
        | "heic" | "avif" | "ico" => Category::Image,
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
            if let (Some(high), Some(low)) = (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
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
    } else if trimmed == "." || trimmed == ".." || trimmed.starts_with("./") || trimmed.starts_with("../")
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

pub fn move_to_trash_in(path: &Path, data_dir: &Path) -> Result<TrashedItem, String> {
    let files_dir = data_dir.join("Trash/files");
    let info_dir = data_dir.join("Trash/info");
    fs::create_dir_all(&files_dir).map_err(|err| err.to_string())?;
    fs::create_dir_all(&info_dir).map_err(|err| err.to_string())?;
    let base = path
        .file_name()
        .ok_or_else(|| "missing filename".to_owned())?
        .to_string_lossy()
        .into_owned();
    let mut name = base.clone();
    let mut counter = 2usize;
    while files_dir.join(&name).exists() || info_dir.join(format!("{name}.trashinfo")).exists() {
        name = format!("{base}.{counter}");
        counter += 1;
        if counter > 10_000 {
            return Err("could not find a free trash name".into());
        }
    }
    let trashed = files_dir.join(&name);
    move_path(path, &trashed)?;
    let info_path = info_dir.join(format!("{name}.trashinfo"));
    let info = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        percent_encode_path(path),
        deletion_date_now()
    );
    if let Err(err) = fs::write(&info_path, info) {
        let _ = move_path(&trashed, path);
        return Err(err.to_string());
    }
    Ok(TrashedItem {
        original: path.to_path_buf(),
        trashed,
        info: info_path,
    })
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
                format!("{} ({bytes} bytes)", format_size(meta.len()), bytes = meta.len()),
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
        .filter(|&&byte| byte == b'\n' || byte == b'\r' || byte == b'\t' || (0x20..0x7f).contains(&byte) || byte >= 0x80)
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
        let Some(path) = uri_to_path(uri) else { continue };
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
        "ext2" | "ext3" | "ext4" | "btrfs" | "xfs" | "vfat" | "exfat" | "ntfs" | "ntfs3"
            | "fuseblk" | "f2fs" | "zfs" | "hfsplus" | "ufs"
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
        let factor = match ch {
            ' ' => 0.28,
            'i' | 'l' | 'I' | '!' | '.' | ',' | ':' | ';' | '|' | '\'' => 0.28,
            'm' | 'w' | 'M' | 'W' => 0.82,
            'f' | 't' | 'r' | 'j' => 0.36,
            c if c.is_ascii_digit() => 0.62,
            c if c.is_uppercase() => 0.67,
            c if c.is_ascii() => 0.54,
            _ => 0.9,
        };
        let width_ch = factor * size;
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
    text.chars()
        .map(|ch| {
            let factor = match ch {
                ' ' => 0.28,
                'i' | 'l' | 'I' | '!' | '.' | ',' | ':' | ';' | '|' | '\'' => 0.28,
                'm' | 'w' | 'M' | 'W' => 0.82,
                'f' | 't' | 'r' | 'j' => 0.36,
                c if c.is_ascii_digit() => 0.62,
                c if c.is_uppercase() => 0.67,
                c if c.is_ascii() => 0.54,
                _ => 0.9,
            };
            factor * size
        })
        .sum()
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

pub fn write_system_clipboard(paths: &[PathBuf], cut: bool) {
    if paths.is_empty() {
        return;
    }
    let uri_list = paths
        .iter()
        .map(|path| path_to_uri(path))
        .collect::<Vec<_>>()
        .join("\r\n");
    let text = if cut {
        uri_list
    } else {
        uri_list.clone()
    };
    let _ = std::thread::Builder::new()
        .name("files-clipboard".into())
        .spawn(move || {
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
        &["--signal=KILL", "0.5", "wl-paste", "--no-newline", "--type", "text/uri-list"][..],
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
        prefs.extra.insert("filesSidebar".into(), json!(self.sidebar));
        prefs.extra.insert("filesPreview".into(), json!(self.preview));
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
        assert_eq!(bookmarks[0], ("My Docs".into(), PathBuf::from("/tmp/My Docs")));
        assert_eq!(bookmarks[1].0, "Raw");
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
}
