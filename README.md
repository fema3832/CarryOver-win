# Reinstall helper

One Windows app (Rust + egui). **Save** on the PC you are about to wipe. **Restore** on the fresh Windows.

## Save

```text
cargo run --release
```

Scan finds programs from winget, Chocolatey, and the uninstall list. An `.exe` install is switched to a Chocolatey package only when the community repo has a clear match. Nothing is copied until you check it.

You can also save:

- Exe apps: the install folder or exe itself, with installer detection and an optional Start Menu shortcut.
- Files and settings: wallpaper, color, taskbar, Explorer, startup apps, scheduled tasks, taskbar pins.
- Config folders: hand-picked ones (Clink, PowerShell, Oh My Posh, ShareX, FileZilla, Ferdium, SSH, git) plus app configs discovered under AppData/LocalAppData/ProgramData.
- Folders you add. Standard folders (Desktop, Documents, Downloads, Music, Pictures, Videos) are listed separately: they are always saved; the checkbox only decides whether they are also copied back on restore. Use the x button to skip one.
- Editor extensions, bookmark and extension lists, full browser profiles.

Every folder in the list is saved. The checkbox means "also restore on the new Windows"; unchecked means save only. Cache-only folders (`Cache`, `Code Cache`, `GPUCache`, `ShaderCache`, `htmlcache`, `Service Worker`, `Crashpad`, `logs`, ...) are skipped and removed from the snapshot automatically; `Preferences`, `IndexedDB`, `Local Storage`, and `settings` are kept.

Optional extras:

- Privacy: embedded privacy.sexy Standard/Strict/All script. A revert script can be run on the current PC; it is not stored in the snapshot.
- Debloat: None, Curated (configurable tweaks and optional bloat-app removal), or Win11Debloat.
- Drivers: Online or Offline (this PC only).

The snapshot stores `manifest.json`, `apps/`, `files/`, `bookmark/`, `profile/`, `startup/`, `tasks/`, `scripts/`, `drivers/`, `privacy-script.bat`, `restore.cmd`, and `reinstall-helper.exe`.

## Restore

```text
reinstall-helper.exe restore --snapshot <folder>
```

After Windows is back, run `restore.cmd` in the snapshot folder. It asks for administrator once, may ask once which saved folders to copy back, then continues unattended. The log is `restore.log`.

Order:

1. The privacy.sexy script, with a temporary Defender exclusion for the snapshot.
2. Chocolatey and/or winget when a checked app needs it.
3. Drivers (online or the offline set saved with this PC).
4. The programs you checked.
5. Editor extensions, files, configs, bookmarks, profiles, wallpaper, and settings.
6. Startup apps, scheduled tasks, and taskbar pins.

Windows Update is blocked from installing drivers. A required restart is collected and listed at the end. If the log says a restart is needed, restart manually.

## Drivers

- Online: stripped NVIDIA package on GeForce, Lenovo Windows 11 SCCM pack on Lenovo, Dell Command Update on Dell, HP Image Assistant on HP, then Snappy Driver Installer Origin for the rest.
- Offline (this PC only): clean NVIDIA download, Lenovo pack, SDIO download-only packs, and a copy of the local driver cache.

## Build and test

No .NET SDK is needed; you need Rust.

```text
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --release
```

The executable is `target\release\reinstall-helper.exe`.

## Notes

- Do not run `irm christitus.com/win | iex`, the Office activator, or the activation script.
- The log never prints SSH key material.
- The window throttles repaints while busy, so GPU use stays low.
