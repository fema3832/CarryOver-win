use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result};
use walkdir::WalkDir;

pub use crate::model::env_path;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const CACHE_DIRS: &[&str] = &[
    "cache",
    "cacheddata",
    "cachestorage",
    "code cache",
    "gpucache",
    "shadercache",
    "grshadercache",
    "dawncache",
    "graphitedawncache",
    "service worker",
    "htmlcache",
    "crashpad",
    "crashes",
    "crashdumps",
    "blob_storage",
    "logs",
    "log",
    "temp",
    "tmp",
    "media cache",
    "dawnwebgpucache",
    "dawnwebgpu",
    "graphitecache",
    "gpu cache",
    "component_crx_cache",
    "extensions_crx_cache",
    "optimization hints",
    "optimizationhints",
    "persistent origin trials",
    "segmentation platform",
    "shared dictionary",
    "shared_proto_db",
    "safe browsing",
    "safe_browsing",
    "thumbnails",
    "workspacestorage",
    "history",
    "cachedprofilesdata",
    "cachedextensionvsixs",
    "cachedvsixs",
    "statsig",
    "shell-snapshots",
    "shell_snapshots",
    "todos",
    "node_modules",
    "repos",
    "tool-output",
];

static SEQUENTIAL_COPY: AtomicBool = AtomicBool::new(false);

pub fn set_sequential_copy(value: bool) {
    SEQUENTIAL_COPY.store(value, Ordering::Relaxed);
}

pub fn strip_bom(text: &str) -> &str {
    text.trim_start_matches('\u{feff}')
}

pub fn is_cache_dir(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    CACHE_DIRS.contains(&lower.as_str())
}

pub fn remove_cache_dirs(root: &Path) {
    if !root.is_dir() {
        return;
    }
    let mut targets: Vec<PathBuf> = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry.depth() > 0
                && entry.file_type().is_dir()
                && is_cache_dir(&entry.file_name().to_string_lossy())
        })
        .map(|entry| entry.into_path())
        .collect();
    targets.sort_by_key(|path| path.components().count());
    for path in targets {
        if path.exists() {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

pub fn remove_named_dir(root: &Path, name: &str) {
    let target = root.join(name);
    if target.is_dir() {
        let _ = fs::remove_dir_all(&target);
    }
}

pub struct LogFile {
    file: File,
}

impl LogFile {
    pub fn create(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = File::create(path).with_context(|| format!("create log {}", path.display()))?;
        Ok(Self { file })
    }

    pub fn line(&mut self, message: &str) {
        println!("{message}");
        let _ = writeln!(self.file, "{message}");
        let _ = self.file.flush();
    }
}

pub fn command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

pub struct Captured {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

pub fn output_with_timeout(mut cmd: Command, timeout: std::time::Duration) -> Result<Captured> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().context("start process")?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_reader = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(mut pipe) = stdout {
            let _ = io::copy(&mut pipe, &mut buffer);
        }
        buffer
    });
    let err_reader = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(mut pipe) = stderr {
            let _ = io::copy(&mut pipe, &mut buffer);
        }
        buffer
    });
    let start = std::time::Instant::now();
    let mut timed_out = false;
    let code = loop {
        if let Some(status) = child.try_wait().context("wait process")? {
            break status.code().unwrap_or(-1);
        }
        if start.elapsed() >= timeout {
            timed_out = true;
            let _ = child.kill();
            let _ = child.wait();
            break 124;
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    };
    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    let stderr = if timed_out {
        format!("timed out after {}s", timeout.as_secs())
    } else {
        String::from_utf8_lossy(&stderr).into_owned()
    };
    Ok(Captured {
        code,
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr,
    })
}

fn ps_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

pub fn run_elevated(program: &Path, args: &[&str], dir: &Path) -> Result<Captured> {
    let list = args
        .iter()
        .map(|arg| ps_quote(arg))
        .collect::<Vec<_>>()
        .join(",");
    let script = format!(
        "$ErrorActionPreference='Stop'; $p = Start-Process -FilePath {} -ArgumentList @({}) -WorkingDirectory {} -Verb RunAs -WindowStyle Hidden -Wait -PassThru; exit $p.ExitCode",
        ps_quote(&program.to_string_lossy()),
        list,
        ps_quote(&dir.to_string_lossy()),
    );
    run(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", &script],
    )
}

