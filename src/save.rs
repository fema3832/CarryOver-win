use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::model::{
    classify_path, format_bytes, AppEntry, AppFiles, AppSource, DebloatChoice, DriverMode,
    ExtensionChoice, ExtensionSet, FileChoice, LookSettings, Manifest, PrivacyFlavor, SavedApp,
    SavedKind, SavedPath, StartupEntry, SystemChoice, TaskEntry, TweakSelection, MANIFEST_VERSION,
};
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use winreg::RegKey;
use crate::scan;
use crate::util::{self, copy_tree_mode, CopyMode};

pub struct LoadedSnapshot {
    pub apps: Vec<AppEntry>,
    pub files: Vec<FileChoice>,
    pub extensions: Vec<ExtensionChoice>,
    pub bookmarks: Vec<FileChoice>,
    pub profiles: Vec<FileChoice>,
    pub look: Option<LookSettings>,
    pub shortcuts: bool,
    pub tweaks: TweakSelection,
    pub system: SystemChoice,
    pub privacy: PrivacyFlavor,
    pub privacy_revert: bool,
    pub debloat: DebloatChoice,
    pub drivers: DriverMode,
    pub notes: Vec<String>,
}

pub struct SaveOutcome {
    pub kept_files: bool,
    pub notes: Vec<String>,
}

pub fn load(dir: &Path) -> Result<LoadedSnapshot> {
    let path = dir.join("manifest.json");
    let text = fs::read_to_string(&path)
        .with_context(|| format!("no manifest.json in {}", dir.display()))?;
    let manifest: Manifest =
        serde_json::from_str(&text).with_context(|| format!("read {}", path.display()))?;
    let mut apps = manifest.apps;
    let notes = scan::collapse_duplicate_packages(&mut apps);
    let app_names: Vec<String> = apps.iter().map(|app| app.name.to_lowercase()).collect();
    let mut files: Vec<FileChoice> = manifest.files.iter().map(choice_from_saved).collect();
    for file in &mut files {
        if file.app.is_none() {
            if let Some(owner) = file.label.strip_suffix(" config") {
                if app_names.iter().any(|name| name.eq_ignore_ascii_case(owner)) {
                    file.app = Some(owner.to_string());
                }
            }
        }
    }
    Ok(LoadedSnapshot {
        apps,
        files,
        extensions: manifest
            .extensions
            .iter()
            .map(extension_from_saved)
            .collect(),
        bookmarks: manifest.bookmarks.iter().map(choice_from_saved).collect(),
        profiles: manifest
            .browser_profiles
            .iter()
            .map(choice_from_saved)
            .collect(),
        look: manifest.look,
        shortcuts: manifest.shortcuts,
        tweaks: manifest.tweaks,
        system: manifest.system,
        privacy: manifest.privacy,
        privacy_revert: manifest.privacy_revert,
        debloat: manifest.debloat,
        drivers: manifest.drivers,
        notes,
    })
}

fn choice_from_saved(saved: &SavedPath) -> FileChoice {
    let source = saved.resolve();
    FileChoice {
        bytes: if source.exists() {
            util::dir_size(&source)
        } else {
            0
        },
        label: saved.label.clone(),
        source,
        restore_to: None,
        checked: true,
        restore: saved.include_on_restore(),
        app: None,
    }
}

fn extension_from_saved(set: &ExtensionSet) -> ExtensionChoice {
    let name = match set.editor.as_str() {
        "codium" => "VSCodium",
        "code" => "VS Code",
        "cursor" => "Cursor",
        other => other,
    };
    ExtensionChoice {
        label: format!("{name} extensions ({})", set.specs.len()),
        editor: set.editor.clone(),
        specs: set.specs.clone(),
        checked: true,
    }
}

#[derive(Debug, Clone)]
pub struct StartupFileRef {
    pub folder: String,
    pub source: PathBuf,
}

#[derive(Debug, Clone, Default)]
pub struct StartupSelection {
    pub entries: Vec<StartupEntry>,
    pub files: Vec<StartupFileRef>,
}

#[derive(Debug, Clone, Default)]
pub struct SystemSelection {
    /// `None` means save every startup item; `Some` saves only the listed ones.
    pub startup: Option<StartupSelection>,
    /// `None` means export every scheduled task; `Some` exports only the listed ones.
    pub tasks: Option<Vec<TaskEntry>>,
}

pub struct SaveRequest {
    pub dir: PathBuf,
    pub system_selection: Option<SystemSelection>,
    pub apps: Vec<AppEntry>,
    pub files: Vec<FileChoice>,
    pub extensions: Vec<ExtensionChoice>,
    pub look: LookSettings,
    pub look_checked: bool,
    pub bookmarks: Vec<FileChoice>,
    pub profiles: Vec<FileChoice>,
    /// Recreate Start Menu shortcuts for saved exe apps on restore.
    pub shortcuts: bool,
    /// Curated registry tweaks applied on restore.
    pub tweaks: TweakSelection,
    /// Embedded privacy.sexy flavor to write as privacy-script.bat.
    pub privacy: PrivacyFlavor,
    pub privacy_revert: bool,
    /// Debloat script choice.
    pub debloat: DebloatChoice,
    /// Remove common bloat apps in the curated debloat script.
    pub debloat_remove_apps: bool,
    /// Driver handling mode.
    pub drivers: DriverMode,
    /// Extra scripts to copy into the snapshot `scripts\` folder.
    pub scripts: Vec<PathBuf>,
    /// Startup apps, scheduled tasks, and taskbar pins.
    pub system: SystemChoice,
    /// When false, an existing snapshot keeps its bookmarks, profiles, and look.
    pub rewrite_files: bool,
    /// When true, a stored folder drops files that are gone from the original.
    pub synchronize: bool,
}

