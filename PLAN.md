# Plan

One Rust program. Save is the only interactive step and happens before the wipe. Restore runs unattended after the one-time folder picker.

## Save

The window scans the live PC. Programs come from winget, Chocolatey, and the uninstall registry. Nothing starts checked.

For an uninstall entry that is not a package manager, Save queries the Chocolatey community repo. A clear id or title match becomes a `choco` row. Anything ambiguous stays `exe`.

Exe apps save their install folder (or the exe alone) into `apps/`, with the installer detected for restore and an optional Start Menu shortcut.

Config discovery:

- Hand-picked groups: Clink, PowerShell profiles, Oh My Posh theme, ShareX, FileZilla, Ferdium, SSH keys, git config and gitignore.
- Generic app configs: folders under AppData/LocalAppData/ProgramData matched to installed apps.
- Cache-only folders are excluded from discovery, copy, and existing snapshots; sizes ignore them.

Files list semantics: every listed folder is saved. The checkbox is "also restore"; unchecked means save only. Standard folders (Desktop, Documents, Downloads, Music, Pictures, Videos) live in the Add-folders section and are always saved. Cache folders are stripped on each save.

The snapshot stores `manifest.json`, the checked folders, `privacy-script.bat`, `reinstall-helper.exe`, and `restore.cmd`. Paths under the user profile are stored relative to the current user so a new profile name still resolves.

Privacy: the embedded privacy.sexy script is written at Save. The revert script is a Save-time action for the current PC only and is not stored.

## Restore

`restore.cmd` relaunches elevated if it has to, writes `restore.log`, and keeps going after a failed step. If the snapshot has saved folders it asks once which ones to copy, then continues unattended.

1. Run `privacy-script.bat` with stdin from `nul` so its final `pause` does not wait. A temporary Defender exclusion covers the snapshot folder and is removed afterwards.
2. Install Chocolatey and/or ensure winget only if a checked app needs it.
3. Drivers:
   - Set `ExcludeWUDriversInQualityUpdate` so Windows Update does not install drivers later.
   - Online: NVIDIA clean strip on GeForce, Lenovo SCCM INF pack on Lenovo, Dell Command Update on Dell, HP Image Assistant on HP, Snappy Driver Installer Origin otherwise.
   - Offline: install the clean NVIDIA set and Lenovo pack from the snapshot, then the SDIO download-only packs.
4. `choco install -y`, `winget install`, or copy the saved exe folder and run its installer silently. Exe rows with no package are logged and skipped.
5. Editor extensions, then files, configs, bookmarks, profiles, wallpaper, and the small settings set.
6. Startup apps, scheduled tasks (XML from the snapshot), and taskbar pins.

A requested restart (3010/1641 or pending-reboot registry keys) is summarized at the end; the app does not force a reboot.
