# Todo

- Run Save on this PC and confirm the program list, Chocolatey matches, config discovery, and cache filtering (Steam/Sublime should no longer copy cache folders).
- Confirm re-saving an old snapshot removes previously copied cache folders without affecting real config files.
- Run Restore in a virtual machine: privacy.sexy completes without stopping on `pause`, Chocolatey installs a checked package, the NVIDIA strip keeps only the intended folders, a Lenovo model finds an SCCM pack, and Snappy Driver Installer installs without a wizard.
- Confirm a non-Lenovo PC still gets NVIDIA (when present) and Snappy Driver Installer, and does not call Windows Update.
- Confirm offline driver prep (NVIDIA clean, Lenovo pack, SDIO download-only, local cache) and the offline restore path.
- Confirm SSH key file contents never appear in `restore.log`.
