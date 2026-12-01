#![windows_subsystem = "windows"]

use std::os::windows::io::AsRawHandle;

fn main() {
    if std::env::args().len() > 1 {
        attach_parent_console();
    }
    if let Err(error) = reinstall_helper::run() {
        rfd::MessageDialog::new()
            .set_title("Reinstall Helper")
            .set_description(format!("{error:#}"))
            .set_level(rfd::MessageLevel::Error)
            .show();
        std::process::exit(1);
    }
}

fn attach_parent_console() {
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    const STD_INPUT_HANDLE: u32 = 0xFFFF_FFF6;
    const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5;
    const STD_ERROR_HANDLE: u32 = 0xFFFF_FFF4;

    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
        fn SetStdHandle(std_handle: u32, handle: *mut std::ffi::c_void) -> i32;
    }

    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            return;
        }
        if let Ok(input) = std::fs::OpenOptions::new().read(true).open("CONIN$") {
            SetStdHandle(STD_INPUT_HANDLE, input.as_raw_handle().cast());
            std::mem::forget(input);
        }
        let Ok(output) = std::fs::OpenOptions::new().write(true).open("CONOUT$") else {
            return;
        };
        let raw = output.as_raw_handle();
        SetStdHandle(STD_OUTPUT_HANDLE, raw.cast());
        SetStdHandle(STD_ERROR_HANDLE, raw.cast());
        std::mem::forget(output);
    }
}
