use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use walkdir::WalkDir;

pub use crate::model::env_path;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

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

pub fn run(program: &str, args: &[&str]) -> Result<Captured> {
    let output = command(program)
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
            "Start-Process -FilePath $env:HELPER_EXE -ArgumentList @('restore','--snapshot',$env:HELPER_SNAP) -Verb RunAs",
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
        .user_agent("reinstall-helper")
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
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .filter_map(|entry| entry.metadata().ok())
        .map(|meta| meta.len())
        .sum()
}

pub fn copy_tree(source: &Path, dest: &Path, skip: Option<&Path>) -> Result<u64> {
    if source.is_file() {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(source, dest).with_context(|| format!("copy {}", source.display()))?;
        return Ok(source.metadata().map(|meta| meta.len()).unwrap_or(0));
    }
    let mut bytes = 0u64;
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
        match fs::copy(path, &target) {
            Ok(len) => bytes += len,
            Err(error) => eprintln!("skip {}: {error}", path.display()),
        }
    }
    Ok(bytes)
}

pub fn find_privacy_script() -> Option<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            roots.push(parent.to_path_buf());
        }
    }
    for mut dir in roots {
        for _ in 0..6 {
            let candidate = dir.join("Windows reinstall kit").join("privacy-script.bat");
            if candidate.is_file() {
                return Some(candidate);
            }
            if !dir.pop() {
                break;
            }
        }
    }
    None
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