pub fn save(request: &SaveRequest, progress: &dyn Fn(f32, &str)) -> Result<SaveOutcome> {
    let dir = &request.dir;
    if dir.as_os_str().is_empty() {
        anyhow::bail!("choose a snapshot folder");
    }
    progress(0.03, "Preparing snapshot");
    fs::create_dir_all(dir)?;

    let mut apps: Vec<AppEntry> = request
        .apps
        .iter()
        .filter(|app| app.checked)
        .cloned()
        .collect();
    let existing = existing_manifest(dir)?;
    let old_app_saved: Vec<String> = existing
        .as_ref()
        .map(|manifest| {
            manifest
                .apps
                .iter()
                .filter_map(|app| {
                    app.app_files
                        .as_ref()
                        .and_then(|files| files.saved.as_ref())
                        .map(|saved| saved.rel_in_snapshot.clone())
                })
                .collect()
        })
        .unwrap_or_default();
    let keep_files = !request.rewrite_files && existing.is_some();
    let mode = if request.synchronize {
        CopyMode::Synchronize
    } else {
        CopyMode::Update
    };
    let launch = system_launch_exes(&request.system, request.system_selection.as_ref());
    add_launch_apps(&mut apps, &launch);
    let mut notes = store_app_files(dir, &mut apps, mode, progress)?;
    let new_saved: std::collections::HashSet<String> = apps
        .iter()
        .filter_map(|app| {
            app.app_files
                .as_ref()
                .and_then(|files| files.saved.as_ref())
                .map(|saved| saved.rel_in_snapshot.clone())
        })
        .collect();
    let removed = cleanup_stale_apps(dir, &old_app_saved, &new_saved);
    if removed > 0 {
        notes.push(format!(
            "Removed {removed} app folder(s) that are no longer selected."
        ));
    }
    progress(0.35, "Apps saved");
    let (files, bookmarks, browser_profiles, look, extensions) =
        if let Some(existing) = existing.filter(|_| keep_files) {
            notes.extend(refresh_stored_files(
                dir,
                &existing.files,
                &request.files,
                mode,
                progress,
            )?);
            let (mut files, mut warnings) =
                append_new_files(dir, existing.files, &request.files, mode, progress)?;
            notes.append(&mut warnings);
            sync_restore_flags(&mut files, &request.files);
            (
                files,
                existing.bookmarks,
                existing.browser_profiles,
                existing.look,
                existing.extensions,
            )
        } else {
            let (files, mut warnings) =
                store_choices(dir, "file", &request.files, mode, progress)?;
            notes.append(&mut warnings);
            let (bookmarks, mut warnings) =
                store_choices(dir, "bookmark", &request.bookmarks, mode, progress)?;
            notes.append(&mut warnings);
            let (browser_profiles, mut warnings) =
                store_choices(dir, "profile", &request.profiles, mode, progress)?;
            notes.append(&mut warnings);
            let look = if request.look_checked {
                let (look, mut warnings) = store_look(dir, &request.look)?;
                notes.append(&mut warnings);
                Some(look)
            } else {
                None
            };
            let extensions = request
                .extensions
                .iter()
                .filter(|set| set.checked)
                .map(|set| ExtensionSet {
                    editor: set.editor.clone(),
                    specs: set.specs.clone(),
                })
                .collect();
            (files, bookmarks, browser_profiles, look, extensions)
        };

    progress(0.6, "Files saved");
    if request.privacy != PrivacyFlavor::None {
        write_privacy_script(dir, request.privacy, request.privacy_revert)?;
        notes.push("Wrote the embedded privacy.sexy script.".to_string());
    }
    notes.extend(write_debloat(
        dir,
        request.debloat,
        &request.tweaks,
        request.debloat_remove_apps,
        progress,
    )?);
    if request.drivers == DriverMode::Offline {
        notes.extend(stage_offline_drivers(dir, progress));
        match crate::util::LogFile::create(&dir.join("driver-prep.log")) {
            Ok(mut driver_log) => {
                match crate::drivers::prepare_offline(&dir.join("drivers"), &mut driver_log, progress)
                {
                    Ok(()) => notes.push("Offline drivers prepared for this PC.".to_string()),
                    Err(error) => {
                        notes.push(format!("Offline driver download failed: {error:#}"));
                    }
                }
            }
            Err(error) => notes.push(format!("Could not write driver prep log: {error:#}")),
        }
    }
    notes.extend(acquire_tools(dir, progress, request.privacy == PrivacyFlavor::None)?);
    notes.extend(copy_custom_scripts(dir, &request.scripts)?);
    progress(0.85, "Tools ready");

    let manifest = Manifest {
        version: MANIFEST_VERSION,
        apps,
        files,
        extensions,
        look,
        bookmarks,
        browser_profiles,
        extension_notes: Vec::new(),
        shortcuts: request.shortcuts,
        tweaks: request.tweaks,
        system: request.system,
        privacy: request.privacy,
        privacy_revert: request.privacy_revert,
        debloat: request.debloat,
        drivers: request.drivers,
    };
    notes.extend(save_system(
        dir,
        &request.system,
        request.system_selection.as_ref(),
    )?);
    progress(0.93, "Writing manifest");
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_string_pretty(&manifest)?,
    )?;
    copy_self(dir)?;
    fs::write(dir.join("restore.cmd"), RESTORE_CMD)?;
    progress(0.99, "Finished");
    Ok(SaveOutcome {
        kept_files: keep_files,
        notes,
    })
}

fn write_oosu_launcher(dir: &Path) -> Result<Option<String>> {
    let tools = dir.join("tools");
    if !tools.is_dir() {
        return Ok(None);
    }
    let scripts = dir.join("scripts");
    if scripts.is_dir()
        && fs::read_dir(&scripts)?.filter_map(Result::ok).any(|entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            name.contains("oosu10") || name.contains("shutup")
        })
    {
        return Ok(None);
    }
    let mut exe = None;
    let mut cfg = None;
    for entry in fs::read_dir(&tools)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name.starts_with("oosu10") && name.ends_with(".exe") {
            exe = Some(entry.file_name().to_string_lossy().into_owned());
        } else if name.ends_with(".cfg") && cfg.is_none() {
            cfg = Some(entry.file_name().to_string_lossy().into_owned());
        }
    }
    let (Some(exe), Some(cfg)) = (exe, cfg) else {
        return Ok(None);
    };
    fs::create_dir_all(&scripts)?;
    let line = format!(
        "@echo off\r\n\"%~dp0..\\tools\\{exe}\" \"%~dp0..\\tools\\{cfg}\" /quiet /nosrp\r\n"
    );
    fs::write(scripts.join("90-ooshutup10.bat"), line)
        .context("write the O&O ShutUp10 launcher")?;
    Ok(Some("Added an unattended O&O ShutUp10 launcher.".to_string()))
}

const OOSU_URL: &str = "https://dl5.oo-software.com/files/ooshutup10/OOSU10.exe";
const OOSU_CFG_URL: &str =
    "https://raw.githubusercontent.com/ChrisTitusTech/win10script/master/ooshutup10.cfg";

const DEFAULT_PRIVACY_SCRIPT: &str = r#"@echo off
setlocal
echo Applying built-in privacy settings...
reg add "HKCU\Software\Policies\Microsoft\Windows\WindowsAI" /v DisableAIDataAnalysis /t REG_DWORD /d 1 /f >nul 2>&1
reg add "HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsAI" /v AllowRecallEnablement /t REG_DWORD /d 0 /f >nul 2>&1
reg add "HKCU\Software\Policies\Microsoft\Windows\WindowsCopilot" /v TurnOffWindowsCopilot /t REG_DWORD /d 1 /f >nul 2>&1
reg add "HKCU\Software\Policies\Microsoft\Windows\Explorer" /v DisableSearchBoxSuggestions /t REG_DWORD /d 1 /f >nul 2>&1
reg add "HKCU\Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo" /v Enabled /t REG_DWORD /d 0 /f >nul 2>&1
reg add "HKCU\Software\Microsoft\Windows\CurrentVersion\Privacy" /v PublishUserActivities /t REG_DWORD /d 0 /f >nul 2>&1
reg add "HKCU\Software\Microsoft\Siuf\Rules" /v NumberOfSIUFInPeriod /t REG_DWORD /d 0 /f >nul 2>&1
reg add "HKLM\SOFTWARE\Policies\Microsoft\Windows\DataCollection" /v AllowTelemetry /t REG_DWORD /d 0 /f >nul 2>&1
reg add "HKLM\SOFTWARE\Policies\Microsoft\Windows\CloudContent" /v DisableWindowsConsumerFeatures /t REG_DWORD /d 1 /f >nul 2>&1
echo Privacy settings applied.
exit /b 0
"#;

const PRIVACY_STANDARD: &[u8] = include_bytes!("../assets/privacy/standard.bat");
const PRIVACY_STRICT: &[u8] = include_bytes!("../assets/privacy/strict.bat");
const PRIVACY_ALL: &[u8] = include_bytes!("../assets/privacy/all.bat");
const PRIVACY_STANDARD_REVERT: &[u8] = include_bytes!("../assets/privacy/standard-revert.bat");
const PRIVACY_STRICT_REVERT: &[u8] = include_bytes!("../assets/privacy/strict-revert.bat");
const PRIVACY_ALL_REVERT: &[u8] = include_bytes!("../assets/privacy/all-revert.bat");
const WIN11DEBLOAT_URL: &str =
    "https://raw.githubusercontent.com/Raphire/Win11Debloat/master/Win11Debloat.ps1";

