<a id="readme-top"></a>

<div align="center">
  <img src="assets/icon.png" alt="CarryOver icon" width="96" height="96">

  <h1>CarryOver</h1>

  <p>
    A native Windows app in Rust for reinstalls.
    <br />
    Save your apps, configs, drivers and settings, then restore them on the fresh install.
  </p>

  <p>
    <a href="https://github.com/fema3832/CarryOver-win/releases/latest"><strong>Download the latest release »</strong></a>
    <br />
    <br />
    <a href="https://github.com/fema3832/CarryOver-win/issues/new?labels=bug">Report a bug</a>
    ·
    <a href="https://github.com/fema3832/CarryOver-win/issues/new?labels=enhancement">Request a feature</a>
    ·
    <a href="#usage">Usage</a>
  </p>

  <p>
    <img src="https://github.com/fema3832/CarryOver-win/actions/workflows/deploy.yml/badge.svg" alt="Build status" />
    <img src="https://img.shields.io/github/v/release/fema3832/CarryOver-win?include_prereleases&style=flat-square" alt="Latest release" />
    <img src="https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-blue?style=flat-square" alt="Platform" />
    <img src="https://img.shields.io/badge/Rust-2021-orange?style=flat-square&logo=rust" alt="Rust 2021" />
    <img src="https://img.shields.io/github/license/fema3832/CarryOver-win?style=flat-square" alt="License" />
  </p>
</div>

> **Project status:** early (0.1.x). Windows 10/11 only. Restore needs administrator rights and may request UAC for offline SDIO driver downloads. Offline drivers are machine-specific.

<!-- TABLE OF CONTENTS -->
<details>
  <summary>Table of Contents</summary>
  <ol>
    <li><a href="#about-the-project">About The Project</a></li>
    <li><a href="#built-with">Built With</a></li>
    <li><a href="#getting-started">Getting Started</a></li>
    <li><a href="#usage">Usage</a></li>
    <li><a href="#snapshot-layout">Snapshot Layout</a></li>
    <li><a href="#roadmap">Roadmap</a></li>
    <li><a href="#contributing">Contributing</a></li>
    <li><a href="#license">License</a></li>
    <li><a href="#contact">Contact</a></li>
    <li><a href="#acknowledgments">Acknowledgments</a></li>
  </ol>
</details>

## About The Project

**CarryOver** is a native Windows desktop app built in Rust. Before you wipe or reinstall Windows, it saves the programs, configs, drivers, and settings you choose into a portable snapshot folder. After the fresh install, `restore.cmd` puts everything back mostly unattended.

Why it exists:

- Reinstalling Windows means redoing hours of setup: apps, editor extensions, browser data, drivers, startup items, taskbar pins.
- Package managers cover apps, but they do not cover app configs, drivers, system state, or the small things.
- CarryOver fills that gap with one save step and one restore step.

What it can save and restore:

- **Programs**: winget, Chocolatey, uninstall entries, and standalone exe installs (installer detection plus optional Start Menu shortcuts).
- **App configs**: discovered under `AppData`/`LocalAppData`/`ProgramData`, grouped per app with a single checkbox. Cache-only folders are skipped.
- **AI/dev configs**: OpenCode (including sessions), `.agents/skills`, Claude, Codex, Gemini, Cline, Continue, Cursor, Twinny, aislop, Hermes, and other agent folders discovered automatically. Model caches (`.ollama`, `.lmstudio`) stay out.
- **Files and settings**: wallpaper, accent color, taskbar alignment, Explorer settings, Windows Terminal settings, mouse cursor scheme, startup apps, scheduled tasks, taskbar pins.
- **Screenshots**: Steam per-game screenshots, Minecraft (Java/Bedrock), Roblox, Xbox Game Bar/NVIDIA/Medal captures, and screenshot folders found under Documents, Pictures, and Videos.
- **Extensions and browser data**: VS Code/VSCodium/Cursor extensions, bookmark files, extension lists, full browser profiles.
- **Privacy and debloat**: embedded privacy.sexy Standard/Strict/All scripts, curated debloat, or Win11Debloat.
- **Drivers**: online (clean NVIDIA, Lenovo SCCM, Dell/HP tools, SDIO) or offline packs saved with this PC.

Quality-of-life:

- Undo/redo with buttons and `Ctrl+Z` / `Ctrl+Y`.
- Add a package by hand: search Chocolatey or winget, check that the id exists, then include it in the snapshot.
- Per-step Save and Restore (`--step`) for debugging.
- Colored, timestamped log with per-folder copy time and size estimates.
- Snapshot cleanup: removed apps and cache folders are pruned.

<p align="right">(<a href="#readme-top">back to top</a>)</p>

### Built With

