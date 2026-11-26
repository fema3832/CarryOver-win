use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const MANIFEST_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppSource {
    Winget,
    Choco,
    Scoop,
    Exe,
}

impl AppSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Winget => "winget",
            Self::Choco => "choco",
            Self::Scoop => "scoop",
            Self::Exe => "exe",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppEntry {
    pub name: String,
    pub source: AppSource,
    pub id: String,
    pub version: Option<String>,
    pub checked: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    UserProfile,
    AppData,
    LocalAppData,
    Absolute,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedPath {
    pub label: String,
    pub anchor: Anchor,
    pub relative: String,
    pub absolute: String,
    pub rel_in_snapshot: String,
}

impl SavedPath {
    pub fn resolve(&self) -> PathBuf {
        let root = match self.anchor {
            Anchor::UserProfile => env_path("USERPROFILE"),
            Anchor::AppData => env_path("APPDATA"),
            Anchor::LocalAppData => env_path("LOCALAPPDATA"),
            Anchor::Absolute => None,
        };
        if let Some(root) = root {
            if self.anchor != Anchor::Absolute {
                return root.join(&self.relative);
            }
        }
        PathBuf::from(&self.absolute)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LookSettings {
    pub wallpaper: Option<SavedPath>,
    pub accent: Option<u32>,
    pub apps_light: Option<u32>,
    pub system_light: Option<u32>,
    pub transparency: Option<u32>,
    pub taskbar_alignment: Option<u32>,
    pub show_hidden: Option<u32>,
    pub hide_file_ext: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtensionSet {
    pub editor: String,
    pub specs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub version: u32,
    pub apps: Vec<AppEntry>,
    pub files: Vec<SavedPath>,
    pub extensions: Vec<ExtensionSet>,
    pub look: Option<LookSettings>,
    pub bookmarks: Vec<SavedPath>,
    pub browser_profiles: Vec<SavedPath>,
    pub extension_notes: Vec<SavedPath>,
}

#[derive(Debug, Clone)]
pub struct FileChoice {
    pub label: String,
    pub source: PathBuf,
    /// Where the file should be put back. Defaults to `source` when empty.
    pub restore_to: Option<PathBuf>,
    pub bytes: u64,
    pub checked: bool,
}

#[derive(Debug, Clone)]
pub struct ExtensionChoice {
    pub editor: String,
    pub label: String,
    pub specs: Vec<String>,
    pub checked: bool,
}

#[derive(Debug, Clone)]
pub struct ScanResult {
    pub apps: Vec<AppEntry>,
    pub files: Vec<FileChoice>,
    pub extensions: Vec<ExtensionChoice>,
    pub look: LookSettings,
    pub bookmarks: Vec<FileChoice>,
    pub browser_profiles: Vec<FileChoice>,
    pub notes: Vec<String>,
}

pub fn classify_path(path: &Path) -> (Anchor, String) {
    let anchors = [
        ("LOCALAPPDATA", Anchor::LocalAppData),
        ("APPDATA", Anchor::AppData),
        ("USERPROFILE", Anchor::UserProfile),
    ];
    for (var, anchor) in anchors {
        if let Some(root) = env_path(var) {
            if let Some(relative) = strip_prefix_ascii_case(path, &root) {
                return (anchor, relative);
            }
        }
    }
    (Anchor::Absolute, String::new())
}

pub fn env_path(var: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
}

fn strip_prefix_ascii_case(path: &Path, root: &Path) -> Option<String> {
    let path_text = path.to_string_lossy();
    let root_text = root.to_string_lossy();
    let path_key = path_text.trim_end_matches(['\\', '/']).to_ascii_lowercase();
    let root_key = root_text.trim_end_matches(['\\', '/']).to_ascii_lowercase();
    if path_key == root_key {
        return Some(String::new());
    }
    let prefix = format!("{root_key}\\");
    let prefix_slash = format!("{root_key}/");
    let key = path_text.to_ascii_lowercase();
    let rest = if key.starts_with(&prefix) {
        &path_text[prefix.len()..]
    } else if key.starts_with(&prefix_slash) {
        &path_text[prefix_slash.len()..]
    } else {
        return None;
    };
    Some(rest.replace('/', "\\"))
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_bytes_uses_binary_units() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
    }
}
