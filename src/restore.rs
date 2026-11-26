use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, Result};

use crate::drivers;
use crate::model::{AppSource, LookSettings, Manifest, SavedPath};
use crate::util::{self, command, copy_tree, is_admin, relaunch_elevated, LogFile};

pub fn restore(snapshot: &Path) -> Result<()> {
    let snapshot = snapshot
        .canonicalize()
        .unwrap_or_else(|_| snapshot.to_path_buf());
    if !is_admin() {
        relaunch_elevated(&snapshot)?;
        return Ok(());
    }
    let mut log = LogFile::create(&snapshot.join("restore.log"))?;
    log.line("Restore started.");
    let manifest = load_manifest(&snapshot, &mut log)?;

    step(&mut log, "privacy.sexy", |log| run_privacy(&snapshot, log));
    step(&mut log, "chocolatey", |log| {
        ensure_chocolatey(&manifest, log)
    });
    step(&mut log, "drivers", drivers::install);
    step(&mut log, "packages", |log| install_packages(&manifest, log));
    step(&mut log, "editor extensions", |log| {
        install_extensions(&manifest, log)
    });
    step(&mut log, "files", |log| {
        restore_paths(&snapshot, &manifest.files, log)
    });
    step(&mut log, "bookmarks", |log| {
        restore_paths(&snapshot, &manifest.bookmarks, log)
    });
    step(&mut log, "browser profiles", |log| {
        restore_paths(&snapshot, &manifest.browser_profiles, log)
    });
    step(&mut log, "settings", |log| {
        apply_look(&snapshot, manifest.look.as_ref(), log)
    });
    log.line("Restore finished.");
    Ok(())
}

fn step(log: &mut LogFile, name: &str, action: impl FnOnce(&mut LogFile) -> Result<()>) {
    log.line(&format!("-- {name}"));
    if let Err(error) = action(log) {
        log.line(&format!("FAILED {name}: {error:#}"));
    }
}

fn load_manifest(snapshot: &Path, log: &mut LogFile) -> Result<Manifest> {
    let path = snapshot.join("manifest.json");
    let text = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let manifest: Manifest = serde_json::from_str(&text).context("parse manifest")?;
    log.line(&format!(
        "Snapshot has {} apps and {} file groups.",
        manifest.apps.len(),
        manifest.files.len()
    ));
    Ok(manifest)
}

fn run_privacy(snapshot: &Path, log: &mut LogFile) -> Result<()> {
    let script = snapshot.join("privacy-script.bat");
    if !script.is_file() {
        log.line("privacy-script.bat is not in the snapshot. Skipped.");
        return Ok(());
    }
    let child = command("cmd")
        .args(["/c", &script.to_string_lossy()])
        .current_dir(snapshot)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("start privacy.sexy")?;
    let output = child.wait_with_output().context("wait for privacy.sexy")?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !stdout.trim().is_empty() {
        log.line(stdout.trim());
    }
    log.line(&format!(
        "privacy.sexy exit {}",
        output.status.code().unwrap_or(-1)
    ));
    Ok(())
}

fn ensure_chocolatey(manifest: &Manifest, log: &mut LogFile) -> Result<()> {
    let needed = manifest
        .apps
        .iter()
        .any(|app| app.source == AppSource::Choco);
    if !needed {
        log.line("No Chocolatey packages selected.");
        return Ok(());
    }
    if util::program_exists("choco") {
        log.line("Chocolatey is already installed.");
        return Ok(());
    }
    log.line("Installing Chocolatey.");
    let captured = util::run_ps(
        "Set-ExecutionPolicy Bypass -Scope Process -Force; iex ((New-Object System.Net.WebClient).DownloadString('https://community.chocolatey.org/install.ps1'))",
    )?;
    log.line(&captured.stdout);
    if captured.code != 0 {
        anyhow::bail!("Chocolatey install failed: {}", captured.stderr.trim());
    }
    Ok(())
}

