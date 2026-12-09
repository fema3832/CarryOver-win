use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, Result};

use crate::drivers;
use crate::model::{
    AppEntry, AppSource, CursorScheme, DriverMode, LookSettings, Manifest, PrivacyFlavor,
    SavedKind, SavedPath, StartupEntry, SystemChoice, TaskEntry, TweakSelection,
};
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use winreg::RegKey;
use crate::util::{self, command, copy_tree, is_admin, relaunch_elevated, LogFile};

pub fn restore(snapshot: &Path, folders_chosen: bool) -> Result<()> {
    let snapshot = snapshot
        .canonicalize()
        .unwrap_or_else(|_| snapshot.to_path_buf());
    if !folders_chosen {
        let mut manifest = read_manifest(&snapshot)?;
        if choose_folders(&mut manifest.files)? {
            write_manifest(&snapshot, &manifest)?;
        }
    }
    if !is_admin() {
        relaunch_elevated(&snapshot)?;
        return Ok(());
    }
    let mut log = LogFile::create(&snapshot.join("restore.log"))?;
    log.line("Restore started.");
    let manifest = load_manifest(&snapshot, &mut log)?;
    let mut reboot: Vec<String> = Vec::new();

    step(&mut log, "defender exclusion", |log| {
        set_defender_exclusion(&snapshot, log)
    });
    step(&mut log, "privacy script", |log| {
        ensure_privacy_script(&snapshot, &manifest, log)
    });
    step(&mut log, "privacy.sexy", |log| run_privacy(&snapshot, log));
    step(&mut log, "network", |log| {
        drivers::ensure_network(log);
        Ok(())
    });
    step(&mut log, "chocolatey", |log| {
        ensure_chocolatey(&manifest, log)
    });
    step(&mut log, "winget", |log| ensure_winget(&manifest, log));
    step(&mut log, "drivers", |log| {
        if manifest.drivers == DriverMode::Offline {
            install_offline_drivers(&snapshot, log)
        } else {
            drivers::install(log)
        }
    });
    step(&mut log, "driver check", report_problem_devices);
    step(&mut log, "packages", |log| {
        install_packages(&manifest, log, &mut reboot)
    });
    step(&mut log, "app files", |log| {
        restore_app_files(&snapshot, &manifest.apps, manifest.shortcuts, log)
    });
    step(&mut log, "editor extensions", |log| {
        install_extensions(&manifest, log)
    });
    step(&mut log, "files", |log| {
        restore_paths(&snapshot, &manifest.files, log)?;
        restore_paths(&snapshot, &manifest.screenshots, log)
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
    step(&mut log, "cursors", |log| {
        restore_cursor_scheme(&snapshot, log)
    });
    step(&mut log, "tweaks", |log| {
        apply_tweaks(&manifest.tweaks, log)
    });
    step(&mut log, "scripts", |log| run_scripts(&snapshot, log));
    step(&mut log, "defender cleanup", |log| {
        clear_defender_exclusion(&snapshot, log)
    });
    step(&mut log, "system state", |log| {
        restore_system(&snapshot, &manifest.system, log)
    });
    drivers::allow_windows_update_after_restore(&mut log);
    log_reboot_summary(&reboot, &mut log)?;
    log.line("Restore finished.");
    Ok(())
}

pub fn restore_step(snapshot: &Path, step: &str) -> Result<()> {
    let snapshot = snapshot
        .canonicalize()
        .unwrap_or_else(|_| snapshot.to_path_buf());
    let mut log = LogFile::create(&snapshot.join(format!("step-{step}.log")))?;
    log.line(&format!("Step {step} started."));
    let manifest = read_manifest(&snapshot)?;
    let mut reboot = Vec::new();
    match step {
        "apps" => restore_app_files(&snapshot, &manifest.apps, manifest.shortcuts, &mut log)?,
        "files" => {
            restore_paths(&snapshot, &manifest.files, &mut log)?;
            restore_paths(&snapshot, &manifest.screenshots, &mut log)?;
        }
        "bookmarks" => restore_paths(&snapshot, &manifest.bookmarks, &mut log)?,
        "profiles" => restore_paths(&snapshot, &manifest.browser_profiles, &mut log)?,
        "extensions" => install_extensions(&manifest, &mut log)?,
        "settings" => apply_look(&snapshot, manifest.look.as_ref(), &mut log)?,
        "cursors" => restore_cursor_scheme(&snapshot, &mut log)?,
        "tweaks" => apply_tweaks(&manifest.tweaks, &mut log)?,
        "scripts" => run_scripts(&snapshot, &mut log)?,
        "system" => restore_system(&snapshot, &manifest.system, &mut log)?,
        "packages" => {
            ensure_chocolatey(&manifest, &mut log)?;
            ensure_winget(&manifest, &mut log)?;
            install_packages(&manifest, &mut log, &mut reboot)?;
            log_reboot_summary(&reboot, &mut log)?;
        }
        "drivers" => {
            if manifest.drivers == DriverMode::Offline {
                install_offline_drivers(&snapshot, &mut log)?;
            } else {
                drivers::install(&mut log)?;
            }
        }
        "privacy" => {
            ensure_privacy_script(&snapshot, &manifest, &mut log)?;
            run_privacy(&snapshot, &mut log)?;
        }
        "defender" => set_defender_exclusion(&snapshot, &mut log)?,
        other => anyhow::bail!("unknown step: {other}"),
    }
    log.line("Step finished.");
    Ok(())
}

fn step(log: &mut LogFile, name: &str, action: impl FnOnce(&mut LogFile) -> Result<()>) {
    log.line(&format!("-- {name}"));
    if let Err(error) = action(log) {
        log.line(&format!("FAILED {name}: {error:#}"));
    }
}

fn read_manifest(snapshot: &Path) -> Result<Manifest> {
    let path = snapshot.join("manifest.json");
    let text = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    serde_json::from_str(util::strip_bom(&text)).context("parse manifest")
}

fn write_manifest(snapshot: &Path, manifest: &Manifest) -> Result<()> {
    let path = snapshot.join("manifest.json");
    let text = serde_json::to_string_pretty(manifest)?;
    fs::write(&path, text).with_context(|| format!("write {}", path.display()))
}

fn choose_folders(files: &mut [SavedPath]) -> Result<bool> {
    if files.is_empty() || !io::stdin().is_terminal() {
        return Ok(false);
    }
    println!();
    println!("Saved folders. Enter keeps this list. A number flips that folder.");
    for (index, file) in files.iter().enumerate() {
        let mark = if file.include_on_restore() {
            "yes"
        } else {
            "no "
        };
        println!(
            "  {:>2}  {mark}  {}  ->  {}",
            index + 1,
            file.label,
            file.resolve().display()
        );
    }
    print!("> ");
    io::stdout().flush().context("show the folder list")?;
    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .context("read the folder list")?;
    let mut chosen: Vec<bool> = files.iter().map(SavedPath::include_on_restore).collect();
    for token in line.split_whitespace() {
        let Ok(number) = token.parse::<usize>() else {
            continue;
        };
        let Some(flag) = chosen.get_mut(number.wrapping_sub(1)) else {
            continue;
        };
        *flag = !*flag;
    }
    for (file, flag) in files.iter_mut().zip(chosen) {
        file.restore = Some(flag);
        let mark = if flag { "include" } else { "skip" };
        println!("{mark} {}", file.label);
    }
    Ok(true)
}

fn load_manifest(snapshot: &Path, log: &mut LogFile) -> Result<Manifest> {
    let manifest = read_manifest(snapshot)?;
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
    if !manifest.use_choco {
        log.line("Chocolatey is disabled in this snapshot.");
        return Ok(());
    }
    let needed = manifest
        .apps
        .iter()
        .any(|app| app.source == AppSource::Choco);
    if !needed {
        log.line("No Chocolatey packages selected.");
        return Ok(());
    }
    install_chocolatey(log)
}

fn install_chocolatey(log: &mut LogFile) -> Result<()> {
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

fn ensure_winget(manifest: &Manifest, log: &mut LogFile) -> Result<()> {
    let needed = manifest
        .apps
        .iter()
        .any(|app| app.source == AppSource::Winget);
    if !needed {
        log.line("No winget packages selected.");
        return Ok(());
    }
    if util::program_exists("winget") {
        log.line("winget is already available.");
        return Ok(());
    }
    if !manifest.use_choco {
        log.line("winget is missing and Chocolatey is disabled; winget packages are skipped.");
        return Ok(());
    }
    log.line("winget is missing. Installing winget-cli with Chocolatey.");
    install_chocolatey(log)?;
    let captured = util::run(
        &choco_program(),
        &["install", "winget-cli", "-y", "--no-progress"],
    )?;
    log.line(trim_tail(&captured.stdout));
    if captured.code != 0 {
        log.line(&format!(
            "winget-cli install failed: {}",
            captured.stderr.trim()
        ));
    }
    if util::program_exists("winget") {
        log.line("winget is now available.");
    } else {
        log.line("winget is still missing; winget packages may fail.");
    }
    Ok(())
}

fn install_packages(
    manifest: &Manifest,
    log: &mut LogFile,
    reboot: &mut Vec<String>,
) -> Result<()> {
    for app in &manifest.apps {
        match app.source {
            AppSource::Choco => {
                if !manifest.use_choco {
                    log.line(&format!(
                        "Skipped {}: Chocolatey is disabled in this snapshot.",
                        app.id
                    ));
                    continue;
                }
                log.line(&format!("choco install {}", app.id));
                let choco = choco_program();
                let captured = util::run(&choco, &["install", &app.id, "-y", "--no-progress"])?;
                log.line(trim_tail(&captured.stdout));
                note_install(&captured, &format!("choco {}", app.id), log, reboot);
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
                note_install(&captured, &format!("winget {}", app.id), log, reboot);
            }
            AppSource::Scoop => {
                log.line(&format!("Skipped {}: scoop support was removed.", app.id));
            }
            AppSource::Exe => {
                log.line(&format!("No Chocolatey package for {}. Skipped.", app.name));
            }
        }
    }
    Ok(())
}

fn note_install(
    captured: &util::Captured,
    label: &str,
    log: &mut LogFile,
    reboot: &mut Vec<String>,
) {
    if captured.code == 3010 || captured.code == 1641 {
        log.line(&format!("{label}: restart required ({})", captured.code));
        reboot.push(label.to_string());
    } else if captured.code != 0 {
        log.line(&format!("FAILED {label}: {}", captured.stderr.trim()));
    }
}

fn restore_app_files(
    snapshot: &Path,
    apps: &[AppEntry],
    shortcuts: bool,
    log: &mut LogFile,
) -> Result<()> {
    for app in apps.iter().filter(|app| app.source == AppSource::Exe) {
        let Some(saved) = app.app_files.as_ref().and_then(|files| files.saved.as_ref()) else {
            log.line(&format!("No package or saved files for {}. Skipped.", app.name));
            continue;
        };
        let source = snapshot.join(&saved.rel_in_snapshot);
        if !source.exists() {
            log.line(&format!("Missing snapshot copy for {}", app.name));
            continue;
        }
        let dest = PathBuf::from(&saved.restore_to);
        let mut installed = false;
        if let Some(installer) = &saved.installer {
            let path = snapshot.join(installer);
            if path.is_file() {
                log.line(&format!(
                    "Run installer for {}: {}",
                    app.name,
                    path.display()
                ));
                match run_installer(&path, log) {
                    Ok(true) => installed = true,
                    Ok(false) => log.line(&format!(
                        "Installer for {} did not finish cleanly; copying files instead.",
                        app.name
                    )),
                    Err(error) => {
                        log.line(&format!("Installer for {} failed: {error:#}", app.name));
                    }
                }
            }
        }
        if !installed {
            let result = match saved.kind {
                SavedKind::Folder => copy_tree(&source, &dest, None).map(|_| ()),
                SavedKind::File => copy_file(&source, &dest),
            };
            match result {
                Ok(()) => log.line(&format!("Restore {} -> {}", app.name, dest.display())),
                Err(error) => log.line(&format!("FAILED {}: {error:#}", app.name)),
            }
        }
        if shortcuts {
            if let Some(exe) = &saved.exe_path {
                create_shortcut(&app.name, exe, log);
            }
        }
    }
    Ok(())
}

fn copy_file(source: &Path, dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(source, dest).with_context(|| format!("copy {}", source.display()))?;
    Ok(())
}

fn run_installer(path: &Path, log: &mut LogFile) -> Result<bool> {
    let text = path.to_string_lossy();
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let captured = if ext == "msi" {
        util::run("msiexec", &["/i", text.as_ref(), "/qn", "/norestart"])?
    } else {
        util::run(
            text.as_ref(),
            &["/S", "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"],
        )?
    };
    let stdout = captured.stdout.trim();
    if !stdout.is_empty() {
        log.line(stdout);
    }
    let stderr = captured.stderr.trim();
    if !stderr.is_empty() {
        log.line(stderr);
    }
    Ok(captured.code == 0)
}

fn create_shortcut(name: &str, exe: &str, log: &mut LogFile) {
    let target = Path::new(exe);
    if !target.is_file() {
        log.line(&format!("Skip shortcut for {name}: {exe} is missing."));
        return;
    }
    let Some(programs) = util::env_path("APPDATA")
        .map(|path| path.join(r"Microsoft\Windows\Start Menu\Programs"))
    else {
        return;
    };
    let link = programs.join(format!("{}.lnk", safe_name(name)));
    let working = target
        .parent()
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_default();
    let script = format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}');$s.TargetPath='{}';$s.WorkingDirectory='{}';$s.Save()",
        escape_quote(&link.to_string_lossy()),
        escape_quote(exe),
        escape_quote(&working),
    );
    match util::run_ps(&script) {
        Ok(captured) if captured.code == 0 => {
            log.line(&format!("Created shortcut {}.", link.display()));
        }
        Ok(captured) => {
            log.line(&format!(
                "Shortcut for {name} failed: {}",
                captured.stderr.trim()
            ));
        }
        Err(error) => log.line(&format!("Shortcut for {name} failed: {error:#}")),
    }
}

fn escape_quote(text: &str) -> String {
    text.replace('\'', "''")
}

fn safe_name(name: &str) -> String {
    name.chars()
        .map(|ch| {
            if matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                ch
            }
        })
        .collect()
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

fn editor_program(editor: &str) -> String {
    let local = util::env_path("LOCALAPPDATA");
    let mut candidates = Vec::new();
    match editor {
        "codium" => {
            candidates.push(PathBuf::from(r"C:\Program Files\VSCodium\bin\codium.cmd"));
            if let Some(path) = &local {
                candidates.push(path.join(r"Programs\VSCodium\bin\codium.cmd"));
            }
        }
        "code" => {
            candidates.push(PathBuf::from(
                r"C:\Program Files\Microsoft VS Code\bin\code.cmd",
            ));
            if let Some(path) = &local {
                candidates.push(path.join(r"Programs\Microsoft VS Code\bin\code.cmd"));
            }
        }
        "cursor" => {
            if let Some(path) = &local {
                candidates.push(path.join(r"Programs\cursor\resources\app\bin\cursor.cmd"));
            }
        }
        _ => {}
    }
    candidates
        .into_iter()
        .find(|path| path.is_file())
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_else(|| editor.to_string())
}

fn restore_paths(snapshot: &Path, files: &[SavedPath], log: &mut LogFile) -> Result<()> {
    for file in files {
        let source = snapshot.join(&file.rel_in_snapshot);
        let dest = file.resolve();
        if !file.include_on_restore() {
            log.line(&format!("Skip {}.", file.label));
            continue;
        }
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

fn restore_system(snapshot: &Path, system: &SystemChoice, log: &mut LogFile) -> Result<()> {
    if !(system.startup || system.scheduled_tasks || system.taskbar) {
        log.line("No startup, scheduled task, or taskbar state selected.");
        return Ok(());
    }
    if system.startup {
        restore_startup(snapshot, log)?;
    }
    if system.scheduled_tasks {
        restore_tasks(snapshot, log)?;
    }
    if system.taskbar {
        restore_taskbar(snapshot, log)?;
    }
    Ok(())
}

fn restore_startup(snapshot: &Path, log: &mut LogFile) -> Result<()> {
    let startup = snapshot.join("startup");
    let run_path = startup.join("run.json");
    if run_path.is_file() {
        let text = fs::read_to_string(&run_path)?;
        let entries: Vec<StartupEntry> =
            serde_json::from_str(util::strip_bom(&text)).unwrap_or_default();
        for entry in &entries {
            write_run_entry(entry, log);
        }
        log.line(&format!(
            "Restored {} startup registry entries.",
            entries.len()
        ));
    }
    for (label, dest) in startup_folders() {
        let source = startup.join(label);
        if !source.is_dir() {
            continue;
        }
        match copy_tree(&source, &dest, None) {
            Ok(_) => log.line(&format!("Restored {label} startup shortcuts.")),
            Err(error) => log.line(&format!("Startup {label} failed: {error:#}")),
        }
    }
    Ok(())
}

fn write_run_entry(entry: &StartupEntry, log: &mut LogFile) {
    let hkey = if entry.hive == "HKLM" {
        HKEY_LOCAL_MACHINE
    } else {
        HKEY_CURRENT_USER
    };
    let root = RegKey::predef(hkey);
    match root.create_subkey(&entry.key) {
        Ok((key, _)) => {
            if let Err(error) = key.set_value(&entry.name, &entry.command) {
                log.line(&format!("Startup {} failed: {error}", entry.name));
            }
        }
        Err(error) => log.line(&format!("Startup key {} failed: {error}", entry.key)),
    }
}

fn startup_folders() -> Vec<(&'static str, PathBuf)> {
    let mut out = Vec::new();
    if let Some(path) = util::env_path("APPDATA")
        .map(|base| base.join(r"Microsoft\Windows\Start Menu\Programs\Startup"))
    {
        out.push(("user", path));
    }
    if let Some(path) = util::env_path("ProgramData")
        .map(|base| base.join(r"Microsoft\Windows\Start Menu\Programs\Startup"))
    {
        out.push(("machine", path));
    }
    out
}

fn restore_tasks(snapshot: &Path, log: &mut LogFile) -> Result<()> {
    let tasks = snapshot.join("tasks");
    let index = tasks.join("index.json");
    if !index.is_file() {
        log.line("No scheduled task index in the snapshot. Skipped.");
        return Ok(());
    }
    let text = fs::read_to_string(&index)?;
    let entries: Vec<TaskEntry> =
        serde_json::from_str(util::strip_bom(&text)).unwrap_or_default();
    for entry in entries {
        let file = tasks.join(&entry.file);
        if !file.is_file() {
            continue;
        }
        let file_text = file.to_string_lossy().into_owned();
        let full = format!("{}{}", entry.path, entry.name);
        match util::run(
            "schtasks",
            &[
                "/create",
                "/tn",
                full.as_str(),
                "/xml",
                file_text.as_str(),
                "/f",
            ],
        ) {
            Ok(captured) if captured.code == 0 => log.line(&format!("Restored task {full}")),
            Ok(captured) => log.line(&format!("Task {full} failed: {}", captured.stderr.trim())),
            Err(error) => log.line(&format!("Task {full} failed: {error:#}")),
        }
    }
    Ok(())
}

fn restore_taskbar(snapshot: &Path, log: &mut LogFile) -> Result<()> {
    let taskbar = snapshot.join("taskbar");
    let pins = taskbar.join("pins");
    if pins.is_dir() {
        if let Some(dest) = util::env_path("APPDATA")
            .map(|base| base.join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"))
        {
            match copy_tree(&pins, &dest, None) {
                Ok(_) => log.line("Restored taskbar pin shortcuts."),
                Err(error) => log.line(&format!("Taskbar pins failed: {error:#}")),
            }
        }
    }
    let reg = taskbar.join("Taskband.reg");
    if reg.is_file() {
        let reg_text = reg.to_string_lossy().into_owned();
        let _ = util::run("reg", &["import", reg_text.as_str()]);
        log.line("Taskbar layout imported (best effort). Restart Explorer to see it.");
    }
    Ok(())
}

fn set_defender_exclusion(snapshot: &Path, log: &mut LogFile) -> Result<()> {
    let path = snapshot.to_string_lossy().replace('\'', "''");
    let script = format!("Add-MpPreference -ExclusionPath '{path}' -ErrorAction SilentlyContinue");
    match util::run_ps(&script) {
        Ok(captured) if captured.code == 0 => {
            log.line("Temporarily excluded the snapshot folder from Windows Defender.");
        }
        _ => log.line("Could not add a Defender exclusion; scripts may still be flagged."),
    }
    Ok(())
}

fn clear_defender_exclusion(snapshot: &Path, log: &mut LogFile) -> Result<()> {
    let path = snapshot.to_string_lossy().replace('\'', "''");
    let script = format!("Remove-MpPreference -ExclusionPath '{path}' -ErrorAction SilentlyContinue");
    let _ = util::run_ps(&script);
    log.line("Removed the temporary Defender exclusion.");
    Ok(())
}

fn ensure_privacy_script(snapshot: &Path, manifest: &Manifest, log: &mut LogFile) -> Result<()> {
    if manifest.privacy == PrivacyFlavor::None {
        return Ok(());
    }
    if snapshot.join("privacy-script.bat").is_file() {
        return Ok(());
    }
    if crate::save::write_privacy_script(snapshot, manifest.privacy, manifest.privacy_revert)? {
        log.line("Wrote the embedded privacy.sexy script at restore time.");
    }
    Ok(())
}

fn pending_reboot() -> bool {
    use winreg::enums::KEY_READ;
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    for path in [
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending",
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired",
    ] {
        if hklm.open_subkey_with_flags(path, KEY_READ).is_ok() {
            return true;
        }
    }
    if let Ok(key) = hklm.open_subkey_with_flags(
        r"SYSTEM\CurrentControlSet\Control\Session Manager",
        KEY_READ,
    ) {
        if key
            .get_value::<Vec<String>, _>("PendingFileRenameOperations")
            .is_ok()
        {
            return true;
        }
    }
    false
}

fn log_reboot_summary(reboot: &[String], log: &mut LogFile) -> Result<()> {
    let pending = pending_reboot();
    if reboot.is_empty() && !pending {
        log.line("No restart required.");
        return Ok(());
    }
    log.line("A restart is required. Requested by:");
    for item in reboot {
        log.line(&format!("  - {item}"));
    }
    if reboot.is_empty() && pending {
        log.line("  - one or more installers/drivers (not reported by name)");
    }
    Ok(())
}

fn install_offline_drivers(snapshot: &Path, log: &mut LogFile) -> Result<()> {
    let drivers = snapshot.join("drivers");
    if !drivers.is_dir() {
        log.line("Offline driver mode, but the snapshot has no drivers folder. Skipped.");
        return Ok(());
    }
    let nvidia = drivers.join("nvidia");
    if let Ok(entries) = fs::read_dir(&drivers) {
        for entry in entries.filter_map(Result::ok) {
            if !entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name.eq_ignore_ascii_case("nvidia") || name.eq_ignore_ascii_case("SDIO") {
                continue;
            }
            let inf = entry.path().join("*.inf").to_string_lossy().into_owned();
            match util::run(
                "pnputil",
                &["/add-driver", inf.as_str(), "/subdirs", "/install"],
            ) {
                Ok(captured) => {
                    log.line(&format!("{name}: driver import exit {}", captured.code));
                    let text = captured.stdout.trim();
                    if !text.is_empty() {
                        log.line(text);
                    }
                }
                Err(error) => log.line(&format!("{name}: driver import failed: {error:#}")),
            }
        }
    }
    let has_root_inf = fs::read_dir(&drivers)
        .map(|entries| {
            entries.filter_map(Result::ok).any(|entry| {
                entry
                    .path()
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("inf"))
            })
        })
        .unwrap_or(false);
    if has_root_inf {
        let inf = drivers.join("*.inf").to_string_lossy().into_owned();
        match util::run("pnputil", &["/add-driver", inf.as_str(), "/install"]) {
            Ok(captured) => log.line(captured.stdout.trim()),
            Err(error) => log.line(&format!("Driver import failed: {error:#}")),
        }
    }
    crate::drivers::install_offline_sdio(&drivers, log)?;
    if nvidia.is_dir() {
        if let Some(setup) = find_named(&nvidia, "setup.exe") {
            log.line("Installing the prepared clean NVIDIA driver (display driver wins).");
            match util::run(
                &setup.to_string_lossy(),
                &["-s", "-noreboot", "-noeula", "-nofinish", "-clean"],
            ) {
                Ok(captured) => log.line(&format!("NVIDIA setup exit {}", captured.code)),
                Err(error) => log.line(&format!("NVIDIA setup failed: {error:#}")),
            }
        }
    }
    Ok(())
}

fn find_named(root: &Path, name: &str) -> Option<PathBuf> {
    walkdir::WalkDir::new(root)
        .max_depth(4)
        .into_iter()
        .filter_map(Result::ok)
        .map(|entry| entry.path().to_path_buf())
        .find(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|value| value.to_str())
                    .is_some_and(|value| value.eq_ignore_ascii_case(name))
        })
}

fn report_problem_devices(log: &mut LogFile) -> Result<()> {
    match util::run("pnputil", &["/enum-devices", "/problem"]) {
        Ok(captured) => {
            let out = captured.stdout.trim();
            let err = captured.stderr.trim();
            if out.is_empty() && err.is_empty() {
                log.line("Driver check: no problem devices reported.");
            } else {
                if !out.is_empty() {
                    log.line(out);
                }
                if !err.is_empty() {
                    log.line(err);
                }
            }
        }
        Err(error) => log.line(&format!("Driver check failed: {error:#}")),
    }
    Ok(())
}

fn apply_tweaks(tweaks: &TweakSelection, log: &mut LogFile) -> Result<()> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    if !(tweaks.ai || tweaks.privacy || tweaks.system || tweaks.onedrive) {
        log.line("No curated tweaks selected.");
        return Ok(());
    }
    if tweaks.ai {
        write_dword(
            HKEY_CURRENT_USER,
            r"Software\Policies\Microsoft\Windows\WindowsAI",
            "DisableAIDataAnalysis",
            Some(1),
        )?;
        write_dword(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Policies\Microsoft\Windows\WindowsAI",
            "AllowRecallEnablement",
            Some(0),
        )?;
        write_dword(
            HKEY_CURRENT_USER,
            r"Software\Policies\Microsoft\Windows\WindowsCopilot",
            "TurnOffWindowsCopilot",
            Some(1),
        )?;
        write_dword(
            HKEY_CURRENT_USER,
            r"Software\Policies\Microsoft\Windows\Explorer",
            "DisableSearchBoxSuggestions",
            Some(1),
        )?;
        log.line("AI tweaks applied (Recall, Copilot, Start web search).");
    }
    if tweaks.privacy {
        write_dword(
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo",
            "Enabled",
            Some(0),
        )?;
        write_dword(
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Privacy",
            "PublishUserActivities",
            Some(0),
        )?;
        write_dword(
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Siuf\Rules",
            "NumberOfSIUFInPeriod",
            Some(0),
        )?;
        write_dword(
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
            "SystemPaneSuggestionsEnabled",
            Some(0),
        )?;
        write_dword(
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
            "SilentInstalledAppsEnabled",
            Some(0),
        )?;
        write_dword(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Policies\Microsoft\Windows\DataCollection",
            "AllowTelemetry",
            Some(0),
        )?;
        write_dword(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Policies\Microsoft\Windows\CloudContent",
            "DisableWindowsConsumerFeatures",
            Some(1),
        )?;
        log.line("Privacy tweaks applied (ad ID, activity, suggestions, telemetry).");
    }
    if tweaks.system {
        write_dword(
            HKEY_LOCAL_MACHINE,
            r"SYSTEM\CurrentControlSet\Control\FileSystem",
            "LongPathsEnabled",
            Some(1),
        )?;
        write_dword(
            HKEY_CURRENT_USER,
            r"System\GameConfigStore",
            "GameDVR_Enabled",
            Some(0),
        )?;
        write_dword(
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\GameDVR",
            "AppCaptureEnabled",
            Some(0),
        )?;
        write_dword(
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
            "TaskbarDa",
            Some(0),
        )?;
        log.line("System tweaks applied (long paths, Game DVR, widgets button).");
    }
    if tweaks.onedrive {
        write_dword(
            HKEY_CURRENT_USER,
            r"Software\Policies\Microsoft\Windows\OneDrive",
            "DisableFileSyncNGSC",
            Some(1),
        )?;
        write_dword(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Policies\Microsoft\Windows\OneDrive",
            "DisableFileSyncNGSC",
            Some(1),
        )?;
        log.line("OneDrive sync disabled.");
    }
    Ok(())
}

