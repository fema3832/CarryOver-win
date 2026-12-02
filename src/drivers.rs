use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::NaiveDate;
use roxmltree::Document;
use serde::Deserialize;

use crate::util::{self, LogFile};

const WORK: &str = r"C:\ProgramData\CleanDrivers";
const NVIDIA_KEEP: &[&str] = &["Display.Driver", "NVI2", "HDAudio", "Display.Optimus"];

pub fn install(log: &mut LogFile) -> Result<()> {
    let work = PathBuf::from(WORK);
    fs::create_dir_all(&work)?;
    wait_for_network(log);
    block_windows_update_drivers(log)?;
    install_oem_enterprise(log)?;
    install_lenovo(log, &work)?;
    install_sdio(log, &work)?;
    log.line("Clean NVIDIA driver runs last so the display driver is not taken from SDIO.");
    install_nvidia(log, &work)?;
    Ok(())
}

fn install_oem_enterprise(log: &mut LogFile) -> Result<()> {
    let Some((manufacturer, model)) = computer()? else {
        log.line("Could not read the OEM. Skipping the enterprise driver tool.");
        return Ok(());
    };
    let lower = manufacturer.to_ascii_lowercase();
    log.line(&format!("OEM: {manufacturer} {model}"));
    if lower.contains("dell") {
        run_dell_update(log)
    } else if lower.contains("hp") || lower.contains("hewlett") {
        run_hp_update(log)
    } else if lower.contains("lenovo") {
        log.line("Lenovo uses the SCCM driver pack.");
        Ok(())
    } else if ["asus", "acer", "micro-star", "microstar", "msi"]
        .iter()
        .any(|key| lower.contains(key))
    {
        log.line(&format!(
            "No clean enterprise driver tool for {manufacturer}; Snappy Driver Installer fills missing drivers."
        ));
        Ok(())
    } else {
        log.line("Unknown OEM; Snappy Driver Installer fills missing drivers.");
        Ok(())
    }
}

fn ensure_choco(log: &mut LogFile) -> bool {
    if util::program_exists("choco") {
        return true;
    }
    log.line("Installing Chocolatey for the OEM driver tool.");
    let script = "Set-ExecutionPolicy Bypass -Scope Process -Force; iex ((New-Object System.Net.WebClient).DownloadString('https://community.chocolatey.org/install.ps1'))";
    match util::run_ps(script) {
        Ok(captured) if captured.code == 0 => util::program_exists("choco"),
        Ok(captured) => {
            log.line(&format!(
                "Chocolatey install failed: {}",
                captured.stderr.trim()
            ));
            false
        }
        Err(error) => {
            log.line(&format!("Chocolatey install failed: {error:#}"));
            false
        }
    }
}

fn run_dell_update(log: &mut LogFile) -> Result<()> {
    if !ensure_choco(log) {
        return Ok(());
    }
    log.line("Installing Dell Command | Update.");
    let captured = util::run(
        "choco",
        &["install", "dellcommandupdate", "-y", "--no-progress"],
    )?;
    log.line(captured.stdout.trim());
    let dcu = find_exe(&[
        r"C:\Program Files\Dell\CommandUpdate\dcu-cli.exe",
        r"C:\Program Files (x86)\Dell\CommandUpdate\dcu-cli.exe",
    ])
    .or_else(|| search_exe(Path::new(r"C:\Program Files\Dell"), "dcu-cli.exe"));
    let Some(dcu) = dcu else {
        log.line("Dell Command | Update CLI was not found.");
        return Ok(());
    };
    log.line("Applying Dell driver updates.");
    let captured = util::run(
        &dcu.to_string_lossy(),
        &[
            "/applyUpdates",
            "-updateType=driver",
            "-silent",
            "-reboot=disable",
        ],
    )?;
    log.line(captured.stdout.trim());
    log.line(&format!("Dell Command | Update exit {}", captured.code));
    log.line("Removing Dell Command | Update to keep the system clean.");
    let _ = util::run(
        "choco",
        &["uninstall", "dellcommandupdate", "-y", "--no-progress"],
    );
    Ok(())
}

