//! Window rescue: any normal top-level window that shows up on (or is dragged
//! onto) a physical display hidden behind our renderer is moved onto the
//! virtual displays.
//!
//! * When the virtual displays have exactly their pieces' sizes they tile the
//!   hidden display 1:1, so a window keeps its exact place (it may span
//!   pieces): nothing moves on screen.
//! * Otherwise it goes to the piece under its centre (piece 0 as a fallback),
//!   keeping its offset inside the piece and clamping its size to fit.
//! * Maximized windows are maximized on the piece under their centre.
//!
//! All moves are asynchronous, so a hung app cannot block the session.
//! `return_windows` does the reverse when a session stops.
use crate::displays::Rect;
use anyhow::{anyhow, Result};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::{Arc, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, EnumWindows, GetAncestor, GetClassNameW, GetMessageW, GetWindowLongPtrW,
    GetWindowRect, IsHungAppWindow, IsIconic, IsWindowVisible, IsZoomed, KillTimer,
    PostThreadMessageW, SetTimer, SetWindowPos, ShowWindowAsync, TranslateMessage,
    EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED,
    EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MOVESIZEEND, GA_ROOT,
    GWL_EXSTYLE, GWL_STYLE, MSG, OBJID_WINDOW, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOZORDER,
    SW_MAXIMIZE, SW_RESTORE, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_QUIT, WM_TIMER,
    WS_CHILD, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

/// A window counts as "on" a hidden display when at least this much of it
/// (in both directions) is there; less is a shadow or an invisible border.
const MIN_OVERLAP: i32 = 16;
/// Window events are collected and handled together after this delay (a
/// move or an animation sends many).
const BATCH_MS: u32 = 120;
/// A window that keeps coming back (an app that insists on its position)
/// is moved at most this many times per `FIGHT_WINDOW`.
const MAX_MOVES: u32 = 3;
const FIGHT_WINDOW: Duration = Duration::from_secs(3);
/// After that, the window is left alone this long before trying again.
const FIGHT_COOLDOWN: Duration = Duration::from_secs(30);

/// One hidden physical display and the virtual displays standing in for it.
#[derive(Debug, Clone)]
pub struct RescueSplit {
    pub physical_hmon: isize,
    /// Desktop rect of the hidden physical display.
    pub physical: Rect,
    /// Per piece: (source rect relative to `physical`, desktop rect of the
    /// virtual display showing it).
    pub pieces: Vec<(Rect, Rect)>,
}

struct State {
    splits: Vec<RescueSplit>,
    /// Renderer windows (also skipped by SKIPOWNPROCESS, but be explicit).
    own_hwnds: Vec<isize>,
}

/// The piece under the window centre (relative to `physical`), else piece 0.
/// Returns (source rect in desktop coordinates, virtual target rect).
pub fn pick_piece(split: &RescueSplit, win: Rect) -> Option<(Rect, Rect)> {
    let cx = win.x + win.w / 2 - split.physical.x;
    let cy = win.y + win.h / 2 - split.physical.y;
    let (src, virt) = split
        .pieces
        .iter()
        .find(|(s, _)| cx >= s.x && cx < s.right() && cy >= s.y && cy < s.bottom())
        .or(split.pieces.first())?;
    Some((
        Rect::new(
            split.physical.x + src.x,
            split.physical.y + src.y,
            src.w,
            src.h,
        ),
        *virt,
    ))
}

/// Bounding box of some rects.
fn bbox(rects: impl Iterator<Item = Rect>) -> Option<Rect> {
    rects.reduce(|a, b| {
        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
        Rect::new(
            x,
            y,
            a.right().max(b.right()) - x,
            a.bottom().max(b.bottom()) - y,
        )
    })
}

/// The virtual displays have exactly their pieces' sizes, so together they
/// are a 1:1 copy of the hidden display: returns that area.
fn exact_area(split: &RescueSplit) -> Option<Rect> {
    let exact =
        !split.pieces.is_empty() && split.pieces.iter().all(|(s, v)| (s.w, s.h) == (v.w, v.h));
    let area = bbox(split.pieces.iter().map(|(_, v)| *v))?;
    (exact && (area.w, area.h) == (split.physical.w, split.physical.h)).then_some(area)
}

/// Where a normal (not maximized) window from the hidden display goes, as
/// (from, to) for `rescue_rect`: 1:1 for an exact split, else the piece under
/// its centre.
pub fn destination(split: &RescueSplit, win: Rect) -> Option<(Rect, Rect)> {
    match exact_area(split) {
        Some(area) => Some((split.physical, area)),
        None => pick_piece(split, win),
    }
}

/// The reverse of `destination`, for a window on the virtual displays when
/// the session stops: (from, to) back onto the hidden display.
pub fn origin(split: &RescueSplit, win: Rect) -> Option<(Rect, Rect)> {
    if let Some(area) = exact_area(split) {
        return Some((area, split.physical));
    }
    let (cx, cy) = (win.x + win.w / 2, win.y + win.h / 2);
    let (src, virt) = split
        .pieces
        .iter()
        .find(|(_, v)| cx >= v.x && cx < v.right() && cy >= v.y && cy < v.bottom())?;
    Some((
        *virt,
        Rect::new(
            split.physical.x + src.x,
            split.physical.y + src.y,
            src.w,
            src.h,
        ),
    ))
}

/// Move a window by (from -> to) without waiting for its app. A maximized
/// window is restored, moved and maximized again on the new monitor; the
/// three requests are queued to the app's thread and run in order.
unsafe fn place(hwnd: HWND, from: Rect, to: Rect, win: Rect, maximized: bool) {
    let n = rescue_rect(from, to, win);
    tracing::info!("window rescue: {hwnd:?} {win:?} -> {n:?} (maximized={maximized})");
    move_window(hwnd, n, maximized);
}

/// SetWindowPos without waiting; a refusal is logged (Windows does not let
/// a normal app move the windows of apps running as administrator).
unsafe fn move_window(hwnd: HWND, n: Rect, maximized: bool) {
    if maximized {
        let _ = ShowWindowAsync(hwnd, SW_RESTORE);
    }
    if let Err(e) = SetWindowPos(
        hwnd,
        None,
        n.x,
        n.y,
        n.w,
        n.h,
        SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
    ) {
        tracing::warn!("could not move window {hwnd:?} ({e}); it may be running as administrator");
        return;
    }
    if maximized {
        let _ = ShowWindowAsync(hwnd, SW_MAXIMIZE);
    }
}

/// Size of the overlap of two rects (0 x 0 if none).
fn overlap(a: Rect, b: Rect) -> (i32, i32) {
    let w = a.right().min(b.right()) - a.x.max(b.x);
    let h = a.bottom().min(b.bottom()) - a.y.max(b.y);
    if w <= 0 || h <= 0 {
        (0, 0)
    } else {
        (w, h)
    }
}

/// How a window relates to the hidden displays, from its visible rect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// Not (noticeably) on a hidden display.
    Fine,
    /// Its centre is on hidden display `i`: it moves onto that split's pieces.
    OnHidden(usize),
    /// It reaches onto hidden display `i` from another display: it is pushed
    /// back fully onto the display its centre is on.
    Overhangs(usize),
}

