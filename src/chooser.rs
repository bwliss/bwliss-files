// SPDX-License-Identifier: MPL-2.0
//! File picker (chooser) configuration, glob/MIME filters, and structured output.

use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Picker mode requested by `--chooser` CLI flags or the XDG Desktop Portal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChooserMode {
    #[default]
    OpenFile,
    OpenMultiple,
    OpenDirectory,
    SaveFile,
    SaveFiles,
}

/// One selectable file filter (e.g. `"Images" -> ["*.png", "*.jpg", "image/*"]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChooserFilter {
    pub label: String,
    pub patterns: Vec<String>,
}

impl ChooserFilter {
    /// Parses a CLI filter spec `"Label|*.png;*.jpg"` or bare `"*.png;*.jpg"`.
    pub fn parse_cli(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let (label, rest) = match trimmed.split_once('|') {
            Some((l, r)) => (l.trim(), r.trim()),
            None => (trimmed, trimmed),
        };
        let patterns: Vec<String> = rest
            .split([';', ','])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        if patterns.is_empty() {
            return None;
        }
        let label = if label.is_empty() {
            patterns.join(", ")
        } else {
            label.to_owned()
        };
        Some(Self { label, patterns })
    }

    /// Returns `true` when this filter accepts every file (`*` or `*.*`).
    pub fn is_catch_all(&self) -> bool {
        self.patterns.iter().any(|p| p == "*" || p == "*.*")
    }

    /// Returns `true` if a non-directory filename matches any pattern in this filter.
    pub fn matches_name(&self, name: &str) -> bool {
        if self.patterns.is_empty() || self.is_catch_all() {
            return true;
        }
        let lower = name.to_ascii_lowercase();
        for pat in &self.patterns {
            let p = pat.trim().to_ascii_lowercase();
            if p.is_empty() || p == "*" || p == "*.*" {
                return true;
            }
            if p.contains('/') {
                if mime_pattern_matches_filename(&p, &lower) {
                    return true;
                }
            } else if glob_match(&p, &lower) {
                return true;
            }
        }
        false
    }
}

/// Full configuration for a `--chooser` session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChooserConfig {
    pub mode: ChooserMode,
    pub title: Option<String>,
    pub accept_label: Option<String>,
    pub current_name: String,
    pub save_files: Vec<String>,
    pub filters: Vec<ChooserFilter>,
    pub active_filter: usize,
    pub json_output: bool,
}

impl Default for ChooserConfig {
    fn default() -> Self {
        Self {
            mode: ChooserMode::OpenFile,
            title: None,
            accept_label: None,
            current_name: String::new(),
            save_files: Vec::new(),
            filters: Vec::new(),
            active_filter: 0,
            json_output: false,
        }
    }
}

impl ChooserConfig {
    pub fn is_save(&self) -> bool {
        matches!(self.mode, ChooserMode::SaveFile | ChooserMode::SaveFiles)
    }

    pub fn is_save_single(&self) -> bool {
        self.mode == ChooserMode::SaveFile
    }

    pub fn is_directory(&self) -> bool {
        matches!(self.mode, ChooserMode::OpenDirectory | ChooserMode::SaveFiles)
    }

    pub fn effective_title(&self) -> &str {
        if let Some(t) = self.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return t;
        }
        match self.mode {
            ChooserMode::OpenFile => "Open file",
            ChooserMode::OpenMultiple => "Open files",
            ChooserMode::OpenDirectory => "Choose folder",
            ChooserMode::SaveFile => "Save file",
            ChooserMode::SaveFiles => "Choose destination folder",
        }
    }

    pub fn effective_accept_label(&self) -> &str {
        if let Some(l) = self
            .accept_label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return l;
        }
        match self.mode {
            ChooserMode::OpenFile | ChooserMode::OpenMultiple => "Open",
            ChooserMode::OpenDirectory => "Select folder",
            ChooserMode::SaveFile | ChooserMode::SaveFiles => "Save",
        }
    }

    pub fn current_filter(&self) -> Option<&ChooserFilter> {
        self.filters.get(self.active_filter)
    }

    /// Ensures an `"All files (*)"` option exists whenever custom filters are supplied.
    pub fn ensure_all_files_fallback(&mut self) {
        if !self.filters.is_empty() && !self.filters.iter().any(ChooserFilter::is_catch_all) {
            self.filters.push(ChooserFilter {
                label: "All files".to_owned(),
                patterns: vec!["*".to_owned()],
            });
        }
        if self.active_filter >= self.filters.len() {
            self.active_filter = 0;
        }
    }

    /// Formats chosen paths either as JSON (`--json`) or newline-delimited paths.
    pub fn format_output(&self, paths: &[PathBuf]) -> String {
        if self.json_output {
            let path_strs: Vec<String> = paths
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            let filter_label = self.current_filter().map(|f| f.label.as_str());
            serde_json::json!({
                "paths": path_strs,
                "filter_index": self.active_filter,
                "filter_label": filter_label,
            })
            .to_string()
        } else {
            paths
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("\n")
        }
    }
}

