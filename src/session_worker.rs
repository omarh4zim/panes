//! A dedicated worker thread owns the `Session` so the UI thread never blocks
//! on the 10 s+ start or the stop (WinRT is initialised there, MTA).
//!
//! The UI sends `Command`s; every status change is stored (see `status()`,
//! `orders()`) and announced through a notify callback. `for_hwnd` builds the
//! usual callback: it posts `WM_WORKER_STATUS` to a window.
use crate::capture::init_winrt;
use crate::config::Config;
use crate::displays;
use crate::session::{self, Health, Session};
use crate::vdd::parsec::{remember_limit, Refused};
use anyhow::Result;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Posted to the window given to `SessionWorker::for_hwnd` after every status change.
pub const WM_WORKER_STATUS: u32 = WM_APP + 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Idle,
    /// Starting (also used while a cycle rebuilds the pipeline).
    Starting,
    /// Running; `splits` are the config indices of the running splits.
    Running {
        splits: Vec<usize>,
    },
    Stopping,
    /// The last start/cycle failed or the session was lost; nothing is running.
    Error(String),
}

impl Status {
    /// True while a session is running or about to.
    pub fn is_active(&self) -> bool {
        matches!(self, Status::Running { .. } | Status::Starting)
    }
}

#[derive(Debug)]
pub enum Command {
    /// (Re)start with the enabled splits of this config whose displays are
    /// present; an existing session is stopped first.
    Start(Box<Config>),
    Stop,
    /// Rotate the piece order of every running split.
    CycleAll,
    /// Rotate the piece order of one split (config index).
    Cycle(usize),
    /// Check the running session: stop it if its display is gone, start it
    /// again if it broke (a virtual display vanished, the layout changed,
    /// the graphics driver was reset).
    CheckHealth,
    /// Put the user's display layout back if the last stop could not (it
    /// happened on the lock screen). Sent after unlocking.
    Repair,
    Shutdown,
}

struct Shared {
    status: Status,
    orders: Vec<(usize, Vec<usize>)>,
}

pub struct SessionWorker {
    tx: Sender<Command>,
    shared: Arc<Mutex<Shared>>,
    thread: Option<JoinHandle<()>>,
}

impl SessionWorker {
    /// Spawn the worker; `notify` is called (on the worker thread) after each
    /// status change.
    pub fn spawn(notify: Box<dyn Fn() + Send>) -> Result<Self> {
        let (tx, rx) = mpsc::channel::<Command>();
        let shared = Arc::new(Mutex::new(Shared {
            status: Status::Idle,
            orders: Vec::new(),
        }));
        let sh = shared.clone();
        let thread = std::thread::Builder::new()
            .name("session-worker".into())
            .spawn(move || worker_loop(rx, sh, notify))?;
        Ok(Self {
            tx,
            shared,
            thread: Some(thread),
        })
    }

    /// Spawn a worker that posts `WM_WORKER_STATUS` to `hwnd` on every change.
    pub fn for_hwnd(hwnd: isize) -> Result<Self> {
        Self::spawn(Box::new(move || unsafe {
            let _ = PostMessageW(
                Some(HWND(hwnd as *mut _)),
                WM_WORKER_STATUS,
                WPARAM(0),
                LPARAM(0),
            );
        }))
    }

    /// Queue a command. False if the worker thread is gone.
    pub fn send(&self, cmd: Command) -> bool {
        self.tx.send(cmd).is_ok()
    }