pub fn placement(splits: &[RescueSplit], vis: Rect) -> Placement {
    let (cx, cy) = (vis.x + vis.w / 2, vis.y + vis.h / 2);
    for (i, s) in splits.iter().enumerate() {
        let p = s.physical;
        if cx >= p.x && cx < p.right() && cy >= p.y && cy < p.bottom() {
            return Placement::OnHidden(i);
        }
    }
    for (i, s) in splits.iter().enumerate() {
        let (w, h) = overlap(vis, s.physical);
        if w >= MIN_OVERLAP && h >= MIN_OVERLAP {
            return Placement::Overhangs(i);
        }
    }
    Placement::Fine
}

/// The shift that brings `vis` fully inside `area` (as far as it fits).
pub fn shift_into(area: Rect, vis: Rect) -> (i32, i32) {
    let x = vis.x.clamp(area.x, (area.right() - vis.w).max(area.x));
    let y = vis.y.clamp(area.y, (area.bottom() - vis.h).max(area.y));
    (x - vis.x, y - vis.y)
}

/// A normal app window this module may move: visible, top-level, not ours to
/// skip (tool / no-activate windows, the shell, our renderer and cover),
/// not cloaked, not minimized and not hung.
unsafe fn movable(hwnd: HWND) -> bool {
    if hwnd.0.is_null()
        || !IsWindowVisible(hwnd).as_bool()
        || IsIconic(hwnd).as_bool()
        || GetAncestor(hwnd, GA_ROOT) != hwnd
        || IsHungAppWindow(hwnd).as_bool()
    {
        return false;
    }
    let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
    let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
    if style & WS_CHILD.0 != 0 || ex & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) != 0 {
        return false;
    }
    if is_ignored_class(hwnd) {
        return false;
    }
    let mut cloaked = 0u32;
    !(DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut u32 as *mut _,
        size_of::<u32>() as u32,
    )
    .is_ok()
        && cloaked != 0)
}

