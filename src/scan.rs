use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::Deserialize;
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use winreg::RegKey;

use crate::choco_match::{self, normalize};
use crate::icons;
use crate::model::{AppEntry, AppFiles, AppSource, ScanResult};
use crate::util::{self, program_exists};

pub fn scan_with(progress: &dyn Fn(f32, &str), use_choco: bool) -> Result<ScanResult> {
    let mut notes = Vec::new();
    let mut apps = Vec::new();
    let mut seen = BTreeSet::new();

    progress(0.02, "Reading package managers");
    match winget_apps() {
        Ok(found) => push_unique(&mut apps, &mut seen, found),
        Err(error) => notes.push(format!("winget: {error:#}")),
    }
    progress(0.15, "Winget done");
    if use_choco {
        match choco_apps() {
            Ok(found) => push_unique(&mut apps, &mut seen, found),
            Err(error) => notes.push(format!("chocolatey: {error:#}")),
        }
    } else {
        notes.push("Chocolatey is disabled; choco packages were not scanned.".to_string());
    }
    progress(0.28, "Chocolatey done");
    notes.extend(collapse_duplicate_packages(&mut apps));

    progress(0.45, "Reading installed programs");
    let (exe_apps, icons) = uninstall_apps()?;
    let exe_total = exe_apps.len().max(1);
    for (exe_index, mut app) in exe_apps.into_iter().enumerate() {
        progress(
            0.45 + 0.2 * exe_index as f32 / exe_total as f32,
            "Matching installed programs",
        );
        if seen.contains(&normalize(&app.name))
            || seen.contains(&normalize(&app.id))
            || apps.iter().any(|existing| {
                same_product(&existing.id, &app.name) || same_product(&existing.id, &app.id)
            })
        {
            attach_icon(&mut apps, &app.name, app.icon);
            continue;
        }
        if !use_choco {
            app.note = Some("Chocolatey disabled".to_string());
            seen.insert(normalize(&app.name));
            apps.push(app);
            continue;
        }
        match choco_match::lookup_choco(&app.name) {
            Ok(Some(id)) => {
                let key = normalize(&id);
                if seen.contains(&key) {
                    continue;
                }
                app.note = Some(format!("exe matched Chocolatey package {id}"));
                app.source = AppSource::Choco;
                app.id = id;
                seen.insert(key);
                seen.insert(normalize(&app.name));
                apps.push(app);
            }
            Ok(None) => {
                app.note = Some("no Chocolatey package".to_string());
                seen.insert(normalize(&app.name));
                apps.push(app);
            }
            Err(error) => {
                app.note = Some(format!("Chocolatey lookup failed: {error:#}"));
                seen.insert(normalize(&app.name));
                apps.push(app);
            }
        }
    }

    fill_icons(&mut apps, &icons);
    let sized: Vec<usize> = apps
        .iter()
        .enumerate()
        .filter(|(_, app)| app.source == AppSource::Exe && !app.game)
        .map(|(index, _)| index)
        .collect();
    let sized_total = sized.len().max(1);
    for (done, &index) in sized.iter().enumerate() {
        progress(
            0.7 + 0.18 * done as f32 / sized_total as f32,
            "Sizing app folders",
        );
        let path = app_files_source(&apps[index]).map(|(path, _)| path);
        apps[index].payload_bytes = path.map_or(0, |path| util::dir_size(&path));
    }
    apps.sort_by_key(|app| app.name.to_lowercase());
    progress(0.9, "Reading config folders");
    let mut result = crate::groups::discover();
    result.files.extend(crate::groups::app_config_folders(&apps));
    result.screenshots = crate::screenshots::discover();
    let mut seen_files = std::collections::HashSet::new();
    result
        .files
        .retain(|choice| seen_files.insert(choice.source.clone()));
    result.apps = apps;
    result.notes.extend(notes);
    progress(0.99, "Finishing scan");
    Ok(result)
}

fn push_unique(apps: &mut Vec<AppEntry>, seen: &mut BTreeSet<String>, found: Vec<AppEntry>) {
    for app in found {
        let id_key = normalize(&app.id);
        let name_key = normalize(&app.name);
        if id_key.is_empty() || seen.contains(&id_key) {
            continue;
        }
        seen.insert(id_key);
        if !name_key.is_empty() {
            seen.insert(name_key);
        }
        apps.push(app);
    }
}

