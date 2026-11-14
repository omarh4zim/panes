//! The settings window: a plain Win32 window with the system backdrop (Mica
//! on Windows 11) that hosts the WebView2 page from `web/`.
//!
//! Page -> Rust: `window.ipc.postMessage(json)` lands in an inbox and a
//! `WM_PAGE` message drains it into the `Bridge`. Rust -> page: the effects
//! of the bridge are delivered with `evaluate_script` to `window.__panes`.
use super::assets;
use super::bridge::{Bridge, Effect};
use crate::ipc::SETTINGS_CLASS;
use anyhow::{anyhow, Result};
use raw_window_handle::{
    HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::num::NonZeroIsize;
use std::rc::Rc;
use std::sync::Arc;
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_MAINWINDOW,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, HBRUSH, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};
use windows::Win32::UI::Controls::{LoadIconMetric, LIM_LARGE, LIM_SMALL, MARGINS};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, KillTimer,
    LoadCursorW, LoadIconW, PostMessageW, PostQuitMessage, RegisterClassExW, SetForegroundWindow,
    SetTimer, SetWindowPos, ShowWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT,
    IDC_ARROW, MINMAXINFO, MSG, SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOWNORMAL, WINDOW_EX_STYLE,
    WM_APP, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_GETMINMAXINFO, WM_SETTINGCHANGE, WM_TIMER,
    WNDCLASSEXW, WS_OVERLAPPEDWINDOW,
};
use wry::{
    NewWindowResponse, Theme, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows,
};

/// Messages from the page are waiting in the inbox.
const WM_PAGE: u32 = WM_APP + 20;
/// A worker thread finished a step.
const WM_TASK: u32 = WM_APP + 21;
const TIMER_POLL: usize = 1;
/// Show the window even if the page never reports that it is ready.
const TIMER_SHOW: usize = 2;
const TIMER_SELFTEST_END: usize = 3;

const ORIGIN: &str = "https://panes.localhost/";
/// Logical window size (scaled by the monitor's DPI).
const START_SIZE: (i32, i32) = (1120, 780);
/// Smallest logical size: narrow enough for the compact (phone-like) layout.
const MIN_SIZE: (i32, i32) = (400, 560);

struct Host {
    bridge: Bridge,
    webview: Option<WebView>,
}

thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
    static SHOWN: Cell<bool> = const { Cell::new(false) };
}

/// Borrowed Win32 handle for wry.
struct Parent(HWND);

impl HasWindowHandle for Parent {
    fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
        let raw = NonZeroIsize::new(self.0 .0 as isize).ok_or(HandleError::Unavailable)?;
        let mut h = Win32WindowHandle::new(raw);
        h.hinstance = unsafe { GetModuleHandleW(None) }
            .ok()
            .and_then(|m| NonZeroIsize::new(m.0 as isize));
        // SAFETY: the window outlives the webview (both live until WM_DESTROY).
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(h)) })
    }
}

/// `CurrentBuildNumber` of Windows (22000+ is Windows 11).
pub fn windows_build() -> Option<u32> {
    let mut buf = [0u16; 32];
    let mut len = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    if r.is_err() {
        return None;
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..n]).trim().parse().ok()
}

/// The system backdrop (Mica) needs Windows 11 22H2.
fn has_mica() -> bool {
    windows_build().is_some_and(|b| b >= 22621)
}

/// Apps use the dark theme (Settings > Personalization > Colors).
fn system_dark() -> bool {
    let mut v: u32 = 1;
    let mut len = 4u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut v as *mut u32).cast()),
            Some(&mut len),
        )
    };
    r.is_ok() && v == 0
}

/// Title bar colours follow the system theme; Mica fills the whole window.
fn apply_theme(hwnd: HWND, mica: bool) {
    unsafe {
        let dark = BOOL::from(system_dark());
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const BOOL).cast(),
            size_of::<BOOL>() as u32,
        );
        let corner: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        if mica {
            let m = MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &m);
            let backdrop: DWM_SYSTEMBACKDROP_TYPE = DWMSBT_MAINWINDOW;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                (&backdrop as *const DWM_SYSTEMBACKDROP_TYPE).cast(),
                size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
            );
        }
    }
}

fn scale(hwnd: HWND, v: i32) -> i32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as i32;
    v * dpi / 96
}