fn window_rect(hwnd: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut r) }.ok()?;
    Some(Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top))
}

/// The part of the window you can see (without the invisible resize borders
/// and the shadow); the window rect if DWM does not say.
fn visible_rect(hwnd: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut RECT as *mut _,
            size_of::<RECT>() as u32,
        )
    }
    .is_ok();
    if ok && r.right > r.left && r.bottom > r.top {
        Some(Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top))
    } else {
        window_rect(hwnd)
    }
}

/// Every display as (monitor rect, work area).
fn monitors() -> Vec<(Rect, Rect)> {
    unsafe extern "system" fn cb(hm: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
        let out = &mut *(lp.0 as *mut Vec<(Rect, Rect)>);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hm, &mut mi).as_bool() {
            let r = |r: RECT| Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top);
            out.push((r(mi.rcMonitor), r(mi.rcWork)));
        }
        BOOL(1)
    }
    let mut v: Vec<(Rect, Rect)> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

/// The work area of the visible display (not a hidden one) that holds most
/// of `vis`; None if `vis` is on no visible display at all.
pub fn pick_work_area(monitors: &[(Rect, Rect)], hidden: &[Rect], vis: Rect) -> Option<Rect> {
    monitors
        .iter()
        .filter(|(mon, _)| !hidden.iter().any(|h| h.intersects(mon)))
        .map(|(mon, work)| {
            let (w, h) = overlap(*mon, vis);
            (w as i64 * h as i64, *work)
        })
        .filter(|(area, _)| *area > 0)
        .max_by_key(|(area, _)| *area)
        .map(|(_, work)| work)
}

/// Session stop: move every window on the virtual displays back onto the
/// hidden display, at the same place, while both still exist. When the
/// display is put back afterwards the windows come along, and nothing is
/// left on the virtual displays for Windows to shuffle when they vanish.
pub fn return_windows(splits: &[RescueSplit]) {
    struct Ctx<'a> {
        splits: &'a [RescueSplit],
        moved: usize,
    }
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> BOOL {
        let ctx = &mut *(lp.0 as *mut Ctx);
        if !movable(hwnd) {
            return BOOL(1);
        }
        let Some(win) = window_rect(hwnd) else {
            return BOOL(1);
        };
        let (cx, cy) = (win.x + win.w / 2, win.y + win.h / 2);
        for split in ctx.splits {
            let on_virtual = split
                .pieces
                .iter()
                .any(|(_, v)| cx >= v.x && cx < v.right() && cy >= v.y && cy < v.bottom());
            if !on_virtual {
                continue;
            }
            if let Some((from, to)) = origin(split, win) {
                place(hwnd, from, to, win, IsZoomed(hwnd).as_bool());
                ctx.moved += 1;
            }
            break;
        }
        BOOL(1)
    }
    let mut ctx = Ctx { splits, moved: 0 };
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    tracing::info!("returned {} window(s) to the hidden display(s)", ctx.moved);
}

