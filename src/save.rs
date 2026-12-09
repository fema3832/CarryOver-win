use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result};
use chrono::Local;

use crate::model::{
    classify_path, format_bytes, AppEntry, AppFiles, AppSource, CursorScheme, DebloatChoice,
    DriverMode, ExtensionChoice, ExtensionSet, FileChoice, LookSettings, Manifest, PrivacyFlavor,
    SavedApp, SavedKind, SavedPath, StartupEntry, SystemChoice, TaskEntry, TweakSelection,
    MANIFEST_VERSION,
};
use crate::scan;
use crate::util::{self, copy_tree_mode, CopyMode};
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use winreg::RegKey;

pub struct LoadedSnapshot {
    pub apps: Vec<AppEntry>,
    pub files: Vec<FileChoice>,
    pub screenshots: Vec<FileChoice>,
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
    pub use_choco: bool,
    pub notes: Vec<String>,
}

pub struct SaveOutcome {
    pub notes: Vec<String>,
}

pub fn load(dir: &Path) -> Result<LoadedSnapshot> {
    let path = dir.join("manifest.json");
    let text = fs::read_to_string(&path)
        .with_context(|| format!("no manifest.json in {}", dir.display()))?;
    let text = util::strip_bom(&text);
    let manifest: Manifest =
        serde_json::from_str(text).with_context(|| format!("read {}", path.display()))?;
    let mut apps = manifest.apps;
    let notes = scan::collapse_duplicate_packages(&mut apps);
    let app_names: Vec<String> = apps.iter().map(|app| app.name.to_lowercase()).collect();
    let mut files: Vec<FileChoice> = manifest.files.iter().map(choice_from_saved).collect();
    for file in &mut files {
        if file.app.is_none() {
            if let Some(owner) = file.label.strip_suffix(" config") {
                if app_names
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(owner))
                {
                    file.app = Some(owner.to_string());
                }
            }
        }
    }
    Ok(LoadedSnapshot {
        apps,
        files,
        screenshots: manifest.screenshots.iter().map(choice_from_saved).collect(),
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
        use_choco: manifest.use_choco,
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
    pub screenshots: Vec<FileChoice>,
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
    /// Copy behavior for exe app folders.
    pub apps_mode: util::CopyPlan,
    /// Copy behavior for configs and added/standard folders.
    pub files_mode: util::CopyPlan,
    /// Copy behavior for screenshot and capture folders.
    pub screenshots_mode: util::CopyPlan,
    /// Copy behavior for bookmark files and extension lists.
    pub bookmarks_mode: util::CopyPlan,
    /// Copy behavior for full browser profiles.
    pub profiles_mode: util::CopyPlan,
    /// Use Chocolatey for package matching and installs.
    pub use_choco: bool,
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
    let machine = crate::model::computer_name();
    let same_system = same_machine(existing.as_ref(), &machine);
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
    let mut notes = Vec::new();
    if let Some(mode) = request.apps_mode.mode() {
        let launch = system_launch_exes(&request.system, request.system_selection.as_ref());
        add_launch_apps(&mut apps, &launch);
        notes.extend(store_app_files(dir, &mut apps, mode, progress)?);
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
    } else if let Some(existing) = &existing {
        apps = existing.apps.clone();
        notes.push("Apps: kept the existing snapshot copy.".to_string());
    } else {
        apps.clear();
    }
    progress(0.35, "Apps saved");

    let (files, mut warnings) = save_file_category(
        dir,
        "file",
        existing.as_ref().map(|manifest| &manifest.files),
        &request.files,
        request.files_mode,
        progress,
        0.35,
        0.12,
    )?;
    notes.append(&mut warnings);
    let (bookmarks, mut warnings) = save_file_category(
        dir,
        "bookmark",
        existing.as_ref().map(|manifest| &manifest.bookmarks),
        &request.bookmarks,
        request.bookmarks_mode,
        progress,
        0.51,
        0.04,
    )?;
    notes.append(&mut warnings);
    let (screenshots, mut warnings) = save_screenshots(
        dir,
        existing.as_ref().map(|manifest| &manifest.screenshots),
        &request.screenshots,
        request.screenshots_mode,
        &machine,
        same_system,
        progress,
        0.47,
        0.04,
    )?;
    notes.append(&mut warnings);
    let (browser_profiles, mut warnings) = save_file_category(
        dir,
        "profile",
        existing.as_ref().map(|manifest| &manifest.browser_profiles),
        &request.profiles,
        request.profiles_mode,
        progress,
        0.51,
        0.04,
    )?;
    notes.append(&mut warnings);
    let look = if request.look_checked {
        let (look, mut warnings) = store_look(dir, &request.look)?;
        notes.append(&mut warnings);
        Some(look)
    } else {
        existing.as_ref().and_then(|manifest| manifest.look.clone())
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
    notes.extend(save_cursor_scheme(dir)?);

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
                match crate::drivers::prepare_offline(
                    &dir.join("drivers"),
                    &mut driver_log,
                    progress,
                ) {
                    Ok(()) => notes.push("Offline drivers prepared for this PC.".to_string()),
                    Err(error) => {
                        notes.push(format!("Offline driver download failed: {error:#}"));
                    }
                }
            }
            Err(error) => notes.push(format!("Could not write driver prep log: {error:#}")),
        }
    }
    notes.extend(acquire_tools(
        dir,
        progress,
        request.privacy == PrivacyFlavor::None,
    )?);
    notes.extend(copy_custom_scripts(dir, &request.scripts)?);
    progress(0.85, "Tools ready");

    let manifest = Manifest {
        version: MANIFEST_VERSION,
        apps,
        files,
        screenshots,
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
        use_choco: request.use_choco,
        machine,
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
    Ok(SaveOutcome { notes })
}