fn run_hp_update(log: &mut LogFile) -> Result<()> {
    if !ensure_choco(log) {
        return Ok(());
    }
    log.line("Installing HP Image Assistant.");
    let captured = util::run(
        "choco",
        &["install", "hpimageassistant", "-y", "--no-progress"],
    )?;
    log.line(captured.stdout.trim());
    let hpia = search_exe(
        Path::new(r"C:\ProgramData\chocolatey\lib\hpimageassistant"),
        "HPImageAssistant.exe",
    )
    .or_else(|| {
        search_exe(
            Path::new(r"C:\Program Files\HP\HP Image Assistant"),
            "HPImageAssistant.exe",
        )
    });
    let Some(hpia) = hpia else {
        log.line("HP Image Assistant was not found.");
        return Ok(());
    };
    log.line("Installing HP recommended drivers.");
    let captured = util::run(
        &hpia.to_string_lossy(),
        &[
            "/Operation:Analyze",
            "/Category:Drivers",
            "/Action:Install",
            "/InstallType:AutoInstallable",
            "/Silent",
        ],
    )?;
    log.line(captured.stdout.trim());
    log.line(&format!("HP Image Assistant exit {}", captured.code));
    log.line("Removing HP Image Assistant to keep the system clean.");
    let _ = util::run(
        "choco",
        &["uninstall", "hpimageassistant", "-y", "--no-progress"],
    );
    Ok(())
}

fn find_exe(candidates: &[&str]) -> Option<PathBuf> {
    candidates
        .iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
}

fn search_exe(root: &Path, name: &str) -> Option<PathBuf> {
    if !root.is_dir() {
        return None;
    }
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

fn wait_for_network(log: &mut LogFile) {
    for attempt in 1..=12 {
        if std::net::TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([1, 1, 1, 1], 443)),
            std::time::Duration::from_secs(5),
        )
        .is_ok()
        {
            log.line("Network is up.");
            return;
        }
        log.line(&format!("Waiting for network ({attempt}/12)"));
    }
    log.line("Network still down. Driver downloads may fail.");
}

fn block_windows_update_drivers(log: &mut LogFile) -> Result<()> {
    let hklm = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE);
    let (key, _) = hklm.create_subkey(r"SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate")?;
    key.set_value("ExcludeWUDriversInQualityUpdate", &1u32)?;
    key.set_value("NoAutoUpdate", &1u32)?;
    log.line("Windows Update is paused and will not install drivers during the restore.");
    Ok(())
}

pub fn allow_windows_update_after_restore(log: &mut LogFile) {
    let hklm = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE);
    if let Ok((key, _)) =
        hklm.create_subkey(r"SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate")
    {
        let _ = key.set_value("NoAutoUpdate", &0u32);
        log.line("Windows Update automatic updates re-enabled (drivers still excluded).");
    }
}

pub fn ensure_network(log: &mut LogFile) {
    wait_for_network(log);
}

fn install_nvidia(log: &mut LogFile, work: &Path) -> Result<()> {
    let Some(name) = nvidia_gpu_name()? else {
        log.line("No NVIDIA GPU, skipped.");
        return Ok(());
    };
    log.line(&format!("NVIDIA GPU: {name}"));
    let (psid, pfid) = match lookup_gpu(&name)? {
        Some(ids) => ids,
        None => {
            log.line(&format!("NVIDIA list has no entry for {name}."));
            return Ok(());
        }
    };
    let build = windows_build().unwrap_or(22000);
    let os_id = nvidia_os_id(build);
    let url = format!(
        "https://gfwsl.geforce.com/services_toolkit/services/com/nvidia/services/AjaxDriverService.php?func=DriverManualLookup&psid={psid}&pfid={pfid}&osID={os_id}&languageCode=1033&beta=0&isWHQL=1&dltype=-1&dch=1&upCRD=0&qnf=0&sort1=0&numberOfResults=1"
    );
    let body = http_text(&url)?;
    let info: NvResponse = serde_json::from_str(&body).context("parse NVIDIA driver lookup")?;
    let Some(download) = info
        .ids
        .first()
        .and_then(|item| item.download_info.as_ref())
    else {
        anyhow::bail!("NVIDIA lookup returned no driver");
    };
    let Some(download_url) = download.download_url.as_deref() else {
        anyhow::bail!("NVIDIA lookup returned no download url");
    };
    log.line(&format!(
        "Newest NVIDIA driver: {}",
        download.version.as_deref().unwrap_or("unknown")
    ));
    let package = work.join("nvidia.exe");
    util::download(download_url, &package)?;
    let seven = ensure_7zr(work)?;
    let extracted = work.join("nv_clean");
    let _ = fs::remove_dir_all(&extracted);
    let captured = util::run(
        &seven.to_string_lossy(),
        &[
            "x",
            &package.to_string_lossy(),
            &format!("-o{}", extracted.display()),
            "-y",
        ],
    )?;
    if captured.code != 0 {
        anyhow::bail!("7zr extract failed: {}", captured.stderr.trim());
    }
    strip_nvidia_tree(&extracted)?;
    let setup = extracted.join("setup.exe");
    let captured = util::run(
        &setup.to_string_lossy(),
        &["-s", "-noreboot", "-noeula", "-nofinish", "-clean"],
    )?;
    log.line(&format!("NVIDIA setup exit {}", captured.code));
    disable_nvidia_telemetry(log);
    let _ = fs::remove_dir_all(&extracted);
    let _ = fs::remove_file(&package);
    log.line("NVIDIA clean driver installed.");
    Ok(())
}