static STATE: RwLock<Option<Arc<State>>> = RwLock::new(None);

/// Pure placement: keep the window's offset relative to the physical display,
/// clamp its size to the target, then clamp its position inside the target.
pub fn rescue_rect(physical: Rect, target: Rect, win: Rect) -> Rect {
    let w = win.w.min(target.w).max(1);
    let h = win.h.min(target.h).max(1);
    let x = (target.x + (win.x - physical.x)).clamp(target.x, (target.right() - w).max(target.x));
    let y = (target.y + (win.y - physical.y)).clamp(target.y, (target.bottom() - h).max(target.y));
    Rect { x, y, w, h }
}

fn is_ignored_class(hwnd: HWND) -> bool {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    let class = String::from_utf16_lossy(&buf[..n.min(buf.len())]);
    matches!(
        class.as_str(),
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "#32768"
            | "PanesRenderer"
            | "PanesCover"
    )
}

thread_local! {
    /// Windows with an event since the last batch (rescue thread only).
    static PENDING: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) };
    /// Recent moves per window: (first move in the window, count).
    static MOVES: RefCell<HashMap<isize, (Instant, u32)>> = RefCell::new(HashMap::new());
    /// Windows that fought back, left alone until this time.
    static BLOCKED: RefCell<HashMap<isize, Instant>> = RefCell::new(HashMap::new());
}

/// False when this window was already moved too often just now (an app
/// fighting back); counts the move otherwise.
fn allow_move(hwnd: HWND) -> bool {
    let id = hwnd.0 as isize;
    let now = Instant::now();
    if BLOCKED.with(|b| b.borrow().get(&id).is_some_and(|until| now < *until)) {
        return false;
    }
    let ok = MOVES.with(|m| {
        let mut m = m.borrow_mut();
        m.retain(|_, (t, _)| now.duration_since(*t) < FIGHT_WINDOW);
        let e = m.entry(id).or_insert((now, 0));
        e.1 += 1;
        e.1 <= MAX_MOVES
    });
    if !ok {
        tracing::warn!(
            "window {hwnd:?} keeps moving back onto a hidden display; trying again in {}s",
            FIGHT_COOLDOWN.as_secs()
        );
        BLOCKED.with(|b| b.borrow_mut().insert(id, now + FIGHT_COOLDOWN));
        MOVES.with(|m| m.borrow_mut().remove(&id));
    }
    ok
}

fn maybe_rescue(st: &State, hwnd: HWND) {
    unsafe {
        if st.own_hwnds.contains(&(hwnd.0 as isize)) || !movable(hwnd) {
            return;
        }
        let (Some(win), Some(vis)) = (window_rect(hwnd), visible_rect(hwnd)) else {
            return;
        };
        match placement(&st.splits, vis) {
            Placement::Fine => {}
            Placement::OnHidden(i) => {
                if !allow_move(hwnd) {
                    return;
                }
                let split = &st.splits[i];
                if IsZoomed(hwnd).as_bool() {
                    // Maximized: onto the piece under its centre, maximized again there.
                    if let Some((src, target)) = pick_piece(split, win) {
                        place(hwnd, src, target, win, true);
                    }
                } else if let Some((from, to)) = destination(split, win) {
                    place(hwnd, from, to, win, false);
                }
            }
            Placement::Overhangs(_) => {
                if IsZoomed(hwnd).as_bool() {
                    return;
                }
                let hidden: Vec<Rect> = st.splits.iter().map(|s| s.physical).collect();
                let Some(area) = pick_work_area(&monitors(), &hidden, vis) else {
                    return;
                };
                let (dx, dy) = shift_into(area, vis);
                if (dx, dy) == (0, 0) || !allow_move(hwnd) {
                    return;
                }
                let n = Rect::new(win.x + dx, win.y + dy, win.w, win.h);
                tracing::info!(
                    "window rescue: {hwnd:?} overhangs a hidden display; {win:?} -> {n:?}"
                );
                move_window(hwnd, n, false);
            }
        }
    }
}