#[derive(Clone, Copy)]
pub enum SaveStep {
    Apps,
    Files,
    System,
    Privacy,
    Drivers,
    DeleteDrivers,
}

impl SaveStep {
    pub fn label(self) -> &'static str {
        match self {
            Self::Apps => "apps",
            Self::Files => "files/configs",
            Self::System => "system",
            Self::Privacy => "privacy/debloat",
            Self::Drivers => "offline drivers",
            Self::DeleteDrivers => "delete offline drivers",
        }
    }
}

fn empty_manifest() -> Manifest {
    Manifest {
        version: MANIFEST_VERSION,
        apps: Vec::new(),
        files: Vec::new(),
        screenshots: Vec::new(),
        extensions: Vec::new(),
        look: None,
        bookmarks: Vec::new(),
        browser_profiles: Vec::new(),
        extension_notes: Vec::new(),
        shortcuts: false,
        tweaks: TweakSelection::default(),
        system: SystemChoice::default(),
        privacy: PrivacyFlavor::default(),
        privacy_revert: false,
        debloat: DebloatChoice::default(),
        drivers: DriverMode::default(),
        use_choco: true,
        machine: String::new(),
    }
}

pub fn run_step(
    request: &SaveRequest,
    step: SaveStep,
    progress: &dyn Fn(f32, &str),
) -> Result<Vec<String>> {
    let dir = &request.dir;
    if dir.as_os_str().is_empty() {
        anyhow::bail!("choose a snapshot folder");
    }
    fs::create_dir_all(dir)?;
    let mut manifest = existing_manifest(dir)?.unwrap_or_else(empty_manifest);
    let machine = crate::model::computer_name();
    let same_system = same_machine(Some(&manifest), &machine);
    let mut notes = Vec::new();
    match step {
        SaveStep::Apps => {
            if let Some(mode) = request.apps_mode.mode() {
                let mut apps: Vec<AppEntry> = request
                    .apps
                    .iter()
                    .filter(|app| app.checked)
                    .cloned()
                    .collect();
                let launch = system_launch_exes(&request.system, request.system_selection.as_ref());
                add_launch_apps(&mut apps, &launch);
                notes.extend(store_app_files(dir, &mut apps, mode, progress)?);
                manifest.apps = apps;
                manifest.shortcuts = request.shortcuts;
            } else {
                notes.push("Apps: kept the existing snapshot copy.".to_string());
            }
        }
        SaveStep::Files => {
            let (files, warnings) = save_file_category(
                dir,
                "file",
                Some(&manifest.files),
                &request.files,
                request.files_mode,
                progress,
                0.0,
                0.5,
            )?;
            notes.extend(warnings);
            manifest.files = files;
            let (screenshots, warnings) = save_screenshots(
                dir,
                Some(&manifest.screenshots),
                &request.screenshots,
                request.screenshots_mode,
                &machine,
                same_system,
                progress,
                0.5,
                0.1,
            )?;
            notes.extend(warnings);
            manifest.screenshots = screenshots;
            let (bookmarks, warnings) = save_file_category(
                dir,
                "bookmark",
                Some(&manifest.bookmarks),
                &request.bookmarks,
                request.bookmarks_mode,
                progress,
                0.6,
                0.2,
            )?;
            notes.extend(warnings);
            manifest.bookmarks = bookmarks;
            let (browser_profiles, warnings) = save_file_category(
                dir,
                "profile",
                Some(&manifest.browser_profiles),
                &request.profiles,
                request.profiles_mode,
                progress,
                0.75,
                0.25,
            )?;
            notes.extend(warnings);
            manifest.browser_profiles = browser_profiles;
            manifest.extensions = request
                .extensions
                .iter()
                .filter(|set| set.checked)
                .map(|set| ExtensionSet {
                    editor: set.editor.clone(),
                    specs: set.specs.clone(),
                })
                .collect();
            if request.look_checked {
                let (look, warnings) = store_look(dir, &request.look)?;
                notes.extend(warnings);
                manifest.look = Some(look);
            }
            notes.extend(save_cursor_scheme(dir)?);
        }
        SaveStep::System => {
            notes.extend(save_system(
                dir,
                &request.system,
                request.system_selection.as_ref(),
            )?);
            notes.extend(copy_custom_scripts(dir, &request.scripts)?);
            manifest.system = request.system;
            manifest.tweaks = request.tweaks;
        }
        SaveStep::Privacy => {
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
            manifest.privacy = request.privacy;
            manifest.privacy_revert = request.privacy_revert;
            manifest.debloat = request.debloat;
            manifest.tweaks = request.tweaks;
        }
        SaveStep::Drivers => {
            notes.extend(stage_offline_drivers(dir, progress));
            if request.drivers == DriverMode::Offline {
                match util::LogFile::create(&dir.join("driver-prep.log")) {
                    Ok(mut driver_log) => {
                        match crate::drivers::prepare_offline(
                            &dir.join("drivers"),
                            &mut driver_log,
                            progress,
                        ) {
                            Ok(()) => {
                                notes.push("Offline drivers prepared for this PC.".to_string())
                            }
                            Err(error) => {
                                notes.push(format!("Offline driver download failed: {error:#}"));
                            }
                        }
                    }
                    Err(error) => notes.push(format!("Could not write driver prep log: {error:#}")),
                }
            }
            manifest.drivers = request.drivers;
        }
        SaveStep::DeleteDrivers => {
            let drivers = dir.join("drivers");
            if drivers.is_dir() {
                progress(0.2, "Deleting offline drivers from the snapshot");
                fs::remove_dir_all(&drivers)
                    .with_context(|| format!("delete {}", drivers.display()))?;
                notes.push("Deleted the offline drivers from the snapshot.".to_string());
            } else {
                notes.push("No offline drivers folder in the snapshot.".to_string());
            }
            manifest.drivers = DriverMode::Online;
        }
    }
    manifest.version = MANIFEST_VERSION;
    manifest.use_choco = request.use_choco;
    manifest.machine = machine;
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_string_pretty(&manifest)?,
    )?;
    Ok(notes)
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
    Ok(Some(
        "Added an unattended O&O ShutUp10 launcher.".to_string(),
    ))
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