pub fn write_privacy_script(
    dir: &Path,
    flavor: PrivacyFlavor,
    revert: bool,
) -> Result<bool> {
    let Some(bytes) = privacy_script(flavor, revert) else {
        return Ok(false);
    };
    fs::write(dir.join("privacy-script.bat"), bytes).context("write privacy script")?;
    Ok(true)
}

pub fn write_privacy_revert(path: &Path, flavor: PrivacyFlavor) -> Result<bool> {
    let Some(bytes) = privacy_script(flavor, true) else {
        return Ok(false);
    };
    fs::write(path, bytes).context("write privacy revert script")?;
    Ok(true)
}

fn privacy_script(flavor: PrivacyFlavor, revert: bool) -> Option<&'static [u8]> {
    match (flavor, revert) {
        (PrivacyFlavor::None, _) => None,
        (PrivacyFlavor::Standard, false) => Some(PRIVACY_STANDARD),
        (PrivacyFlavor::Strict, false) => Some(PRIVACY_STRICT),
        (PrivacyFlavor::All, false) => Some(PRIVACY_ALL),
        (PrivacyFlavor::Standard, true) => Some(PRIVACY_STANDARD_REVERT),
        (PrivacyFlavor::Strict, true) => Some(PRIVACY_STRICT_REVERT),
        (PrivacyFlavor::All, true) => Some(PRIVACY_ALL_REVERT),
    }
}

fn write_debloat(
    dir: &Path,
    choice: DebloatChoice,
    tweaks: &TweakSelection,
    remove_apps: bool,
    progress: &dyn Fn(f32, &str),
) -> Result<Vec<String>> {
    let scripts = dir.join("scripts");
    match choice {
        DebloatChoice::None => Ok(Vec::new()),
        DebloatChoice::Curated => {
            fs::create_dir_all(&scripts)?;
            fs::write(
                scripts.join("00-debloat-curated.bat"),
                curated_debloat_script(tweaks, remove_apps),
            )
            .context("write debloat script")?;
            Ok(vec!["Wrote the curated debloat script.".to_string()])
        }
        DebloatChoice::Win11Debloat => {
            fs::create_dir_all(&scripts)?;
            progress(0.82, "Downloading Win11Debloat");
            let ps1 = scripts.join("Win11Debloat.ps1");
            match util::download(WIN11DEBLOAT_URL, &ps1) {
                Ok(()) => {
                    let launcher = "@echo off\r\npowershell -NoProfile -ExecutionPolicy Bypass -File \"%~dp0Win11Debloat.ps1\" -Silent -RunDefaults\r\nexit /b %ERRORLEVEL%\r\n";
                    fs::write(scripts.join("05-win11debloat.bat"), launcher)
                        .context("write Win11Debloat launcher")?;
                    Ok(vec![
                        "Downloaded Win11Debloat and added a silent launcher.".to_string(),
                    ])
                }
                Err(error) => Ok(vec![format!(
                    "Win11Debloat download failed: {error:#}"
                )]),
            }
        }
    }
}

fn reg_line(path: &str, name: &str, value: u32) -> String {
    format!("reg add \"{path}\" /v {name} /t REG_DWORD /d {value} /f >nul 2>&1\r\n")
}

fn curated_debloat_script(tweaks: &TweakSelection, remove_apps: bool) -> String {
    let mut script = String::from("@echo off\r\nsetlocal\r\n");
    if remove_apps {
        script.push_str("echo Removing common Windows bloat apps...\r\n");
        script.push_str("for %%A in (");
        for app in [
            "Microsoft.BingNews",
            "Microsoft.BingWeather",
            "Microsoft.GetHelp",
            "Microsoft.Getstarted",
            "Microsoft.MicrosoftOfficeHub",
            "Microsoft.MicrosoftSolitaireCollection",
            "Microsoft.People",
            "Microsoft.SkypeApp",
            "Microsoft.WindowsFeedbackHub",
            "Microsoft.WindowsMaps",
            "Microsoft.WindowsSoundRecorder",
            "Microsoft.YourPhone",
            "Microsoft.ZuneMusic",
            "Microsoft.ZuneVideo",
            "MicrosoftTeams",
        ] {
            script.push('"');
            script.push_str(app);
            script.push_str("\" ");
        }
        script.push_str(") do powershell -NoProfile -Command \"Get-AppxPackage -AllUsers %%~A | Remove-AppxPackage -AllUsers -ErrorAction SilentlyContinue\" >nul 2>&1\r\n");
    }
    if tweaks.ai {
        script.push_str(&reg_line(
            r"HKCU\Software\Policies\Microsoft\Windows\WindowsAI",
            "DisableAIDataAnalysis",
            1,
        ));
        script.push_str(&reg_line(
            r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsAI",
            "AllowRecallEnablement",
            0,
        ));
        script.push_str(&reg_line(
            r"HKCU\Software\Policies\Microsoft\Windows\WindowsCopilot",
            "TurnOffWindowsCopilot",
            1,
        ));
        script.push_str(&reg_line(
            r"HKCU\Software\Policies\Microsoft\Windows\Explorer",
            "DisableSearchBoxSuggestions",
            1,
        ));
    }
    if tweaks.privacy {
        script.push_str(&reg_line(
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo",
            "Enabled",
            0,
        ));
        script.push_str(&reg_line(
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Privacy",
            "PublishUserActivities",
            0,
        ));
        script.push_str(&reg_line(
            r"HKCU\Software\Microsoft\Siuf\Rules",
            "NumberOfSIUFInPeriod",
            0,
        ));
        script.push_str(&reg_line(
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
            "SystemPaneSuggestionsEnabled",
            0,
        ));
        script.push_str(&reg_line(
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
            "SilentInstalledAppsEnabled",
            0,
        ));
        script.push_str(&reg_line(
            r"HKLM\SOFTWARE\Policies\Microsoft\Windows\DataCollection",
            "AllowTelemetry",
            0,
        ));
        script.push_str(&reg_line(
            r"HKLM\SOFTWARE\Policies\Microsoft\Windows\CloudContent",
            "DisableWindowsConsumerFeatures",
            1,
        ));
    }
    if tweaks.system {
        script.push_str(&reg_line(
            r"HKLM\SYSTEM\CurrentControlSet\Control\FileSystem",
            "LongPathsEnabled",
            1,
        ));
        script.push_str(&reg_line(
            r"HKCU\System\GameConfigStore",
            "GameDVR_Enabled",
            0,
        ));
        script.push_str(&reg_line(
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\GameDVR",
            "AppCaptureEnabled",
            0,
        ));
        script.push_str(&reg_line(
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
            "TaskbarDa",
            0,
        ));
    }
    if tweaks.onedrive {
        script.push_str(&reg_line(
            r"HKCU\Software\Policies\Microsoft\Windows\OneDrive",
            "DisableFileSyncNGSC",
            1,
        ));
        script.push_str(&reg_line(
            r"HKLM\SOFTWARE\Policies\Microsoft\Windows\OneDrive",
            "DisableFileSyncNGSC",
            1,
        ));
    }
    script.push_str("exit /b 0\r\n");
    script
}

