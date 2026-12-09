use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use regex::Regex;
use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

use crate::groups::choice;
use crate::model::FileChoice;
use crate::util;

/// Screenshot folders for games and capture tools found on this PC.
pub fn discover() -> Vec<FileChoice> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    discover_steam(&mut out, &mut seen);
    for (label, path) in known_folders() {
        if let Some(path) = path {
            push(&mut out, &mut seen, label, path);
        }
    }
    discover_common(&mut out, &mut seen);
    out
}

fn known_folders() -> Vec<(&'static str, Option<PathBuf>)> {
    vec![
        ("Minecraft screenshots", home(r".minecraft\screenshots")),
        (
            "Minecraft Bedrock screenshots",
            local(r"Packages\Microsoft.MinecraftUWP_8wekyb3d8bbwe\LocalState\screenshots"),
        ),
        (
            "Minecraft Bedrock Preview screenshots",
            local(r"Packages\Microsoft.MinecraftWindowsBeta_8wekyb3d8bbwe\LocalState\screenshots"),
        ),
        ("Roblox screenshots", pictures("Roblox")),
        ("Xbox Game Bar captures", videos("Captures")),
        ("NVIDIA captures", videos("NVIDIA")),
        ("Medal captures", videos("Medal")),
    ]
}

fn discover_steam(out: &mut Vec<FileChoice>, seen: &mut HashSet<String>) {
    let mut roots = steam_roots();
    roots.sort();
    roots.dedup();
    for root in roots {
        for (label, path) in steam_entries(&root) {
            push(out, seen, &label, path);
        }
    }
}

fn steam_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(r"Software\Valve\Steam") {
        if let Ok(path) = key.get_value::<String, _>("SteamPath") {
            roots.push(PathBuf::from(path));
        }
    }
    for var in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(program_files) = util::env_path(var) {
            roots.push(program_files.join("Steam"));
        }
    }
    roots.retain(|root| root.join("userdata").is_dir());
    roots = roots.into_iter().map(normalize_path).collect();
    roots.sort();
    roots.dedup();
    roots
}

fn normalize_path(path: PathBuf) -> PathBuf {
    let Ok(canonical) = std::fs::canonicalize(&path) else {
        return path;
    };
    let text = canonical.to_string_lossy();
    let Some(rest) = text.strip_prefix(r"\\?\") else {
        return canonical;
    };
    if rest.starts_with("UNC\\") {
        return canonical;
    }
    PathBuf::from(rest)
}

fn steam_entries(root: &Path) -> Vec<(String, PathBuf)> {
    let names = steam_game_names(root);
    let mut entries = Vec::new();
    let Ok(accounts) = std::fs::read_dir(root.join("userdata")) else {
        return entries;
    };
    for account in accounts.filter_map(Result::ok) {
        let account_path = account.path();
        if !account_path.is_dir() {
            continue;
        }
        let account_name = account.file_name().to_string_lossy().to_string();
        if let Ok(games) = std::fs::read_dir(account_path.join("760").join("remote")) {
            for game in games.filter_map(Result::ok) {
                let shots = game.path().join("screenshots");
                if !shots.is_dir() {
                    continue;
                }
                let app_id = game.file_name().to_string_lossy().to_string();
                let label = match names.get(&app_id) {
                    Some(game) => format!("Steam screenshots - {game} ({account_name})"),
                    None => format!("Steam screenshots - app {app_id} ({account_name})"),
                };
                entries.push((label, shots));
            }
        }
        let shared = account_path.join("760").join("screenshots");
        if shared.is_dir() {
            entries.push((format!("Steam screenshots ({account_name})"), shared));
        }
    }
    entries
}

fn steam_game_names(root: &Path) -> HashMap<String, String> {
    let mut names = HashMap::new();
    for steamapps in steamapps_dirs(root) {
        let Ok(entries) = std::fs::read_dir(&steamapps) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let file_name = entry.file_name().to_string_lossy().to_string();
            let Some(app_id) = file_name
                .strip_prefix("appmanifest_")
                .and_then(|rest| rest.strip_suffix(".acf"))
            else {
                continue;
            };
            let Ok(text) = std::fs::read_to_string(entry.path()) else {
                continue;
            };
            if let Some(name) = acf_name(&text) {
                names.insert(app_id.to_string(), name);
            }
        }
    }
    names
}

fn steamapps_dirs(root: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![root.join("steamapps")];
    let vdf = root.join("steamapps").join("libraryfolders.vdf");
    let Ok(text) = std::fs::read_to_string(&vdf) else {
        return dirs;
    };
    let Ok(pattern) = Regex::new(r#"(?i)"path"\s+"([^"]+)""#) else {
        return dirs;
    };
    for captures in pattern.captures_iter(&text) {
        let path = PathBuf::from(captures[1].replace("\\\\", "\\"));
        dirs.push(path.join("steamapps"));
    }
    dirs
}

