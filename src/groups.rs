use std::collections::HashSet;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde_json::Value;
use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

use crate::choco_match::normalize;
use crate::model::{AppEntry, ExtensionChoice, FileChoice, LookSettings, ScanResult};
use crate::util::{self, dir_size, documents_dir, program_exists};

pub fn discover() -> ScanResult {
    let mut files = Vec::new();
    let mut notes = Vec::new();

    push_dir(&mut files, "Clink", local("clink"));
    push_file_group(
        &mut files,
        "Windows PowerShell profile",
        documents_file(r"WindowsPowerShell\Microsoft.PowerShell_profile.ps1"),
    );
    push_file_group(
        &mut files,
        "PowerShell 7 profile",
        documents_file(r"PowerShell\Microsoft.PowerShell_profile.ps1"),
    );
    if let Some(theme) = oh_my_posh_theme() {
        push_file_group(&mut files, "Oh My Posh theme", Some(theme));
    }
    push_dir(&mut files, "ShareX", documents_file("ShareX"));
    push_dir(&mut files, "FileZilla", appdata("FileZilla"));
    push_dir(&mut files, "Ferdium", appdata("Ferdium"));
    push_dir(&mut files, "SSH keys", home(".ssh"));
    push_file_group(&mut files, "Git config", home(".gitconfig"));
    if let Some(ignore) = git_excludes() {
        push_file_group(&mut files, "Global gitignore", Some(ignore));
    }
    let under_home = |parts: &[&str]| {
        util::env_path("USERPROFILE")
            .map(|root| parts.iter().fold(root, |path, part| path.join(*part)))
    };
    push_dir(
        &mut files,
        "OpenCode config",
        under_home(&[".config", "opencode"]),
    );
    push_dir(
        &mut files,
        "OpenCode skills",
        under_home(&[".agents", "skills"]),
    );
    push_dir(&mut files, "Claude config", under_home(&[".claude"]));
    push_dir(&mut files, "Codex config", under_home(&[".codex"]));
    push_dir(&mut files, "Gemini config", under_home(&[".gemini"]));
    push_dir(&mut files, "OpenCode data", under_home(&[".opencode"]));
    push_dir(
        &mut files,
        "OpenCode sessions",
        under_home(&[".local", "share", "opencode"]),
    );
    push_dir(
        &mut files,
        "OpenCode state",
        under_home(&[".local", "state", "opencode"]),
    );
    push_dir(&mut files, "Cline config", under_home(&[".cline"]));
    push_dir(&mut files, "Continue config", under_home(&[".continue"]));
    push_dir(&mut files, "Cursor config", under_home(&[".cursor"]));
    push_dir(&mut files, "Twinny config", under_home(&[".twinny"]));
    push_dir(&mut files, "Caveman config", under_home(&[".caveman"]));
    push_dir(&mut files, "aislop config", under_home(&[".aislop"]));
    push_dir(
        &mut files,
        "OpenChamber config",
        under_home(&[".config", "openchamber"]),
    );

    let terminal_package = |package: &str| {
        local("Packages").map(|root| root.join(package).join("LocalState"))
    };
    push_dir(
        &mut files,
        "Windows Terminal settings",
        terminal_package("Microsoft.WindowsTerminal_8wekyb3d8bbwe"),
    );
    push_dir(
        &mut files,
        "Windows Terminal Preview settings",
        terminal_package("Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe"),
    );
    push_file_group(
        &mut files,
        "Windows Terminal settings (unpackaged)",
        local(r"Microsoft\Windows Terminal\settings.json"),
    );
    discover_agents(&mut files);
    let extensions = editor_sets();
    let (bookmarks, browser_profiles) = browsers();
    if bookmarks.is_empty() {
        notes.push("No browser bookmarks or extensions were found.".to_string());
    }

    ScanResult {
        apps: Vec::new(),
        files,
        screenshots: Vec::new(),
        extensions,
        look: read_look(),
        bookmarks,
        browser_profiles,
        notes,
    }
}