fn disable_nvidia_telemetry(log: &mut LogFile) {
    let _ = util::run("sc", &["stop", "NvTelemetryContainer"]);
    let _ = util::run(
        "sc",
        &["config", "NvTelemetryContainer", "start=", "disabled"],
    );
    let script = r#"Get-ScheduledTask -TaskName 'NvTm*','NvDriverUpdateCheck*','NvProfileUpdater*' -ErrorAction SilentlyContinue | Disable-ScheduledTask | Out-Null"#;
    if let Err(error) = util::run_ps(script) {
        log.line(&format!("NVIDIA task disable failed: {error:#}"));
    }
}

fn install_lenovo(log: &mut LogFile, work: &Path) -> Result<()> {
    let Some((manufacturer, model)) = computer()? else {
        log.line("Could not read the computer model.");
        return Ok(());
    };
    if !manufacturer.to_ascii_lowercase().contains("lenovo") {
        log.line("Not a Lenovo. Skipping the SCCM pack.");
        return Ok(());
    }
    let Some(machine) = machine_type(&model) else {
        log.line(&format!("Lenovo model '{model}' has no 4-character type."));
        return Ok(());
    };
    log.line(&format!("Lenovo machine type {machine}"));
    let catalog = http_text("https://download.lenovo.com/cdrt/td/catalogv2.xml")?;
    let Some(url) = newest_sccm_url(&catalog, &machine) else {
        log.line("No Windows 11 SCCM pack for this Lenovo. Snappy Driver Installer still runs.");
        return Ok(());
    };
    log.line(&format!("Lenovo pack: {url}"));
    let exe = work.join("lenovo_pack.exe");
    util::download(&url, &exe)?;
    let dir = work.join("Lenovo");
    fs::create_dir_all(&dir)?;
    let args = format!(r#"/VERYSILENT /DIR="{}" /EXTRACT=YES"#, dir.display());
    let captured = util::run(&exe.to_string_lossy(), &[&args])?;
    if captured.code != 0 {
        log.line(&format!(
            "Lenovo extract exit {}. Trying to install any INFs anyway.",
            captured.code
        ));
    }
    let captured = util::run(
        "pnputil",
        &[
            "/add-driver",
            &format!(r"{}\*.inf", dir.display()),
            "/subdirs",
            "/install",
        ],
    )?;
    log.line(&captured.stdout);
    if captured.code != 0 {
        log.line(&format!("pnputil exit {}", captured.code));
    } else {
        log.line("Lenovo drivers installed.");
    }
    Ok(())
}

fn install_sdio(log: &mut LogFile, work: &Path) -> Result<()> {
    let sdio_dir = work.join("SDIO");
    fs::create_dir_all(&sdio_dir)?;
    if find_sdio(&sdio_dir).is_none() {
        download_sdio(log, &sdio_dir)?;
    }
    let Some(exe) = find_sdio(&sdio_dir) else {
        anyhow::bail!("Snappy Driver Installer Origin executable was not found");
    };
    let script = sdio_dir.join("reinstall.txt");
    fs::write(
        &script,
        "enableinstall on\nlogging on\ncheckupdates\ninit\nget indexes\nselect missing better\nget driverpacks updates\ninstall\nend\n",
    )?;
    log.line("Snappy Driver Installer Origin is installing missing and newer drivers.");
    let captured = util::run(
        &exe.to_string_lossy(),
        &[&format!("-script:{}", script.display())],
    )?;
    log.line(&captured.stdout);
    if !captured.stderr.trim().is_empty() {
        log.line(&captured.stderr);
    }
    log.line(&format!("Snappy Driver Installer exit {}", captured.code));
    Ok(())
}

fn download_sdio(log: &mut LogFile, dest: &Path) -> Result<()> {
    let zip_path = dest.join("SDIO.zip");
    let urls = [
        "https://www.glenn.delahoy.com/downloads/sdio/SDIO_2.0.8.891.zip",
        "https://www.glenn.delahoy.com/downloads/sdio/SDIO.zip",
    ];
    let mut downloaded = false;
    for url in urls {
        match util::download(url, &zip_path) {
            Ok(()) => {
                downloaded = true;
                log.line(&format!("Downloaded SDIO from {url}"));
                break;
            }
            Err(error) => log.line(&format!("SDIO download failed ({url}): {error:#}")),
        }
    }
    if !downloaded {
        log.line("Asking winget to download Snappy Driver Installer Origin.");
        let captured = util::run(
            "winget",
            &[
                "download",
                "-e",
                "--id",
                "GlennDelahoy.SnappyDriverInstallerOrigin",
                "--download-directory",
                &dest.to_string_lossy(),
                "--accept-package-agreements",
                "--accept-source-agreements",
                "--disable-interactivity",
            ],
        )?;
        log.line(&captured.stdout);
        if captured.code != 0 {
            anyhow::bail!("could not download Snappy Driver Installer Origin");
        }
    }
    if zip_path.is_file() {
        unzip(&zip_path, dest)?;
    }
    for entry in walkdir::WalkDir::new(dest)
        .max_depth(3)
        .into_iter()
        .filter_map(Result::ok)
    {
        if entry
            .path()
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
            && entry.path() != zip_path
        {
            let _ = unzip(entry.path(), dest);
        }
    }
    Ok(())
}

fn unzip(zip_path: &Path, dest: &Path) -> Result<()> {
    let file = fs::File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file).context("open SDIO zip")?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry
            .enclosed_name()
            .unwrap_or_else(|| PathBuf::from(format!("file{index}")));
        let target = dest.join(name);
        if entry.is_dir() {
            fs::create_dir_all(&target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut outfile = fs::File::create(&target)?;
        std::io::copy(&mut entry, &mut outfile)?;
    }
    Ok(())
}

fn find_sdio(root: &Path) -> Option<PathBuf> {
    walkdir::WalkDir::new(root)
        .max_depth(4)
        .into_iter()
        .filter_map(Result::ok)
        .map(|entry| entry.into_path())
        .find(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.to_ascii_lowercase().starts_with("sdio_x64"))
        })
}