/// Size the window for its monitor's DPI and center it in the work area.
fn place(hwnd: HWND) {
    unsafe {
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(mon, &mut mi).as_bool() {
            return;
        }
        let wa = mi.rcWork;
        let (aw, ah) = (wa.right - wa.left, wa.bottom - wa.top);
        let w = scale(hwnd, START_SIZE.0).min(aw * 92 / 100);
        let h = scale(hwnd, START_SIZE.1).min(ah * 92 / 100);
        let _ = SetWindowPos(
            hwnd,
            None,
            wa.left + (aw - w) / 2,
            wa.top + (ah - h) / 2,
            w,
            h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// `PANES_SELFTEST=1`: load the page in a window that is never shown, log
/// whether it rendered, and close. Used to check a build without touching
/// the screen.
fn selftest() -> bool {
    std::env::var_os("PANES_SELFTEST").is_some()
}

fn show(hwnd: HWND) {
    if SHOWN.with(|s| s.replace(true)) {
        return;
    }
    if selftest() {
        tracing::info!("selftest: the page is ready; closing in a moment");
        unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_SHOW);
            SetTimer(Some(hwnd), TIMER_SELFTEST_END, 2500, None);
        }
        return;
    }
    unsafe {
        let _ = KillTimer(Some(hwnd), TIMER_SHOW);
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
    }
    HOST.with(|h| {
        if let Some(wv) = h.borrow().as_ref().and_then(|h| h.webview.as_ref()) {
            let _ = wv.focus();
        }
    });
}

/// Deliver the bridge's effects. Runs without a mutable borrow of the host,
/// so closing the window from here is safe.
fn run_effects(hwnd: HWND, effects: Vec<Effect>) {
    let mut close = false;
    let mut want_show = false;
    HOST.with(|h| {
        let h = h.borrow();
        let wv = h.as_ref().and_then(|h| h.webview.as_ref());
        for e in effects {
            match e {
                Effect::Send(json) => {
                    if let Some(wv) = wv {
                        let js = format!("window.__panes&&window.__panes({json})");
                        if let Err(e) = wv.evaluate_script(&js) {
                            tracing::warn!("could not reach the page: {e}");
                        }
                    }
                }
                Effect::Show => want_show = true,
                Effect::Close => close = true,
            }
        }
    });
    if want_show {
        show(hwnd);
    }
    if close {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

/// Run `f` on the bridge; None when the host is gone or busy (re-entrancy).
fn with_bridge<R>(f: impl FnOnce(&mut Bridge) -> R) -> Option<R> {
    HOST.with(|h| {
        let mut h = h.try_borrow_mut().ok()?;
        Some(f(&mut h.as_mut()?.bridge))
    })
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAGE => {
            let pending: Vec<String> = INBOX.with(|q| q.borrow_mut().drain(..).collect());
            for text in pending {
                if let Some(fx) = with_bridge(|b| b.handle(&text)) {
                    run_effects(hwnd, fx);
                }
            }
            LRESULT(0)
        }
        WM_TASK => {
            if let Some(fx) = with_bridge(|b| b.drain_tasks()) {
                run_effects(hwnd, fx);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            match wp.0 {
                TIMER_POLL => {
                    if let Some(fx) = with_bridge(|b| b.tick()) {
                        run_effects(hwnd, fx);
                    }
                }
                TIMER_SHOW if selftest() => {
                    tracing::error!("selftest FAILED: the page never reported ready");
                    let _ = DestroyWindow(hwnd);
                }
                TIMER_SHOW => show(hwnd),
                TIMER_SELFTEST_END => {
                    tracing::info!("selftest: done");
                    let _ = DestroyWindow(hwnd);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            // Unsaved changes: the page asks what to do and answers with `close`.
            let dirty = with_bridge(|b| b.dirty()).unwrap_or(false);
            if dirty && SHOWN.with(Cell::get) {
                run_effects(
                    hwnd,
                    vec![Effect::Send(r#"{"type":"closeRequested"}"#.into())],
                );
            } else {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let mmi = lp.0 as *mut MINMAXINFO;
            if let Some(mmi) = mmi.as_mut() {
                mmi.ptMinTrackSize.x = scale(hwnd, MIN_SIZE.0);
                mmi.ptMinTrackSize.y = scale(hwnd, MIN_SIZE.1);
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            // Use the size Windows suggests for the new DPI.
            if let Some(r) = (lp.0 as *const RECT).as_ref() {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            let name = PCWSTR(lp.0 as *const u16);
            if !name.is_null() && name.to_string().is_ok_and(|n| n == "ImmersiveColorSet") {
                apply_theme(hwnd, MICA.with(Cell::get));
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_DESTROY => {
            HOST.with(|h| {
                if let Ok(mut h) = h.try_borrow_mut() {
                    if let Some(host) = h.as_mut() {
                        host.bridge.shutdown();
                    }
                    // Drop the webview while its parent still exists.
                    *h = None;
                }
            });
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

thread_local! {
    static INBOX: Rc<RefCell<VecDeque<String>>> = Rc::new(RefCell::new(VecDeque::new()));
    static MICA: Cell<bool> = const { Cell::new(false) };
}

/// `%LOCALAPPDATA%\Panes\WebView2`: the browser cache of the page (never
/// next to the exe, which may sit on the Desktop or in Program Files).
fn web_data_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| {
        std::path::PathBuf::from(d)
            .join(crate::brand::DIR)
            .join("WebView2")
    })
}

/// Create the window and the page and run until the window is closed.
pub fn run(first_run: bool) -> Result<()> {
    let mica = has_mica();
    MICA.with(|m| m.set(mica));
    let dark = system_dark();
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let id = PCWSTR(std::ptr::without_provenance::<u16>(1));
        // Each size drawn for its DPI (title bar / taskbar), not a scaled one.
        let icon = LoadIconMetric(Some(hinst.into()), id, LIM_LARGE)
            .or_else(|_| LoadIconW(Some(hinst.into()), id))
            .unwrap_or_default();
        let icon_sm = LoadIconMetric(Some(hinst.into()), id, LIM_SMALL).unwrap_or(icon);
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hIcon: icon,
            hIconSm: icon_sm,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            // No background brush: the backdrop (or the page) paints it.
            hbrBackground: HBRUSH::default(),
            lpszClassName: SETTINGS_CLASS,
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Err(anyhow!("RegisterClassExW failed"));
        }
        let title: Vec<u16> = crate::brand::NAME.encode_utf16().chain(Some(0)).collect();
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            SETTINGS_CLASS,
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            START_SIZE.0,
            START_SIZE.1,
            None,
            None,
            Some(hinst.into()),
            None,
        )?;
        place(hwnd);
        apply_theme(hwnd, mica);

        let hw = hwnd.0 as isize;
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = PostMessageW(Some(HWND(hw as *mut _)), WM_TASK, WPARAM(0), LPARAM(0));
        });
        let bridge = Bridge::new(first_run, wake);

        let mut ctx = WebContext::new(web_data_dir());
        let inbox = INBOX.with(Rc::clone);
        let env = format!(
            "window.__PANES_ENV={{mica:{mica},dark:{dark},build:{}}};",
            windows_build().unwrap_or(0)
        );
        // Without Mica the page paints its own opaque background.
        let bg = if mica {
            (0, 0, 0, 0)
        } else if dark {
            (28, 28, 30, 255)
        } else {
            (242, 242, 247, 255)
        };
        let webview = WebViewBuilder::new_with_web_context(&mut ctx)
            .with_url(format!("{ORIGIN}index.html"))
            .with_custom_protocol("panes".into(), |_id, req| assets::respond(&req))
            .with_ipc_handler(move |req| {
                inbox.borrow_mut().push_back(req.into_body());
                let _ = PostMessageW(Some(HWND(hw as *mut _)), WM_PAGE, WPARAM(0), LPARAM(0));
            })
            .with_initialization_script(env)
            .with_transparent(mica)
            .with_background_color(bg)
            .with_devtools(cfg!(debug_assertions))
            .with_hotkeys_zoom(false)
            .with_navigation_handler(|url| url.starts_with(ORIGIN))
            .with_new_window_req_handler(|_url, _features| NewWindowResponse::Deny)
            .with_https_scheme(true)
            .with_browser_accelerator_keys(false)
            .with_default_context_menus(cfg!(debug_assertions))
            .with_theme(Theme::Auto)
            .build(&Parent(hwnd))
            .map_err(|e| anyhow!("WebView2 could not start: {e}"))?;

        HOST.with(|h| {
            *h.borrow_mut() = Some(Host {
                bridge,
                webview: Some(webview),
            })
        });
        SetTimer(Some(hwnd), TIMER_POLL, 1000, None);
        SetTimer(
            Some(hwnd),
            TIMER_SHOW,
            if selftest() { 15_000 } else { 2500 },
            None,
        );

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        drop(ctx);
    }
    Ok(())
}