fn run_scripts(snapshot: &Path, log: &mut LogFile) -> Result<()> {
    let dir = snapshot.join("scripts");
    if !dir.is_dir() {
        log.line("No scripts folder in the snapshot. Skipped.");
        return Ok(());
    }
    let mut scripts: Vec<PathBuf> = fs::read_dir(&dir)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .filter(|path| {
            let ext = path
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            matches!(ext.as_str(), "bat" | "cmd" | "ps1")
        })
        .collect();
    scripts.sort();
    if scripts.is_empty() {
        log.line("No .bat/.cmd/.ps1 scripts in the snapshot. Skipped.");
        return Ok(());
    }
    for script in scripts {
        let name = script
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        log.line(&format!("Run script {name}"));
        match run_script(snapshot, &script) {
            Ok((code, stdout, stderr)) => {
                if !stdout.trim().is_empty() {
                    log.line(stdout.trim());
                }
                if !stderr.trim().is_empty() {
                    log.line(stderr.trim());
                }
                log.line(&format!("{name} exit {code}"));
            }
            Err(error) => log.line(&format!("FAILED {name}: {error:#}")),
        }
    }
    Ok(())
}

fn run_script(snapshot: &Path, script: &Path) -> Result<(i32, String, String)> {
    let text = script.to_string_lossy();
    let powershell = script
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ps1"));
    let mut cmd = if powershell {
        let mut cmd = util::command("powershell");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            text.as_ref(),
        ]);
        cmd
    } else {
        let mut cmd = util::command("cmd");
        cmd.args(["/c", text.as_ref()]);
        cmd
    };
    let output = cmd
        .current_dir(snapshot)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .with_context(|| format!("start {}", script.display()))?;
    Ok((
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ))
}

