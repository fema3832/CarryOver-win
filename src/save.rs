use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::model::{
    classify_path, AppEntry, ExtensionChoice, ExtensionSet, FileChoice, LookSettings, Manifest,
    SavedPath, MANIFEST_VERSION,
};
use crate::util::{self, copy_tree};

pub struct SaveRequest {
    pub dir: PathBuf,
    pub apps: Vec<AppEntry>,
    pub files: Vec<FileChoice>,
    pub extensions: Vec<ExtensionChoice>,
    pub look: LookSettings,
    pub look_checked: bool,
    pub bookmarks: Vec<FileChoice>,
    pub profiles: Vec<FileChoice>,
}

pub fn save(request: &SaveRequest) -> Result<()> {
    let dir = &request.dir;
    if dir.as_os_str().is_empty() {
        anyhow::bail!("choose a snapshot folder");
    }
    fs::create_dir_all(dir)?;

    let apps: Vec<AppEntry> = request
        .apps
        .iter()
        .filter(|app| app.checked)
        .cloned()
        .collect();
    let files = store_choices(dir, "file", &request.files)?;
    let bookmarks = store_choices(dir, "bookmark", &request.bookmarks)?;
    let browser_profiles = store_choices(dir, "profile", &request.profiles)?;
    let extensions = request
        .extensions
        .iter()
        .filter(|set| set.checked)
        .map(|set| ExtensionSet {
            editor: set.editor.clone(),
            specs: set.specs.clone(),
        })
        .collect();

    let look = if request.look_checked {
        Some(store_look(dir, &request.look)?)
    } else {
        None
    };

    if let Some(script) = util::find_privacy_script() {
        fs::copy(&script, dir.join("privacy-script.bat"))
            .with_context(|| format!("copy {}", script.display()))?;
    }

    let manifest = Manifest {
        version: MANIFEST_VERSION,
        apps,
        files,
        extensions,
        look,
        bookmarks,
        browser_profiles,
        extension_notes: Vec::new(),
    };
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_string_pretty(&manifest)?,
    )?;
    copy_self(dir)?;
    fs::write(dir.join("restore.cmd"), RESTORE_CMD)?;
    Ok(())
}

fn store_choices(dir: &Path, kind: &str, choices: &[FileChoice]) -> Result<Vec<SavedPath>> {
    let mut stored = Vec::new();
    for (index, choice) in choices
        .iter()
        .enumerate()
        .filter(|(_, choice)| choice.checked)
    {
        let destination = choice
            .restore_to
            .clone()
            .unwrap_or_else(|| choice.source.clone());
        let saved = store_one(
            dir,
            kind,
            index,
            &choice.label,
            &choice.source,
            &destination,
        )?;
        stored.push(saved);
    }
    Ok(stored)
}

fn store_one(
    dir: &Path,
    kind: &str,
    index: usize,
    label: &str,
    source: &Path,
    restore_to: &Path,
) -> Result<SavedPath> {
    if !source.exists() {
        anyhow::bail!("{label} is missing: {}", source.display());
    }
    let slug = slugify(&choice_name(source));
    let rel_dir = format!("files/{kind}-{index}-{slug}");
    let snapshot_root = dir.join(&rel_dir);
    if source.is_file() {
        let name = source.file_name().unwrap_or_default();
        let rel = format!("{rel_dir}/{}", name.to_string_lossy());
        copy_tree(source, &dir.join(&rel), Some(dir))?;
        return Ok(make_saved(label, restore_to, rel));
    }
    copy_tree(source, &snapshot_root, Some(dir))?;
    Ok(make_saved(label, restore_to, rel_dir))
}

fn store_look(dir: &Path, look: &LookSettings) -> Result<LookSettings> {
    let mut stored = look.clone();
    if let Some(wallpaper) = &look.wallpaper {
        let source = PathBuf::from(&wallpaper.absolute);
        if source.is_file() {
            let name = source.file_name().unwrap_or_default();
            let rel = format!("files/wallpaper/{}", name.to_string_lossy());
            copy_tree(&source, &dir.join(&rel), Some(dir))?;
            stored.wallpaper = Some(make_saved("Wallpaper", &source, rel));
        }
    }
    Ok(stored)
}

fn make_saved(label: &str, restore_to: &Path, rel: String) -> SavedPath {
    let (anchor, relative) = classify_path(restore_to);
    SavedPath {
        label: label.to_string(),
        anchor,
        relative,
        absolute: restore_to.to_string_lossy().to_string(),
        rel_in_snapshot: rel,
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

    #[test]
    fn slug_keeps_letters_and_digits() {
        assert_eq!(slugify("Oh My Posh.json"), "oh-my-posh-json");
    }
}