fn winget_apps() -> Result<Vec<AppEntry>> {
    if !program_exists("winget") {
        anyhow::bail!("winget is not installed");
    }
    let dir = std::env::temp_dir().join("carryover");
    std::fs::create_dir_all(&dir)?;
    let out = dir.join("winget.json");
    let _ = std::fs::remove_file(&out);
    let out_arg = out.to_string_lossy().to_string();
    let captured = util::run(
        "winget",
        &[
            "export",
            "-o",
            &out_arg,
            "--accept-source-agreements",
            "--disable-interactivity",
        ],
    )?;
    if !out.is_file() {
        anyhow::bail!("winget export failed: {}", captured.stderr.trim());
    }
    let text = std::fs::read_to_string(&out)?;
    let parsed: WingetExport = serde_json::from_str(&text).unwrap_or(WingetExport {
        sources: Vec::new(),
    });
    let mut apps = Vec::new();
    for source in parsed.sources {
        for package in source.packages {
            apps.push(AppEntry {
                name: package.package_identifier.clone(),
                source: AppSource::Winget,
                id: package.package_identifier,
                version: package.version,
                checked: false,
                note: None,
                icon: None,
                game: false,
                app_files: None,
                payload_bytes: 0,
            });
        }
    }
    Ok(apps)
}

fn choco_apps() -> Result<Vec<AppEntry>> {
    if !program_exists("choco") {
        return Ok(Vec::new());
    }
    let captured = util::run("choco", &["list", "--limit-output"])?;
    if captured.code != 0 {
        anyhow::bail!("{}", captured.stderr.trim());
    }
    let mut apps = Vec::new();
    for line in captured.stdout.lines() {
        let mut parts = line.split('|');
        let Some(id) = parts.next().map(str::trim).filter(|id| !id.is_empty()) else {
            continue;
        };
        if id.eq_ignore_ascii_case("chocolatey") {
            continue;
        }
        let version = parts
            .next()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        apps.push(AppEntry {
            name: id.to_string(),
            source: AppSource::Choco,
            id: id.to_string(),
            version: version.map(str::to_string),
            checked: false,
            note: None,
            icon: None,
            game: false,
            app_files: None,
            payload_bytes: 0,
        });
    }
    Ok(apps)
}

fn uninstall_apps() -> Result<(Vec<AppEntry>, HashMap<String, String>)> {
    let mut apps = Vec::new();
    let mut icons = HashMap::new();
    let hives = [
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_CURRENT_USER,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
    ];
    for (hive, path) in hives {
        let root = RegKey::predef(hive);
        let Ok(key) = root.open_subkey(path) else {
            continue;
        };
        for subkey_name in key.enum_keys().filter_map(Result::ok) {
            let Ok(sub) = key.open_subkey(&subkey_name) else {
                continue;
            };
            if dword(&sub, "SystemComponent") == Some(1) {
                continue;
            }
            let Ok(name) = sub.get_value::<String, _>("DisplayName") else {
                continue;
            };
            let name = name.trim().to_string();
            if name.is_empty() || skip_uninstall_name(&name) {
                continue;
            }
            let version = sub.get_value::<String, _>("DisplayVersion").ok();
            let icon = sub
                .get_value::<String, _>("DisplayIcon")
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty());
            let location = reg_string(&sub, "InstallLocation");
            let uninstall = reg_string(&sub, "UninstallString");
            let game = looks_like_game(&name, &location, icon.as_deref().unwrap_or(""), &uninstall);
            if let Some(spec) = &icon {
                let key = normalize(&name);
                if key.len() >= 3 {
                    icons.entry(key).or_insert_with(|| spec.clone());
                }
            }
            let install_location = install_folder(&location, icon.as_deref(), &uninstall);
            let exe_path = icon
                .as_deref()
                .and_then(icons::parse_icon_spec)
                .map(|(path, _)| path)
                .filter(|path| path.is_file())
                .map(|path| path.to_string_lossy().into_owned());
            let app_files = (install_location.is_some() || exe_path.is_some()).then_some(AppFiles {
                install_location,
                exe_path,
                saved: None,
            });
            apps.push(AppEntry {
                name,
                source: AppSource::Exe,
                id: subkey_name,
                version,
                checked: false,
                note: None,
                icon,
                game,
                app_files,
                payload_bytes: 0,
            });
        }
    }
    Ok((apps, icons))
}