const DRIVER_CACHE: &str = r"C:\ProgramData\CleanDrivers";

fn stage_offline_drivers(dir: &Path, progress: &dyn Fn(f32, &str)) -> Vec<String> {
    let source = PathBuf::from(DRIVER_CACHE);
    if !source.is_dir() {
        return vec![
            "Offline is machine-specific: no local driver cache found. Run the tool once on this PC or place this PC's drivers under snapshot\\drivers."
                .to_string(),
        ];
    }
    progress(0.61, "Copying local drivers for offline use");
    match util::copy_tree_mode(&source, &dir.join("drivers"), Some(dir), CopyMode::Update) {
        Ok(outcome) => {
            let mut notes = vec![
                "Copied the local driver cache for offline use (this PC only).".to_string(),
            ];
            if outcome.partial {
                notes.push("Offline drivers: some files were in use and skipped.".to_string());
            }
            notes
        }
        Err(error) => vec![format!("Offline driver staging failed: {error:#}")],
    }
}

fn acquire_tools(
    dir: &Path,
    progress: &dyn Fn(f32, &str),
    write_privacy: bool,
) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    let roots = search_roots();
    let (privacy, oosu, mut cfg) = find_tools(&roots);
    if write_privacy && !dir.join("privacy-script.bat").is_file() {
        if let Some(path) = privacy {
            fs::copy(&path, dir.join("privacy-script.bat"))
                .with_context(|| format!("copy {}", path.display()))?;
            notes.push(format!("Copied privacy script from {}.", path.display()));
        } else {
            fs::write(dir.join("privacy-script.bat"), DEFAULT_PRIVACY_SCRIPT)
                .context("write the default privacy script")?;
            notes.push(
                "Wrote a built-in default privacy script. Export one from privacy.sexy to use that instead."
                    .to_string(),
            );
        }
    }
    let tools = dir.join("tools");
    let mut have_oosu = false;
    let exe = oosu.or_else(|| download_oosu(progress));
    if let Some(path) = exe {
        fs::create_dir_all(&tools)?;
        copy_file_into(&path, &tools)?;
        have_oosu = true;
    }
    if cfg.is_none() && have_oosu {
        cfg = download_oosu_cfg(progress);
        if cfg.is_some() {
            notes.push("Downloaded a recommended O&O ShutUp10 config.".to_string());
        }
    }
    if let Some(path) = cfg {
        fs::create_dir_all(&tools)?;
        copy_file_into(&path, &tools)?;
    } else if have_oosu {
        notes.push(
            "O&O ShutUp10 needs a .cfg for unattended settings; none found or downloaded, so it is not auto-run."
                .to_string(),
        );
    }
    if let Some(note) = write_oosu_launcher(dir)? {
        notes.push(note);
    }
    Ok(notes)
}

fn search_roots() -> Vec<(PathBuf, usize)> {
    let mut roots = Vec::new();
    for var in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(base) = util::env_path(var) {
            let oo = base.join("OO Software");
            if oo.is_dir() {
                roots.push((oo, 3));
            }
        }
    }
    if let Some(home) = util::env_path("USERPROFILE") {
        for sub in ["Downloads", "Desktop", "Documents"] {
            let path = home.join(sub);
            if path.is_dir() {
                roots.push((path, 1));
            }
        }
        roots.push((home, 1));
    }
    for var in ["LOCALAPPDATA", "APPDATA"] {
        if let Some(path) = util::env_path(var) {
            if path.is_dir() {
                roots.push((path, 1));
            }
        }
    }
    roots
}

fn find_tools(roots: &[(PathBuf, usize)]) -> (Option<PathBuf>, Option<PathBuf>, Option<PathBuf>) {
    let mut privacy = None;
    let mut oosu = None;
    let mut cfg = None;
    for (root, depth) in roots {
        for entry in walkdir::WalkDir::new(root)
            .max_depth(*depth)
            .follow_links(false)
        {
            let Ok(entry) = entry else {
                continue;
            };
            if !entry.file_type().is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            let path = entry.path().to_path_buf();
            if privacy.is_none() && name.starts_with("privacy-script") && name.ends_with(".bat") {
                privacy = Some(path);
            } else if oosu.is_none() && name.starts_with("oosu10") && name.ends_with(".exe") {
                oosu = Some(path);
            } else if cfg.is_none() && name.ends_with(".cfg") && is_oosu_cfg(entry.path()) {
                cfg = Some(path);
            }
        }
    }
    (privacy, oosu, cfg)
}

fn is_oosu_cfg(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if name.contains("oosu") || name.contains("shutup") {
        return true;
    }
    path.parent()
        .and_then(|parent| parent.file_name())
        .map(|name| {
            let name = name.to_string_lossy().to_ascii_lowercase();
            name.contains("oo software") || name.contains("shutup") || name.contains("o&o")
        })
        .unwrap_or(false)
}

fn copy_file_into(source: &Path, dir: &Path) -> Result<()> {
    let name = source.file_name().unwrap_or_default();
    fs::copy(source, dir.join(name)).with_context(|| format!("copy {}", source.display()))?;
    Ok(())
}

fn download_oosu(progress: &dyn Fn(f32, &str)) -> Option<PathBuf> {
    let cache = util::env_path("LOCALAPPDATA").map(|path| path.join("reinstall-helper").join("cache"))?;
    let exe = cache.join("OOSU10.exe");
    if exe.is_file() && exe.metadata().map(|meta| meta.len() > 1_000_000).unwrap_or(false) {
        return Some(exe);
    }
    fs::create_dir_all(&cache).ok()?;
    progress(0.7, "Downloading O&O ShutUp10");
    let temp = cache.join("OOSU10.download");
    if util::download(OOSU_URL, &temp).is_err() {
        return None;
    }
    let ok = temp
        .metadata()
        .map(|meta| meta.len() > 1_000_000)
        .unwrap_or(false);
    if !ok {
        let _ = fs::remove_file(&temp);
        return None;
    }
    if fs::rename(&temp, &exe).is_err() {
        let _ = fs::remove_file(&temp);
        return None;
    }
    Some(exe)
}

fn download_oosu_cfg(progress: &dyn Fn(f32, &str)) -> Option<PathBuf> {
    let cache = util::env_path("LOCALAPPDATA")?
        .join("reinstall-helper")
        .join("cache");
    let cfg = cache.join("ooshutup10.cfg");
    if valid_oosu_cfg(&cfg) {
        return Some(cfg);
    }
    fs::create_dir_all(&cache).ok()?;
    progress(0.78, "Downloading O&O recommended config");
    let temp = cache.join("ooshutup10.download");
    if util::download(OOSU_CFG_URL, &temp).is_err() {
        return None;
    }
    if !valid_oosu_cfg(&temp) {
        let _ = fs::remove_file(&temp);
        return None;
    }
    if fs::rename(&temp, &cfg).is_err() {
        let _ = fs::remove_file(&temp);
        return None;
    }
    Some(cfg)
}

fn valid_oosu_cfg(path: &Path) -> bool {
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    text.len() > 20
        && (text.contains(";+")
            || text.contains(";-")
            || text.contains("\t+")
            || text.contains("\t-"))
}

