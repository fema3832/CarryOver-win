# Agents

CarryOver is a Windows-only Rust app (`carryover`). Save is an eframe/egui window. Restore is `carryover.exe restore --snapshot <folder>` and must stay unattended after the one-time folder picker.

## Build and test

```text
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --release
```

Run the window with `cargo run --release` or `target\release\carryover.exe`. Do not build while the app is running: the exe is locked.

Restore:

```text
carryover.exe restore --snapshot <folder>
carryover.exe restore --snapshot <folder> --step apps|files|system|drivers|packages|privacy|extensions|bookmarks|profiles|settings|tweaks|scripts
```

## Rules

- Return `Result` from fallible functions. Do not use `unwrap` or `expect` outside tests.
- Take `&str` and `&Path` when the function does not need to own the value.
- Do not shell out to the old kit bats except `privacy-script.bat`, which Save copies into the snapshot and Restore runs.
- Do not call `irm christitus.com/win | iex`.
- Do not run the Office activator or the activation script.
- Drivers: Windows Update must never install drivers. Windows Update is paused during restore (`NoAutoUpdate` + `ExcludeWUDriversInQualityUpdate`) and re-enabled after.
- Drivers: the clean NVIDIA package runs **last** so the display driver does not come from SDIO. Lenovo SCCM is only used when the model is in the Lenovo catalog; otherwise SDIO covers it.
- SDIO offline prep uses the no-torrent build and keeps selected `DP_*.7z` packs compressed in `drivers/SDIO/drivers`, so later saves do not re-download them.
- Matching an exe install to Chocolatey happens at Save time. Restore must not ask which package to use.
- Config rows are grouped per app. A row checkbox means “include in the snapshot”; the section switch means “copy back on restore”. Cache-like folders are never saved.
- Each copy category (apps, files/folders, bookmarks, profiles) has Keep / Update / Synchronize. Keep is the default after Load; Update is the default for a new scan. Keep must not copy, delete, or rewrite the existing snapshot entries.
- The GUI must remain responsive: long work runs on a worker thread, the busy popup is fixed/centered, and repaints are throttled while busy.
- The log must not print SSH key material or other secrets.
- Only force-push when the user explicitly asks; the GitHub Actions workflow releases on every `main` push.