fn marker_matches(path: &Path, value: &str) -> bool {
    fs::read_to_string(path)
        .map(|text| text.trim() == value)
        .unwrap_or(false)
}

fn write_check_time(path: &Path) -> Result<()> {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    fs::write(path, seconds.to_string()).context("write driver check marker")?;
    Ok(())
}

fn marker_is_fresh(path: &Path, max_age_seconds: u64) -> bool {
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(checked_at) = text.trim().parse::<u64>() else {
        return false;
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    now.saturating_sub(checked_at) < max_age_seconds
}

fn contains_file_named(root: &Path, name: &str) -> bool {
    root.is_dir()
        && walkdir::WalkDir::new(root)
            .max_depth(6)
            .into_iter()
            .filter_map(Result::ok)
            .any(|entry| {
                entry.file_type().is_file()
                    && entry
                        .file_name()
                        .to_str()
                        .is_some_and(|value| value.eq_ignore_ascii_case(name))
            })
}

fn contains_extension(root: &Path, extension: &str) -> bool {
    root.is_dir()
        && walkdir::WalkDir::new(root)
            .into_iter()
            .filter_map(Result::ok)
            .any(|entry| {
                entry.file_type().is_file()
                    && entry
                        .path()
                        .extension()
                        .and_then(|value| value.to_str())
                        .is_some_and(|value| value.eq_ignore_ascii_case(extension))
            })
}

fn find_sdio_download(root: &Path) -> Option<PathBuf> {
    let no_torrent = walkdir::WalkDir::new(root)
        .max_depth(4)
        .into_iter()
        .filter_map(Result::ok)
        .map(|entry| entry.into_path())
        .find(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.to_ascii_lowercase().starts_with("sdio-xp_x64"))
        });
    no_torrent.or_else(|| find_sdio(root))
}

fn apply_sdio_packs(
    sdio_dir: &Path,
    drivers: &Path,
    log: &mut LogFile,
    progress: &dyn Fn(f32, &str),
) -> Result<()> {
    let staging = sdio_dir
        .join("update")
        .join("SDIO_Update")
        .join("drivers");
    let Ok(entries) = fs::read_dir(&staging) else {
        log.line("Offline drivers: no staged SDIO driver packs found.");
        return Ok(());
    };
    let mut packs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("7z"))
        })
        .collect();
    if packs.is_empty() {
        log.line("Offline drivers: no staged SDIO driver packs found.");
        return Ok(());
    }
    packs.sort();
    let total = packs.len().max(1);
    for (index, pack) in packs.iter().enumerate() {
        let name = pack
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        progress(
            0.84 + 0.04 * ((index + 1) as f32 / total as f32),
            &format!("Keeping SDIO pack {}/{}: {name}", index + 1, total),
        );
        let destination = drivers.join(&name);
        if destination.exists() {
            let _ = fs::remove_file(pack);
            continue;
        }
        match fs::rename(pack, &destination) {
            Ok(()) => log.line(&format!("Offline drivers: kept {name} (compressed)")),
            Err(_) => match fs::copy(pack, &destination) {
                Ok(_) => {
                    let _ = fs::remove_file(pack);
                    log.line(&format!("Offline drivers: kept {name} (compressed)"));
                }
                Err(error) => log.line(&format!(
                    "Offline drivers: could not keep {name}: {error}"
                )),
            },
        }
    }
    Ok(())
}