fn copy_custom_scripts(dir: &Path, scripts: &[PathBuf]) -> Result<Vec<String>> {
    if scripts.is_empty() {
        return Ok(Vec::new());
    }
    let target = dir.join("scripts");
    fs::create_dir_all(&target)?;
    let mut copied = 0;
    for source in scripts {
        if !source.is_file() {
            continue;
        }
        let name = source.file_name().unwrap_or_default();
        fs::copy(source, target.join(name))
            .with_context(|| format!("copy {}", source.display()))?;
        copied += 1;
    }
    Ok(vec![format!("Copied {copied} custom script(s).")])
}

fn system_launch_exes(
    system: &SystemChoice,
    selection: Option<&SystemSelection>,
) -> Vec<PathBuf> {
    let mut commands: Vec<String> = Vec::new();
    if system.startup {
        if let Some(startup) = selection.and_then(|value| value.startup.as_ref()) {
            commands.extend(
                startup
                    .entries
                    .iter()
                    .map(|entry| entry.command.clone()),
            );
        }
    }
    if system.scheduled_tasks {
        if let Some(tasks) = selection.and_then(|value| value.tasks.as_deref()) {
            commands.extend(
                tasks
                    .iter()
                    .filter(|task| !task.command.is_empty())
                    .map(|task| task.command.clone()),
            );
        }
    }
    commands
        .iter()
        .filter_map(|command| scan::executable_from_command(command))
        .collect()
}

fn add_launch_apps(apps: &mut Vec<AppEntry>, exes: &[PathBuf]) {
    let mut covered: Vec<PathBuf> = Vec::new();
    for app in apps.iter().filter(|app| app.checked) {
        if let Some(files) = &app.app_files {
            if let Some(folder) = &files.install_location {
                covered.push(PathBuf::from(folder));
            }
            if let Some(exe) = &files.exe_path {
                covered.push(PathBuf::from(exe));
            }
        }
    }
    for exe in exes {
        if !exe.is_file() || is_system_launch_exe(exe) {
            continue;
        }
        if covered.iter().any(|path| exe.starts_with(path)) {
            continue;
        }
        if apps.iter().any(|app| {
            app.app_files
                .as_ref()
                .and_then(|files| files.exe_path.as_deref())
                .is_some_and(|path| Path::new(path) == exe.as_path())
        }) {
            continue;
        }
        let install_location = exe
            .parent()
            .filter(|dir| dir.is_dir())
            .map(|dir| dir.to_string_lossy().into_owned());
        let name = exe
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or_else(|| "startup app".to_string());
        apps.push(AppEntry {
            name,
            source: AppSource::Exe,
            id: format!("launch:{}", exe.display()),
            version: None,
            checked: true,
            note: Some("launched at startup or by a task".to_string()),
            icon: None,
            game: false,
            app_files: Some(AppFiles {
                install_location,
                exe_path: Some(exe.to_string_lossy().into_owned()),
                saved: None,
            }),
            payload_bytes: 0,
        });
        covered.push(exe.clone());
    }
}

fn is_system_launch_exe(exe: &Path) -> bool {
    let lower = exe.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
    if lower.contains(r"\windows\") {
        return true;
    }
    let name = exe
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        name.as_str(),
        "cmd.exe"
            | "powershell.exe"
            | "pwsh.exe"
            | "wscript.exe"
            | "cscript.exe"
            | "rundll32.exe"
            | "msiexec.exe"
            | "schtasks.exe"
            | "conhost.exe"
            | "explorer.exe"
            | "svchost.exe"
    )
}

pub fn discover_startup() -> (Vec<StartupEntry>, Vec<StartupFileRef>) {
    (read_run_entries(), discover_startup_files())
}

#[derive(Debug, Default)]
pub struct SavedStartup {
    pub entries: Vec<StartupEntry>,
    pub files: Vec<(String, String)>,
}

pub fn saved_startup(dir: &Path) -> SavedStartup {
    let mut saved = SavedStartup::default();
    if let Ok(text) = fs::read_to_string(dir.join("startup").join("run.json")) {
        saved.entries = serde_json::from_str(&text).unwrap_or_default();
    }
    for folder in ["user", "machine"] {
        let Ok(entries) = fs::read_dir(dir.join("startup").join(folder)) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            saved.files.push((
                folder.to_string(),
                entry.file_name().to_string_lossy().into_owned(),
            ));
        }
    }
    saved
}

pub fn saved_tasks(dir: &Path) -> Vec<TaskEntry> {
    read_task_index(&dir.join("tasks").join("index.json"))
}

fn save_system(
    dir: &Path,
    system: &SystemChoice,
    selection: Option<&SystemSelection>,
) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    if system.startup {
        notes.extend(save_startup(
            dir,
            selection.and_then(|value| value.startup.as_ref()),
        )?);
    }
    if system.scheduled_tasks {
        notes.extend(save_tasks(
            dir,
            selection.and_then(|value| value.tasks.as_deref()),
        )?);
    }
    if system.taskbar {
        notes.extend(save_taskbar(dir)?);
    }
    Ok(notes)
}

fn save_startup(dir: &Path, selection: Option<&StartupSelection>) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    let startup = dir.join("startup");
    fs::create_dir_all(&startup)?;
    let (entries, files) = match selection {
        Some(sel) => (sel.entries.clone(), sel.files.clone()),
        None => (read_run_entries(), discover_startup_files()),
    };
    fs::write(
        startup.join("run.json"),
        serde_json::to_string_pretty(&entries)?,
    )?;
    notes.push(format!("Saved {} startup entries.", entries.len()));
    for file in files {
        let dest = startup.join(&file.folder);
        fs::create_dir_all(&dest)?;
        let name = file.source.file_name().unwrap_or_default();
        if let Err(error) = fs::copy(&file.source, dest.join(name)) {
            notes.push(format!(
                "Startup file {} skipped: {error}",
                file.source.display()
            ));
        }
    }
    Ok(notes)
}

fn discover_startup_files() -> Vec<StartupFileRef> {
    let mut out = Vec::new();
    for (folder, source_dir) in startup_folders() {
        let Ok(entries) = fs::read_dir(&source_dir) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_file() {
                out.push(StartupFileRef {
                    folder: folder.to_string(),
                    source: path,
                });
            }
        }
    }
    out
}

fn startup_folders() -> Vec<(&'static str, PathBuf)> {
    let mut out = Vec::new();
    if let Some(path) = util::env_path("APPDATA")
        .map(|base| base.join(r"Microsoft\Windows\Start Menu\Programs\Startup"))
    {
        if path.is_dir() {
            out.push(("user", path));
        }
    }
    if let Some(path) = util::env_path("ProgramData")
        .map(|base| base.join(r"Microsoft\Windows\Start Menu\Programs\Startup"))
    {
        if path.is_dir() {
            out.push(("machine", path));
        }
    }
    out
}

fn read_run_entries() -> Vec<StartupEntry> {
    let mut out = Vec::new();
    let hives = [("HKCU", HKEY_CURRENT_USER), ("HKLM", HKEY_LOCAL_MACHINE)];
    let keys = [
        r"Software\Microsoft\Windows\CurrentVersion\Run",
        r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run",
    ];
    for (hive, hkey) in hives {
        let root = RegKey::predef(hkey);
        for key_path in keys {
            let Ok(key) = root.open_subkey(key_path) else {
                continue;
            };
            for (name, _) in key.enum_values().filter_map(Result::ok) {
                let Ok(command) = key.get_value::<String, _>(&name) else {
                    continue;
                };
                if is_windows_launch(&command) {
                    continue;
                }
                out.push(StartupEntry {
                    hive: hive.to_string(),
                    key: key_path.to_string(),
                    name,
                    command,
                });
            }
        }
    }
    out
}