    /// False if the worker thread ended (it never should while the app runs).
    pub fn is_alive(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    pub fn status(&self) -> Status {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .status
            .clone()
    }

    /// Piece order per running split: (config index, order).
    pub fn orders(&self) -> Vec<(usize, Vec<usize>)> {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .orders
            .clone()
    }

    /// Stop the session (if any), end the thread and wait for it.
    pub fn shutdown(mut self) {
        self.shutdown_inner();
    }

    fn shutdown_inner(&mut self) {
        if let Some(t) = self.thread.take() {
            let _ = self.tx.send(Command::Shutdown);
            let _ = t.join();
        }
    }
}

impl Drop for SessionWorker {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

fn start_once(cfg: &Config) -> Result<Session> {
    let targets = displays::enumerate()?;
    let resolved = session::resolve_all(cfg, &targets);
    Session::start(cfg, resolved)
}

/// Start; if the driver refuses a display partway (it can, right after
/// displays were removed, or at a limit of its own), wait for it to recover
/// and try once more. Only the same refusal twice counts as a limit.
fn start_session(cfg: &Config) -> Result<Session> {
    let first = match start_once(cfg) {
        Ok(s) => return Ok(s),
        Err(e) => e,
    };
    let Some(r1) = first.downcast_ref::<Refused>().copied() else {
        return Err(first);
    };
    tracing::warn!("{r1}; waiting for the driver, then trying again");
    session::wait_pending_release();
    // The refused handle is closed by now; give the driver time to drop
    // what it had and to settle.
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(10) {
        let left = displays::enumerate()
            .map(|v| v.iter().any(|t| t.is_virtual()))
            .unwrap_or(false);
        if !left {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    std::thread::sleep(Duration::from_secs(4));
    match start_once(cfg) {
        Ok(s) => Ok(s),
        Err(e) => match e.downcast_ref::<Refused>().copied() {
            Some(r2) if r2.got == r1.got => {
                remember_limit(r2.got);
                Err(anyhow::anyhow!(
                    "the display driver takes only {} virtual displays on this PC; use {} or \
                     fewer pieces in total",
                    r2.got,
                    r2.got
                ))
            }
            Some(_) => Err(anyhow::anyhow!(
                "the display driver stopped taking new virtual displays; wait a minute and \
                 try again"
            )),
            None => Err(e),
        },
    }
}

/// A broken session is started again at most once in this time; a second
/// break stops it with an error instead of looping.
const RESTART_WINDOW: Duration = Duration::from_secs(60);

/// Worker state between commands.
struct Worker {
    session: Option<Session>,
    /// The config of the last start (to start a broken session again).
    last_cfg: Option<Box<Config>>,
    last_restart: Option<Instant>,
    /// Health checks in a row that found a split display missing.
    lost_strikes: u32,
}

impl Worker {
    /// Stop the session (if any).
    fn stop_session(&mut self) {
        if let Some(mut s) = self.session.take() {
            s.stop();
        }
        self.lost_strikes = 0;
    }

    /// An earlier session could not put the user's layout back (its stop ran
    /// on the lock screen, or a failed start could not undo itself): the
    /// marker file is still there. Let Windows apply the stored layout.
    fn repair(&mut self) {
        // A stop still finishing in the background puts the layout back and
        // clears the marker itself.
        if self.session.is_some() || session::release_pending() {
            return;
        }
        if !session::marker_exists() {
            return;
        }
        tracing::info!("putting the display layout back after an earlier failed restore");
        match displays::reset_to_database() {
            Ok(()) => session::clear_marker(),
            Err(e) => tracing::warn!("layout repair failed: {e:#}"),
        }
    }
}

fn worker_loop(
    rx: mpsc::Receiver<Command>,
    shared: Arc<Mutex<Shared>>,
    notify: Box<dyn Fn() + Send>,
) {
    init_winrt();
    let mut w = Worker {
        session: None,
        last_cfg: None,
        last_restart: None,
        lost_strikes: 0,
    };
    let set = |status: Status, session: &Option<Session>| {
        {
            let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
            g.orders = session.as_ref().map(|s| s.orders()).unwrap_or_default();
            if g.status == status {
                return;
            }
            g.status = status;
        }
        notify();
    };

    while let Ok(cmd) = rx.recv() {
        if matches!(cmd, Command::Shutdown) {
            break;
        }
        // A bug in one command must not kill the worker: the tray would sit
        // on a stale status and silently ignore every later command.
        let r = catch_unwind(AssertUnwindSafe(|| handle(&mut w, cmd, &set)));
        if r.is_err() {
            tracing::error!("internal error while handling a command; stopping the split");
            let _ = catch_unwind(AssertUnwindSafe(|| w.stop_session()));
            w.session = None;
            set(
                Status::Error(
                    "Panes hit an internal error and stopped the split. The log has the details."
                        .into(),
                ),
                &w.session,
            );
        }
    }
    let _ = catch_unwind(AssertUnwindSafe(|| w.stop_session()));
    w.session = None;
    // Exiting: let the virtual displays go and the layout settle first.
    let _ = catch_unwind(session::wait_pending_release);
    set(Status::Idle, &w.session);
}

fn handle(w: &mut Worker, cmd: Command, set: &dyn Fn(Status, &Option<Session>)) {
    let running = |s: &Session| Status::Running {
        splits: s.split_indices(),
    };
    match cmd {
        Command::Start(cfg) => {
            // Running already with as many virtual displays as the new config
            // needs: switch over in place (seconds instead of a full restart).
            if w.session.is_some() {
                set(Status::Starting, &w.session);
                let resolved = displays::enumerate().map(|t| session::resolve_all(&cfg, &t));
                let r = match (resolved, w.session.as_mut()) {
                    (Ok(res), Some(s)) => s.reconfigure(&cfg, res),
                    _ => Ok(false),
                };
                match r {
                    Ok(true) => {
                        if let Some(s) = w.session.as_ref() {
                            let st = running(s);
                            set(st, &w.session);
                        }
                        w.last_cfg = Some(cfg);
                        w.last_restart = None;
                        return;
                    }
                    Ok(false) => {}
                    Err(e) => {
                        // It stopped itself; start from scratch below.
                        tracing::warn!("switching in place failed ({e:#}); starting again");
                        w.session = None;
                    }
                }
            }
            if w.session.is_some() {
                set(Status::Stopping, &w.session);
                w.stop_session();
            }
            w.repair();
            set(Status::Starting, &w.session);
            w.last_restart = None;
            match start_session(&cfg) {
                Ok(s) => {
                    let st = running(&s);
                    w.session = Some(s);
                    set(st, &w.session);
                }
                Err(e) => {
                    tracing::error!("start failed: {e:#}");
                    set(Status::Error(format!("{e:#}")), &w.session);
                }
            }
            w.last_cfg = Some(cfg);
        }
        Command::Stop => {
            if w.session.is_some() {
                set(Status::Stopping, &w.session);
                w.stop_session();
            }
            w.repair();
            set(Status::Idle, &w.session);
        }
        Command::CycleAll | Command::Cycle(_) => {
            if w.session.is_none() {
                return;
            }
            set(Status::Starting, &w.session);
            let r = match (&cmd, w.session.as_mut()) {
                (Command::Cycle(i), Some(s)) => s.cycle_order(*i),
                (_, Some(s)) => s.cycle_all(),
                (_, None) => Ok(()),
            };
            match (r, w.session.as_ref()) {
                (Ok(()), Some(s)) => {
                    let st = running(s);
                    set(st, &w.session);
                }
                (Ok(()), None) => set(Status::Idle, &w.session),
                (Err(e), _) => {
                    // The session already stopped itself cleanly.
                    tracing::error!("cycle failed: {e:#}");
                    w.session = None;
                    set(
                        Status::Error(format!(
                            "Cycling the pieces failed ({e:#}); the split was stopped."
                        )),
                        &w.session,
                    );
                }
            }
        }
        Command::CheckHealth => {
            let Some(health) = w.session.as_ref().map(|s| s.health()) else {
                return;
            };
            // A split display that drops out for a moment (an input switch, a
            // monitor waking up) is not gone: a real unplug is handled by the
            // tray's display-change check. Only a display missing on two
            // checks in a row (its identity changed, e.g. after a graphics
            // driver update) makes the split start again.
            let health = match health {
                Health::Lost(why) => {
                    w.lost_strikes += 1;
                    if w.lost_strikes < 2 {
                        tracing::info!("split display missing ({why}); checking again");
                        return;
                    }
                    Health::Broken(why)
                }
                other => {
                    w.lost_strikes = 0;
                    other
                }
            };
            match health {
                Health::Ok | Health::Lost(_) => {}
                Health::Unknown(why) => {
                    tracing::debug!("health unknown ({why}); checking again later");
                }
                Health::Broken(why) => {
                    let recent = w.last_restart.is_some_and(|t| t.elapsed() < RESTART_WINDOW);
                    set(Status::Stopping, &w.session);
                    w.stop_session();
                    match (w.last_cfg.clone(), recent) {
                        (Some(cfg), false) => {
                            tracing::warn!("the split broke ({why}); starting it again");
                            w.repair();
                            set(Status::Starting, &w.session);
                            w.last_restart = Some(Instant::now());
                            match start_session(&cfg) {
                                Ok(s) => {
                                    let st = running(&s);
                                    w.session = Some(s);
                                    set(st, &w.session);
                                }
                                Err(e) => {
                                    tracing::error!("restart failed: {e:#}");
                                    set(
                                        Status::Error(format!(
                                            "The split stopped because {why}, and starting it \
                                             again failed: {e:#}"
                                        )),
                                        &w.session,
                                    );
                                }
                            }
                        }
                        _ => {
                            tracing::error!("the split broke again ({why}); stopping");
                            set(
                                Status::Error(format!(
                                    "The split stopped because {why}. Your layout was restored."
                                )),
                                &w.session,
                            );
                        }
                    }
                }
            }
        }
        Command::Repair => w.repair(),
        Command::Shutdown => {}
    }
}