/// Handle the windows collected since the last batch.
fn run_batch() {
    let pending = PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()));
    let Some(st) = STATE.read().ok().and_then(|g| g.clone()) else {
        return;
    };
    for h in pending {
        maybe_rescue(&st, HWND(h as *mut _));
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if id_object != OBJID_WINDOW.0 || id_child != 0 || hwnd.0.is_null() {
        return;
    }
    if event == EVENT_OBJECT_LOCATIONCHANGE {
        // Only top-level windows, and not while the user drags one (the end
        // of the drag is its own event).
        if GetAncestor(hwnd, GA_ROOT) != hwnd
            || GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0
            || GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0
        {
            return;
        }
    }
    let first = PENDING.with(|p| {
        let mut p = p.borrow_mut();
        let first = p.is_empty();
        if !p.contains(&(hwnd.0 as isize)) {
            p.push(hwnd.0 as isize);
        }
        first
    });
    if first {
        // A thread timer: WM_TIMER arrives in this thread's message loop.
        SetTimer(None, 0, BATCH_MS, None);
    }
}

unsafe extern "system" fn enum_proc(hwnd: HWND, _lp: LPARAM) -> BOOL {
    let st = STATE.read().ok().and_then(|g| g.clone());
    if let Some(st) = st {
        maybe_rescue(&st, hwnd);
    }
    BOOL(1)
}