pub fn prepare_offline(
    target: &Path,
    log: &mut LogFile,
    progress: &dyn Fn(f32, &str),
) -> Result<()> {
    fs::create_dir_all(target)?;
    progress(0.62, "Preparing offline drivers");
    wait_for_network(log);
    prepare_nvidia(target, log, progress)?;
    prepare_lenovo(target, log, progress)?;
    prepare_sdio_offline(target, log, progress)?;
    log.line("Offline drivers: NVIDIA, Lenovo and SDIO prepared where available.");
    Ok(())
}

fn run_in(dir: &Path, program: &str, args: &[&str]) -> Result<util::Captured> {
    let output = util::command(program)
        .args(args)
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .with_context(|| format!("start {program}"))?;
    Ok(util::Captured {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

fn prepare_sdio_offline(
    target: &Path,
    log: &mut LogFile,
    progress: &dyn Fn(f32, &str),
) -> Result<()> {
    let sdio_dir = target.join("SDIO");
    fs::create_dir_all(&sdio_dir)?;
    if find_sdio(&sdio_dir).is_none() {
        progress(0.75, "Downloading SDIO");
        download_sdio(log, &sdio_dir)?;
    }
    let Some(exe) = find_sdio_download(&sdio_dir) else {
        log.line("Offline drivers: SDIO executable not found.");
        return Ok(());
    };
    let drivers = sdio_dir.join("drivers");
    let indexes = sdio_dir.join("indexes");
    let logs = sdio_dir.join("logs");
    fs::create_dir_all(&drivers)?;
    fs::create_dir_all(&logs)?;
    let check_marker = sdio_dir.join(".carryover-checked");
    if contains_extension(&drivers, "7z")
        && marker_is_fresh(&check_marker, 7 * 24 * 60 * 60)
    {
        log.line("Offline drivers: SDIO packs were checked recently; skipping download.");
        return Ok(());
    }
    let script = std::env::temp_dir().join("carryover-sdio-prepare.txt");
    let script_text = format!(
        "verbose 384\nlogging on\nlogdir {}\ndrpdir {}\nindexdir {}\nenableinstall off\ninit\nget indexes\ninit\nselect missing better\nget driverpacks selected\nend\n",
        logs.display(),
        drivers.display(),
        indexes.display()
    );
    fs::write(&script, script_text)?;
    progress(0.80, "SDIO: downloading this PC's driver packs (accept UAC)");
    log.line("Offline drivers: SDIO is downloading this PC's driver packs. Accept the UAC prompt.");
    let arg = format!("-script:{}", script.display());
    let args = [arg.as_str()];
    let captured = if util::is_admin() {
        run_in(&sdio_dir, &exe.to_string_lossy(), &args)?
    } else {
        util::run_elevated(&exe, &args, &sdio_dir)?
    };
    let _ = fs::remove_file(&script);
    log.line(captured.stdout.trim());
    if !captured.stderr.trim().is_empty() {
        log.line(captured.stderr.trim());
    }
    apply_sdio_packs(&sdio_dir, &drivers, log, progress)?;
    if contains_extension(&drivers, "7z") {
        let _ = write_check_time(&check_marker);
    }
    log.line(&format!("Driver packs are in {}", drivers.display()));
    if let Some(newest) = newest_file(&logs) {
        if let Ok(text) = fs::read_to_string(&newest) {
            let lines: Vec<&str> = text.lines().collect();
            for line in lines.iter().rev().take(30).rev() {
                log.line(line);
            }
        }
    }
    log.line(&format!("SDIO download-only exit {}", captured.code));
    Ok(())
}

fn newest_file(dir: &Path) -> Option<PathBuf> {
    fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().map(|kind| kind.is_file()).unwrap_or(false))
        .max_by_key(|entry| entry.metadata().and_then(|meta| meta.modified()).ok())
        .map(|entry| entry.path())
}

pub fn install_offline_sdio(target: &Path, log: &mut LogFile) -> Result<()> {
    let Some(exe) = find_sdio(target) else {
        return Ok(());
    };
    let Some(dir) = exe.parent() else {
        return Ok(());
    };
    let script = std::env::temp_dir().join("carryover-sdio-install.txt");
    fs::write(
        &script,
        "logging on\ninit\nselect missing better\ninstall\nend\n",
    )?;
    log.line("SDIO is installing the prepared driver packs offline.");
    let arg = format!("-script:{}", script.display());
    let captured = run_in(dir, &exe.to_string_lossy(), &[arg.as_str()])?;
    let _ = fs::remove_file(&script);
    log.line(captured.stdout.trim());
    if !captured.stderr.trim().is_empty() {
        log.line(captured.stderr.trim());
    }
    log.line(&format!("SDIO offline exit {}", captured.code));
    Ok(())
}

fn prepare_nvidia(target: &Path, log: &mut LogFile, progress: &dyn Fn(f32, &str)) -> Result<()> {
    let extracted = target.join("nvidia");
    let has_setup = contains_file_named(&extracted, "setup.exe");
    let marker = extracted.join(".carryover-url");
    let keep_existing = |log: &mut LogFile, error: &anyhow::Error| {
        log.line(&format!(
            "Offline drivers: NVIDIA update check failed; keeping the existing driver ({error:#})."
        ));
    };
    let name = match nvidia_gpu_name() {
        Ok(Some(name)) => name,
        Ok(None) => return Ok(()),
        Err(error) => {
            if has_setup {
                keep_existing(log, &error);
                return Ok(());
            }
            return Err(error);
        }
    };
    let ids = match lookup_gpu(&name) {
        Ok(Some(ids)) => ids,
        Ok(None) => {
            log.line(&format!("NVIDIA list has no entry for {name}."));
            return Ok(());
        }
        Err(error) => {
            if has_setup {
                keep_existing(log, &error);
                return Ok(());
            }
            return Err(error);
        }
    };
    let (psid, pfid) = ids;
    let build = windows_build().unwrap_or(22000);
    let url = format!(
        "https://gfwsl.geforce.com/services_toolkit/services/com/nvidia/services/AjaxDriverService.php?func=DriverManualLookup&psid={psid}&pfid={pfid}&osID={}&languageCode=1033&beta=0&isWHQL=1&dltype=-1&dch=1&upCRD=0&qnf=0&sort1=0&numberOfResults=1",
        nvidia_os_id(build)
    );
    let body = match http_text(&url) {
        Ok(body) => body,
        Err(error) => {
            if has_setup {
                keep_existing(log, &error);
                return Ok(());
            }
            return Err(error);
        }
    };
    let info: NvResponse = match serde_json::from_str(&body) {
        Ok(info) => info,
        Err(error) => {
            let error = anyhow::Error::new(error).context("parse NVIDIA driver lookup");
            if has_setup {
                keep_existing(log, &error);
                return Ok(());
            }
            return Err(error);
        }
    };
    let Some(download_url) = info
        .ids
        .first()
        .and_then(|item| item.download_info.as_ref())
        .and_then(|download| download.download_url.as_deref())
    else {
        log.line("Offline drivers: NVIDIA lookup returned no download url.");
        return Ok(());
    };
    if has_setup && marker_matches(&marker, download_url) {
        log.line("Offline drivers: NVIDIA is up to date; skipping download.");
        return Ok(());
    }
    progress(0.65, "Downloading NVIDIA driver");
    log.line("Offline drivers: downloading the clean NVIDIA driver.");
    let package = target.join("nvidia.exe");
    util::download(download_url, &package)?;
    progress(0.70, "Extracting NVIDIA driver");
    let seven = ensure_7zr(target)?;
    let _ = fs::remove_dir_all(&extracted);
    let captured = util::run(
        &seven.to_string_lossy(),
        &[
            "x",
            &package.to_string_lossy(),
            &format!("-o{}", extracted.display()),
            "-y",
        ],
    )?;
    let _ = fs::remove_file(&seven);
    let _ = fs::remove_file(&package);
    if captured.code != 0 {
        anyhow::bail!("7zr extract failed: {}", captured.stderr.trim());
    }
    strip_nvidia_tree(&extracted)?;
    let _ = fs::write(&marker, download_url);
    log.line("Offline drivers: clean NVIDIA driver prepared.");
    Ok(())
}

fn prepare_lenovo(target: &Path, log: &mut LogFile, progress: &dyn Fn(f32, &str)) -> Result<()> {
    let Some((manufacturer, model)) = computer()? else {
        log.line("Offline drivers: could not read the Lenovo manufacturer/model; SDIO covers it.");
        return Ok(());
    };
    if !manufacturer.to_ascii_lowercase().contains("lenovo") {
        return Ok(());
    }
    let Some(machine) = machine_type(&model) else {
        log.line(&format!(
            "Offline drivers: model {model} has no Lenovo SCCM machine type; SDIO covers it."
        ));
        return Ok(());
    };
    let dir = target.join("lenovo");
    let has_pack = contains_extension(&dir, "inf");
    let marker = dir.join(".carryover-url");
    let catalog = match http_text("https://download.lenovo.com/cdrt/td/catalogv2.xml") {
        Ok(catalog) => catalog,
        Err(error) => {
            if has_pack {
                log.line(&format!(
                    "Offline drivers: Lenovo update check failed; keeping the existing pack ({error:#})."
                ));
                return Ok(());
            }
            return Err(error);
        }
    };
    let Some(url) = newest_sccm_url(&catalog, &machine) else {
        log.line(&format!(
            "Offline drivers: no Lenovo SCCM pack for {machine}; SDIO covers it."
        ));
        return Ok(());
    };
    if has_pack && marker_matches(&marker, &url) {
        log.line("Offline drivers: Lenovo pack is up to date; skipping download.");
        return Ok(());
    }
    progress(0.72, "Downloading Lenovo driver pack");
    log.line("Offline drivers: downloading the Lenovo driver pack.");
    let exe = target.join("lenovo_pack.exe");
    util::download(&url, &exe)?;
    fs::create_dir_all(&dir)?;
    let args = format!(r#"/VERYSILENT /DIR="{}" /EXTRACT=YES"#, dir.display());
    let _ = util::run(&exe.to_string_lossy(), &[&args]);
    let _ = fs::remove_file(&exe);
    let _ = fs::write(&marker, &url);
    log.line("Offline drivers: Lenovo driver pack prepared.");
    Ok(())
}

fn ensure_7zr(work: &Path) -> Result<PathBuf> {
    let path = work.join("7zr.exe");
    if !path.is_file() {
        util::download("https://www.7-zip.org/a/7zr.exe", &path)?;
    }
    Ok(path)
}

fn nvidia_gpu_name() -> Result<Option<String>> {
    let captured = util::run_ps(
        r#"@(Get-CimInstance Win32_VideoController | ForEach-Object { $_.Name }) | ConvertTo-Json -Compress"#,
    )?;
    if captured.code != 0 {
        anyhow::bail!("{}", captured.stderr.trim());
    }
    let value: serde_json::Value =
        serde_json::from_str(captured.stdout.trim()).unwrap_or(serde_json::Value::Null);
    let names: Vec<String> = match value {
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect(),
        serde_json::Value::String(text) => vec![text],
        _ => Vec::new(),
    };
    Ok(names
        .into_iter()
        .find(|name| name.to_ascii_lowercase().contains("nvidia"))
        .map(|name| {
            name.replace("NVIDIA", "")
                .replace("nvidia", "")
                .trim()
                .to_string()
        }))
}

fn lookup_gpu(name: &str) -> Result<Option<(String, String)>> {
    let series_xml = http_text(
        "https://www.nvidia.com/Download/API/lookupValueSearch.aspx?TypeID=2&ParentID=1",
    )?;
    for (series_name, series_id) in lookup_pairs(&series_xml) {
        let _ = series_name;
        let products = http_text(&format!(
            "https://www.nvidia.com/Download/API/lookupValueSearch.aspx?TypeID=3&ParentID={series_id}"
        ))?;
        for (product_name, product_id) in lookup_pairs(&products) {
            if strip_nvidia(&product_name) == name {
                return Ok(Some((series_id, product_id)));
            }
        }
    }
    Ok(None)
}

fn strip_nvidia(name: &str) -> String {
    name.replace("NVIDIA", "")
        .replace("nvidia", "")
        .trim()
        .to_string()
}

fn computer() -> Result<Option<(String, String)>> {
    let captured = util::run_ps(
        r#"$cs = Get-CimInstance Win32_ComputerSystem; [pscustomobject]@{ Manufacturer = $cs.Manufacturer; Model = $cs.Model } | ConvertTo-Json -Compress"#,
    )?;
    if captured.code != 0 {
        return Ok(None);
    }
    let value: serde_json::Value =
        serde_json::from_str(captured.stdout.trim()).unwrap_or(serde_json::Value::Null);
    let manufacturer = value
        .get("Manufacturer")
        .and_then(|item| item.as_str())
        .unwrap_or("");
    let model = value
        .get("Model")
        .and_then(|item| item.as_str())
        .unwrap_or("");
    if manufacturer.is_empty() {
        return Ok(None);
    }
    Ok(Some((manufacturer.to_string(), model.to_string())))
}

fn windows_build() -> Option<u32> {
    let hklm = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE);
    let key = hklm
        .open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
        .ok()?;
    let text: String = key.get_value("CurrentBuildNumber").ok()?;
    text.parse().ok()
}

fn http_text(url: &str) -> Result<String> {
    let client = reqwest::blocking::Client::builder()
        .user_agent("carryover")
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .context("http client")?;
    let response = client
        .get(url)
        .send()
        .with_context(|| format!("GET {url}"))?;
    if !response.status().is_success() {
        anyhow::bail!("GET {url} returned {}", response.status());
    }
    Ok(response.text()?.trim_start_matches('\u{feff}').to_string())
}

fn strip_nvidia_tree(root: &Path) -> Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if !nvidia_dir_kept(&name) {
            fs::remove_dir_all(entry.path())?;
        }
    }
    let cfg = root.join("setup.cfg");
    if cfg.is_file() {
        let text = fs::read_to_string(&cfg)?;
        let filtered: Vec<&str> = text
            .lines()
            .filter(|line| {
                !line.contains("EulaHtmlFile")
                    && !line.contains("FunctionalConsentFile")
                    && !line.contains("PrivacyPolicyFile")
            })
            .collect();
        fs::write(&cfg, filtered.join("\r\n"))?;
    }
    Ok(())
}

