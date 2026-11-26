# Plan

One Rust program. Save is the only interactive step, and it happens before the wipe. Restore is unattended.

## Save

The window scans the live PC. Programs come from winget, Chocolatey, Scoop, and the uninstall registry. Nothing starts checked.

For an uninstall entry that is not already one of those package managers, Save queries the Chocolatey community repo. A clear id or title match becomes a `choco` row. Anything ambiguous stays `exe` and is labeled "no Chocolatey package".

Optional copies: Clink, PowerShell profiles, the Oh My Posh theme the profile points at, ShareX, FileZilla, Ferdium, SSH keys, git config, folders you add (Desktop, Documents, and Downloads are listed, not checked), VSCodium and VS Code extensions, browser bookmarks and extension lists, full browser profiles, wallpaper, accent color, light/dark, transparency, taskbar alignment, and Explorer file-extension and hidden-file settings.

The snapshot stores `manifest.json`, the checked files, `privacy-script.bat`, `reinstall-helper.exe`, and `restore.cmd`. Paths under the user profile are stored relative to the current user so a new profile name still resolves.

## Restore

`restore.cmd` relaunches elevated if it has to, then writes `restore.log` and keeps going after a failed step.

1. Run `privacy-script.bat` with stdin from `nul` so its final `pause` does not wait. This runs before files are copied back.
2. Install Chocolatey only if a checked app needs it, in the normal machine-wide location.
3. Drivers, on any brand:
   - Set `ExcludeWUDriversInQualityUpdate` so Windows Update does not install drivers later.
   - GeForce: download the newest WHQL DCH package, keep `Display.Driver`, `NVI2`, `HDAudio`, and `Display.Optimus`, then silent setup. Disable NVIDIA telemetry services and tasks.
   - Lenovo: newest Windows 11 SCCM pack for the first four characters of the model, INF files only, via `pnputil`.
   - Every other device: Snappy Driver Installer Origin, unattended, from its own indexes.
4. `choco install -y`, `winget install`, or `scoop install` for the saved rows. Exe rows with no package are skipped.
5. Editor extensions, then files, bookmarks, profiles, wallpaper, and the small settings set.
