# Agents

This is a Windows-only Rust binary, `reinstall-helper`. Save is an eframe window. Restore is `reinstall-helper restore --snapshot <folder>` and must stay unattended.

## Build and test

```text
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --release
```

Run the window with `cargo run --release`. Restore is `reinstall-helper.exe restore --snapshot <folder>`.

## Rules

- Return `Result` from fallible functions. Do not use `unwrap` or `expect` outside tests.
- Take `&str` and `&Path` when the function does not need to own the value.
- Do not shell out to the old kit bats except `privacy-script.bat`, which Save copies into the snapshot and Restore runs.
- Do not call `irm christitus.com/win | iex`.
- Do not run the Office activator or the activation script.
- Do not install drivers through Windows Update. NVIDIA comes from NVIDIA and is stripped. Lenovo SCCM is extra when the manufacturer is Lenovo. Every other device goes through Snappy Driver Installer Origin.
- Matching an exe install to Chocolatey happens at Save time. Restore must not ask which package to use.
- The log must not print SSH key material.