fn is_windows_launch(command: &str) -> bool {
    let lower = command.replace('/', "\\").to_ascii_lowercase();
    lower.contains(r"\windows\") || lower.contains(r"\windowsapps\")
}

fn save_tasks(dir: &Path, selection: Option<&[TaskEntry]>) -> Result<Vec<String>> {
    let tasks = dir.join("tasks");
    fs::create_dir_all(&tasks)?;
    let source_root = util::env_path("SystemRoot")
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("System32")
        .join("Tasks");
    let discovered = discover_tasks();
    let chosen: Vec<TaskEntry> = match selection {
        Some(selection) => discovered
            .into_iter()
            .filter(|task| {
                selection
                    .iter()
                    .any(|item| item.name == task.name && item.path == task.path)
            })
            .collect(),
        None => discovered,
    };
    let mut entries = Vec::new();
    for task in chosen {
        let safe = format!("{}{}", task.path, task.name).replace(
            |c: char| matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'),
            "_",
        );
        let file = format!("{safe}.xml");
        if fs::copy(source_root.join(&task.file), tasks.join(&file)).is_err() {
            continue;
        }
        entries.push(TaskEntry {
            name: task.name,
            path: task.path,
            file,
            command: task.command,
        });
    }
    let keep: std::collections::HashSet<&str> =
        entries.iter().map(|entry| entry.file.as_str()).collect();
    for item in fs::read_dir(&tasks)?.filter_map(Result::ok) {
        let name = item.file_name().to_string_lossy().into_owned();
        if name.ends_with(".xml") && !keep.contains(name.as_str()) {
            let _ = fs::remove_file(item.path());
        }
    }
    fs::write(tasks.join("index.json"), serde_json::to_string_pretty(&entries)?)?;
    Ok(vec![format!("Saved {} scheduled tasks.", entries.len())])
}

fn read_task_index(path: &Path) -> Vec<TaskEntry> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    if let Ok(list) = serde_json::from_str::<Vec<TaskEntry>>(&text) {
        return list;
    }
    if let Ok(one) = serde_json::from_str::<TaskEntry>(&text) {
        return vec![one];
    }
    Vec::new()
}

pub fn discover_tasks() -> Vec<TaskEntry> {
    let root = util::env_path("SystemRoot")
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("System32")
        .join("Tasks");
    let mut tasks = Vec::new();
    for entry in walkdir::WalkDir::new(&root)
        .min_depth(1)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let relative = entry.path().strip_prefix(&root).unwrap_or(entry.path());
        let mut parts: Vec<String> = relative
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect();
        let Some(name) = parts.pop() else {
            continue;
        };
        if parts
            .first()
            .is_some_and(|part| part.eq_ignore_ascii_case("Microsoft"))
        {
            continue;
        }
        let path = if parts.is_empty() {
            "\\".to_string()
        } else {
            format!("\\{}\\", parts.join("\\"))
        };
        tasks.push(TaskEntry {
            name,
            path,
            file: relative.to_string_lossy().replace('/', "\\"),
            command: task_command(entry.path()),
        });
    }
    tasks
}