fn attach_icon(apps: &mut [AppEntry], name: &str, icon: Option<String>) {
    let Some(icon) = icon.filter(|value| !value.is_empty()) else {
        return;
    };
    let key = normalize(name);
    if let Some(app) = apps
        .iter_mut()
        .find(|app| normalize(&app.name) == key || normalize(&app.id) == key)
    {
        if app.icon.is_none() {
            app.icon = Some(icon);
        }
    }
}

pub fn attach_icons(apps: &mut [AppEntry]) {
    let Ok((_, icons)) = uninstall_apps() else {
        return;
    };
    fill_icons(apps, &icons);
}

pub fn merge_apps(previous: &[AppEntry], mut scanned: Vec<AppEntry>) -> (Vec<AppEntry>, usize) {
    let mut matched = vec![false; scanned.len()];
    for old in previous {
        if let Some((index, found)) = scanned
            .iter_mut()
            .enumerate()
            .find(|(_, app)| same_entry(app, old))
        {
            matched[index] = true;
            if old.checked {
                found.checked = true;
            }
            if found.icon.is_none() {
                found.icon.clone_from(&old.icon);
            }
            merge_app_files(found, old);
            if found.payload_bytes == 0 {
                found.payload_bytes = old.payload_bytes;
            }
        } else {
            scanned.push(old.clone());
        }
    }
    let added = matched.iter().filter(|seen| !**seen).count();
    scanned.sort_by_key(|app| app.name.to_lowercase());
    (scanned, added)
}

fn same_entry(left: &AppEntry, right: &AppEntry) -> bool {
    if left.source == right.source && left.id.eq_ignore_ascii_case(&right.id) {
        return true;
    }
    same_product(&left.id, &right.id) || same_product(&left.name, &right.name)
}

fn merge_app_files(found: &mut AppEntry, old: &AppEntry) {
    let Some(old_files) = old.app_files.as_ref() else {
        return;
    };
    let files = found.app_files.get_or_insert_with(AppFiles::default);
    if files.install_location.is_none() {
        files.install_location.clone_from(&old_files.install_location);
    }
    if files.exe_path.is_none() {
        files.exe_path.clone_from(&old_files.exe_path);
    }
    if files.saved.is_none() {
        files.saved.clone_from(&old_files.saved);
    }
}

/// The folder or exe to copy into the snapshot for an app with no package manager entry.
pub fn app_files_source(app: &AppEntry) -> Option<(PathBuf, bool)> {
    if let Some(files) = &app.app_files {
        if let Some(folder) = files
            .install_location
            .as_deref()
            .map(PathBuf::from)
            .filter(|path| path.is_dir() && !too_broad_for_copy(path))
        {
            return Some((folder, true));
        }
        if let Some(exe) = files
            .exe_path
            .as_deref()
            .map(PathBuf::from)
            .filter(|path| path.is_file())
        {
            return Some((exe, false));
        }
    }
    if let Some((exe, _)) = app.icon.as_deref().and_then(icons::parse_icon_spec) {
        if exe.is_file() {
            return Some((exe, false));
        }
    }
    None
}

/// A registry `InstallLocation` of a whole system folder is never copied as one app.
fn too_broad_for_copy(path: &Path) -> bool {
    if path.parent().is_none() {
        return true;
    }
    let key = path
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase();
    if key.ends_with(r"\program files") || key.ends_with(r"\program files (x86)") {
        return true;
    }
    if matches!(
        key.as_str(),
        r"c:\programdata" | r"c:\windows" | r"c:\windows\system32" | r"c:\users"
    ) {
        return true;
    }
    util::env_path("USERPROFILE").is_some_and(|home| home.as_path() == path)
}