pub fn run(program: &str, args: &[&str]) -> Result<Captured> {
    let mut cmd = if has_cmd_extension(program) {
        let mut cmd = command("cmd");
        cmd.arg("/c").arg(program);
        cmd
    } else {
        command(program)
    };
    let output = cmd
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .with_context(|| format!("start {program}"))?;
    Ok(Captured {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

fn has_cmd_extension(program: &str) -> bool {
    let lower = program.to_ascii_lowercase();
    lower.ends_with(".cmd") || lower.ends_with(".bat")
}

pub fn run_ps(script: &str) -> Result<Captured> {
    run(
        "powershell",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ],
    )
}

pub fn is_admin() -> bool {
    run("net", &["session"]).is_ok_and(|out| out.code == 0)
}

pub fn relaunch_elevated(snapshot: &Path) -> Result<()> {
    let exe = std::env::current_exe().context("current exe")?;
    let captured = command("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Start-Process -FilePath $env:HELPER_EXE -ArgumentList @('restore','--snapshot',$env:HELPER_SNAP,'--folders-chosen') -Verb RunAs",
        ])
        .env("HELPER_EXE", &exe)
        .env("HELPER_SNAP", snapshot)
        .stdin(Stdio::null())
        .output()
        .context("relaunch elevated")?;
    if !captured.status.success() {
        let stderr = String::from_utf8_lossy(&captured.stderr);
        anyhow::bail!("could not elevate: {stderr}");
    }
    Ok(())
}

pub fn download(url: &str, dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let client = reqwest::blocking::Client::builder()
        .user_agent("carryover")
        .connect_timeout(std::time::Duration::from_secs(30))
        .timeout(std::time::Duration::from_secs(60 * 30))
        .build()
        .context("http client")?;
    let mut response = client
        .get(url)
        .send()
        .with_context(|| format!("GET {url}"))?;
    if !response.status().is_success() {
        anyhow::bail!("GET {url} returned {}", response.status());
    }
    let mut file = File::create(dest).with_context(|| format!("create {}", dest.display()))?;
    io::copy(&mut response, &mut file).context("write download")?;
    Ok(())
}

pub fn dir_size(root: &Path) -> u64 {
    if root.is_file() {
        return root.metadata().map(|meta| meta.len()).unwrap_or(0);
    }
    WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            entry.depth() == 0 || !is_cache_dir(&entry.file_name().to_string_lossy())
        })
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .filter_map(|entry| entry.metadata().ok())
        .map(|meta| meta.len())
        .sum()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyMode {
    /// Copy new and changed files. Files already in the destination stay.
    Update,
    /// Make the destination match the source, including removals.
    Synchronize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyPlan {
    /// Leave the snapshot copy untouched.
    Keep,
    /// Copy new and changed files, keep removed files.
    Update,
    /// Mirror the source and delete removed files.
    Synchronize,
}

impl CopyPlan {
    pub fn mode(self) -> Option<CopyMode> {
        match self {
            Self::Keep => None,
            Self::Update => Some(CopyMode::Update),
            Self::Synchronize => Some(CopyMode::Synchronize),
        }
    }
}

pub struct CopyOutcome {
    /// True when some source files were in use and could not be copied.
    pub partial: bool,
}

pub fn copy_tree(source: &Path, dest: &Path, skip: Option<&Path>) -> Result<CopyOutcome> {
    copy_tree_mode(source, dest, skip, CopyMode::Update)
}

pub fn copy_tree_mode(
    source: &Path,
    dest: &Path,
    skip: Option<&Path>,
    mode: CopyMode,
) -> Result<CopyOutcome> {
    match copy_with_robocopy(source, dest, skip, mode) {
        Ok(outcome) => Ok(outcome),
        Err(error) if robocopy_missing(&error) => copy_walk(source, dest, skip, mode),
        Err(error) => Err(error),
    }
}

fn robocopy_missing(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<io::Error>()
        .is_some_and(|io_error| io_error.kind() == io::ErrorKind::NotFound)
}

fn copy_with_robocopy(
    source: &Path,
    dest: &Path,
    skip: Option<&Path>,
    mode: CopyMode,
) -> Result<CopyOutcome> {
    let mut cmd = command("robocopy");
    if source.is_file() {
        let parent = source.parent().context("file has no parent folder")?;
        let name = source
            .file_name()
            .context("file has no name")?
            .to_string_lossy();
        let dest_dir = dest.parent().unwrap_or(dest);
        cmd.arg(parent).arg(dest_dir).arg(name.as_ref());
    } else {
        let flag = if mode == CopyMode::Synchronize {
            "/MIR"
        } else {
            "/E"
        };
        cmd.arg(source).arg(dest).arg(flag);
    }
    cmd.args([
        "/COPY:DAT",
        "/DCOPY:DAT",
        "/R:1",
        "/W:1",
        "/NFL",
        "/NDL",
        "/NJH",
        "/NJS",
        "/NP",
        "/XJ",
    ]);
    cmd.arg(if SEQUENTIAL_COPY.load(Ordering::Relaxed) {
        "/MT:1"
    } else {
        "/MT:32"
    });
    if source.is_dir() {
        cmd.arg("/XD");
        for name in CACHE_DIRS {
            cmd.arg(*name);
        }
    }
    if let Some(skip) = skip {
        cmd.arg("/XD").arg(skip);
    }
    let output = output_with_timeout(cmd, std::time::Duration::from_secs(1800))?;
    let code = output.code;
    if code == 124 {
        eprintln!("robocopy timed out; continuing without the rest of this folder");
        return Ok(CopyOutcome { partial: true });
    }
    if code < 8 {
        return Ok(CopyOutcome { partial: false });
    }
    let detail = output.stderr.trim();
    let extra = if detail.is_empty() {
        output.stdout.trim().to_string()
    } else {
        detail.to_string()
    };
    // Codes 8..=15 mean some files could not be copied (usually they are in use),
    // but the rest did copy. Only 16 and above is a hard failure.
    if code < 16 {
        eprintln!("robocopy skipped in-use files (exit {code}): {extra}");
        return Ok(CopyOutcome { partial: true });
    }
    anyhow::bail!("robocopy exited {code}: {extra}")
}

fn copy_walk(
    source: &Path,
    dest: &Path,
    skip: Option<&Path>,
    mode: CopyMode,
) -> Result<CopyOutcome> {
    if source.is_file() {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(source, dest).with_context(|| format!("copy {}", source.display()))?;
        return Ok(CopyOutcome { partial: false });
    }
    let mut partial = false;
    for entry in WalkDir::new(source).follow_links(false) {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        let path = entry.path();
        if let Some(skip) = skip {
            if path.starts_with(skip) {
                continue;
            }
        }
        let relative = path.strip_prefix(source).unwrap_or(path);
        if relative.components().any(|part| {
            is_cache_dir(&part.as_os_str().to_string_lossy())
        }) {
            continue;
        }
        let target = dest.join(relative);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target)?;
            continue;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        if let Err(error) = fs::copy(path, &target) {
            eprintln!("skip {}: {error}", path.display());
            partial = true;
        }
    }
    if mode == CopyMode::Synchronize && source.is_dir() {
        remove_files_missing_from_source(source, dest)?;
    }
    Ok(CopyOutcome { partial })
}