/// Generic config folders: match `%APPDATA%`/`%LOCALAPPDATA%`/`%ProgramData%` folders to
/// installed apps by name and install folder, so new apps are covered without hardcoding.
pub fn app_config_folders(apps: &[AppEntry]) -> Vec<FileChoice> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    if apps.is_empty() {
        return out;
    }
    let roots: Vec<PathBuf> = ["APPDATA", "LOCALAPPDATA", "ProgramData"]
        .iter()
        .filter_map(|var| util::env_path(var))
        .collect();
    let mut candidates: Vec<(PathBuf, String)> = Vec::new();
    for root in &roots {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if util::is_cache_dir(&name) {
                continue;
            }
            candidates.push((path.clone(), normalize(&name)));
            let Ok(subs) = std::fs::read_dir(&path) else {
                continue;
            };
            for sub in subs.filter_map(Result::ok) {
                let sub_path = sub.path();
                if !sub_path.is_dir() {
                    continue;
                }
                let sub_name = sub.file_name().to_string_lossy().into_owned();
                if util::is_cache_dir(&sub_name) {
                    continue;
                }
                candidates.push((sub_path, normalize(&sub_name)));
            }
        }
    }
    for app in apps {
        let keys = app_config_keys(app);
        if keys.is_empty() {
            continue;
        }
        for (path, name) in &candidates {
            if keys.contains(name) && seen.insert(path.clone()) {
                let mut entry = choice(format!("{} config", app.name), path.clone());
                entry.app = Some(app.name.clone());
                out.push(entry);
            }
        }
    }
    out
}

fn app_config_keys(app: &AppEntry) -> HashSet<String> {
    let mut keys = HashSet::new();
    let mut add = |value: &str| {
        let norm = normalize(value);
        if norm.len() >= 4 {
            keys.insert(norm);
        }
    };
    add(&app.name);
    if let Some(files) = &app.app_files {
        if let Some(folder) = &files.install_location {
            if let Some(name) = Path::new(folder).file_name() {
                add(&name.to_string_lossy());
            }
        }
        if let Some(exe) = &files.exe_path {
            if let Some(stem) = Path::new(exe).file_stem() {
                add(&stem.to_string_lossy());
            }
        }
    }
    keys
}

const AGENT_NAMES: &[&str] = &[
    "agent",
    "claude",
    "codex",
    "gemini",
    "qwen",
    "cursor",
    "cline",
    "continue",
    "aider",
    "hermes",
    "copilot",
    "windsurf",
    "codeium",
    "roo",
    "opencode",
    "kiro",
    "trae",
    "junie",
    "devin",
    "twinny",
    "caveman",
    "aislop",
    "ui-craft",
    "openchamber",
];

const AGENT_SKIP: &[&str] = &["ollama", "lmstudio", "node_modules", "models"];

fn discover_agents(files: &mut Vec<FileChoice>) {
    let Some(home) = util::env_path("USERPROFILE") else {
        return;
    };
    let roots = [
        (home.clone(), ""),
        (home.join(".config"), " config"),
        (home.join(".local").join("share"), " data"),
        (home.join(".local").join("state"), " state"),
    ];
    for (root, suffix) in roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let lower = name.to_ascii_lowercase();
            if AGENT_SKIP.iter().any(|skip| lower == *skip) {
                continue;
            }
            if !AGENT_NAMES.iter().any(|key| lower.contains(key)) {
                continue;
            }
            if files.iter().any(|existing| existing.source == path) {
                continue;
            }
            files.push(choice(format!("{name}{suffix}"), path));
        }
    }
    for (label, name) in [
        ("Claude settings", ".claude.json"),
        ("Aider config", ".aider.conf.yml"),
    ] {
        let path = home.join(name);
        if path.is_file() && !files.iter().any(|existing| existing.source == path) {
            files.push(choice(label, path));
        }
    }
}

fn push_dir(files: &mut Vec<FileChoice>, label: &str, path: Option<PathBuf>) {
    let Some(path) = path.filter(|path| path.is_dir()) else {
        return;
    };
    files.push(choice(label, path));
}