fn task_command(path: &Path) -> String {
    let Ok(bytes) = fs::read(path) else {
        return String::new();
    };
    let text = if bytes.starts_with(&[0xFF, 0xFE]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(&bytes[3..]).into_owned()
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let command = task_tag(&text, "Command");
    let arguments = task_tag(&text, "Arguments");
    format!("{command} {arguments}").trim().to_string()
}

fn task_tag(text: &str, tag: &str) -> String {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let Some(start) = text.find(&open) else {
        return String::new();
    };
    let rest = &text[start + open.len()..];
    let Some(end) = rest.find(&close) else {
        return String::new();
    };
    rest[..end].trim().to_string()
}

fn save_taskbar(dir: &Path) -> Result<Vec<String>> {
    let target = dir.join("taskbar");
    fs::create_dir_all(&target)?;
    let mut notes = Vec::new();
    if let Some(source) = util::env_path("APPDATA")
        .map(|base| base.join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"))
        .filter(|path| path.is_dir())
    {
        let outcome = util::copy_tree_mode(
            &source,
            &target.join("pins"),
            Some(dir),
            CopyMode::Update,
        )?;
        if outcome.partial {
            notes.push("Taskbar pins: some files were in use.".to_string());
        }
    }
    let reg = target.join("Taskband.reg").to_string_lossy().into_owned();
    let _ = util::run(
        "reg",
        &[
            "export",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Taskband",
            reg.as_str(),
            "/y",
        ],
    );
    notes.push("Saved taskbar pins (best effort).".to_string());
    Ok(notes)
}

fn existing_manifest(dir: &Path) -> Result<Option<Manifest>> {
    let path = dir.join("manifest.json");
    if !path.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let manifest =
        serde_json::from_str(&text).with_context(|| format!("read {}", path.display()))?;
    Ok(Some(manifest))
}

fn refresh_stored_files(
    dir: &Path,
    stored: &[SavedPath],
    choices: &[FileChoice],
    mode: CopyMode,
    progress: &dyn Fn(f32, &str),
) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    for saved in stored {
        let Some(choice) = choices
            .iter()
            .find(|choice| choice.checked && saved.resolve() == choice.source)
        else {
            continue;
        };
        if !choice.source.exists() {
            anyhow::bail!("{} is missing: {}", choice.label, choice.source.display());
        }
        progress(0.35, &format!("Updating {}", choice.label));
        let outcome = copy_tree_mode(
            &choice.source,
            &dir.join(&saved.rel_in_snapshot),
            Some(dir),
            mode,
        )?;
        if outcome.partial {
            notes.push(partial_note(&choice.label));
        }
        util::remove_cache_dirs(&dir.join(&saved.rel_in_snapshot));
        progress(0.35, &format!("Updated {}", choice.label));
    }
    Ok(notes)
}

fn append_new_files(
    dir: &Path,
    mut stored: Vec<SavedPath>,
    choices: &[FileChoice],
    mode: CopyMode,
    progress: &dyn Fn(f32, &str),
) -> Result<(Vec<SavedPath>, Vec<String>)> {
    let mut notes = Vec::new();
    let mut index = stored.len();
    for choice in choices.iter().filter(|choice| choice.checked) {
        if stored.iter().any(|saved| saved.resolve() == choice.source) {
            continue;
        }
        progress(0.45, &format!("Copying {}", choice.label));
        let destination = choice
            .restore_to
            .clone()
            .unwrap_or_else(|| choice.source.clone());
        let (saved, warnings) = store_one(
            dir,
            "file",
            index,
            &choice.label,
            &choice.source,
            &destination,
            choice.restore,
            mode,
        )?;
        util::remove_cache_dirs(&dir.join(&saved.rel_in_snapshot));
        stored.push(saved);
        notes.extend(warnings);
        progress(0.45, &format!("Copied {}", choice.label));
        index += 1;
    }
    Ok((stored, notes))
}

fn store_choices(
    dir: &Path,
    kind: &str,
    choices: &[FileChoice],
    mode: CopyMode,
    progress: &dyn Fn(f32, &str),
) -> Result<(Vec<SavedPath>, Vec<String>)> {
    let mut stored = Vec::new();
    let mut notes = Vec::new();
    for (index, choice) in choices
        .iter()
        .enumerate()
        .filter(|(_, choice)| choice.checked)
    {
        progress(0.4, &format!("Copying {}", choice.label));
        let destination = choice
            .restore_to
            .clone()
            .unwrap_or_else(|| choice.source.clone());
        let (saved, warnings) = store_one(
            dir,
            kind,
            index,
            &choice.label,
            &choice.source,
            &destination,
            choice.restore,
            mode,
        )?;
        util::remove_cache_dirs(&dir.join(&saved.rel_in_snapshot));
        stored.push(saved);
        notes.extend(warnings);
        progress(0.4, &format!("Saved {}", choice.label));
    }
    Ok((stored, notes))
}

fn partial_note(label: &str) -> String {
    format!("{label}: some files were in use and could not be saved.")
}

#[expect(clippy::too_many_arguments)]
fn store_one(
    dir: &Path,
    kind: &str,
    index: usize,
    label: &str,
    source: &Path,
    restore_to: &Path,
    restore: bool,
    mode: CopyMode,
) -> Result<(SavedPath, Vec<String>)> {
    if !source.exists() {
        anyhow::bail!("{label} is missing: {}", source.display());
    }
    let slug = slugify(&choice_name(source));
    let rel_dir = format!("files/{kind}-{index}-{slug}");
    let snapshot_root = dir.join(&rel_dir);
    let outcome = if source.is_file() {
        let name = source.file_name().unwrap_or_default();
        let rel = format!("{rel_dir}/{}", name.to_string_lossy());
        let outcome = copy_tree_mode(source, &dir.join(&rel), Some(dir), mode)?;
        return Ok((
            make_saved(label, restore_to, rel, restore),
            partial_notes(label, &outcome),
        ));
    } else {
        copy_tree_mode(source, &snapshot_root, Some(dir), mode)?
    };
    Ok((
        make_saved(label, restore_to, rel_dir, restore),
        partial_notes(label, &outcome),
    ))
}

fn partial_notes(label: &str, outcome: &crate::util::CopyOutcome) -> Vec<String> {
    if outcome.partial {
        vec![partial_note(label)]
    } else {
        Vec::new()
    }
}

fn store_app_files(
    dir: &Path,
    apps: &mut [AppEntry],
    mode: CopyMode,
    progress: &dyn Fn(f32, &str),
) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    let total = apps.len().max(1) as f32;
    for (index, app) in apps.iter_mut().enumerate() {
        if app.source != AppSource::Exe || !app.checked {
            continue;
        }
        if let Some(saved) = app.app_files.as_ref().and_then(|files| files.saved.clone()) {
            let stored = dir.join(&saved.rel_in_snapshot);
            if stored.exists() {
                util::remove_cache_dirs(&stored);
                continue;
            }
        }
        let Some((source, is_dir)) = resolve_app_source(app) else {
            notes.push(format!(
                "{}: no install folder or exe on this PC; only the name is saved.",
                app.name
            ));
            continue;
        };
        let slug = slugify(&choice_name(&source));
        let rel_dir = format!("apps/app-{index}-{slug}");
        progress(0.03 + 0.30 * (index as f32 / total), &format!("Copying app: {}", app.name));
        let (rel_in_snapshot, kind, outcome) = if is_dir {
            let outcome = copy_tree_mode(&source, &dir.join(&rel_dir), Some(dir), mode)
                .with_context(|| format!("copy {}", source.display()))?;
            (rel_dir.clone(), SavedKind::Folder, outcome)
        } else {
            let name = source.file_name().unwrap_or_default();
            let rel = format!("{rel_dir}/{}", name.to_string_lossy());
            let outcome = copy_tree_mode(&source, &dir.join(&rel), Some(dir), mode)
                .with_context(|| format!("copy {}", source.display()))?;
            (rel, SavedKind::File, outcome)
        };
        notes.extend(partial_notes(&app.name, &outcome));
        util::remove_cache_dirs(&dir.join(&rel_in_snapshot));
        let installer = is_dir.then(|| find_installer(dir, &rel_dir)).flatten();
        let exe_path =
            app_exe_path(app).or_else(|| (!is_dir).then(|| source.to_string_lossy().into_owned()));
        let bytes = util::dir_size(&dir.join(&rel_in_snapshot));
        let files = app.app_files.get_or_insert_with(AppFiles::default);
        files.saved = Some(SavedApp {
            rel_in_snapshot,
            kind,
            restore_to: source.to_string_lossy().into_owned(),
            exe_path,
            installer,
            bytes,
        });
        let what = if is_dir { "folder" } else { "exe" };
        notes.push(format!("{}: saved {what} ({}).", app.name, format_bytes(bytes)));
    }
    Ok(notes)
}

fn cleanup_stale_apps(
    dir: &Path,
    old: &[String],
    keep: &std::collections::HashSet<String>,
) -> usize {
    let mut removed = 0;
    for rel in old {
        if keep.contains(rel) {
            continue;
        }
        let path = dir.join(rel);
        if path.is_dir() {
            if fs::remove_dir_all(&path).is_ok() {
                removed += 1;
            }
        } else if path.is_file() {
            if fs::remove_file(&path).is_ok() {
                removed += 1;
            }
            if let Some(parent) = path.parent() {
                let _ = fs::remove_dir(parent);
            }
        }
    }
    removed
}

fn resolve_app_source(app: &mut AppEntry) -> Option<(PathBuf, bool)> {
    let needs_folder = app
        .app_files
        .as_ref()
        .is_none_or(|files| files.install_location.is_none());
    if needs_folder {
        if let Some(files) = scan::lookup_install(&app.id) {
            let target = app.app_files.get_or_insert_with(AppFiles::default);
            if target.install_location.is_none() {
                target.install_location = files.install_location;
            }
            if target.exe_path.is_none() {
                target.exe_path = files.exe_path;
            }
        }
    }
    scan::app_files_source(app)
}

fn app_exe_path(app: &AppEntry) -> Option<String> {
    if let Some(exe) = app.app_files.as_ref().and_then(|files| files.exe_path.clone()) {
        return Some(exe);
    }
    app.icon
        .as_deref()
        .and_then(crate::icons::parse_icon_spec)
        .map(|(path, _)| path.to_string_lossy().into_owned())
}

fn find_installer(snapshot: &Path, rel_dir: &str) -> Option<String> {
    let root = snapshot.join(rel_dir);
    let mut candidates = Vec::new();
    for entry in walkdir::WalkDir::new(&root).max_depth(2).follow_links(false) {
        let Ok(entry) = entry else {
            continue;
        };
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let ext = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext != "exe" && ext != "msi" {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if stem.contains("uninst") {
            continue;
        }
        if stem.contains("setup") || stem.contains("install") {
            candidates.push(path.to_path_buf());
        }
    }
    candidates.sort_by_key(|path| {
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        !(stem.contains("setup") || stem == "install")
    });
    candidates
        .first()
        .and_then(|path| path.strip_prefix(snapshot).ok())
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
}

fn store_look(dir: &Path, look: &LookSettings) -> Result<(LookSettings, Vec<String>)> {
    let mut stored = look.clone();
    let mut notes = Vec::new();
    if let Some(wallpaper) = &look.wallpaper {
        let source = wallpaper.resolve();
        if source.is_file() {
            let name = source.file_name().unwrap_or_default();
            let rel = format!("files/wallpaper/{}", name.to_string_lossy());
            let outcome = copy_tree_mode(&source, &dir.join(&rel), Some(dir), CopyMode::Update)?;
            notes.extend(partial_notes("Wallpaper", &outcome));
            stored.wallpaper = Some(make_saved("Wallpaper", &source, rel, true));
        }
    }
    Ok((stored, notes))
}

fn sync_restore_flags(stored: &mut [SavedPath], choices: &[FileChoice]) {
    for saved in stored {
        let resolved = saved.resolve();
        if let Some(choice) = choices
            .iter()
            .find(|choice| choice.source == resolved || choice.label == saved.label)
        {
            saved.restore = Some(choice.restore);
        }
    }
}

fn make_saved(label: &str, restore_to: &Path, rel: String, restore: bool) -> SavedPath {
    let (anchor, relative) = classify_path(restore_to);
    let absolute = if anchor == crate::model::Anchor::Absolute {
        restore_to.to_string_lossy().to_string()
    } else {
        String::new()
    };
    SavedPath {
        label: label.to_string(),
        anchor,
        relative,
        absolute,
        rel_in_snapshot: rel,
        restore: Some(restore),
    }
}

fn copy_self(dir: &Path) -> Result<()> {
    let exe = std::env::current_exe().context("current exe")?;
    let target = dir.join("reinstall-helper.exe");
    if exe != target {
        fs::copy(&exe, &target).context("copy reinstall-helper.exe into the snapshot")?;
    }
    Ok(())
}

fn choice_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "item".to_string())
}

