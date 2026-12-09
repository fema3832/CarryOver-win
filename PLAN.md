# Plan

CarryOver is one Windows-only Rust program. Save is interactive and runs before the wipe. Restore runs unattended after the optional one-time folder picker.

## Save

The window scans the live PC. Programs come from winget, Chocolatey, and the uninstall registry. Nothing starts checked.

For an uninstall entry that is not a package manager, Save queries the Chocolatey community repo. A clear id or title match becomes a `choco` row. Anything ambiguous stays `exe`.

The Programs tab can also add a package by hand: pick Chocolatey or winget, search the source, then Add a result or check an exact id. The add is refused when the source does not know the id.

Exe apps save their install folder (or the exe alone) into `apps/`, with the installer detected for restore and an optional Start Menu shortcut.

Config discovery:

- Hand-picked groups: Clink, PowerShell profiles, Oh My Posh theme, ShareX, FileZilla, Ferdium, SSH keys, git config and gitignore, plus Windows Terminal / Terminal Preview `LocalState`, unpackaged settings, and the active mouse cursor scheme (registry + `.cur`/`.ani` files).
- AI/dev groups: explicit entries for OpenCode (config, data, sessions, state), `.agents/skills`, Claude/Codex/Gemini, Cline/Continue/Cursor/Twinny/caveman/aislop/OpenChamber, plus a generic scan of home, `.config`, `.local/share` and `.local/state` for agent-like folders (Claude Code, Hermes, Qwen, Copilot, Windsurf, Kiro, Trae, Junie, etc.). Model caches (`.ollama`, `.lmstudio`) are skipped.
- Generic app configs: folders under AppData/LocalAppData/ProgramData matched to installed apps.
- Screenshots: Steam `userdata/<account>/760/remote/<appid>/screenshots` (game name from `appmanifest_*.acf`, other libraries from `libraryfolders.vdf`), Minecraft Java/Bedrock, Roblox, Xbox Game Bar, NVIDIA, Medal, plus screenshot/capture folders under Documents (3 levels), Pictures, and Videos.
- Cache-only folders are excluded from discovery, copy, sizes, and old snapshots. Known examples: `Cache`, `Code Cache`, `GPUCache`, `ShaderCache`, `htmlcache`, `logs`, `Crashpad`, `Service Worker`, `workspaceStorage`, `History`, `node_modules`.

Copy modes (per category: apps, configs/folders, bookmarks, profiles):

- **Keep** — leave the snapshot copy untouched. This is the default after loading a snapshot.
- **Update** — copy new/changed files, keep files removed from the source. This is the default for a new scan.
- **Synchronize** — mirror the source and delete files that no longer exist there.

Files list semantics:

- A row checkbox means "include in the snapshot".
- The section switch "Copy saved folders back on restore" decides whether saved folders are copied back; unchecked means save only.
- App configs are grouped per app: one checkbox, expandable list of the exact folders and sizes. Loaded snapshots are normalized so an app group is either all in or all out.
- Standard folders (Desktop, Documents, Downloads, Music, Pictures, Videos) are opt-in and live in the Files tab.
- Extra folders can be added from the Files tab.

The Steps tab can run one Save part manually: apps, files/configs, system, privacy/debloat, offline drivers, or delete the offline drivers from the snapshot.

Undo/redo covers lists, checks, startup/tasks selection, privacy/debloat/drivers and the file switches. Buttons plus `Ctrl+Z` / `Ctrl+Y`.

The snapshot stores `manifest.json`, `apps/`, `files/`, `bookmark/`, `profile/`, `startup/`, `tasks/`, `scripts/`, `drivers/`, `privacy-script.bat`, `carryover.exe`, and `restore.cmd`. Paths under the user profile are stored relative to the current user so a new profile name still resolves.

Privacy: the embedded privacy.sexy script is written at Save. The revert script is a Save-time action for the current PC only and is not stored.

Debloat: None, Curated (configurable tweaks and optional bloat-app removal), or Win11Debloat.

Drivers:

- Online: clean NVIDIA on GeForce, Lenovo SCCM on models present in the Lenovo catalog, Dell Command Update on Dell, HP Image Assistant on HP, Snappy Driver Installer Origin otherwise.
- Offline (this PC only): clean NVIDIA download, Lenovo SCCM pack when available, and SDIO packs for the drivers this PC needs.
- SDIO download uses the no-torrent build and keeps the selected `DP_*.7z` packs compressed in `drivers/SDIO/drivers`. Later saves reuse them instead of downloading again.
- Offline drivers can be deleted from the snapshot (Steps/drivers switch) to free space and switch the manifest to Online.

## Restore

`restore.cmd` relaunches elevated if it has to, writes `restore.log`, and keeps going after a failed step. If the snapshot has saved folders it asks once which ones to copy, then continues unattended.

1. Run `privacy-script.bat` with stdin from `nul` so its final `pause` does not wait. A temporary Defender exclusion covers the snapshot folder and is removed afterwards.
2. Wait for network, then install Chocolatey and/or ensure winget only if a checked app needs it.
3. Drivers:
   - Set `ExcludeWUDriversInQualityUpdate` and pause automatic Windows Update during the restore.
   - Online: clean NVIDIA, OEM tool/Lenovo pack, then SDIO.
   - Offline: import non-SDIO/non-NVIDIA INF packs, install SDIO packs, then run the clean NVIDIA setup **last** so the display driver comes from NVIDIA.
4. `choco install -y`, `winget install`, or copy the saved exe folder and run its installer silently. Exe rows with no package are logged and skipped.
5. Editor extensions, then files, configs, bookmarks, profiles, wallpaper, and the small settings set.
6. Startup apps, scheduled tasks (XML from the snapshot), taskbar pins, tweaks, custom scripts.
7. Re-enable automatic Windows Update (driver exclusion stays).

A single restore step can be run with `carryover.exe restore --snapshot <folder> --step <name>` (`apps`, `files`, `system`, `drivers`, `packages`, `privacy`, `extensions`, `bookmarks`, `profiles`, `settings`, `tweaks`, `scripts`).

A requested restart (3010/1641 or pending-reboot registry keys) is summarized at the end; the app does not force a reboot.

## Constraints

- Windows Update must never install drivers; Windows Update is paused while CarryOver runs.
- Do not run `irm christitus.com/win | iex`, the Office activator, or the activation script.
- The log must never print SSH key material.
- The GUI throttles repaints while busy so GPU use stays low.
