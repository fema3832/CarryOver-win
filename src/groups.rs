use std::path::{Path, PathBuf};

use regex::Regex;
use serde_json::Value;
use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

use crate::model::{ExtensionChoice, FileChoice, LookSettings, ScanResult};
use crate::util::{self, desktop_dir, dir_size, documents_dir, program_exists};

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

    for (label, path) in [
        ("Desktop", desktop_dir()),
        ("Documents", documents_dir()),
        ("Downloads", home("Downloads").filter(|path| path.is_dir())),
    ] {
        if let Some(path) = path {
            files.push(FileChoice {
                label: label.to_string(),
                bytes: dir_size(&path),
                source: path,
                restore_to: None,
                checked: false,
            });
        }
    }

    let extensions = editor_sets();
    let (bookmarks, browser_profiles) = browsers();
    if bookmarks.is_empty() {
        notes.push("No Firefox, Chrome, or Edge bookmarks were found.".to_string());
    }

    ScanResult {
        apps: Vec::new(),
        files,
        extensions,
        look: read_look(),
        bookmarks,
        browser_profiles,
        notes,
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

fn choice(label: impl AsRef<str>, path: PathBuf) -> FileChoice {
    FileChoice {
        bytes: dir_size(&path),
        label: label.as_ref().to_string(),
        source: path,
        restore_to: None,
        checked: false,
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
    let mut sets = Vec::new();
    if let Some(specs) = list_extensions("codium") {
        sets.push(ExtensionChoice {
            label: format!("VSCodium extensions ({})", specs.len()),
            editor: "codium".to_string(),
            specs,
            checked: false,
        });
    }
    if let Some(specs) = list_extensions("code") {
        sets.push(ExtensionChoice {
            label: format!("VS Code extensions ({})", specs.len()),
            editor: "code".to_string(),
            specs,
            checked: false,
        });
    }
    sets
}

fn list_extensions(command: &str) -> Option<Vec<String>> {
    if !program_exists(command) {
        return None;
    }
    let captured = util::run(command, &["--list-extensions", "--show-versions"]).ok()?;
    let specs: Vec<String> = captured
        .stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    (!specs.is_empty()).then_some(specs)
}

fn browsers() -> (Vec<FileChoice>, Vec<FileChoice>) {
    let mut bookmarks = Vec::new();
    let mut profiles = Vec::new();

    if let Some(firefox) = appdata(r"Mozilla\Firefox") {
        if let Some(ini) = firefox
            .join("profiles.ini")
            .is_file()
            .then(|| firefox.join("profiles.ini"))
        {
            bookmarks.push(choice("Firefox profile list", ini));
        }
        if let Some(root) = firefox
            .join("Profiles")
            .is_dir()
            .then(|| firefox.join("Profiles"))
        {
            if let Ok(entries) = std::fs::read_dir(&root) {
                for entry in entries.filter_map(Result::ok) {
                    let path = entry.path();
                    if path.join("places.sqlite").is_file() {
                        bookmarks.push(choice("Firefox bookmarks", path.join("places.sqlite")));
                    }
                    if path.join("extensions.json").is_file() {
                        bookmarks.push(choice(
                            "Firefox extension list",
                            path.join("extensions.json"),
                        ));
                    }
                    profiles.push(choice(
                        format!("Firefox profile {}", entry.file_name().to_string_lossy()),
                        path,
                    ));
                }
            }
        }
    }

    for (label, root) in [
        ("Chrome", local(r"Google\Chrome\User Data")),
        ("Edge", local(r"Microsoft\Edge\User Data")),
    ] {
        let Some(root) = root.filter(|path| path.is_dir()) else {
            continue;
        };
        collect_chromium(label, &root, &mut bookmarks);
        profiles.push(choice(format!("{label} profile"), root));
    }

    (bookmarks, profiles)
}

fn collect_chromium(label: &str, root: &Path, bookmarks: &mut Vec<FileChoice>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name != "Default" && !name.starts_with("Profile ") {
            continue;
        }
        let book = path.join("Bookmarks");
        if book.is_file() {
            bookmarks.push(choice(format!("{label} {name} bookmarks"), book));
        }
        if let Some(note) = chromium_extension_note(&path) {
            let dest = std::env::temp_dir()
                .join("reinstall-helper")
                .join(format!("{label}-{name}-extensions.txt"));
            let parent = dest.parent().unwrap_or(Path::new("."));
            if std::fs::create_dir_all(parent).is_ok() && std::fs::write(&dest, note).is_ok() {
                let mut item = choice(format!("{label} {name} extension list"), dest);
                item.restore_to = Some(path.join("reinstall-helper-extensions.txt"));
                bookmarks.push(item);
            }
        }
    }
}

fn chromium_extension_note(profile: &Path) -> Option<String> {
    let text = std::fs::read_to_string(profile.join("Preferences")).ok()?;
    let lines = chromium_extension_lines(&text);
    (!lines.is_empty()).then(|| lines.join("\n"))
}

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
    fn reads_chromium_extension_ids() {
        let text = r#"{"extensions":{"settings":{"abc":{"manifest":{"name":"Thing"}}}}}"#;
        assert_eq!(
            chromium_extension_lines(text),
            vec!["abc\tThing".to_string()]
        );
    }
}