pub fn nvidia_dir_kept(name: &str) -> bool {
    NVIDIA_KEEP.contains(&name)
}

pub fn nvidia_os_id(build: u32) -> &'static str {
    if build >= 22000 {
        "135"
    } else {
        "57"
    }
}

pub fn machine_type(model: &str) -> Option<String> {
    let trimmed = model.trim();
    let kind: String = trimmed.chars().take(4).collect();
    (kind.chars().count() == 4).then_some(kind)
}

pub fn newest_sccm_url(xml: &str, machine: &str) -> Option<String> {
    let doc = Document::parse(xml.trim_start_matches('\u{feff}')).ok()?;
    let mut best: Option<(NaiveDate, String)> = None;
    for model in doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "Model")
    {
        let matches = model.descendants().any(|node| {
            node.is_element()
                && node.tag_name().name() == "Type"
                && node.text().is_some_and(|text| text.trim() == machine)
        });
        if !matches {
            continue;
        }
        for pack in model
            .children()
            .filter(|node| node.is_element() && node.tag_name().name() == "SCCM")
        {
            let os = pack.attribute("os").unwrap_or("");
            if !os.contains("11") {
                continue;
            }
            let url = pack.text().unwrap_or("").trim().to_string();
            if url.is_empty() {
                continue;
            }
            let date = pack.attribute("date").and_then(parse_pack_date);
            let replace = match &best {
                None => true,
                Some((current, _)) => date.unwrap_or(NaiveDate::MIN) >= *current,
            };
            if replace {
                best = Some((date.unwrap_or(NaiveDate::MIN), url));
            }
        }
    }
    best.map(|(_, url)| url)
}