pub struct WindowRescue {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl WindowRescue {
    pub fn start(splits: Vec<RescueSplit>, own_hwnds: Vec<isize>) -> Result<Self> {
        *STATE.write().unwrap_or_else(|e| e.into_inner()) =
            Some(Arc::new(State { splits, own_hwnds }));
        let (tx, rx) = mpsc::channel::<Result<u32, String>>();
        let thread = std::thread::Builder::new()
            .name("window-rescue".into())
            .spawn(move || unsafe {
                let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
                let mut hooks = Vec::new();
                // Shown, activated, dragged, restored from the taskbar, shown
                // on another virtual desktop, or moved by its app or a
                // shortcut (Win+Shift+Arrow).
                for ev in [
                    EVENT_OBJECT_SHOW,
                    EVENT_SYSTEM_FOREGROUND,
                    EVENT_SYSTEM_MOVESIZEEND,
                    EVENT_SYSTEM_MINIMIZEEND,
                    EVENT_OBJECT_UNCLOAKED,
                    EVENT_OBJECT_LOCATIONCHANGE,
                ] {
                    let h = SetWinEventHook(ev, ev, None, Some(win_event_proc), 0, 0, flags);
                    if h.is_invalid() {
                        let _ = tx.send(Err(format!("SetWinEventHook({ev:#x}) failed")));
                        for h in hooks {
                            let _ = UnhookWinEvent(h);
                        }
                        return;
                    }
                    hooks.push(h);
                }
                let _ = tx.send(Ok(GetCurrentThreadId()));
                // Initial sweep for windows already on a hidden display.
                let _ = EnumWindows(Some(enum_proc), LPARAM(0));
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    if msg.message == WM_TIMER && msg.hwnd.0.is_null() {
                        let _ = KillTimer(None, msg.wParam.0);
                        run_batch();
                        continue;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                for h in hooks {
                    let _ = UnhookWinEvent(h);
                }
            })?;
        match rx.recv() {
            Ok(Ok(thread_id)) => Ok(Self {
                thread_id,
                thread: Some(thread),
            }),
            Ok(Err(e)) => {
                *STATE.write().unwrap_or_else(|e| e.into_inner()) = None;
                Err(anyhow!(e))
            }
            Err(_) => {
                *STATE.write().unwrap_or_else(|e| e.into_inner()) = None;
                Err(anyhow!("window rescue thread died"))
            }
        }
    }

    pub fn stop(&mut self) {
        if let Some(t) = self.thread.take() {
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            let _ = t.join();
            *STATE.write().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }
}

impl Drop for WindowRescue {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHYS: Rect = Rect {
        x: 1520,
        y: 1440,
        w: 1920,
        h: 2160,
    };
    const TOP: Rect = Rect {
        x: -1920,
        y: 0,
        w: 1920,
        h: 1080,
    };

    #[test]
    fn keeps_relative_offset() {
        let r = rescue_rect(PHYS, TOP, Rect::new(1620, 1540, 800, 600));
        assert_eq!(r, Rect::new(-1820, 100, 800, 600));
    }

    #[test]
    fn clamps_size_and_position() {
        // too large: shrunk to target
        let r = rescue_rect(PHYS, TOP, Rect::new(1520, 1440, 1920, 2160));
        assert_eq!(r, TOP);
        // lower-half window: pushed up into V-top
        let r = rescue_rect(PHYS, TOP, Rect::new(2000, 3000, 500, 400));
        assert_eq!(r, Rect::new(-1440, 680, 500, 400));
    }

    #[test]
    fn picks_piece_under_window_centre() {
        let split = RescueSplit {
            physical_hmon: 1,
            physical: PHYS,
            pieces: vec![
                (Rect::new(0, 0, 1920, 1080), TOP),
                (
                    Rect::new(0, 1080, 1920, 1080),
                    Rect::new(-1920, 1080, 1920, 1080),
                ),
            ],
        };
        // centre in the upper half
        let (src, t) = pick_piece(&split, Rect::new(1620, 1540, 800, 600)).unwrap();
        assert_eq!((src, t), (Rect::new(1520, 1440, 1920, 1080), TOP));
        // centre in the lower half
        let (src, t) = pick_piece(&split, Rect::new(2000, 3000, 500, 400)).unwrap();
        assert_eq!(src, Rect::new(1520, 2520, 1920, 1080));
        assert_eq!(t, Rect::new(-1920, 1080, 1920, 1080));
        // lower-half window keeps its offset inside its own piece
        assert_eq!(
            rescue_rect(src, t, Rect::new(2000, 3000, 500, 400)),
            Rect::new(-1440, 1560, 500, 400)
        );
        // centre outside every piece: piece 0
        let (_, t) = pick_piece(&split, Rect::new(0, 0, 10, 10)).unwrap();
        assert_eq!(t, TOP);
        // no pieces: nothing to do
        let empty = RescueSplit {
            pieces: vec![],
            ..split
        };
        assert!(pick_piece(&empty, Rect::new(0, 0, 1, 1)).is_none());
    }

    #[test]
    fn exact_split_maps_one_to_one() {
        // Laptop panel parked above; its halves where it was.
        let parked = Rect::new(1920, -1080, 1920, 1080);
        let split = RescueSplit {
            physical_hmon: 1,
            physical: parked,
            pieces: vec![
                (Rect::new(0, 0, 960, 1080), Rect::new(0, 0, 960, 1080)),
                (Rect::new(960, 0, 960, 1080), Rect::new(960, 0, 960, 1080)),
            ],
        };
        // A window across the middle keeps its place (it spans both pieces).
        let win = Rect::new(1920 + 700, -1080 + 100, 600, 400);
        let (from, to) = destination(&split, win).unwrap();
        assert_eq!(rescue_rect(from, to, win), Rect::new(700, 100, 600, 400));
        // And back again on stop.
        let back = Rect::new(700, 100, 600, 400);
        let (from, to) = origin(&split, back).unwrap();
        assert_eq!(rescue_rect(from, to, back), win);
    }

    #[test]
    fn stretched_split_uses_pieces() {
        // Fallback modes larger than the pieces: no 1:1 copy.
        let parked = Rect::new(1920, -1080, 1920, 1080);
        let split = RescueSplit {
            physical_hmon: 1,
            physical: parked,
            pieces: vec![
                (Rect::new(0, 0, 960, 1080), Rect::new(0, 0, 1600, 1200)),
                (Rect::new(960, 0, 960, 1080), Rect::new(1600, 0, 1600, 1200)),
            ],
        };
        let win = Rect::new(1920 + 1000, -1080 + 100, 400, 300);
        let (from, to) = destination(&split, win).unwrap();
        assert_eq!(to, Rect::new(1600, 0, 1600, 1200));
        assert_eq!(from, Rect::new(1920 + 960, -1080, 960, 1080));
        // Reverse: a window in the second virtual display goes to the right half.
        let (from, to) = origin(&split, Rect::new(1700, 50, 300, 200)).unwrap();
        assert_eq!(
            (from, to),
            (
                Rect::new(1600, 0, 1600, 1200),
                Rect::new(2880, -1080, 960, 1080)
            )
        );
        // Not on any virtual display: nothing to return.
        assert!(origin(&split, Rect::new(-500, -500, 10, 10)).is_none());
    }

    #[test]
    fn placement_by_centre_and_overhang() {
        let split = RescueSplit {
            physical_hmon: 1,
            physical: Rect::new(0, -1080, 1920, 1080),
            pieces: vec![],
        };
        let splits = [split];
        // Centre on the hidden display.
        assert_eq!(
            placement(&splits, Rect::new(100, -900, 800, 600)),
            Placement::OnHidden(0)
        );
        // Mostly below it, 200 px reaching up onto it.
        assert_eq!(
            placement(&splits, Rect::new(100, -200, 800, 600)),
            Placement::Overhangs(0)
        );
        // A shadow-sized overlap does not count.
        assert_eq!(
            placement(&splits, Rect::new(100, -8, 800, 600)),
            Placement::Fine
        );
        // Elsewhere.
        assert_eq!(
            placement(&splits, Rect::new(2000, 0, 800, 600)),
            Placement::Fine
        );
    }

    #[test]
    fn work_area_skips_hidden_displays() {
        let hidden = Rect::new(0, -1080, 1920, 1080);
        let left = (Rect::new(0, 0, 960, 1080), Rect::new(0, 0, 960, 1040));
        let right = (Rect::new(960, 0, 960, 1080), Rect::new(960, 0, 960, 1040));
        let mons = [(hidden, hidden), left, right];
        // Mostly on the right piece, reaching up onto the hidden display.
        let vis = Rect::new(1000, -300, 600, 800);
        assert_eq!(pick_work_area(&mons, &[hidden], vis), Some(right.1));
        // Only on the hidden display: no visible display to push it onto.
        assert_eq!(
            pick_work_area(&mons, &[hidden], Rect::new(10, -900, 100, 100)),
            None
        );
    }

    #[test]
    fn shift_into_keeps_inside() {
        let area = Rect::new(0, 0, 1920, 1040);
        // Reaching 200 px above the top: pushed down by 200.
        assert_eq!(shift_into(area, Rect::new(100, -200, 800, 600)), (0, 200));
        // Already inside: no shift.
        assert_eq!(shift_into(area, Rect::new(100, 100, 800, 600)), (0, 0));
        // Larger than the area: aligned to its top-left.
        assert_eq!(shift_into(area, Rect::new(-50, -50, 4000, 3000)), (50, 50));
    }

    #[test]
    fn column_pieces() {
        let hidden = Rect::new(0, -1440, 3440, 1440);
        let split = RescueSplit {
            physical_hmon: 1,
            physical: hidden,
            pieces: vec![
                (Rect::new(0, 0, 1720, 1440), Rect::new(0, 0, 1720, 1440)),
                (
                    Rect::new(1720, 0, 1720, 1440),
                    Rect::new(1720, 0, 1720, 1440),
                ),
            ],
        };
        let win = Rect::new(2000, -1000, 400, 300);
        let (src, t) = pick_piece(&split, win).unwrap();
        assert_eq!(t.x, 1720);
        assert_eq!(rescue_rect(src, t, win), Rect::new(2000, 440, 400, 300));
    }
}
