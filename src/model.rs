use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const MANIFEST_VERSION: u32 = 1;

/// Folders above this size are left unchecked on scan so saving them is a deliberate choice.
pub const APP_SAVE_LIMIT: u64 = 4 * 1024 * 1024 * 1024;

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
    /// Uninstall `DisplayIcon`. Used by the window only.
    #[serde(skip)]
    pub icon: Option<String>,
    /// Exe install that belongs to a game store. Used by the window only.
    #[serde(skip)]
    pub game: bool,
    /// Install folder and exe path for apps that have no package manager entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_files: Option<AppFiles>,
    /// Size of the saved payload. Used by the window only.
    #[serde(skip)]
    pub payload_bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppFiles {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_location: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<SavedApp>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedKind {
    Folder,
    File,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedApp {
    pub rel_in_snapshot: String,
    pub kind: SavedKind,
    pub restore_to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installer: Option<String>,
    #[serde(default)]
    pub bytes: u64,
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
    /// Only set when `anchor` is `absolute`. User folders are stored as `anchor` plus `relative`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub absolute: String,
    pub rel_in_snapshot: String,
    /// `None` on older snapshots: personal folders stay off, everything else is included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore: Option<bool>,
    /// Computer that produced this snapshot copy. Used to keep screenshots from different PCs apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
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

    pub fn include_on_restore(&self) -> bool {
        self.restore
            .unwrap_or_else(|| !personal_folder(&self.label))
    }
}

pub fn personal_folder(label: &str) -> bool {
    matches!(
        label,
        "Desktop" | "Documents" | "Downloads" | "Pictures" | "Music" | "Videos"
    )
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyFlavor {
    #[default]
    None,
    Standard,
    Strict,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriverMode {
    #[default]
    Online,
    Offline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DebloatChoice {
    #[default]
    None,
    Curated,
    Win11Debloat,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct SystemChoice {
    #[serde(default)]
    pub startup: bool,
    #[serde(default)]
    pub scheduled_tasks: bool,
    #[serde(default)]
    pub taskbar: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartupEntry {
    pub hive: String,
    pub key: String,
    pub name: String,
    pub command: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskEntry {
    pub name: String,
    pub path: String,
    pub file: String,
    #[serde(default)]
    pub command: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct TweakSelection {
    #[serde(default)]
    pub ai: bool,
    #[serde(default)]
    pub privacy: bool,
    #[serde(default)]
    pub system: bool,
    #[serde(default)]
    pub onedrive: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub version: u32,
    pub apps: Vec<AppEntry>,
    pub files: Vec<SavedPath>,
    /// Screenshot and capture folders. Missing on snapshots made before screenshots were saved.
    #[serde(default)]
    pub screenshots: Vec<SavedPath>,
    pub extensions: Vec<ExtensionSet>,
    pub look: Option<LookSettings>,
    pub bookmarks: Vec<SavedPath>,
    pub browser_profiles: Vec<SavedPath>,
    pub extension_notes: Vec<SavedPath>,
    /// Recreate Start Menu shortcuts for saved exe apps on restore.
    #[serde(default)]
    pub shortcuts: bool,
    /// Curated registry tweaks applied on restore.
    #[serde(default)]
    pub tweaks: TweakSelection,
    /// Startup apps, scheduled tasks, and taskbar pins to save and restore.
    #[serde(default)]
    pub system: SystemChoice,
    /// Embedded privacy.sexy flavor.
    #[serde(default)]
    pub privacy: PrivacyFlavor,
    #[serde(default)]
    pub privacy_revert: bool,
    /// Debloat script choice.
    #[serde(default)]
    pub debloat: DebloatChoice,
    /// Driver handling: download at restore, or use drivers staged in the snapshot.
    #[serde(default)]
    pub drivers: DriverMode,
    /// Use Chocolatey for matching and installing packages.
    #[serde(default = "default_true")]
    pub use_choco: bool,
    /// Computer name that last wrote the snapshot; decides whether screenshots get a dated folder.
    #[serde(default)]
    pub machine: String,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CursorScheme {
    /// Active scheme name from the default value of HKCU\Control Panel\Cursors.
    #[serde(default)]
    pub name: String,
    /// Cursor role name -> original file path.
    #[serde(default)]
    pub values: Vec<(String, String)>,
    /// Comma-separated scheme value from the Schemes key.
    #[serde(default)]
    pub scheme_value: String,
    /// Original file path -> path inside look/cursors.
    #[serde(default)]
    pub files: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct FileChoice {
    pub label: String,
    pub source: PathBuf,
    /// Where the file should be put back. Defaults to `source` when empty.
    pub restore_to: Option<PathBuf>,
    pub bytes: u64,
    pub checked: bool,
    /// Copy this folder back when `restore.cmd` runs.
    pub restore: bool,
    /// Owning app name when this is a discovered app config folder.
    pub app: Option<String>,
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
    pub screenshots: Vec<FileChoice>,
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

/// Name reported by Windows for this PC. Used to separate screenshot batches.
pub fn computer_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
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

    #[test]
    fn older_manifest_without_screenshot_fields_still_loads() {
        let manifest: Manifest = serde_json::from_str(
            r#"{"version":1,"apps":[],"files":[],"extensions":[],"look":null,"bookmarks":[],"browser_profiles":[],"extension_notes":[]}"#,
        )
        .expect("manifest");
        assert!(manifest.screenshots.is_empty());
        assert!(manifest.machine.is_empty());
    }

    #[test]
    fn user_path_resolves_for_the_current_account() {
        let saved = SavedPath {
            label: "FileZilla".to_string(),
            anchor: Anchor::AppData,
            relative: "FileZilla".to_string(),
            absolute: r"C:\Users\SomeoneElse\AppData\Roaming\FileZilla".to_string(),
            rel_in_snapshot: "files/filezilla".to_string(),
            restore: None,
            machine: None,
        };
        let resolved = saved.resolve();
        let appdata = env_path("APPDATA").expect("APPDATA");
        assert_eq!(resolved, appdata.join("FileZilla"));
        assert!(!resolved.to_string_lossy().contains("SomeoneElse"));
    }

    #[test]
    fn older_snapshot_skips_desktop_and_keeps_app_folders() {
        let desktop: SavedPath = serde_json::from_str(
            r#"{"label":"Desktop","anchor":"user_profile","relative":"Desktop","rel_in_snapshot":"files/desktop"}"#,
        )
        .expect("desktop");
        let app: SavedPath = serde_json::from_str(
            r#"{"label":"FileZilla","anchor":"app_data","relative":"FileZilla","rel_in_snapshot":"files/filezilla"}"#,
        )
        .expect("app");
        assert!(!desktop.include_on_restore());
        assert!(app.include_on_restore());
    }
}