fn push_file_group(files: &mut Vec<FileChoice>, label: &str, path: Option<PathBuf>) {
    let Some(path) = path.filter(|path| path.exists()) else {
        return;
    };
    files.push(choice(label, path));
}

pub(crate) fn choice(label: impl AsRef<str>, path: PathBuf) -> FileChoice {
    FileChoice {
        bytes: dir_size(&path),
        label: label.as_ref().to_string(),
        source: path,
        restore_to: None,
        checked: false,
        restore: true,
        app: None,
    }
}

fn home(name: &str) -> Option<PathBuf> {
    util::env_path("USERPROFILE").map(|path| path.join(name))
}

fn local(name: &str) -> Option<PathBuf> {
    util::env_path("LOCALAPPDATA").map(|path| path.join(name))
}

fn appdata(name: &str) -> Option<PathBuf> {
    util::env_path("APPDATA").map(|path| path.join(name))
}

fn documents_file(name: &str) -> Option<PathBuf> {
    documents_dir().map(|path| path.join(name))
}

fn oh_my_posh_theme() -> Option<PathBuf> {
    let profiles = [
        documents_file(r"WindowsPowerShell\Microsoft.PowerShell_profile.ps1"),
        documents_file(r"PowerShell\Microsoft.PowerShell_profile.ps1"),
    ];
    let pattern = Regex::new(r#"(?i)--config(?:=|\s+)\"?([^\"\r\n]+)"#).ok()?;
    for profile in profiles.into_iter().flatten() {
        let Ok(text) = std::fs::read_to_string(&profile) else {
            continue;
        };
        if let Some(found) = pattern.captures(&text).and_then(|caps| caps.get(1)) {
            let path = PathBuf::from(found.as_str().trim().trim_matches('"'));
            if path.exists() {
                return Some(path);
            }
        }
    }
    None
}

fn git_excludes() -> Option<PathBuf> {
    if !program_exists("git") {
        return None;
    }
    let captured = util::run("git", &["config", "--global", "--get", "core.excludesfile"]).ok()?;
    let path = PathBuf::from(captured.stdout.trim());
    path.is_file().then_some(path)
}

fn editor_sets() -> Vec<ExtensionChoice> {
    let Some(home) = util::env_path("USERPROFILE") else {
        return Vec::new();
    };
    let homes = [
        (
            "codium",
            "VSCodium",
            home.join(".vscode-oss").join("extensions"),
        ),
        ("code", "VS Code", home.join(".vscode").join("extensions")),
        ("cursor", "Cursor", home.join(".cursor").join("extensions")),
    ];
    let mut sets = Vec::new();
    for (editor, label, dir) in homes {
        let specs = read_editor_extensions(&dir);
        if specs.is_empty() {
            continue;
        }
        sets.push(ExtensionChoice {
            label: format!("{label} extensions ({})", specs.len()),
            editor: editor.to_string(),
            specs,
            checked: false,
        });
    }
    sets
}

fn read_editor_extensions(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut specs = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if let Some(spec) = extension_spec_from_dir(&path) {
            specs.push(spec);
        }
    }
    specs.sort();
    specs
}

fn extension_spec_from_dir(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("package.json")).ok()?;
    extension_spec_from_package(&text)
}

pub(crate) fn extension_spec_from_package(json: &str) -> Option<String> {
    let value: Value = serde_json::from_str(json).ok()?;
    let name = value.get("name")?.as_str()?.trim();
    let publisher = value.get("publisher")?.as_str()?.trim();
    if name.is_empty() || publisher.is_empty() {
        return None;
    }
    match value.get("version").and_then(|item| item.as_str()) {
        Some(version) if !version.is_empty() => Some(format!("{publisher}.{name}@{version}")),
        _ => Some(format!("{publisher}.{name}")),
    }
}