fn remove_files_missing_from_source(source: &Path, dest: &Path) -> Result<()> {
    if !dest.is_dir() {
        return Ok(());
    }
    let mut extras = Vec::new();
    for entry in WalkDir::new(dest).follow_links(false) {
        let Ok(entry) = entry else {
            continue;
        };
        let path = entry.path();
        let Ok(relative) = path.strip_prefix(dest) else {
            continue;
        };
        if relative.as_os_str().is_empty() || source.join(relative).exists() {
            continue;
        }
        extras.push(path.to_path_buf());
    }
    extras.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    for path in extras {
        if path.is_dir() {
            let _ = fs::remove_dir(&path);
        } else {
            fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
        }
    }
    Ok(())
}

pub fn user_dir(name: &str) -> Option<PathBuf> {
    env_path("USERPROFILE").map(|profile| profile.join(name))
}

pub fn expand_percent(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        rest = &rest[start + 1..];
        let Some(end) = rest.find('%') else {
            out.push('%');
            out.push_str(rest);
            return out;
        };
        let name = &rest[..end];
        if let Some(value) = std::env::var_os(name) {
            out.push_str(&value.to_string_lossy());
        } else {
            out.push('%');
            out.push_str(name);
            out.push('%');
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

pub fn shell_folder(value_name: &str) -> Option<PathBuf> {
    let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    let key = hkcu
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders")
        .ok()?;
    let raw: String = key.get_value(value_name).ok()?;
    let expanded = expand_percent(&raw);
    let path = PathBuf::from(expanded);
    path.is_dir().then_some(path)
}

pub fn documents_dir() -> Option<PathBuf> {
    shell_folder("Personal").or_else(|| user_dir("Documents"))
}

pub fn desktop_dir() -> Option<PathBuf> {
    shell_folder("Desktop").or_else(|| user_dir("Desktop"))
}

pub fn program_exists(name: &str) -> bool {
    run("where", &[name]).is_ok_and(|out| out.code == 0 && !out.stdout.trim().is_empty())
}
