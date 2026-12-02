# Todo

## Save

- Confirm per-app config groups: one checkbox per app, expandable folder list, and saved snapshots stay normalized.
- Test per-category copy modes: Keep leaves the snapshot untouched, Update keeps removed files, Synchronize deletes them. Verify Keep is the default after Load and Update after a new Scan.
- Verify cache filtering on Steam/Sublime/Cursor: no `Cache`, `Code Cache`, `GPUCache`, `htmlcache`, `logs`, `workspaceStorage`, `History`, `node_modules` in the snapshot.
- Test undo/redo: checkboxes, lists, startup/tasks selection, privacy/debloat/drivers, and `Ctrl+Z` / `Ctrl+Y`.
- Confirm AI config discovery (OpenCode, `.agents/skills`, Claude, Codex, Gemini, Cline, Continue, Cursor).
- Confirm standard folders are opt-in and extra folders still save/restore.
- Confirm removing an app/unchecking a config removes its folder on the next Save.

## Drivers

- Run offline prep twice and confirm SDIO does **not** re-download the same `DP_*.7z` packs the second time.
- Confirm the SDIO packs are kept compressed in `drivers/SDIO/drivers` and restore can install from them.
- Confirm Windows Update is paused during restore (`NoAutoUpdate` + `ExcludeWUDriversInQualityUpdate`) and re-enabled after.
- Confirm the clean NVIDIA driver runs last, so the display driver is not taken from SDIO.
- Confirm the 82K2 Lenovo model logs “no Lenovo SCCM pack; SDIO covers it” and still gets drivers from SDIO.
- Confirm the “Delete offline drivers from snapshot” action frees the driver space and switches the manifest to Online.

## Restore (VM)

- Privacy script completes without stopping on `pause`; Defender exclusion is added and removed.
- Chocolatey/winget installs a checked package when internet is available.
- Offline restore installs NVIDIA, SDIO packs and Lenovo/SCCM INF packs without a wizard.
- `--step` works for apps, files, system, drivers, packages, privacy, extensions, bookmarks, profiles, settings, tweaks, scripts.
- Startup apps, scheduled tasks and taskbar pins restore correctly.
- SSH key contents never appear in `restore.log`.

## Known limitations / decisions

- Offline Chocolatey: decide whether to add a best-effort `.nupkg` cache. Full offline installs need internalized packages (licensed) or manual installers.
- Lenovo consumer driver pack for models missing from the SCCM catalog.
- Code signing for `carryover.exe` and `restore.cmd`.
- GitHub contributor cache may still show Cursor for a while after the history rewrite.
- Add repository social preview and confirm the MIT license badge.
