use std::collections::BTreeSet;

use anyhow::Result;
use serde::Deserialize;
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use winreg::RegKey;

use crate::choco_match::{self, normalize};
use crate::model::{AppEntry, AppSource, ScanResult};
use crate::util::{self, program_exists};

pub fn scan() -> Result<ScanResult> {
    let mut notes = Vec::new();
    let mut apps = Vec::new();
    let mut seen = BTreeSet::new();

    match winget_apps() {
        Ok(found) => push_unique(&mut apps, &mut seen, found),
        Err(error) => notes.push(format!("winget: {error:#}")),
    }
    match choco_apps() {
        Ok(found) => push_unique(&mut apps, &mut seen, found),
        Err(error) => notes.push(format!("chocolatey: {error:#}")),
    }
    match scoop_apps() {
        Ok(found) => push_unique(&mut apps, &mut seen, found),
        Err(error) => notes.push(format!("scoop: {error:#}")),
    }

    let exe_apps = uninstall_apps()?;
    for mut app in exe_apps {
        if seen.contains(&normalize(&app.name)) || seen.contains(&normalize(&app.id)) {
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

    apps.sort_by_key(|app| app.name.to_lowercase());
    let mut result = crate::groups::discover();
    result.apps = apps;
    result.notes.extend(notes);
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
    let dir = std::env::temp_dir().join("reinstall-helper");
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
        });
    }
    Ok(apps)
}

fn scoop_apps() -> Result<Vec<AppEntry>> {
    if !program_exists("scoop") {
        return Ok(Vec::new());
    }
    let captured = util::run("scoop", &["export"])?;
    if captured.code != 0 {
        anyhow::bail!("{}", captured.stderr.trim());
    }
    let value: serde_json::Value =
        serde_json::from_str(&captured.stdout).unwrap_or(serde_json::Value::Null);
    let apps_value = value.get("apps").cloned().unwrap_or(value);
    let Some(list) = apps_value.as_array() else {
        return Ok(Vec::new());
    };
    let mut apps = Vec::new();
    for item in list {
        let Some(name) = item.get("name").and_then(|name| name.as_str()) else {
            continue;
        };
        let version = item
            .get("version")
            .and_then(|version| version.as_str())
            .map(str::to_string);
        apps.push(AppEntry {
            name: name.to_string(),
            source: AppSource::Scoop,
            id: name.to_string(),
            version,
            checked: false,
            note: None,
        });
    }
    Ok(apps)
}

fn uninstall_apps() -> Result<Vec<AppEntry>> {
    let mut apps = Vec::new();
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
            apps.push(AppEntry {
                name,
                source: AppSource::Exe,
                id: subkey_name,
                version,
                checked: false,
                note: None,
            });
        }
    }
    Ok(apps)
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