fn install_packages(manifest: &Manifest, log: &mut LogFile) -> Result<()> {
    let scoop_needed = manifest
        .apps
        .iter()
        .any(|app| app.source == AppSource::Scoop);
    if scoop_needed && !util::program_exists("scoop") {
        log.line("Installing Scoop.");
        let captured = util::run_ps(
            "Set-ExecutionPolicy -Scope CurrentUser RemoteSigned -Force; irm get.scoop.sh | iex",
        )?;
        log.line(&captured.stdout);
        if captured.code != 0 {
            log.line(&format!("Scoop install failed: {}", captured.stderr.trim()));
        }
    }
    for app in &manifest.apps {
        match app.source {
            AppSource::Choco => {
                log.line(&format!("choco install {}", app.id));
                let choco = choco_program();
                let captured = util::run(&choco, &["install", &app.id, "-y", "--no-progress"])?;
                log.line(trim_tail(&captured.stdout));
                if captured.code != 0 {
                    log.line(&format!("FAILED {}: {}", app.id, captured.stderr.trim()));
                }
            }
            AppSource::Winget => {
                log.line(&format!("winget install {}", app.id));
                let captured = util::run(
                    "winget",
                    &[
                        "install",
                        "--id",
                        &app.id,
                        "-e",
                        "--silent",
                        "--accept-package-agreements",
                        "--accept-source-agreements",
                        "--disable-interactivity",
                    ],
                )?;
                log.line(trim_tail(&captured.stdout));
                if captured.code != 0 {
                    log.line(&format!("FAILED {}: {}", app.id, captured.stderr.trim()));
                }
            }
            AppSource::Scoop => {
                log.line(&format!("scoop install {}", app.id));
                let scoop = scoop_program();
                let captured = util::run(&scoop, &["install", &app.id])?;
                log.line(trim_tail(&captured.stdout));
                if captured.code != 0 {
                    log.line(&format!("FAILED {}: {}", app.id, captured.stderr.trim()));
                }
            }
            AppSource::Exe => {
                log.line(&format!("No Chocolatey package for {}. Skipped.", app.name));
            }
        }
    }
    Ok(())
}

fn install_extensions(manifest: &Manifest, log: &mut LogFile) -> Result<()> {
    for set in &manifest.extensions {
        let program = editor_program(&set.editor);
        for spec in &set.specs {
            log.line(&format!("{} --install-extension {spec}", set.editor));
            let captured = util::run(&program, &["--install-extension", spec])?;
            if captured.code != 0 {
                log.line(&format!("FAILED {spec}: {}", captured.stderr.trim()));
            }
        }
    }
    Ok(())
}

fn choco_program() -> String {
    let installed = PathBuf::from(r"C:\ProgramData\chocolatey\bin\choco.exe");
    if installed.is_file() {
        installed.to_string_lossy().to_string()
    } else {
        "choco".to_string()
    }
}

fn scoop_program() -> String {
    util::env_path("USERPROFILE")
        .map(|path| path.join(r"scoop\shims\scoop.cmd"))
        .filter(|path| path.is_file())
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_else(|| "scoop".to_string())
}

fn editor_program(editor: &str) -> String {
    if util::program_exists(editor) {
        return editor.to_string();
    }
    let local = util::env_path("LOCALAPPDATA");
    let candidates = match editor {
        "codium" => [
            local
                .as_ref()
                .map(|path| path.join(r"Programs\VSCodium\bin\codium.cmd")),
            Some(PathBuf::from(r"C:\Program Files\VSCodium\bin\codium.cmd")),
        ],
        "code" => [
            local
                .as_ref()
                .map(|path| path.join(r"Programs\Microsoft VS Code\bin\code.cmd")),
            Some(PathBuf::from(
                r"C:\Program Files\Microsoft VS Code\bin\code.cmd",
            )),
        ],
        _ => [None, None],
    };
    candidates
        .into_iter()
        .flatten()
        .find(|path| path.is_file())
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_else(|| editor.to_string())
}