pub fn write_privacy_script(dir: &Path, flavor: PrivacyFlavor, revert: bool) -> Result<bool> {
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
                        "Downloaded Win11Debloat and added a silent launcher.".to_string()
                    ])
                }
                Err(error) => Ok(vec![format!("Win11Debloat download failed: {error:#}")]),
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
            "No local driver cache found; offline restore will rely on the downloaded packs (NVIDIA/Lenovo/SDIO)."
                .to_string(),
        ];
    }
    progress(0.61, "Copying local drivers for offline use");
    match util::copy_tree_mode(&source, &dir.join("drivers"), Some(dir), CopyMode::Update) {
        Ok(outcome) => {
            let mut notes =
                vec!["Copied the local driver cache for offline use (this PC only).".to_string()];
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
    let cache = util::env_path("LOCALAPPDATA").map(|path| path.join("carryover").join("cache"))?;
    let exe = cache.join("OOSU10.exe");
    if exe.is_file()
        && exe
            .metadata()
            .map(|meta| meta.len() > 1_000_000)
            .unwrap_or(false)
    {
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
        .join("carryover")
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

pub fn snapshot_scripts(dir: &Path) -> Vec<PathBuf> {
    let scripts = dir.join("scripts");
    let Ok(entries) = fs::read_dir(&scripts) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            if !path.is_file() {
                return false;
            }
            let ext = path
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if !matches!(ext.as_str(), "bat" | "cmd" | "ps1") {
                return false;
            }
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            !matches!(
                name.as_str(),
                "privacy-script.bat" | "00-debloat-curated.bat"
            )
        })
        .collect();
    out.sort();
    out
}

fn same_file(left: &Path, right: &Path) -> bool {
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(a), Ok(b)) => a == b,
        _ => left == right,
    }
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
        let destination = target.join(name);
        if same_file(source, &destination) {
            continue;
        }
        fs::copy(source, &destination).with_context(|| format!("copy {}", source.display()))?;
        copied += 1;
    }
    Ok(vec![format!("Copied {copied} custom script(s).")])
}