fn restore_cursor_scheme(snapshot: &Path, log: &mut LogFile) -> Result<()> {
    let base = snapshot.join("look").join("cursors");
    let path = base.join("scheme.json");
    if !path.is_file() {
        return Ok(());
    }
    let text = fs::read_to_string(&path)?;
    let scheme: CursorScheme = serde_json::from_str(util::strip_bom(&text))
        .with_context(|| format!("read {}", path.display()))?;
    let mut copied = 0;
    for (original, rel) in &scheme.files {
        let source = base.join(rel);
        let destination = Path::new(original);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        match fs::copy(&source, destination) {
            Ok(_) => copied += 1,
            Err(error) => log.line(&format!(
                "Cursor file {} failed: {error}",
                destination.display()
            )),
        }
    }
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu.create_subkey(r"Control Panel\Cursors")?;
    for (role, value) in &scheme.values {
        key.set_value(role.as_str(), value)?;
    }
    if !scheme.name.is_empty() {
        key.set_value("", &scheme.name)?;
        if !scheme.scheme_value.is_empty() {
            let (schemes, _) = hkcu.create_subkey(r"Control Panel\Cursors\Schemes")?;
            schemes.set_value(scheme.name.as_str(), &scheme.scheme_value)?;
        }
    }
    let _ = util::run("RUNDLL32.EXE", &["user32.dll,UpdatePerUserSystemParameters"]);
    log.line(&format!(
        "Restored the cursor scheme {} ({copied} files).",
        if scheme.name.is_empty() {
            "active"
        } else {
            scheme.name.as_str()
        }
    ));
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