fn browsers() -> (Vec<FileChoice>, Vec<FileChoice>) {
    let mut bookmarks = Vec::new();
    let mut profiles = Vec::new();
    for (label, root) in firefox_roots() {
        if let Some(root) = root.filter(|path| path.is_dir()) {
            collect_firefox(label, &root, &mut bookmarks, &mut profiles);
        }
    }
    for (label, root) in chromium_roots() {
        if let Some(root) = root.filter(|path| path.is_dir()) {
            collect_chromium(label, &root, &mut bookmarks);
            profiles.push(choice(format!("{label} profile"), root));
        }
    }
    (bookmarks, profiles)
}

fn firefox_roots() -> Vec<(&'static str, Option<PathBuf>)> {
    vec![
        ("Firefox", appdata(r"Mozilla\Firefox")),
        ("LibreWolf", appdata("librewolf")),
        ("Zen", appdata("zen")),
        ("Floorp", appdata("Floorp")),
        ("Waterfox", appdata("Waterfox")),
    ]
}

fn chromium_roots() -> Vec<(&'static str, Option<PathBuf>)> {
    vec![
        ("Chrome", local(r"Google\Chrome\User Data")),
        ("Helium", local(r"imput\Helium\User Data")),
        ("Edge", local(r"Microsoft\Edge\User Data")),
        ("Brave", local(r"BraveSoftware\Brave-Browser\User Data")),
        ("Vivaldi", local(r"Vivaldi\User Data")),
        ("Chromium", local(r"Chromium\User Data")),
        ("Opera", appdata(r"Opera Software\Opera Stable")),
        ("Opera GX", appdata(r"Opera Software\Opera GX Stable")),
    ]
}

fn collect_firefox(
    label: &str,
    root: &Path,
    bookmarks: &mut Vec<FileChoice>,
    profiles: &mut Vec<FileChoice>,
) {
    let ini_path = root.join("profiles.ini");
    let dirs = if let Ok(text) = std::fs::read_to_string(&ini_path) {
        bookmarks.push(choice(format!("{label} profile list"), ini_path));
        firefox_profile_dirs(root, &text)
    } else if root.join("Profiles").is_dir() {
        read_child_dirs(&root.join("Profiles"))
    } else {
        Vec::new()
    };
    for path in dirs {
        let folder = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| "profile".to_string());
        if path.join("places.sqlite").is_file() {
            bookmarks.push(choice(
                format!("{label} {folder} bookmarks"),
                path.join("places.sqlite"),
            ));
        }
        if path.join("extensions.json").is_file() {
            bookmarks.push(choice(
                format!("{label} {folder} extensions"),
                path.join("extensions.json"),
            ));
        }
        if path.join("places.sqlite").is_file() || path.join("extensions.json").is_file() {
            profiles.push(choice(format!("{label} profile {folder}"), path));
        }
    }
}

pub(crate) fn firefox_profile_dirs(root: &Path, ini: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut path = None;
    let mut relative = true;
    for line in ini.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            push_firefox_profile(root, &mut path, relative, &mut out);
            relative = true;
        } else if let Some(value) = line.strip_prefix("Path=") {
            path = Some(value.to_string());
        } else if let Some(value) = line.strip_prefix("IsRelative=") {
            relative = value.trim() != "0";
        }
    }
    push_firefox_profile(root, &mut path, relative, &mut out);
    out
}

fn push_firefox_profile(
    root: &Path,
    path: &mut Option<String>,
    relative: bool,
    out: &mut Vec<PathBuf>,
) {
    let Some(value) = path.take() else {
        return;
    };
    let value = value.trim();
    if value.is_empty() {
        return;
    }
    let full = if relative {
        root.join(value.replace('/', "\\"))
    } else {
        PathBuf::from(value)
    };
    if full.is_dir() {
        out.push(full);
    }
}

fn collect_chromium(label: &str, root: &Path, bookmarks: &mut Vec<FileChoice>) {
    consider_chromium_profile(label, root, bookmarks);
    for path in read_child_dirs(root) {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        if name == "Default" || name.starts_with("Profile ") || name == "Guest Profile" {
            consider_chromium_profile(label, &path, bookmarks);
        }
    }
}