fn restore_paths(snapshot: &Path, files: &[SavedPath], log: &mut LogFile) -> Result<()> {
    for file in files {
        let source = snapshot.join(&file.rel_in_snapshot);
        let dest = file.resolve();
        if !source.exists() {
            log.line(&format!("Missing snapshot file for {}", file.label));
            continue;
        }
        log.line(&format!("Restore {} -> {}", file.label, dest.display()));
        if let Err(error) = copy_tree(&source, &dest, None) {
            log.line(&format!("FAILED {}: {error:#}", file.label));
        }
    }
    Ok(())
}

fn apply_look(snapshot: &Path, look: Option<&LookSettings>, log: &mut LogFile) -> Result<()> {
    let Some(look) = look else {
        log.line("Look and Explorer settings were not selected.");
        return Ok(());
    };
    if let Some(wallpaper) = &look.wallpaper {
        let source = snapshot.join(&wallpaper.rel_in_snapshot);
        let dest = wallpaper.resolve();
        if source.is_file() {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&source, &dest)?;
            set_wallpaper(&dest, log)?;
        }
    }
    write_dword(
        winreg::enums::HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\DWM",
        "AccentColor",
        look.accent,
    )?;
    let personalize = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    write_dword(
        winreg::enums::HKEY_CURRENT_USER,
        personalize,
        "AppsUseLightTheme",
        look.apps_light,
    )?;
    write_dword(
        winreg::enums::HKEY_CURRENT_USER,
        personalize,
        "SystemUsesLightTheme",
        look.system_light,
    )?;
    write_dword(
        winreg::enums::HKEY_CURRENT_USER,
        personalize,
        "EnableTransparency",
        look.transparency,
    )?;
    let advanced = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
    write_dword(
        winreg::enums::HKEY_CURRENT_USER,
        advanced,
        "TaskbarAl",
        look.taskbar_alignment,
    )?;
    write_dword(
        winreg::enums::HKEY_CURRENT_USER,
        advanced,
        "Hidden",
        look.show_hidden,
    )?;
    write_dword(
        winreg::enums::HKEY_CURRENT_USER,
        advanced,
        "HideFileExt",
        look.hide_file_ext,
    )?;
    let _ = util::run(
        "powershell",
        &[
            "-NoProfile",
            "-Command",
            "Stop-Process -Name explorer -Force -ErrorAction SilentlyContinue",
        ],
    );
    log.line("Wallpaper, color, and Explorer settings applied.");
    Ok(())
}

fn set_wallpaper(path: &Path, log: &mut LogFile) -> Result<()> {
    let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    let (key, _) = hkcu.create_subkey(r"Control Panel\Desktop")?;
    key.set_value("Wallpaper", &path.to_string_lossy().to_string())?;
    let script = format!(
        r#"Add-Type -TypeDefinition 'using System.Runtime.InteropServices; public class Wall {{ [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern bool SystemParametersInfo(int a, int b, string c, int d); }}'; [Wall]::SystemParametersInfo(20, 0, '{}', 3) | Out-Null"#,
        path.display().to_string().replace('\'', "''")
    );
    let captured = util::run_ps(&script)?;
    if captured.code != 0 {
        log.line(&format!(
            "Wallpaper refresh failed: {}",
            captured.stderr.trim()
        ));
    }
    Ok(())
}

fn write_dword(hive: winreg::HKEY, path: &str, name: &str, value: Option<u32>) -> Result<()> {
    let Some(value) = value else {
        return Ok(());
    };
    let root = winreg::RegKey::predef(hive);
    let (key, _) = root.create_subkey(path)?;
    key.set_value(name, &value)?;
    Ok(())
}

fn trim_tail(text: &str) -> &str {
    let trimmed = text.trim();
    if trimmed.len() <= 1200 {
        return trimmed;
    }
    let mut start = trimmed.len() - 1200;
    while !trimmed.is_char_boundary(start) {
        start += 1;
    }
    &trimmed[start..]
}