fn is_system_folder(path: &Path) -> bool {
    let key = path.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
    key.contains(r"\windows\") || key.ends_with(r"\windows")
}

/// Pull the executable path out of an `UninstallString` like `"C:\App\uninst.exe" /S`.
fn command_exe(command: &str) -> Option<PathBuf> {
    let text = command.trim();
    if text.is_empty() {
        return None;
    }
    let head = if let Some(rest) = text.strip_prefix('"') {
        rest.split_once('"')
            .map(|(path, _)| path)
            .unwrap_or(rest)
    } else {
        text.split_once(" /").map(|(path, _)| path).unwrap_or(text)
    };
    let path = PathBuf::from(head.trim());
    path.is_file().then_some(path)
}

pub fn executable_from_command(command: &str) -> Option<PathBuf> {
    command_exe(command)
}

/// Work out an app folder from `InstallLocation`, then `DisplayIcon`, then `UninstallString`.
fn install_folder(location: &str, icon: Option<&str>, uninstall: &str) -> Option<String> {
    let direct = Path::new(location);
    if direct.is_dir() && !too_broad_for_copy(direct) {
        return Some(location.to_string());
    }
    let from_icon = icon
        .and_then(icons::parse_icon_spec)
        .map(|(path, _)| path)
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .filter(|dir| dir.is_dir() && !too_broad_for_copy(dir) && !is_system_folder(dir));
    if let Some(dir) = from_icon {
        return Some(dir.to_string_lossy().into_owned());
    }
    let from_uninstall = command_exe(uninstall)
        .filter(|exe| {
            exe.file_name()
                .and_then(|name| name.to_str())
                .is_none_or(|name| !name.eq_ignore_ascii_case("msiexec.exe"))
        })
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .filter(|dir| dir.is_dir() && !too_broad_for_copy(dir) && !is_system_folder(dir));
    from_uninstall.map(|dir| dir.to_string_lossy().into_owned())
}

/// Read install location and exe path for an uninstall key. Used to update old snapshots.
pub fn lookup_install(id: &str) -> Option<AppFiles> {
    if id.is_empty() {
        return None;
    }
    let hives = [
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_CURRENT_USER,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
    ];
    for (hive, path) in hives {
        let root = RegKey::predef(hive);
        let Ok(key) = root.open_subkey(path) else {
            continue;
        };
        let Ok(sub) = key.open_subkey(id) else {
            continue;
        };
        let location = reg_string(&sub, "InstallLocation");
        let icon = sub.get_value::<String, _>("DisplayIcon").ok();
        let uninstall = reg_string(&sub, "UninstallString");
        let install_location = install_folder(&location, icon.as_deref(), &uninstall);
        let exe_path = icon
            .as_deref()
            .and_then(icons::parse_icon_spec)
            .map(|(path, _)| path)
            .filter(|path| path.is_file())
            .map(|path| path.to_string_lossy().into_owned());
        if install_location.is_some() || exe_path.is_some() {
            return Some(AppFiles {
                install_location,
                exe_path,
                saved: None,
            });
        }
    }
    None
}

/// Mark exe apps that belong to a game store so the window can hide them.
pub fn mark_games(apps: &mut [AppEntry]) {
    let keys = installed_game_keys();
    for app in apps.iter_mut().filter(|app| app.source == AppSource::Exe) {
        if app.game
            || keys.contains(&normalize(&app.name))
            || keys.contains(&normalize(&app.id))
        {
            app.game = true;
        }
    }
}

fn fill_icons(apps: &mut [AppEntry], icons: &HashMap<String, String>) {
    for app in apps.iter_mut() {
        if app.icon.is_some() {
            continue;
        }
        if let Some(spec) = lookup_icon(icons, app) {
            app.icon = Some(spec);
        }
    }
}

fn lookup_icon(icons: &HashMap<String, String>, app: &AppEntry) -> Option<String> {
    let name = normalize(&app.name);
    let id = normalize(&app.id);
    let tail = app
        .id
        .rsplit(['.', '_', '-', '\\', '/'])
        .find(|part| !part.is_empty())
        .map(normalize)
        .unwrap_or_default();
    for key in [&name, &id, &tail] {
        if key.len() >= 2 {
            if let Some(spec) = icons.get(key.as_str()) {
                return Some(spec.clone());
            }
        }
    }
    let needle = if tail.len() >= 3 { tail } else { name };
    if needle.len() < 3 {
        return None;
    }
    icons
        .iter()
        .filter(|(key, _)| {
            key.len() >= 3 && (key.contains(&needle) || needle.contains(key.as_str()))
        })
        .min_by_key(|(key, _)| key.len().abs_diff(needle.len()))
        .map(|(_, spec)| spec.clone())
}

fn reg_string(key: &RegKey, name: &str) -> String {
    key.get_value::<String, _>(name).unwrap_or_default()
}

pub fn collapse_duplicate_packages(apps: &mut Vec<AppEntry>) -> Vec<String> {
    let mut notes = Vec::new();
    let choco_ids: Vec<String> = apps
        .iter()
        .filter(|app| app.source == AppSource::Choco)
        .map(|app| app.id.clone())
        .collect();
    let mut kept = Vec::new();
    for app in apps.drain(..) {
        if app.source == AppSource::Winget || app.source == AppSource::Scoop {
            if let Some(id) = choco_ids.iter().find(|id| same_product(&app.id, id)) {
                notes.push(format!(
                    "Keeping Chocolatey {id} and dropping {} {}.",
                    app.source.label(),
                    app.id
                ));
                continue;
            }
        }
        if app.source == AppSource::Choco {
            if let Some(base) = app.id.strip_suffix(".install") {
                if choco_ids.iter().any(|id| id.eq_ignore_ascii_case(base)) {
                    notes.push(format!(
                        "Keeping Chocolatey {base} and dropping Chocolatey {}.",
                        app.id
                    ));
                    continue;
                }
            }
        }
        kept.push(app);
    }
    *apps = kept;
    notes
}

pub fn remove_game_exes(apps: &mut Vec<AppEntry>) -> usize {
    let keys = installed_game_keys();
    let before = apps.len();
    apps.retain(|app| {
        if app.source != AppSource::Exe {
            return true;
        }
        let marked =
            app.game || keys.contains(&normalize(&app.name)) || keys.contains(&normalize(&app.id));
        !marked
    });
    before - apps.len()
}

fn installed_game_keys() -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    let hives = [
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_CURRENT_USER,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
    ];
    for (hive, path) in hives {
        let root = RegKey::predef(hive);
        let Ok(key) = root.open_subkey(path) else {
            continue;
        };
        for subkey_name in key.enum_keys().filter_map(Result::ok) {
            let Ok(sub) = key.open_subkey(&subkey_name) else {
                continue;
            };
            let name = reg_string(&sub, "DisplayName");
            if !looks_like_game(
                &name,
                &reg_string(&sub, "InstallLocation"),
                &reg_string(&sub, "DisplayIcon"),
                &reg_string(&sub, "UninstallString"),
            ) {
                continue;
            }
            let name_key = normalize(&name);
            if name_key.len() >= 3 {
                keys.insert(name_key);
            }
            let id_key = normalize(&subkey_name);
            if id_key.len() >= 3 {
                keys.insert(id_key);
            }
        }
    }
    keys
}

