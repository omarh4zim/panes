//! A frozen snapshot of a display, shown on top of it while the display
//! topology changes underneath (start, stop, rotate), so the screen shows a
//! calm still image instead of flashing through the intermediate states.
//! An optional label ("Splitting your display…") sits in a small pill at the
//! bottom, so a still screen never looks like a hang.
//!
//! A cover never outlives the lifetime it is given: it closes itself even if
//! the session forgets it, so a frozen image can't get stuck on screen.
use crate::displays::Rect;
use anyhow::{anyhow, bail, Result};
use std::sync::mpsc;
use std::thread::JoinHandle;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateSolidBrush,
    DeleteDC, DeleteObject, DrawTextW, EndPaint, GetDC, GetStockObject, ReleaseDC, RoundRect,
    SelectObject, SetBkMode, SetTextColor, CAPTUREBLT, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DT_CALCRECT, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FF_SWISS,
    FW_SEMIBOLD, HBITMAP, NULL_PEN, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
    VARIABLE_PITCH,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetWindowLongPtrW, PostMessageW, PostQuitMessage, RegisterClassExW, SetTimer,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, GWLP_USERDATA, HWND_TOPMOST,
    MA_NOACTIVATE, MSG, SWP_NOACTIVATE, SWP_NOSIZE, SW_SHOWNOACTIVATE, WM_CLOSE, WM_DESTROY,
    WM_ERASEBKGND, WM_MOUSEACTIVATE, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const TIMER_EXPIRE: usize = 1;

/// What the window paints; owned by the window (GWLP_USERDATA) and freed
/// in WM_DESTROY.
struct Painted {
    bmp: HBITMAP,
    /// UTF-16 label without a terminator (empty: no pill).
    label: Vec<u16>,
}

/// Copy what is on screen in `r` (desktop coordinates) into a bitmap.
fn snapshot(r: Rect) -> Result<HBITMAP> {
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            bail!("GetDC(screen) failed");
        }
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, r.w, r.h);
        if mem.is_invalid() || bmp.is_invalid() {
            if !bmp.is_invalid() {
                let _ = DeleteObject(bmp.into());
            }
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            bail!("could not create the snapshot bitmap");
        }
        let old = SelectObject(mem, bmp.into());
        let copied = BitBlt(
            mem,
            0,
            0,
            r.w,
            r.h,
            Some(screen),
            r.x,
            r.y,
            SRCCOPY | CAPTUREBLT,
        );
        SelectObject(mem, old);
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        if let Err(e) = copied {
            let _ = DeleteObject(bmp.into());
            bail!("BitBlt failed: {e}");
        }
        Ok(bmp)
    }
}