fn slugify(text: &str) -> String {
    let mut slug = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        "item".to_string()
    } else {
        slug.to_string()
    }
}

const RESTORE_CMD: &str = r#"@echo off
setlocal
cd /d "%~dp0"
if not exist "%~dp0reinstall-helper.exe" (
  echo reinstall-helper.exe is missing next to this file.
  exit /b 1
)
set "SNAP=%~dp0"
if "%SNAP:~-1%"=="\" set "SNAP=%SNAP:~0,-1%"
"%~dp0reinstall-helper.exe" restore --snapshot "%SNAP%"
exit /b %ERRORLEVEL%
"#;

#[cfg(test)]
mod tests {
    use super::*;

    use crate::util::CopyMode;

    #[test]
    fn slug_keeps_letters_and_digits() {
        assert_eq!(slugify("Oh My Posh.json"), "oh-my-posh-json");
    }

    #[test]
    fn append_records_a_new_folder_and_skips_a_duplicate() {
        let root =
            std::env::temp_dir().join(format!("reinstall-helper-folders-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let snapshot = root.join("snapshot");
        let folder = root.join("notes");
        fs::create_dir_all(folder.join("inside")).expect("dir");
        fs::write(folder.join("inside").join("a.txt"), b"hi").expect("file");
        let checked = FileChoice {
            label: folder.display().to_string(),
            source: folder.clone(),
            restore_to: None,
            bytes: 2,
            checked: true,
            restore: true,
            app: None,
        };
        let unchecked = FileChoice {
            checked: false,
            ..checked.clone()
        };
        let (stored, _) = append_new_files(
            &snapshot,
            Vec::new(),
            &[unchecked, checked.clone()],
            CopyMode::Update,
            &|_, _| {},
        )
        .expect("append");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].resolve(), folder);
        let (again, _) = append_new_files(&snapshot, stored, &[checked], CopyMode::Update, &|_, _| {})
            .expect("append again");
        assert_eq!(again.len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resave_updates_a_stored_folder_and_keeps_files_already_there() {
        let root =
            std::env::temp_dir().join(format!("reinstall-helper-update-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let snapshot = root.join("snapshot");
        let folder = root.join("notes");
        fs::create_dir_all(&folder).expect("dir");
        fs::write(folder.join("a.txt"), b"hi").expect("file");
        let choice = FileChoice {
            label: folder.display().to_string(),
            source: folder.clone(),
            restore_to: None,
            bytes: 2,
            checked: true,
            restore: true,
            app: None,
        };
        let (stored, _) = append_new_files(
            &snapshot,
            Vec::new(),
            std::slice::from_ref(&choice),
            CopyMode::Update,
            &|_, _| {},
        )
        .expect("store");
        let copy = snapshot.join(&stored[0].rel_in_snapshot);
        fs::write(copy.join("stale.txt"), b"keep").expect("stale");
        fs::write(folder.join("b.txt"), b"new").expect("new");
        refresh_stored_files(
            &snapshot,
            &stored,
            std::slice::from_ref(&choice),
            CopyMode::Update,
            &|_, _| {},
        )
        .expect("refresh");
        assert_eq!(fs::read(copy.join("a.txt")).expect("a"), b"hi");
        assert_eq!(fs::read(copy.join("b.txt")).expect("b"), b"new");
        assert_eq!(fs::read(copy.join("stale.txt")).expect("stale"), b"keep");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn synchronize_removes_a_file_that_left_the_original_folder() {
        let root = std::env::temp_dir().join(format!(
            "reinstall-helper-sync-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let snapshot = root.join("snapshot");
        let folder = root.join("notes");
        fs::create_dir_all(&folder).expect("dir");
        fs::write(folder.join("a.txt"), b"hi").expect("file");
        let choice = FileChoice {
            label: folder.display().to_string(),
            source: folder.clone(),
            restore_to: None,
            bytes: 2,
            checked: true,
            restore: true,
            app: None,
        };
        let (stored, _) = append_new_files(
            &snapshot,
            Vec::new(),
            std::slice::from_ref(&choice),
            CopyMode::Update,
            &|_, _| {},
        )
        .expect("store");
        let copy = snapshot.join(&stored[0].rel_in_snapshot);
        fs::write(copy.join("stale.txt"), b"drop").expect("stale");
        refresh_stored_files(
            &snapshot,
            &stored,
            std::slice::from_ref(&choice),
            CopyMode::Synchronize,
            &|_, _| {},
        )
        .expect("sync");
        assert_eq!(fs::read(copy.join("a.txt")).expect("a"), b"hi");
        assert!(!copy.join("stale.txt").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stores_an_exe_app_folder_and_finds_its_installer() {
        let root =
            std::env::temp_dir().join(format!("reinstall-helper-app-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let snapshot = root.join("snapshot");
        let install = root.join("App");
        fs::create_dir_all(&install).expect("install");
        fs::write(install.join("setup.exe"), b"setup").expect("setup");
        fs::write(install.join("app.exe"), b"app").expect("app");
        let mut apps = vec![AppEntry {
            name: "App".to_string(),
            source: AppSource::Exe,
            id: "app-key".to_string(),
            version: None,
            checked: true,
            note: None,
            icon: None,
            game: false,
            app_files: Some(AppFiles {
                install_location: Some(install.to_string_lossy().into_owned()),
                exe_path: Some(install.join("app.exe").to_string_lossy().into_owned()),
                saved: None,
            }),
            payload_bytes: 0,
        }];
        let notes =
            store_app_files(&snapshot, &mut apps, CopyMode::Update, &|_, _| {}).expect("store");
        assert_eq!(notes.len(), 1);
        let saved = apps[0]
            .app_files
            .as_ref()
            .and_then(|files| files.saved.as_ref())
            .expect("saved");
        assert_eq!(saved.kind, SavedKind::Folder);
        assert!(snapshot
            .join(&saved.rel_in_snapshot)
            .join("app.exe")
            .is_file());
        assert!(saved
            .installer
            .as_deref()
            .is_some_and(|path| path.ends_with("setup.exe")));
        let again =
            store_app_files(&snapshot, &mut apps, CopyMode::Update, &|_, _| {})
                .expect("store again");
        assert!(again.is_empty());
        let _ = fs::remove_dir_all(&root);
    }
}