pub(crate) fn same_product(left: &str, right: &str) -> bool {
    let left_bare = strip_install_suffix(left);
    let right_bare = strip_install_suffix(right);
    let a = fold(&left_bare);
    let b = fold(&right_bare);
    if a.len() < 3 || b.len() < 3 {
        return false;
    }
    if a == b || versioned_name(&a, &b) {
        return true;
    }
    let a_tail = fold(last_segment(&left_bare));
    let b_tail = fold(last_segment(&right_bare));
    if !generic_tail(&a_tail) && (a_tail == b || versioned_name(&a_tail, &b)) {
        return true;
    }
    if !generic_tail(&b_tail) && (b_tail == a || versioned_name(&b_tail, &a)) {
        return true;
    }
    if let Some((_, rest)) = left_bare.split_once('.') {
        let rest = fold(rest);
        if rest == b || versioned_name(&rest, &b) {
            return true;
        }
    }
    if let Some((_, rest)) = right_bare.split_once('.') {
        let rest = fold(rest);
        if rest == a || versioned_name(&rest, &a) {
            return true;
        }
    }
    let left_tokens = tokens(&left_bare);
    let right_tokens = tokens(&right_bare);
    !left_tokens.is_empty() && left_tokens == right_tokens
}

fn strip_install_suffix(id: &str) -> String {
    let lower = id.to_ascii_lowercase();
    lower.strip_suffix(".install").unwrap_or(&lower).to_string()
}

fn fold(text: &str) -> String {
    normalize(&text.replace('+', "plus"))
}

fn last_segment(id: &str) -> &str {
    id.rsplit(['.', '\\', '/'])
        .find(|part| !part.is_empty())
        .unwrap_or(id)
}

fn generic_tail(tail: &str) -> bool {
    matches!(
        tail,
        "install" | "portable" | "launcher" | "client" | "setup" | "desktop"
    )
}