/// The label in a dark pill, centred near the bottom of the client area.
unsafe fn paint_label(
    hwnd: HWND,
    hdc: windows::Win32::Graphics::Gdi::HDC,
    rc: RECT,
    label: &mut [u16],
) {
    let dpi = GetDpiForWindow(hwnd).max(96) as i32;
    let px = |v: i32| v * dpi / 96;
    let font = CreateFontW(
        -px(15),
        0,
        0,
        0,
        FW_SEMIBOLD.0 as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS,
        CLIP_DEFAULT_PRECIS,
        CLEARTYPE_QUALITY,
        (VARIABLE_PITCH.0 | FF_SWISS.0) as u32,
        w!("Segoe UI Variable Text"),
    );
    let old_font = SelectObject(hdc, font.into());
    let mut text = RECT::default();
    DrawTextW(
        hdc,
        label,
        &mut text,
        DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
    );
    let (tw, th) = (text.right - text.left, text.bottom - text.top);
    let (pad_x, pad_y) = (px(18), px(9));
    let (w, h) = (tw + pad_x * 2, th + pad_y * 2);
    let left = (rc.right - w) / 2;
    let top = rc.bottom - h - px(56);
    let brush = CreateSolidBrush(COLORREF(0x001E_1C1C)); // rgb(28, 28, 30)
    let old_brush = SelectObject(hdc, brush.into());
    let old_pen = SelectObject(hdc, GetStockObject(NULL_PEN));
    let _ = RoundRect(hdc, left, top, left + w, top + h, h, h);
    SelectObject(hdc, old_pen);
    SelectObject(hdc, old_brush);
    let _ = DeleteObject(brush.into());
    SetBkMode(hdc, TRANSPARENT);
    SetTextColor(hdc, COLORREF(0x00FF_FFFF));
    let mut pill = RECT {
        left,
        top,
        right: left + w,
        bottom: top + h,
    };
    DrawTextW(
        hdc,
        label,
        &mut pill,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
    SelectObject(hdc, old_font);
    let _ = DeleteObject(font.into());
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let data = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Painted;
            if let Some(data) = data.as_mut() {
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let mem = CreateCompatibleDC(Some(hdc));
                let old = SelectObject(mem, data.bmp.into());
                let _ = BitBlt(hdc, 0, 0, rc.right, rc.bottom, Some(mem), 0, 0, SRCCOPY);
                SelectObject(mem, old);
                let _ = DeleteDC(mem);
                if !data.label.is_empty() {
                    paint_label(hwnd, hdc, rc, &mut data.label);
                }
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_EXPIRE => {
            tracing::warn!("a screen cover expired; closing it");
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let data = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut Painted;
            if !data.is_null() {
                let data = Box::from_raw(data);
                let _ = DeleteObject(data.bmp.into());
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// A still image of a display, topmost, that never takes focus or input.
pub struct Cover {
    hwnd: isize,
    thread: Option<JoinHandle<()>>,
}

impl Cover {
    /// Snapshot `r` (a display's desktop rect) and cover it with the image,
    /// with `label` in a pill near the bottom ("" for none), for at most
    /// `lifetime`.
    pub fn show(r: Rect, label: &str, lifetime: std::time::Duration) -> Result<Self> {
        let lifetime_ms = lifetime.as_millis().clamp(1000, 60_000) as u32;
        if r.w <= 0 || r.h <= 0 {
            bail!("empty cover rect");
        }
        let bmp = snapshot(r)?;
        let painted = Box::new(Painted {
            bmp,
            label: label.encode_utf16().collect(),
        });
        let painted = Box::into_raw(painted) as isize;
        let (tx, rx) = mpsc::channel::<Result<isize, String>>();
        let thread = std::thread::Builder::new()
            .name("screen-cover".into())
            .spawn(move || unsafe {
                let hinst = GetModuleHandleW(None).unwrap_or_default();
                let class = w!("PanesCover");
                let wc = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(wndproc),
                    hInstance: hinst.into(),
                    lpszClassName: class,
                    ..Default::default()
                };
                RegisterClassExW(&wc); // 0 if already registered; harmless.
                let hwnd = match CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    class,
                    PCWSTR(w!("Panes").as_ptr()),
                    WS_POPUP,
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    None,
                    None,
                    Some(hinst.into()),
                    None,
                ) {
                    Ok(h) => h,
                    Err(e) => {
                        let data = Box::from_raw(painted as *mut Painted);
                        let _ = DeleteObject(data.bmp.into());
                        let _ = tx.send(Err(format!("CreateWindowExW: {e}")));
                        return;
                    }
                };
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, painted);
                SetTimer(Some(hwnd), TIMER_EXPIRE, lifetime_ms, None);
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let _ = tx.send(Ok(hwnd.0 as isize));
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            })?;
        match rx.recv() {
            Ok(Ok(hwnd)) => Ok(Self {
                hwnd,
                thread: Some(thread),
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(anyhow!(e))
            }
            Err(_) => Err(anyhow!("screen cover thread died")),
        }
    }

    pub fn hwnd(&self) -> isize {
        self.hwnd
    }

    /// Follow the display to its new desktop position (same size).
    pub fn move_to(&self, x: i32, y: i32) {
        unsafe {
            let _ = SetWindowPos(
                HWND(self.hwnd as *mut _),
                Some(HWND_TOPMOST),
                x,
                y,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOSIZE,
            );
        }
    }
}

impl Drop for Cover {
    fn drop(&mut self) {
        if let Some(t) = self.thread.take() {
            // An expired cover is gone, and its handle may already belong to
            // another window: only close a cover whose thread still runs.
            if t.is_finished() {
                let _ = t.join();
                return;
            }
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(self.hwnd as *mut _)),
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
            let _ = t.join();
        }
    }
}