fn acf_name(text: &str) -> Option<String> {
    let pattern = Regex::new(r#"(?i)"name"\s+"([^"]+)""#).ok()?;
    pattern
        .captures(text)?
        .get(1)
        .map(|matched| matched.as_str().to_string())
}

fn discover_common(out: &mut Vec<FileChoice>, seen: &mut HashSet<String>) {
    let Some(home) = util::env_path("USERPROFILE") else {
        return;
    };
    let roots = [
        (util::documents_dir(), 3),
        (Some(home.join("Pictures")), 1),
        (Some(home.join("Videos")), 1),
    ];
    for (root, depth) in roots {
        let Some(root) = root else {
            continue;
        };
        collect_named(&root, depth, out, seen);
    }
}

fn collect_named(dir: &Path, depth: usize, out: &mut Vec<FileChoice>, seen: &mut HashSet<String>) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let lower = name.to_ascii_lowercase();
        if util::is_cache_dir(&lower) {
            continue;
        }
        if is_screenshot_dir(&lower) {
            push(out, seen, &screenshot_label(dir, &name), path);
        } else {
            collect_named(&path, depth - 1, out, seen);
        }
    }
}

fn is_screenshot_dir(lower_name: &str) -> bool {
    lower_name.contains("screenshot") || lower_name == "captures" || lower_name == "capture"
}

fn screenshot_label(parent: &Path, folder: &str) -> String {
    let parent_name = parent
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    if parent_name.is_empty() {
        folder.to_string()
    } else {
        format!("{folder} ({parent_name})")
    }
}

fn push(out: &mut Vec<FileChoice>, seen: &mut HashSet<String>, label: &str, path: PathBuf) {
    if !path.is_dir() || !has_entries(&path) || !seen.insert(path_key(&path)) {
        return;
    }
    out.push(choice(label, path));
}

fn has_entries(path: &Path) -> bool {
    std::fs::read_dir(path)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false)
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().to_ascii_lowercase()
}

fn home(name: &str) -> Option<PathBuf> {
    util::env_path("USERPROFILE").map(|path| path.join(name))
}

fn local(name: &str) -> Option<PathBuf> {
    util::env_path("LOCALAPPDATA").map(|path| path.join(name))
}

fn pictures(name: &str) -> Option<PathBuf> {
    home(r"Pictures").map(|path| path.join(name))
}

fn videos(name: &str) -> Option<PathBuf> {
    home(r"Videos").map(|path| path.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "carryover-screenshots-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        root
    }

    #[test]
    fn steam_entries_use_the_game_name_from_the_manifest() {
        let root = temp_root("steam");
        let shots = root.join(r"userdata\123\760\remote\730\screenshots");
        std::fs::create_dir_all(&shots).unwrap();
        std::fs::write(shots.join("shot.jpg"), b"x").unwrap();
        std::fs::create_dir_all(root.join("steamapps")).unwrap();
        std::fs::write(
            root.join(r"steamapps\appmanifest_730.acf"),
            "\"AppState\"\n{\n\t\"appid\" \"730\"\n\t\"name\" \"Counter-Strike 2\"\n}\n",
        )
        .unwrap();
        let entries = steam_entries(&root);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "Steam screenshots - Counter-Strike 2 (123)");
        assert_eq!(entries[0].1, shots);
    }

    #[test]
    fn steam_entries_keep_the_app_id_without_a_manifest() {
        let root = temp_root("steam-unknown");
        let shots = root.join(r"userdata\456\760\remote\999\screenshots");
        std::fs::create_dir_all(&shots).unwrap();
        std::fs::write(shots.join("shot.png"), b"x").unwrap();
        let entries = steam_entries(&root);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "Steam screenshots - app 999 (456)");
    }

    #[test]
    fn screenshot_names_match_captures_and_screenshots() {
        assert!(is_screenshot_dir("screenshots"));
        assert!(is_screenshot_dir("my screenshots"));
        assert!(is_screenshot_dir("captures"));
        assert!(!is_screenshot_dir("videos"));
        assert!(!is_screenshot_dir("cache"));
    }

    #[test]
    fn screenshot_label_uses_the_parent_game_folder() {
        let parent = Path::new(r"C:\Users\Someone\Documents\My Games\Skyrim");
        assert_eq!(
            screenshot_label(parent, "Screenshots"),
            "Screenshots (Skyrim)"
        );
    }
}
