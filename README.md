# Reinstall helper

One Windows program. **Save** on the PC you are about to wipe. **Restore** runs by itself after Windows is installed again.

## Save

```text
cargo run --release
```

Scan finds programs from winget, Chocolatey, Scoop, and the uninstall list. An `.exe` install is switched to a Chocolatey package when the community repo has a clear match. Nothing is copied until you check it.

You can also check configs (Clink, PowerShell, Oh My Posh, ShareX, FileZilla, Ferdium), SSH and git files, folders, editor extensions, bookmarks, a full browser profile, wallpaper, color, and a few Explorer settings.

Save writes a snapshot folder with `manifest.json`, `privacy-script.bat` when the kit is next to the project, `reinstall-helper.exe`, and `restore.cmd`.

## Restore

After Windows is back, run `restore.cmd` in the snapshot folder. It asks for administrator once, then it does not ask again. The log is `restore.log`.

Order:

1. The privacy.sexy script copied into the snapshot.
2. Chocolatey, if a checked app needs it.
3. Newest drivers: a stripped NVIDIA package when a GeForce card is present, the Lenovo Windows 11 SCCM pack when the PC is a Lenovo, then Snappy Driver Installer Origin for every other device. Windows Update is blocked from installing drivers.
4. The programs you checked.
5. Editor extensions, files, bookmarks, profiles, wallpaper, and settings.

An `.exe` program with no Chocolatey package is logged and skipped. Restore does not open installer windows.

## Build

The .NET SDK is not required. You need Rust.

```text
cargo build --release
```

The executable is `target\release\reinstall-helper.exe`.