fn versioned_name(short: &str, long: &str) -> bool {
    let (short, long) = if short.len() <= long.len() {
        (short, long)
    } else {
        (long, short)
    };
    short.len() >= 3
        && long.starts_with(short)
        && long[short.len()..]
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_digit())
}

fn tokens(text: &str) -> BTreeSet<String> {
    text.replace('+', "plus")
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|part| part.len() >= 2)
        .map(|part| part.to_ascii_lowercase())
        .collect()
}

pub(crate) fn looks_like_game(name: &str, location: &str, icon: &str, uninstall: &str) -> bool {
    let lower = format!("{name}\n{location}\n{icon}\n{uninstall}").to_ascii_lowercase();
    if lower.contains("sdk") && lower.contains("rockstar games") {
        return false;
    }
    if lower.contains("steam://uninstall") {
        return true;
    }
    let blob = lower.replace('/', "\\");
    const MARKERS: &[&str] = &[
        r"\steamapps\",
        r"\epic games\",
        r"\gog galaxy\",
        r"\gog games\",
        r"\ubisoft game launcher\games\",
        r"\ubisoft connect\games\",
        r"\xboxgames\",
        r"\riot games\",
        r"\battle.net\",
        r"\origin games\",
        r"\ea games\",
        r"\rockstar games\",
        "com.epicgames.launcher",
    ];
    MARKERS.iter().any(|marker| blob.contains(marker))
}

fn dword(key: &RegKey, name: &str) -> Option<u32> {
    key.get_value(name).ok()
}

fn skip_uninstall_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    const SKIP: [&str; 8] = [
        "update for",
        "security update",
        "hotfix",
        "microsoft visual c++",
        "windows software development kit",
        "microsoft .net",
        "vs_community",
        "microsoft edge webview",
    ];
    SKIP.iter().any(|needle| lower.contains(needle))
}

#[derive(Debug, Deserialize)]
struct WingetExport {
    #[serde(rename = "Sources", default)]
    sources: Vec<WingetSource>,
}

#[derive(Debug, Deserialize)]
struct WingetSource {
    #[serde(rename = "Packages", default)]
    packages: Vec<WingetPackage>,
}