fn system_launch_exes(system: &SystemChoice, selection: Option<&SystemSelection>) -> Vec<PathBuf> {
    let mut commands: Vec<String> = Vec::new();
    if system.startup {
        if let Some(startup) = selection.and_then(|value| value.startup.as_ref()) {
            commands.extend(startup.entries.iter().map(|entry| entry.command.clone()));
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
    let lower = exe
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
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
        saved.entries = serde_json::from_str(util::strip_bom(&text)).unwrap_or_default();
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
        let startup = selection.and_then(|value| value.startup.as_ref());
        let has_saved = dir.join("startup").join("run.json").is_file();
        if startup.is_some() || !has_saved {
            notes.extend(save_startup(dir, startup)?);
        } else {
            notes.push("Kept the saved startup selection.".to_string());
        }
    }
    if system.scheduled_tasks {
        let tasks = selection.and_then(|value| value.tasks.as_deref());
        let has_saved = dir.join("tasks").join("index.json").is_file();
        if tasks.is_some() || !has_saved {
            notes.extend(save_tasks(dir, tasks)?);
        } else {
            notes.push("Kept the saved scheduled tasks.".to_string());
        }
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
    let chosen: Vec<TaskEntry> = match selection {
        Some(selection) => selection.to_vec(),
        None => discover_tasks(),
    };
    let mut entries = Vec::new();
    for task in chosen {
        if task.name.is_empty() {
            continue;
        }
        let safe = format!("{}{}", task.path, task.name)
            .replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|'], "_");
        entries.push(TaskEntry {
            name: task.name,
            path: task.path,
            file: format!("{safe}.xml"),
            command: task.command,
        });
    }
    if entries.is_empty() {
        return Ok(vec!["No scheduled tasks selected.".to_string()]);
    }
    let list_path = std::env::temp_dir().join("carryover-task-list.json");
    fs::write(&list_path, serde_json::to_string(&entries)?)?;
    let script_path = std::env::temp_dir().join("carryover-export-tasks.ps1");
    fs::write(&script_path, EXPORT_TASKS_SCRIPT).context("write task export script")?;
    let script = script_path.to_string_lossy().into_owned();
    let out = tasks.to_string_lossy().into_owned();
    let list = list_path.to_string_lossy().into_owned();
    let captured = util::run(
        "powershell",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            script.as_str(),
            "-Out",
            out.as_str(),
            "-List",
            list.as_str(),
        ],
    )?;
    let _ = fs::remove_file(&script_path);
    let _ = fs::remove_file(&list_path);
    if captured.code != 0 {
        anyhow::bail!("scheduled task export failed: {}", captured.stderr.trim());
    }
    let entries = read_task_index(&tasks.join("index.json"));
    let keep: std::collections::HashSet<&str> =
        entries.iter().map(|entry| entry.file.as_str()).collect();
    for item in fs::read_dir(&tasks)?.filter_map(Result::ok) {
        let name = item.file_name().to_string_lossy().into_owned();
        if name.ends_with(".xml") && !keep.contains(name.as_str()) {
            let _ = fs::remove_file(item.path());
        }
    }
    Ok(vec![format!("Saved {} scheduled tasks.", entries.len())])
}

const EXPORT_TASKS_SCRIPT: &str = r#"param([string]$Out,[string]$List)
$ErrorActionPreference = 'SilentlyContinue'
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$items = Get-Content -Raw -Path $List | ConvertFrom-Json
$index = @()
foreach ($t in $items) {
  try {
    $dest = Join-Path $Out $t.file
    Export-ScheduledTask -TaskName $t.name -TaskPath $t.path | Set-Content -Encoding Unicode -Path $dest
    $index += [pscustomobject]@{ name = $t.name; path = $t.path; file = $t.file; command = $t.command }
  } catch {}
}
ConvertTo-Json -InputObject @($index) -Depth 4 | Set-Content -Encoding UTF8 (Join-Path $Out 'index.json')
"#;

fn read_task_index(path: &Path) -> Vec<TaskEntry> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let text = util::strip_bom(&text);
    if let Ok(list) = serde_json::from_str::<Vec<TaskEntry>>(text) {
        return list;
    }
    if let Ok(one) = serde_json::from_str::<TaskEntry>(text) {
        return vec![one];
    }
    Vec::new()
}

pub fn discover_tasks() -> Vec<TaskEntry> {
    let Ok(captured) = util::run("schtasks", &["/query", "/fo", "csv", "/nh"]) else {
        return Vec::new();
    };
    if captured.code != 0 {
        return Vec::new();
    }
    let mut tasks = Vec::new();
    for line in captured.stdout.lines() {
        let Some(rest) = line.trim().strip_prefix('"') else {
            continue;
        };
        let Some(end) = rest.find('"') else {
            continue;
        };
        let full = rest[..end].trim();
        if full.is_empty() || full.to_ascii_lowercase().starts_with("\\microsoft\\") {
            continue;
        }
        let trimmed = full.trim_start_matches('\\');
        let (path, name) = match trimmed.rfind('\\') {
            Some(pos) => (
                format!("\\{}\\", &trimmed[..pos]),
                trimmed[pos + 1..].to_string(),
            ),
            None => ("\\".to_string(), trimmed.to_string()),
        };
        if name.is_empty() {
            continue;
        }
        tasks.push(TaskEntry {
            name,
            path,
            file: String::new(),
            command: String::new(),
        });
    }
    tasks
}