- [Rust](https://www.rust-lang.org/)
- [eframe / egui](https://github.com/emilk/egui) for the native window
- [reqwest](https://github.com/seanmonstar/reqwest), [serde](https://serde.rs/), [walkdir](https://github.com/BurntSushi/walkdir), [winreg](https://github.com/gentoo90/winreg-rs)
- [Chocolatey](https://chocolatey.org/), [winget](https://learn.microsoft.com/windows/package-manager/), [Snappy Driver Installer Origin](https://www.snappy-driver-installer.org/)
- [privacy.sexy](https://privacy.sexy/) scripts

<p align="right">(<a href="#readme-top">back to top</a>)</p>

## Getting Started

### Prerequisites

- Windows 10 or Windows 11 (64-bit).
- To build: a current Rust toolchain (`rustup`). No .NET SDK is required.
- Administrator rights are needed for restore and for some driver actions.

### Build

```text
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --release
```

The executable is `target\release\carryover.exe`.

### Run

```text
cargo run --release
```

Or run the built `carryover.exe` directly. Do not use `cargo run` while another copy of the app is running — the exe gets locked.

<p align="right">(<a href="#readme-top">back to top</a>)</p>

## Usage

### Save (before the wipe)

1. Open the app and pick the snapshot folder (a local SSD is fastest).
2. **Scan** this PC.
3. Check the programs you want back. Nothing is copied until it is checked.
4. Review the **Files** tab. Each app config is one checkbox; click the name to expand the exact folders. The top switch decides whether saved folders are copied back on restore.
5. Pick privacy, debloat, and drivers (**Online** needs internet at restore; **Offline** stores this PC's drivers).
6. Press **Save**. Use the **Steps** tab to run one part manually if you are debugging.

Every listed folder is saved; the row checkbox is "include in the snapshot". The folder master switch is "copy back on restore". Cache-like folders (`Cache`, `Code Cache`, `GPUCache`, `ShaderCache`, `htmlcache`, `logs`, `Crashpad`, `Service Worker`, `node_modules`, ...) are never saved.

### Restore (after the fresh install)

Run `restore.cmd` in the snapshot folder. It elevates once, may ask once which saved folders to copy back, then continues automatically. The log is `restore.log`.

Order:

1. privacy.sexy script (temporary Defender exclusion for the snapshot).
2. Network wait, Chocolatey and/or winget (only if needed).
3. Drivers (online or the offline set).
4. Programs.
5. Editor extensions, files, configs, bookmarks, profiles, wallpaper, settings.
6. Startup apps, scheduled tasks, taskbar pins.

Windows Update is paused and blocked from installing drivers during the restore, then auto-updates are re-enabled (driver exclusion stays). A required restart is summarized at the end.

### Restore a single step

```text
carryover.exe restore --snapshot <folder> --step <name>
```

Steps: `apps`, `files`, `bookmarks`, `profiles`, `extensions`, `settings`, `tweaks`, `scripts`, `system`, `packages`, `drivers`, `privacy`, `defender`.

Each step writes its own `step-<name>.log` next to the snapshot.

### Drivers

- **Online**: stripped NVIDIA package on GeForce, Lenovo SCCM pack on supported Lenovo models, Dell Command Update on Dell, HP Image Assistant on HP, Snappy Driver Installer Origin for the rest.
- **Offline** (this PC only): clean NVIDIA driver, Lenovo pack when available, and SDIO driver packs kept compressed in the snapshot. SDIO packs are reused on later saves instead of being downloaded again.
- The clean NVIDIA driver is installed **last**, so the display driver comes from NVIDIA, not SDIO.

### Snapshot Layout

```text
manifest.json
apps/            standalone exe app folders
files/           config folders and files
bookmark/        bookmark files and extension lists
profile/         browser profiles
startup/         startup entries and shortcuts
tasks/           scheduled task XML
scripts/         privacy, debloat, custom scripts
drivers/         online-prep or offline driver data
privacy-script.bat
restore.cmd
carryover.exe
```

<p align="right">(<a href="#readme-top">back to top</a>)</p>

## Roadmap

- [x] Program and config backup with cache filtering
- [x] Online and offline drivers
- [x] Privacy, debloat, startup, tasks, taskbar
- [x] Undo/redo and manual steps
- [ ] Lenovo consumer driver pack lookup
- [ ] Best-effort offline Chocolatey package cache
- [ ] Code signing for the exe and `restore.cmd`
- [ ] More translations

See the [open issues](https://github.com/fema3832/carryover-win/issues) for planned work.

<p align="right">(<a href="#readme-top">back to top</a>)</p>

## Contributing

Contributions are welcome.

1. Fork the project.
2. Create a feature branch (`git checkout -b feature/AmazingFeature`).
3. Run `cargo test` and `cargo clippy --all-targets -- -D warnings`.
4. Open a pull request.

<p align="right">(<a href="#readme-top">back to top</a>)</p>

## License

Distributed under the MIT License. See [LICENSE](LICENSE) for more information.

Third-party components keep their own terms: the embedded privacy.sexy scripts, Snappy Driver Installer Origin, Chocolatey, winget and the NVIDIA driver packages are not relicensed by this project.

<p align="right">(<a href="#readme-top">back to top</a>)</p>

## Contact

Fejes Máté — [@fema3832](https://github.com/fema3832)

Project: [https://github.com/fema3832/carryover-win](https://github.com/fema3832/carryover-win)

<p align="right">(<a href="#readme-top">back to top</a>)</p>

## Acknowledgments

- [privacy.sexy](https://privacy.sexy/) for the privacy scripts
- [Snappy Driver Installer Origin](https://www.snappy-driver-installer.org/) for driver packs
- [Chocolatey](https://chocolatey.org/) and [winget](https://learn.microsoft.com/windows/package-manager/) for package installs
- [NVIDIA](https://www.nvidia.com/) for the clean driver packages
- [egui](https://github.com/emilk/egui) for the immediate-mode GUI
- [Best-README-Template](https://github.com/othneildrew/Best-README-Template) and [awesome-readme](https://github.com/matiassingers/awesome-readme) for the README structure
- [Shields.io](https://shields.io) for the badges

<p align="right">(<a href="#readme-top">back to top</a>)</p>