#[derive(Debug, Deserialize)]
struct WingetPackage {
    #[serde(rename = "PackageIdentifier")]
    package_identifier: String,
    #[serde(rename = "Version")]
    version: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, id: &str) -> AppEntry {
        AppEntry {
            name: name.to_string(),
            source: AppSource::Winget,
            id: id.to_string(),
            version: None,
            checked: false,
            note: None,
            icon: None,
            game: false,
            app_files: None,
            payload_bytes: 0,
        }
    }

    #[test]
    fn winget_id_picks_up_the_uninstall_icon() {
        let mut apps = vec![
            app("Git.Git", "Git.Git"),
            app("VideoLAN.VLC", "VideoLAN.VLC"),
        ];
        let mut icons = HashMap::new();
        icons.insert("git".to_string(), r"C:\git.exe,0".to_string());
        icons.insert("vlcmediaplayer".to_string(), r"C:\vlc.exe,0".to_string());
        fill_icons(&mut apps, &icons);
        assert_eq!(apps[0].icon.as_deref(), Some(r"C:\git.exe,0"));
        assert_eq!(apps[1].icon.as_deref(), Some(r"C:\vlc.exe,0"));
    }

    fn entry(source: AppSource, id: &str) -> AppEntry {
        AppEntry {
            name: id.to_string(),
            source,
            id: id.to_string(),
            version: None,
            checked: true,
            note: None,
            icon: None,
            game: false,
            app_files: None,
            payload_bytes: 0,
        }
    }

    #[test]
    fn choco_wins_when_winget_lists_the_same_program() {
        let mut apps = vec![
            entry(AppSource::Winget, "7zip.7zip"),
            entry(AppSource::Choco, "7zip"),
            entry(AppSource::Choco, "7zip.install"),
            entry(AppSource::Winget, "GitHub.GitHubDesktop"),
            entry(AppSource::Choco, "github"),
            entry(AppSource::Winget, "Python.Launcher"),
            entry(AppSource::Choco, "prismlauncher"),
            entry(AppSource::Winget, "Notepad++.Notepad++"),
            entry(AppSource::Choco, "notepadplusplus"),
        ];
        let notes = collapse_duplicate_packages(&mut apps);
        let ids: Vec<&str> = apps.iter().map(|app| app.id.as_str()).collect();
        assert!(ids.contains(&"7zip"));
        assert!(!ids.contains(&"7zip.7zip"));
        assert!(!ids.contains(&"7zip.install"));
        assert!(ids.contains(&"GitHub.GitHubDesktop"));
        assert!(ids.contains(&"github"));
        assert!(ids.contains(&"Python.Launcher"));
        assert!(ids.contains(&"prismlauncher"));
        assert!(!ids.contains(&"Notepad++.Notepad++"));
        assert!(ids.contains(&"notepadplusplus"));
        assert!(notes.iter().any(|note| note.contains("7zip.7zip")));
    }

    #[test]
    fn steam_uninstall_marks_a_game() {
        assert!(looks_like_game(
            "Left 4 Dead 2",
            "",
            "",
            r#""C:\Program Files (x86)\Steam\steam.exe" steam://uninstall/550"#,
        ));
        assert!(!looks_like_game(
            "7-Zip",
            r"C:\Program Files\7-Zip",
            r"C:\Program Files\7-Zip\7zFM.exe",
            r"C:\Program Files\7-Zip\Uninstall.exe",
        ));
        assert!(!looks_like_game(
            "Rockstar Games SDK",
            r"C:\Program Files\Rockstar Games\Rockstar Games SDK",
            "",
            "",
        ));
    }

    #[test]
    fn scan_keeps_loaded_checks_and_adds_the_rest() {
        let mut loaded = entry(AppSource::Choco, "7zip");
        loaded.checked = true;
        let mut seven = entry(AppSource::Choco, "7zip");
        seven.checked = false;
        let mut git = entry(AppSource::Winget, "Git.Git");
        git.checked = false;
        let scanned = vec![seven, git];
        let (apps, added) = merge_apps(&[loaded], scanned);
        assert_eq!(added, 1);
        assert!(apps.iter().any(|app| app.id == "7zip" && app.checked));
        assert!(apps.iter().any(|app| app.id == "Git.Git" && !app.checked));
    }

    #[test]
    fn broad_system_folders_are_not_app_folders() {
        assert!(too_broad_for_copy(Path::new(r"C:\Program Files")));
        assert!(too_broad_for_copy(Path::new(r"C:\")));
        assert!(!too_broad_for_copy(Path::new(r"C:\Program Files\App")));
    }

    #[test]
    fn finds_install_folder_from_icon_and_uninstall() {
        let root =
            std::env::temp_dir().join(format!("carryover-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let app_dir = root.join("MagicQ PC");
        std::fs::create_dir_all(&app_dir).expect("app dir");
        std::fs::write(app_dir.join("MagicQ.exe"), b"x").expect("exe");
        std::fs::write(app_dir.join("uninst.exe"), b"x").expect("uninst");
        let folder = app_dir.to_string_lossy().into_owned();
        assert_eq!(install_folder(&folder, None, "").as_deref(), Some(folder.as_str()));
        let icon = format!("{},0", app_dir.join("MagicQ.exe").display());
        assert_eq!(install_folder("", Some(icon.as_str()), ""), Some(folder.clone()));
        let uninstall = format!(r#""{}" /S"#, app_dir.join("uninst.exe").display());
        assert_eq!(install_folder("", None, &uninstall), Some(folder));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rescan_keeps_a_saved_exe_payload() {
        let mut old = entry(AppSource::Exe, "old-key");
        old.app_files = Some(AppFiles {
            install_location: Some(r"C:\App".to_string()),
            exe_path: None,
            saved: Some(crate::model::SavedApp {
                rel_in_snapshot: "apps/app-0-old".to_string(),
                kind: crate::model::SavedKind::Folder,
                restore_to: r"C:\App".to_string(),
                exe_path: None,
                installer: None,
                bytes: 3,
            }),
        });
        let mut scanned = entry(AppSource::Exe, "old-key");
        scanned.app_files = Some(AppFiles {
            install_location: Some(r"C:\App".to_string()),
            exe_path: None,
            saved: None,
        });
        let (apps, _) = merge_apps(&[old], vec![scanned]);
        assert!(apps[0]
            .app_files
            .as_ref()
            .and_then(|files| files.saved.as_ref())
            .is_some());
    }
}