/// Encodes an absolute path into an RFC-3986 `file://` URI.
pub fn path_to_file_uri(path: &Path) -> String {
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

/// Simple case-insensitive glob matching supporting `*` and `?`.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None::<usize>, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = Some(pi);
            star_t = ti;
            pi += 1;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn mime_pattern_matches_filename(mime: &str, lower_name: &str) -> bool {
    let ext = lower_name
        .rsplit_once('.')
        .map(|(_, e)| e)
        .unwrap_or("");
    match mime {
        "*/*" | "application/octet-stream" => true,
        "image/*" => matches!(
            ext,
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "bmp" | "ico" | "avif" | "heic" | "tiff" | "tif" | "jxl"
        ),
        "image/png" => ext == "png",
        "image/jpeg" => matches!(ext, "jpg" | "jpeg"),
        "image/webp" => ext == "webp",
        "image/gif" => ext == "gif",
        "image/svg+xml" => ext == "svg",
        "video/*" => matches!(
            ext,
            "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" | "flv" | "wmv" | "ogv"
        ),
        "audio/*" => matches!(
            ext,
            "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac" | "wma"
        ),
        "text/*" => matches!(
            ext,
            "txt" | "md" | "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "c" | "h" | "cpp" | "hpp"
                | "go" | "json" | "toml" | "yaml" | "yml" | "xml" | "html" | "css" | "sh" | "conf" | "ini" | "log" | "csv"
        ),
        "application/pdf" => ext == "pdf",
        "application/json" => ext == "json",
        "application/zip" => ext == "zip",
        "application/gzip" | "application/x-gzip" => matches!(ext, "gz" | "tgz"),
        "application/x-tar" => ext == "tar",
        _ => {
            if let Some(sub) = mime.split_once('/').map(|(_, s)| s) {
                !ext.is_empty() && sub.contains(ext)
            } else {
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_parses_cli_and_matches_globs_and_mimes() {
        let f = ChooserFilter::parse_cli("Images|*.png;*.jpg;image/webp").unwrap();
        assert_eq!(f.label, "Images");
        assert!(f.matches_name("photo.PNG"));
        assert!(f.matches_name("shot.jpg"));
        assert!(f.matches_name("sticker.webp"));
        assert!(!f.matches_name("notes.txt"));

        let any_img = ChooserFilter::parse_cli("All Images|image/*").unwrap();
        assert!(any_img.matches_name("banner.avif"));
        assert!(!any_img.matches_name("archive.zip"));
    }

    #[test]
    fn json_output_and_file_uri_roundtrip() {
        let mut cfg = ChooserConfig {
            mode: ChooserMode::OpenMultiple,
            json_output: true,
            filters: vec![ChooserFilter::parse_cli("Images|*.png").unwrap()],
            ..ChooserConfig::default()
        };
        cfg.ensure_all_files_fallback();
        assert_eq!(cfg.filters.len(), 2);
        let out = cfg.format_output(&[PathBuf::from("/tmp/a b.png")]);
        let val: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(val["paths"][0], "/tmp/a b.png");
        assert_eq!(val["filter_index"], 0);
        assert_eq!(path_to_file_uri(Path::new("/tmp/a b.png")), "file:///tmp/a%20b.png");
    }
}
