//! The settings window (`--settings`): a separate process that shows the
//! page from `web/` (embedded in the exe) in WebView2. The page edits the
//! draft config through `bridge`, which saves `config.toml`, tells the
//! running tray app to reload (see `ipc`) and reads the tray's `status.json`.
mod assets;
pub mod bridge;
pub mod model;
mod window;

pub use window::windows_build;

use crate::ipc::SETTINGS_CLASS;
use anyhow::Result;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, IsIconic, MessageBoxW, SetForegroundWindow, ShowWindow, MB_ICONERROR, MB_OK,
    SW_RESTORE,
};

/// Bring an already open settings window to the front. False if none was found.
fn raise_existing() -> bool {
    unsafe {
        let Ok(h) = FindWindowW(SETTINGS_CLASS, PCWSTR::null()) else {
            return false;
        };
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        let _ = SetForegroundWindow(h);
        true
    }
}

/// Run the settings window until it is closed. A second instance only
/// raises the first one.
pub fn run_settings() -> Result<()> {
    let _mutex = unsafe { CreateMutexW(None, true, crate::brand::SETTINGS_MUTEX)? };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        tracing::info!("settings window already open; raising it");
        raise_existing();
        return Ok(());
    }
    let first_run = crate::config::Config::path().is_none_or(|p| !p.exists());
    let r = window::run(first_run);
    if let Err(e) = &r {
        tracing::error!("settings window failed: {e:#}");
        let text: Vec<u16> = format!(
            "Panes could not open its window.\n\n{e:#}\n\nPanes needs the Microsoft Edge \
             WebView2 Runtime, which comes with Windows 11. On Windows 10, install it from \
             https://developer.microsoft.com/microsoft-edge/webview2/"
        )
        .encode_utf16()
        .chain(Some(0))
        .collect();
        unsafe {
            MessageBoxW(
                None,
                PCWSTR(text.as_ptr()),
                w!("Panes"),
                MB_OK | MB_ICONERROR,
            );
        }
    }
    r
}
