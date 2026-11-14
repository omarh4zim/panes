//! Product identity: the names used in the UI, for files, in the registry and
//! for the messages between the tray and the settings window.
//!
//! The app was called "Virtual Desktop Display" before; `LEGACY_*` names are
//! only used to carry its settings over and to retire a running old copy.
use windows::core::{w, PCWSTR};

pub const NAME: &str = "Panes";
pub const TAGLINE: &str = "One screen. Many displays.";

/// Home of the project: source, releases and the issue tracker.
pub const REPO_URL: &str = "https://github.com/omarh4zim/panes";
pub const RELEASES_URL: &str = "https://github.com/omarh4zim/panes/releases";
pub const ISSUES_URL: &str = "https://github.com/omarh4zim/panes/issues";

/// Folder under `%APPDATA%` (config, status, logs) and `%LOCALAPPDATA%` (web cache).
pub const DIR: &str = "Panes";
/// Folder of the old app under `%APPDATA%`.
pub const LEGACY_DIR: &str = "virtual-desktop-display";
/// Window class of the old app's tray window.
pub const LEGACY_TRAY_CLASS: PCWSTR = w!("VirtualDesktopDisplayTray");
/// HKCU Run value of the old app.
pub const LEGACY_RUN_VALUE: PCWSTR = w!("VirtualDesktopDisplay");

/// Single-instance mutex of the tray app.
pub const TRAY_MUTEX: PCWSTR = w!("Local\\Panes.Tray");
/// Single-instance mutex of the settings window.
pub const SETTINGS_MUTEX: PCWSTR = w!("Local\\Panes.Settings");