fn consider_chromium_profile(label: &str, path: &Path, bookmarks: &mut Vec<FileChoice>) {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "profile".to_string());
    let book = path.join("Bookmarks");
    if book.is_file() {
        bookmarks.push(choice(format!("{label} {name} bookmarks"), book));
    }
    let extensions = path.join("Extensions");
    let count = read_child_dirs(&extensions)
        .iter()
        .filter(|dir| {
            dir.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| !name.starts_with('.'))
        })
        .count();
    if count > 0 {
        bookmarks.push(choice(
            format!("{label} {name} extensions ({count})"),
            extensions,
        ));
    }
}

fn read_child_dirs(path: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(path)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect()
}

#[cfg(test)]
pub(crate) fn chromium_extension_lines(text: &str) -> Vec<String> {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let Some(settings) = value
        .pointer("/extensions/settings")
        .and_then(|value| value.as_object())
    else {
        return Vec::new();
    };
    settings
        .iter()
        .map(|(id, body)| {
            let name = body
                .pointer("/manifest/name")
                .and_then(|name| name.as_str())
                .unwrap_or(id);
            format!("{id}\t{name}")
        })
        .collect()
}

pub fn read_look() -> LookSettings {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let desktop = hkcu.open_subkey(r"Control Panel\Desktop").ok();
    let personalize = hkcu
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .ok();
    let dwm = hkcu.open_subkey(r"Software\Microsoft\Windows\DWM").ok();
    let advanced = hkcu
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced")
        .ok();

    let wallpaper = desktop
        .as_ref()
        .and_then(|key| key.get_value::<String, _>("Wallpaper").ok())
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .or_else(|| {
            appdata(r"Microsoft\Windows\Themes\TranscodedWallpaper").filter(|path| path.is_file())
        });

    LookSettings {
        wallpaper: wallpaper.map(|path| crate::model::SavedPath {
            label: "Wallpaper".to_string(),
            anchor: crate::model::Anchor::Absolute,
            relative: String::new(),
            absolute: path.to_string_lossy().to_string(),
            rel_in_snapshot: "files/wallpaper".to_string(),
            restore: None,
            machine: None,
        }),
        accent: dwm
            .as_ref()
            .and_then(|key| key.get_value("AccentColor").ok()),
        apps_light: personalize
            .as_ref()
            .and_then(|key| key.get_value("AppsUseLightTheme").ok()),
        system_light: personalize
            .as_ref()
            .and_then(|key| key.get_value("SystemUsesLightTheme").ok()),
        transparency: personalize
            .as_ref()
            .and_then(|key| key.get_value("EnableTransparency").ok()),
        taskbar_alignment: advanced
            .as_ref()
            .and_then(|key| key.get_value("TaskbarAl").ok()),
        show_hidden: advanced
            .as_ref()
            .and_then(|key| key.get_value("Hidden").ok()),
        hide_file_ext: advanced
            .as_ref()
            .and_then(|key| key.get_value("HideFileExt").ok()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_editor_package_identity() {
        let json = r#"{"name":"eslint","publisher":"dbaeumer","version":"3.0.34"}"#;
        assert_eq!(
            extension_spec_from_package(json).as_deref(),
            Some("dbaeumer.eslint@3.0.34")
        );
    }

    #[test]
    fn reads_relative_firefox_profiles() {
        let ini = "[Profile0]\nName=default\nIsRelative=1\nPath=Profiles/abc.default\n";
        let root =
            std::env::temp_dir().join(format!("carryover-test-{}", std::process::id()));
        let profile = root.join("Profiles").join("abc.default");
        std::fs::create_dir_all(&profile).unwrap();
        let found = firefox_profile_dirs(&root, ini);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found, vec![profile]);
    }

    #[test]
    fn reads_chromium_extension_ids() {
        let text = r#"{"extensions":{"settings":{"abc":{"manifest":{"name":"Thing"}}}}}"#;
        assert_eq!(
            chromium_extension_lines(text),
            vec!["abc\tThing".to_string()]
        );
    }
}