fn parse_pack_date(text: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .or_else(|_| NaiveDate::parse_from_str(text, "%Y/%m/%d"))
        .or_else(|_| NaiveDate::parse_from_str(text, "%m/%d/%Y"))
        .ok()
}

fn lookup_pairs(xml: &str) -> Vec<(String, String)> {
    let Ok(doc) = Document::parse(xml.trim_start_matches('\u{feff}')) else {
        return Vec::new();
    };
    let mut pairs = Vec::new();
    for node in doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "LookupValue")
    {
        let mut name = None;
        let mut value = None;
        for child in node.children().filter(|child| child.is_element()) {
            match child.tag_name().name() {
                "Name" => name = child.text().map(str::to_string),
                "Value" => value = child.text().map(str::to_string),
                _ => {}
            }
        }
        if let (Some(name), Some(value)) = (name, value) {
            pairs.push((name, value));
        }
    }
    pairs
}

#[derive(Debug, Deserialize)]
struct NvResponse {
    #[serde(rename = "IDS", default)]
    ids: Vec<NvItem>,
}

#[derive(Debug, Deserialize)]
struct NvItem {
    #[serde(rename = "downloadInfo")]
    download_info: Option<NvDownload>,
}

#[derive(Debug, Deserialize)]
struct NvDownload {
    #[serde(rename = "Version")]
    version: Option<String>,
    #[serde(rename = "DownloadURL")]
    download_url: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_11_uses_nvidia_os_135() {
        assert_eq!(nvidia_os_id(22631), "135");
        assert_eq!(nvidia_os_id(19045), "57");
    }

    #[test]
    fn keeps_only_the_stripped_nvidia_folders() {
        assert!(nvidia_dir_kept("Display.Driver"));
        assert!(!nvidia_dir_kept("PhysX"));
        assert!(!nvidia_dir_kept("GFExperience"));
    }

    #[test]
    fn picks_the_newest_windows_11_pack() {
        let xml = r#"<ModelList>
          <Model>
            <Types><Type>82JW</Type></Types>
            <SCCM os="10" date="2024-01-01">https://example/old.exe</SCCM>
            <SCCM os="11" date="2024-02-01">https://example/a.exe</SCCM>
            <SCCM os="11" date="2025-06-01">https://example/new.exe</SCCM>
          </Model>
        </ModelList>"#;
        assert_eq!(
            newest_sccm_url(xml, "82JW").as_deref(),
            Some("https://example/new.exe")
        );
        assert_eq!(newest_sccm_url(xml, "ZZZZ"), None);
    }

    #[test]
    fn machine_type_is_the_first_four_characters() {
        assert_eq!(machine_type("82JW00AB").as_deref(), Some("82JW"));
        assert_eq!(machine_type("abc"), None);
    }
}