fn save_taskbar(dir: &Path) -> Result<Vec<String>> {
    let target = dir.join("taskbar");
    fs::create_dir_all(&target)?;
    let mut notes = Vec::new();
    if let Some(source) = util::env_path("APPDATA")
        .map(|base| base.join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"))
        .filter(|path| path.is_dir())
    {
        let outcome =
            util::copy_tree_mode(&source, &target.join("pins"), Some(dir), CopyMode::Update)?;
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
    let text = util::strip_bom(&text);
    let manifest =
        serde_json::from_str(text).with_context(|| format!("read {}", path.display()))?;
    Ok(Some(manifest))
}

#[expect(clippy::too_many_arguments)]
fn save_file_category(
    dir: &Path,
    kind: &str,
    existing: Option<&Vec<SavedPath>>,
    choices: &[FileChoice],
    plan: util::CopyPlan,
    progress: &dyn Fn(f32, &str),
    base: f32,
    span: f32,
) -> Result<(Vec<SavedPath>, Vec<String>)> {
    let Some(mode) = plan.mode() else {
        return Ok((existing.cloned().unwrap_or_default(), Vec::new()));
    };
    if let Some(stored) = existing {
        let mut notes =
            refresh_stored_files(dir, stored, choices, mode, progress, base, span / 2.0)?;
        let (mut files, mut warnings) = append_new_files(
            dir,
            stored.clone(),
            choices,
            mode,
            progress,
            base + span / 2.0,
            span / 2.0,
        )?;
        notes.append(&mut warnings);
        sync_restore_flags(&mut files, choices);
        Ok((files, notes))
    } else {
        store_choices(dir, kind, choices, mode, progress, base, span)
    }
}

fn same_machine(existing: Option<&Manifest>, machine: &str) -> bool {
    let Some(manifest) = existing else {
        return true;
    };
    if manifest.machine.trim().is_empty() || manifest.machine.eq_ignore_ascii_case(machine) {
        return true;
    }
    manifest.screenshots.iter().any(|saved| {
        saved
            .machine
            .as_deref()
            .is_some_and(|saved_machine| saved_machine.eq_ignore_ascii_case(machine))
    })
}

/// Saves screenshot folders. A repeat save from the same PC updates its own folders in place;
/// a save from another PC gets a dated folder so the two batches never overwrite each other.
#[expect(clippy::too_many_arguments)]
fn save_screenshots(
    dir: &Path,
    existing: Option<&Vec<SavedPath>>,
    choices: &[FileChoice],
    plan: util::CopyPlan,
    machine: &str,
    same_system: bool,
    progress: &dyn Fn(f32, &str),
    base: f32,
    span: f32,
) -> Result<(Vec<SavedPath>, Vec<String>)> {
    let Some(mode) = plan.mode() else {
        return Ok((existing.cloned().unwrap_or_default(), Vec::new()));
    };
    let mut stored = existing.cloned().unwrap_or_default();
    let mut notes = Vec::new();
    let today = Local::now().format("%Y-%m-%d").to_string();
    let checked: Vec<&FileChoice> = choices.iter().filter(|choice| choice.checked).collect();
    let total = checked.len().max(1);
    for (done, choice) in checked.iter().enumerate() {
        if !choice.source.is_dir() {
            notes.push(format!(
                "{}: screenshot folder is missing; skipped.",
                choice.label
            ));
            continue;
        }
        let index = stored
            .iter()
            .position(|saved| {
                saved.resolve() == choice.source
                    && saved
                        .machine
                        .as_deref()
                        .is_some_and(|saved_machine| saved_machine.eq_ignore_ascii_case(machine))
            })
            .or_else(|| {
                if same_system {
                    stored
                        .iter()
                        .position(|saved| saved.resolve() == choice.source)
                } else {
                    None
                }
            });
        let rel = match index {
            Some(index) => stored[index].rel_in_snapshot.clone(),
            None if same_system => {
                unique_rel(&stored, format!("screenshots/{}", slugify(&choice.label)))
            }
            None => unique_rel(
                &stored,
                format!("screenshots/{}/{today}", slugify(&choice.label)),
            ),
        };
        let frac = base + span * (done as f32 / total as f32);
        progress(
            frac,
            &format!(
                "Saving screenshots {done}/{total}: {} ({})",
                choice.label,
                format_bytes(choice.bytes)
            ),
        );
        let outcome = copy_tree_mode(&choice.source, &dir.join(&rel), Some(dir), mode)?;
        notes.extend(partial_notes(&choice.label, &outcome));
        match index {
            Some(index) => stored[index].restore = Some(choice.restore),
            None => {
                let mut saved = make_saved(&choice.label, &choice.source, rel, choice.restore);
                saved.machine = Some(machine.to_string());
                stored.push(saved);
            }
        }
    }
    Ok((stored, notes))
}

fn unique_rel(stored: &[SavedPath], base: String) -> String {
    if !stored.iter().any(|saved| saved.rel_in_snapshot == base) {
        return base;
    }
    let mut counter = 2;
    loop {
        let candidate = format!("{base}-{counter}");
        if !stored
            .iter()
            .any(|saved| saved.rel_in_snapshot == candidate)
        {
            return candidate;
        }
        counter += 1;
    }
}

fn refresh_stored_files(
    dir: &Path,
    stored: &[SavedPath],
    choices: &[FileChoice],
    mode: CopyMode,
    progress: &dyn Fn(f32, &str),
    base: f32,
    span: f32,
) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    let pending = stored
        .iter()
        .filter(|saved| {
            choices
                .iter()
                .any(|choice| choice.checked && saved.resolve() == choice.source)
        })
        .count()
        .max(1);
    let mut done = 0usize;
    for saved in stored {
        if saved.label == "OpenCode data" {
            util::remove_named_dir(&dir.join(&saved.rel_in_snapshot), "bin");
        }
        let Some(choice) = choices
            .iter()
            .find(|choice| choice.checked && saved.resolve() == choice.source)
        else {
            continue;
        };
        if !choice.source.exists() {
            anyhow::bail!("{} is missing: {}", choice.label, choice.source.display());
        }
        done += 1;
        let frac = base + span * (done as f32 / pending as f32);
        progress(
            frac,
            &format!(
                "Updating {done}/{pending}: {} ({})",
                choice.label,
                format_bytes(choice.bytes)
            ),
        );
        let started = Instant::now();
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
        if saved.label == "OpenCode data" {
            util::remove_named_dir(&dir.join(&saved.rel_in_snapshot), "bin");
        }
        progress(
            frac,
            &format!(
                "Updated {done}/{pending}: {} ({}) in {:.1}s",
                choice.label,
                format_bytes(choice.bytes),
                started.elapsed().as_secs_f32()
            ),
        );
    }
    Ok(notes)
}

fn append_new_files(
    dir: &Path,
    mut stored: Vec<SavedPath>,
    choices: &[FileChoice],
    mode: CopyMode,
    progress: &dyn Fn(f32, &str),
    base: f32,
    span: f32,
) -> Result<(Vec<SavedPath>, Vec<String>)> {
    let mut notes = Vec::new();
    let mut index = stored.len();
    let pending = choices
        .iter()
        .filter(|choice| {
            choice.checked && !stored.iter().any(|saved| saved.resolve() == choice.source)
        })
        .count();
    let total = pending.max(1);
    let mut done = 0usize;
    for choice in choices.iter().filter(|choice| choice.checked) {
        if stored.iter().any(|saved| saved.resolve() == choice.source) {
            continue;
        }
        done += 1;
        let frac = base + span * (done as f32 / total as f32);
        progress(
            frac,
            &format!(
                "Copying {done}/{pending}: {} ({})",
                choice.label,
                format_bytes(choice.bytes)
            ),
        );
        let started = Instant::now();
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
        stored.push(saved);
        notes.extend(warnings);
        progress(
            frac,
            &format!(
                "Copied {done}/{pending}: {} ({}) in {:.1}s",
                choice.label,
                format_bytes(choice.bytes),
                started.elapsed().as_secs_f32()
            ),
        );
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
    base: f32,
    span: f32,
) -> Result<(Vec<SavedPath>, Vec<String>)> {
    let mut stored = Vec::new();
    let mut notes = Vec::new();
    let pending = choices
        .iter()
        .filter(|choice| choice.checked)
        .count()
        .max(1);
    let mut done = 0usize;
    for (index, choice) in choices
        .iter()
        .enumerate()
        .filter(|(_, choice)| choice.checked)
    {
        done += 1;
        let frac = base + span * (done as f32 / pending as f32);
        progress(
            frac,
            &format!(
                "Copying {done}/{pending}: {} ({})",
                choice.label,
                format_bytes(choice.bytes)
            ),
        );
        let started = Instant::now();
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
        stored.push(saved);
        notes.extend(warnings);
        progress(
            frac,
            &format!(
                "Copied {done}/{pending}: {} ({}) in {:.1}s",
                choice.label,
                format_bytes(choice.bytes),
                started.elapsed().as_secs_f32()
            ),
        );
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
        let outcome = copy_tree_mode(source, &snapshot_root, Some(dir), mode)?;
        util::remove_cache_dirs(&snapshot_root);
        if label == "OpenCode data" {
            util::remove_named_dir(&snapshot_root, "bin");
        }
        outcome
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
    let total_count = apps
        .iter()
        .filter(|app| app.source == AppSource::Exe && app.checked)
        .count()
        .max(1);
    let total = total_count as f32;
    let mut done = 0usize;
    for (index, app) in apps.iter_mut().enumerate() {
        if app.source != AppSource::Exe || !app.checked {
            continue;
        }
        let saved_existing = app.app_files.as_ref().and_then(|files| files.saved.clone());
        let Some((source, is_dir)) = resolve_app_source(app) else {
            if saved_existing.is_some() {
                notes.push(format!(
                    "{}: source is missing; kept the existing snapshot copy.",
                    app.name
                ));
            } else {
                notes.push(format!(
                    "{}: no install folder or exe on this PC; only the name is saved.",
                    app.name
                ));
            }
            continue;
        };
        let (rel_in_snapshot, kind) = if let Some(saved) = &saved_existing {
            (saved.rel_in_snapshot.clone(), saved.kind)
        } else {
            let slug = slugify(&choice_name(&source));
            let rel_dir = format!("apps/app-{index}-{slug}");
            if is_dir {
                (rel_dir, SavedKind::Folder)
            } else {
                let name = source.file_name().unwrap_or_default();
                (
                    format!("{rel_dir}/{}", name.to_string_lossy()),
                    SavedKind::File,
                )
            }
        };
        done += 1;
        progress(
            0.03 + 0.30 * (done as f32 / total),
            &format!("Copying app {done}/{total_count}: {}", app.name),
        );
        let target = dir.join(&rel_in_snapshot);
        let outcome = copy_tree_mode(&source, &target, Some(dir), mode)
            .with_context(|| format!("copy {}", source.display()))?;
        util::remove_cache_dirs(&target);
        notes.extend(partial_notes(&app.name, &outcome));
        let installer = is_dir
            .then(|| find_installer(dir, &rel_in_snapshot))
            .flatten();
        let exe_path =
            app_exe_path(app).or_else(|| (!is_dir).then(|| source.to_string_lossy().into_owned()));
        let bytes = util::dir_size(&target);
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
        notes.push(format!(
            "{}: saved {what} ({}).",
            app.name,
            format_bytes(bytes)
        ));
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
    if let Some(exe) = app
        .app_files
        .as_ref()
        .and_then(|files| files.exe_path.clone())
    {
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
    for entry in walkdir::WalkDir::new(&root)
        .max_depth(2)
        .follow_links(false)
    {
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

fn save_cursor_scheme(dir: &Path) -> Result<Vec<String>> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let Ok(key) = hkcu.open_subkey(r"Control Panel\Cursors") else {
        return Ok(Vec::new());
    };
    let name = key.get_value::<String, _>("").unwrap_or_default();
    let roles = [
        "Arrow",
        "Help",
        "AppStarting",
        "Wait",
        "Crosshair",
        "IBeam",
        "NWPen",
        "No",
        "SizeNS",
        "SizeWE",
        "SizeNWSE",
        "SizeNESW",
        "SizeAll",
        "UpArrow",
        "Hand",
        "Pin",
        "Person",
    ];
    let mut values = Vec::new();
    let mut paths: Vec<String> = Vec::new();
    for role in roles {
        if let Ok(value) = key.get_value::<String, _>(role) {
            if !value.trim().is_empty() {
                values.push((role.to_string(), value.clone()));
                if !paths.contains(&value) {
                    paths.push(value);
                }
            }
        }
    }
    if values.is_empty() {
        return Ok(Vec::new());
    }
    let scheme_value = hkcu
        .open_subkey(r"Control Panel\Cursors\Schemes")
        .ok()
        .and_then(|schemes| schemes.get_value::<String, _>(&name).ok())
        .unwrap_or_default();
    let base = dir.join("look").join("cursors");
    fs::create_dir_all(base.join("files"))?;
    let mut files = Vec::new();
    let mut notes = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        let source = Path::new(path);
        if !source.is_file() {
            continue;
        }
        let extension = source
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("bin");
        let rel = format!("files/cursor-{index}.{extension}");
        match fs::copy(source, base.join(&rel)) {
            Ok(_) => files.push((path.clone(), rel)),
            Err(error) => notes.push(format!("Cursor file {} skipped: {error}", source.display())),
        }
    }
    let scheme = CursorScheme {
        name: name.clone(),
        values,
        scheme_value,
        files,
    };
    fs::write(
        base.join("scheme.json"),
        serde_json::to_string_pretty(&scheme)?,
    )?;
    if name.is_empty() {
        notes.push("Saved the active cursor scheme.".to_string());
    } else {
        notes.push(format!("Saved the cursor scheme {name}."));
    }
    Ok(notes)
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
        machine: None,
    }
}

fn copy_self(dir: &Path) -> Result<()> {
    let exe = std::env::current_exe().context("current exe")?;
    let target = dir.join("carryover.exe");
    if exe != target {
        fs::copy(&exe, &target).context("copy carryover.exe into the snapshot")?;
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
if not exist "%~dp0carryover.exe" (
  echo carryover.exe is missing next to this file.
  exit /b 1
)
set "SNAP=%~dp0"
if "%SNAP:~-1%"=="\" set "SNAP=%SNAP:~0,-1%"
"%~dp0carryover.exe" restore --snapshot "%SNAP%"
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
        let root = std::env::temp_dir().join(format!("carryover-folders-{}", std::process::id()));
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
            0.35,
            0.25,
        )
        .expect("append");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].resolve(), folder);
        let (again, _) = append_new_files(
            &snapshot,
            stored,
            &[checked],
            CopyMode::Update,
            &|_, _| {},
            0.35,
            0.25,
        )
        .expect("append again");
        assert_eq!(again.len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resave_updates_a_stored_folder_and_keeps_files_already_there() {
        let root = std::env::temp_dir().join(format!("carryover-update-{}", std::process::id()));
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
            0.35,
            0.25,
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
            0.35,
            0.25,
        )
        .expect("refresh");
        assert_eq!(fs::read(copy.join("a.txt")).expect("a"), b"hi");
        assert_eq!(fs::read(copy.join("b.txt")).expect("b"), b"new");
        assert_eq!(fs::read(copy.join("stale.txt")).expect("stale"), b"keep");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn synchronize_removes_a_file_that_left_the_original_folder() {
        let root = std::env::temp_dir().join(format!("carryover-sync-{}", std::process::id()));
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
            0.35,
            0.25,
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
            0.35,
            0.25,
        )
        .expect("sync");
        assert_eq!(fs::read(copy.join("a.txt")).expect("a"), b"hi");
        assert!(!copy.join("stale.txt").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stores_an_exe_app_folder_and_finds_its_installer() {
        let root = std::env::temp_dir().join(format!("carryover-app-{}", std::process::id()));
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
        let first_rel = saved.rel_in_snapshot.clone();
        store_app_files(&snapshot, &mut apps, CopyMode::Update, &|_, _| {}).expect("store again");
        let again = apps[0]
            .app_files
            .as_ref()
            .and_then(|files| files.saved.as_ref())
            .expect("saved again");
        assert_eq!(again.rel_in_snapshot, first_rel);
        assert!(snapshot
            .join(&again.rel_in_snapshot)
            .join("app.exe")
            .is_file());
        let _ = fs::remove_dir_all(&root);
    }

    fn screenshot_choice(source: &Path) -> FileChoice {
        FileChoice {
            label: "Steam screenshots - Game (1)".to_string(),
            source: source.to_path_buf(),
            restore_to: None,
            bytes: 2,
            checked: true,
            restore: true,
            app: None,
        }
    }

    #[test]
    fn a_new_pc_stores_screenshots_in_a_dated_folder() {
        let root = std::env::temp_dir().join(format!("carryover-shots-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let snapshot = root.join("snapshot");
        let source = root.join("screenshots");
        fs::create_dir_all(&source).expect("source");
        fs::write(source.join("a.jpg"), b"hi").expect("shot");
        let choice = screenshot_choice(&source);
        let (first, _) = save_screenshots(
            &snapshot,
            None,
            std::slice::from_ref(&choice),
            util::CopyPlan::Update,
            "PC-A",
            true,
            &|_, _| {},
            0.0,
            1.0,
        )
        .expect("first save");
        assert_eq!(first.len(), 1);
        assert!(!first[0].rel_in_snapshot.contains("20"));
        let (second, _) = save_screenshots(
            &snapshot,
            Some(&first),
            std::slice::from_ref(&choice),
            util::CopyPlan::Update,
            "PC-B",
            false,
            &|_, _| {},
            0.0,
            1.0,
        )
        .expect("second save");
        assert_eq!(second.len(), 2);
        assert_eq!(second[0].rel_in_snapshot, first[0].rel_in_snapshot);
        assert_eq!(second[1].machine.as_deref(), Some("PC-B"));
        assert!(second[1]
            .rel_in_snapshot
            .starts_with("screenshots/steam-screenshots-game-1/"));
        assert!(snapshot
            .join(&second[1].rel_in_snapshot)
            .join("a.jpg")
            .is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_known_screenshot_pc_keeps_updating_its_own_folders() {
        let mut manifest = empty_manifest();
        manifest.machine = "PC-B".to_string();
        let mut saved = make_saved(
            "Shots",
            Path::new(r"C:\Shots"),
            "screenshots/shots".to_string(),
            true,
        );
        saved.machine = Some("PC-A".to_string());
        manifest.screenshots.push(saved);
        assert!(same_machine(Some(&manifest), "PC-A"));
        assert!(!same_machine(Some(&manifest), "PC-C"));
    }

    #[test]
    fn the_same_pc_updates_its_dated_folder_in_place() {        let root =
            std::env::temp_dir().join(format!("carryover-shots-dated-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let snapshot = root.join("snapshot");
        let source = root.join("screenshots");
        fs::create_dir_all(&source).expect("source");
        fs::write(source.join("a.jpg"), b"hi").expect("shot");
        let choice = screenshot_choice(&source);
        let (first, _) = save_screenshots(
            &snapshot,
            None,
            std::slice::from_ref(&choice),
            util::CopyPlan::Update,
            "PC-A",
            false,
            &|_, _| {},
            0.0,
            1.0,
        )
        .expect("first save");
        fs::write(source.join("b.jpg"), b"new").expect("shot");
        let copy = snapshot.join(&first[0].rel_in_snapshot);
        fs::write(copy.join("stale.jpg"), b"drop").expect("stale");
        let (second, _) = save_screenshots(
            &snapshot,
            Some(&first),
            std::slice::from_ref(&choice),
            util::CopyPlan::Synchronize,
            "PC-A",
            true,
            &|_, _| {},
            0.0,
            1.0,
        )
        .expect("second save");
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].rel_in_snapshot, first[0].rel_in_snapshot);
        assert!(copy.join("b.jpg").is_file());
        assert!(!copy.join("stale.jpg").exists());
        let _ = fs::remove_dir_all(&root);
    }
}
