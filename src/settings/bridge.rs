//! State and commands behind the settings page.
//!
//! The page sends JSON commands (`{"id": 7, "cmd": "save"}`); the bridge
//! answers with `Effect`s: messages for the page (a reply, a toast, a fresh
//! `View` snapshot) and window actions. All work happens on the UI thread;
//! slow jobs (driver download, the UAC helper) run on worker threads and come
//! back as `TaskMsg` through a channel.
use super::model;
use crate::autostart;
use crate::config::{Config, LayoutKind, SplitConfig};
use crate::displays::{self, Rect, TargetInfo};
use crate::driver::{self as drv, DriverStatus};
use crate::hotkeys::{self, Action};
use crate::ipc::{self, Msg, StatusFile};
use crate::modes::{self, Mode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What the window host must do after a command.
#[derive(Debug, PartialEq)]
pub enum Effect {
    /// Deliver this JSON message to the page.
    Send(String),
    /// The page has rendered: show the window.
    Show,
    /// Close the window (the page confirmed it).
    Close,
}

/// A command from the page. Unknown fields (such as `id`) are ignored.
#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "camelCase")]
enum Cmd {
    Ready,
    /// The page's edited config. `seq` is echoed back in the view so the
    /// page knows when its optimistic copy has been confirmed.
    Draft {
        cfg: Box<Config>,
        #[serde(default)]
        seq: u64,
    },
    Save,
    Discard,
    AddSplit,
    Start,
    Stop,
    /// Rotate the pieces of the running splits now (one split with `index`).
    Cycle {
        #[serde(default)]
        index: Option<usize>,
    },
    LaunchService,
    InstallDriver,
    RecheckDriver,
    RegisterModes,
    #[serde(rename_all = "camelCase")]
    SetHotkey {
        action: String,
        ctrl: bool,
        alt: bool,
        shift: bool,
        win: bool,
        code: String,
    },
    Recording {
        on: bool,
    },
    OpenLink {
        which: String,
    },
    OpenFolder {
        which: String,
    },
    Diagnostics,
    RecentLog,
    /// A line for the log file (page errors, the first render).
    Log {
        #[serde(default)]
        level: String,
        text: String,
    },
    /// Close after the page asked about unsaved changes.
    Close {
        save: bool,
    },
}

/// Result of a worker thread job.
pub enum TaskMsg {
    InstallStep(String),
    InstallDone(Result<String, String>),
    RegisterDone(Result<bool, String>),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct TaskView {
    /// idle | working | done | failed
    state: &'static str,
    text: String,
}

impl TaskView {
    fn idle() -> Self {
        Self {
            state: "idle",
            text: String::new(),
        }
    }
    fn working(text: impl Into<String>) -> Self {
        Self {
            state: "working",
            text: text.into(),
        }
    }
}

// ---- the snapshot sent to the page ------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct View {
    app: AppInfo,
    /// Last draft sequence number applied.
    seq: u64,
    first_run: bool,
    cfg: Config,
    dirty: bool,
    errors: Vec<String>,
    displays: Vec<DisplayView>,
    splits: Vec<SplitView>,
    total_pieces: usize,
    max_pieces: usize,
    service: ServiceView,
    driver: DriverView,
    slots: SlotsView,
    install: TaskView,
    register: TaskView,
    hotkeys: Vec<HotkeyView>,
    autostart_actual: bool,
    paths: PathsView,
}

#[derive(Serialize)]
struct AppInfo {
    name: &'static str,
    tagline: &'static str,
    version: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DisplayView {
    key: String,
    name: String,
    id: String,
    instance: String,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    primary: bool,
    /// Config index of the split on this display, if any.
    split: Option<usize>,
    running: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SplitView {
    index: usize,
    title: String,
    display_key: Option<String>,
    display_name: String,
    connected: bool,
    /// Size of the display (when connected).
    size: Option<(i32, i32)>,
    primary: bool,
    running: bool,
    pieces: Vec<PieceView>,
    /// Some piece needs a custom resolution that is not registered.
    needs_setup: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PieceView {
    /// Virtual display number (0-based).
    index: usize,
    /// Geometric cell (row-major) this virtual display shows.
    cell: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    mode: String,
    /// builtin | registered | needs | overflow
    status: &'static str,
    fallback: Option<String>,
    main: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ServiceView {
    /// The tray app runs.
    running: bool,
    /// idle | starting | running | stopping | error
    state: String,
    message: String,
    /// Unix seconds since the splits run (0: unknown).
    since: u64,
}

#[derive(Serialize)]
struct DriverView {
    installed: bool,
    version: Option<u32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SlotsView {
    used: usize,
    max: usize,
    needed: Vec<String>,
    builtin: Vec<String>,
    ready: Vec<String>,
    to_register: Vec<String>,
    overflow: Vec<String>,
    registered: Vec<String>,
    needs_write: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HotkeyView {
    action: &'static str,
    label: &'static str,
    keys: String,
    enabled: bool,
    live: String,
    /// ok | warn | bad | muted
    tone: &'static str,
}

#[derive(Serialize)]
struct PathsView {
    config: String,
    logs: String,
}

fn key_string(t: &TargetInfo) -> String {
    format!("{}:{}:{}", t.key.luid_low, t.key.luid_high, t.key.target_id)
}

fn split_title(i: usize, sc: &SplitConfig) -> String {
    if sc.name.trim().is_empty() {
        format!("Split {}", i + 1)
    } else {
        sc.name.trim().to_string()
    }
}

fn modes_text(v: &[Mode]) -> Vec<String> {
    v.iter().map(|m| m.to_string()).collect()
}

/// Rects of the virtual displays grouped into touching clusters (bounding boxes).
fn clusters(rects: &[Rect]) -> Vec<Rect> {
    let touches = |a: &Rect, b: &Rect| {
        a.x <= b.right() && b.x <= a.right() && a.y <= b.bottom() && b.y <= a.bottom()
    };
    let mut group: Vec<usize> = (0..rects.len()).collect();
    // Tiny union-find: few rects, so quadratic is fine.
    fn root(g: &mut [usize], i: usize) -> usize {
        let mut r = i;
        while g[r] != r {
            r = g[r];
        }
        g[i] = r;
        r
    }
    for i in 0..rects.len() {
        for j in i + 1..rects.len() {
            if touches(&rects[i], &rects[j]) {
                let (a, b) = (root(&mut group, i), root(&mut group, j));
                group[a] = b;
            }
        }
    }
    let mut out: Vec<(usize, Rect)> = Vec::new();
    for (i, r) in rects.iter().enumerate() {
        let g = root(&mut group, i);
        match out.iter_mut().find(|(k, _)| *k == g) {
            Some((_, b)) => {
                let (x, y) = (b.x.min(r.x), b.y.min(r.y));
                let (rx, by) = (b.right().max(r.right()), b.bottom().max(r.bottom()));
                *b = Rect::new(x, y, rx - x, by - y);
            }
            None => out.push((g, *r)),
        }
    }
    out.into_iter().map(|(_, r)| r).collect()
}

/// Real displays where the user sees them. While a split runs, its display is
/// parked out of the way and its virtual pieces sit where it was: show it at
/// the place of the cluster of virtual displays with its exact size, and as
/// primary when that cluster holds the primary display.
fn arrange(targets: &[TargetInfo], running_keys: &[String]) -> Vec<(TargetInfo, bool)> {
    let virt: Vec<&TargetInfo> = targets.iter().filter(|t| t.is_virtual()).collect();
    let rects: Vec<Rect> = virt.iter().map(|t| t.rect).collect();
    let mut free = clusters(&rects);
    let primary_rect = virt.iter().find(|t| t.primary).map(|t| t.rect);
    targets
        .iter()
        .filter(|t| !t.is_virtual())
        .map(|t| {
            let mut t = t.clone();
            let running = running_keys.contains(&key_string(&t));
            if running {
                if let Some(i) = free.iter().position(|c| c.w == t.rect.w && c.h == t.rect.h) {
                    let c = free.remove(i);
                    if primary_rect.is_some_and(|p| p.intersects(&c)) {
                        t.primary = true;
                    }
                    t.rect = c;
                }
            }
            (t, running)
        })
        .collect()
}

// ---- the bridge -------------------------------------------------------------

pub struct Bridge {
    cfg: Config,
    /// What is on disk.
    saved: Config,
    targets: Vec<TargetInfo>,
    status: Option<StatusFile>,
    tray_running: bool,
    driver: DriverStatus,
    registered: Vec<Mode>,
    install: TaskView,
    register: TaskView,
    first_run: bool,
    /// Sequence number of the last draft from the page.
    seq: u64,
    /// The page asked to keep hotkeys released while it records one.
    recording: bool,
    tx: Sender<TaskMsg>,
    rx: Receiver<TaskMsg>,
    /// Wakes the window when a worker thread finished (posts a message).
    wake: Arc<dyn Fn() + Send + Sync>,
    last_sent: String,
    last_displays: Instant,
    /// Modification time of config.toml when last read or written.
    disk_mtime: Option<std::time::SystemTime>,
}

fn config_mtime() -> Option<std::time::SystemTime> {
    Config::path().and_then(|p| std::fs::metadata(p).ok()?.modified().ok())
}

impl Bridge {
    pub fn new(first_run: bool, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        // Normalised like every draft, so "unsaved changes" means a real edit
        // (not an empty `order` the page filled in).
        let mut cfg = Config::load();
        cfg.splits.iter_mut().for_each(model::normalize);
        let (tx, rx) = channel();
        let mut b = Self {
            saved: cfg.clone(),
            cfg,
            targets: Vec::new(),
            status: None,
            tray_running: false,
            driver: DriverStatus {
                installed: false,
                version: None,
                adapter_present: false,
            },
            registered: Vec::new(),
            install: TaskView::idle(),
            register: TaskView::idle(),
            first_run,
            seq: 0,
            recording: false,
            tx,
            rx,
            wake,
            last_sent: String::new(),
            last_displays: Instant::now(),
            disk_mtime: config_mtime(),
        };
        b.refresh_displays();
        b.poll_status();
        b.recheck_driver();
        b
    }

    pub fn dirty(&self) -> bool {
        self.cfg != self.saved
    }

    fn refresh_displays(&mut self) {
        match displays::enumerate() {
            Ok(t) => self.targets = t,
            Err(e) => tracing::warn!("enumerate displays failed: {e:#}"),
        }
        self.last_displays = Instant::now();
    }

    fn poll_status(&mut self) {
        self.tray_running = ipc::find_tray().is_some();
        self.status = ipc::read_status();
    }

    fn session_busy(&self) -> bool {
        self.tray_running
            && self
                .status
                .as_ref()
                .is_some_and(|s| matches!(s.state.as_str(), "starting" | "running" | "stopping"))
    }

    /// Driver state and custom modes. While the tray runs splits the driver is
    /// not opened a second time: its reported state is used.
    fn recheck_driver(&mut self) {
        if self.session_busy() {
            if let Some(s) = &self.status {
                self.driver = DriverStatus {
                    installed: s.driver.installed,
                    version: s.driver.version,
                    adapter_present: s.driver.installed,
                };
            }
        } else {
            self.driver = drv::status();
        }
        self.registered = modes::read_custom_modes().unwrap_or_default();
    }

    /// The tray rewrote config.toml (rotated pieces, a split switched from
    /// its menu): take it over. Pending edits stay; they now compare against
    /// the new file.
    fn follow_disk(&mut self) {
        let now = config_mtime();
        if now == self.disk_mtime {
            return;
        }
        self.disk_mtime = now;
        let mut disk = Config::load();
        disk.splits.iter_mut().for_each(model::normalize);
        if disk == self.saved {
            return;
        }
        tracing::info!("config.toml changed on disk; reloading it");
        if !self.dirty() {
            self.cfg = disk.clone();
        }
        self.saved = disk;
    }

    /// Timer tick (about once a second): tray status, displays every 2 s.
    pub fn tick(&mut self) -> Vec<Effect> {
        self.poll_status();
        self.follow_disk();
        if self.last_displays.elapsed() >= Duration::from_secs(2) {
            self.refresh_displays();
            // After the installer was started, notice when it is done.
            if self.install.state == "done" && !self.driver.installed {
                self.recheck_driver();
                if self.driver.installed {
                    self.install = TaskView::idle();
                    let mut out = vec![toast("The display driver is installed.", "ok")];
                    out.extend(self.state(false));
                    return out;
                }
            }
        }
        self.state(false)
    }

    /// A worker thread finished a step.
    pub fn drain_tasks(&mut self) -> Vec<Effect> {
        let mut out = Vec::new();
        while let Ok(m) = self.rx.try_recv() {
            match m {
                TaskMsg::InstallStep(t) => self.install = TaskView::working(t),
                TaskMsg::InstallDone(Ok(signer)) => {
                    self.install = TaskView {
                        state: "done",
                        text: format!(
                            "Signed by {signer}. Approve the Windows prompt and follow the installer."
                        ),
                    };
                }
                TaskMsg::InstallDone(Err(e)) => {
                    self.install = TaskView {
                        state: "failed",
                        text: e,
                    };
                    out.push(toast("The driver could not be installed.", "error"));
                }
                TaskMsg::RegisterDone(r) => {
                    self.register = TaskView::idle();
                    self.registered = modes::read_custom_modes().unwrap_or_default();
                    out.push(match r {
                        Ok(true) => toast(
                            "Resolutions added. They apply the next time you start.",
                            "ok",
                        ),
                        Ok(false) => toast(
                            "Nothing was changed: the Windows prompt was cancelled.",
                            "info",
                        ),
                        Err(e) => toast(&format!("Adding resolutions failed: {e}"), "error"),
                    });
                }
            }
        }
        out.extend(self.state(false));
        out
    }

    /// Handle one message from the page.
    pub fn handle(&mut self, text: &str) -> Vec<Effect> {
        let raw: Value = match serde_json::from_str(text) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("bad message from the page: {e}");
                return Vec::new();
            }
        };
        let id = raw.get("id").and_then(Value::as_u64);
        let cmd: Cmd = match serde_json::from_value(raw) {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("unknown command from the page: {e}");
                return vec![reply(id, Err(format!("unknown command: {e}")))];
            }
        };
        let mut out = Vec::new();
        let result = self.run(cmd, &mut out);
        // The fresh state goes first: when the page's promise for this
        // command resolves, it already sees the result (a new split, ...).
        out.extend(self.state(false));
        out.push(reply(id, result));
        out
    }

    fn run(&mut self, cmd: Cmd, out: &mut Vec<Effect>) -> Result<Value, String> {
        match cmd {
            Cmd::Ready => {
                out.push(Effect::Show);
                out.extend(self.state(true));
            }
            Cmd::Draft { cfg, seq } => {
                let mut cfg = *cfg;
                cfg.splits.iter_mut().for_each(model::normalize);
                self.cfg = cfg;
                self.seq = self.seq.max(seq);
            }
            Cmd::Save => return self.save().map(|m| json!(m)),
            Cmd::Discard => self.cfg = self.saved.clone(),
            Cmd::AddSplit => return Ok(json!(self.add_split())),
            Cmd::Start => self.send_tray(Msg::StartAll)?,
            Cmd::Stop => self.send_tray(Msg::StopAll)?,
            Cmd::Cycle { index } => {
                if !ipc::post_to_tray_with(Msg::CycleAll, index.map_or(0, |i| i + 1)) {
                    return Err("Panes is not running in the background.".into());
                }
            }
            Cmd::LaunchService => {
                let exe = std::env::current_exe().map_err(|e| e.to_string())?;
                std::process::Command::new(exe)
                    .spawn()
                    .map_err(|e| format!("Could not start Panes: {e}"))?;
            }
            Cmd::InstallDriver => self.start_install(),
            Cmd::RecheckDriver => {
                self.poll_status();
                self.recheck_driver();
            }
            Cmd::RegisterModes => self.start_register()?,
            Cmd::SetHotkey {
                action,
                ctrl,
                alt,
                shift,
                win,
                code,
            } => return self.set_hotkey(&action, [ctrl, alt, shift, win], &code),
            Cmd::Recording { on } => {
                if on != self.recording {
                    self.recording = on;
                    let m = if on {
                        Msg::SuspendHotkeys
                    } else {
                        Msg::ResumeHotkeys
                    };
                    ipc::post_to_tray(m);
                }
            }
            Cmd::OpenLink { which } => {
                let url = match which.as_str() {
                    "installer" => drv::INSTALLER_URL,
                    "driverProject" => drv::PROJECT_URL,
                    "driverSupport" => drv::SUPPORT_URL,
                    "upstream" => "https://github.com/Tihi321/virtual-desktop-display",
                    "repo" => crate::brand::REPO_URL,
                    "releases" => crate::brand::RELEASES_URL,
                    "issues" => crate::brand::ISSUES_URL,
                    _ => return Err(format!("unknown link {which:?}")),
                };
                drv::open_url(url).map_err(|e| format!("{e:#}"))?;
            }
            Cmd::OpenFolder { which } => {
                let dir = Config::dir().ok_or("%APPDATA% is not set")?;
                let dir = if which == "logs" {
                    dir.join("logs")
                } else {
                    dir
                };
                let _ = std::fs::create_dir_all(&dir);
                drv::open_folder(&dir).map_err(|e| format!("{e:#}"))?;
            }
            Cmd::Diagnostics => return Ok(json!(self.diagnostics())),
            Cmd::RecentLog => return Ok(json!(recent_log(60))),
            Cmd::Log { level, text } => {
                let text: String = text.chars().take(2000).collect();
                match level.as_str() {
                    "error" => tracing::error!("page: {text}"),
                    "warn" => tracing::warn!("page: {text}"),
                    _ => tracing::info!("page: {text}"),
                }
            }
            Cmd::Close { save } => {
                if save {
                    self.save()?;
                }
                // Never leave the tray's hotkeys released.
                if self.recording {
                    self.recording = false;
                    ipc::post_to_tray(Msg::ResumeHotkeys);
                }
                out.push(Effect::Close);
            }
        }
        Ok(Value::Null)
    }

    /// Called when the window is destroyed.
    pub fn shutdown(&mut self) {
        if self.recording {
            self.recording = false;
            ipc::post_to_tray(Msg::ResumeHotkeys);
        }
    }

    fn send_tray(&mut self, m: Msg) -> Result<(), String> {
        if ipc::post_to_tray(m) {
            Ok(())
        } else {
            Err("Panes is not running in the background.".into())
        }
    }

    fn save(&mut self) -> Result<String, String> {
        if let Some(e) = model::validate(&self.cfg, &self.targets).first() {
            return Err(e.clone());
        }
        self.cfg.splits.iter_mut().for_each(model::normalize);
        model::pin_instances(&mut self.cfg, &self.targets);
        self.cfg.version = crate::config::CONFIG_VERSION;
        self.cfg
            .save()
            .map_err(|e| format!("Could not save: {e:#}"))?;
        self.saved = self.cfg.clone();
        self.disk_mtime = config_mtime();
        let mut note = String::new();
        if self.cfg.autostart != autostart::is_enabled() {
            if let Err(e) = autostart::set_enabled(self.cfg.autostart) {
                note = format!(" Start with Windows could not be changed: {e:#}");
            }
        }
        let msg = if ipc::post_to_tray(Msg::Reload) {
            format!("Saved.{note}")
        } else {
            format!("Saved. Start Panes to use it.{note}")
        };
        self.poll_status();
        Ok(msg)
    }

    /// Add a split for the first real display that has none yet. Returns its index.
    fn add_split(&mut self) -> usize {
        let used: Vec<_> = displays::resolve_splits(&self.targets, &self.cfg.splits)
            .into_iter()
            .flatten()
            .map(|t| t.key)
            .collect();
        let free = self
            .targets
            .iter()
            .filter(|t| !t.is_virtual())
            .find(|t| !used.contains(&t.key))
            .cloned();
        let mut sc = SplitConfig {
            name: format!("Split {}", self.cfg.splits.len() + 1),
            ..SplitConfig::default()
        };
        if let Some(t) = free {
            sc.name = friendly_name(&t);
            sc.display_id = t.display_id().unwrap_or_default();
            sc.display_instance = t.display_instance().unwrap_or_default();
            sc.name_match = t.friendly_name.clone();
            // Wide displays split into columns, tall ones into rows.
            if t.rect.w > t.rect.h {
                model::set_layout(&mut sc, LayoutKind::Columns);
            }
        }
        model::normalize(&mut sc);
        self.cfg.splits.push(sc);
        self.cfg.splits.len() - 1
    }

    fn set_hotkey(&mut self, action: &str, m: [bool; 4], code: &str) -> Result<Value, String> {
        let a = Action::ALL
            .into_iter()
            .find(|a| a.key() == action)
            .ok_or_else(|| format!("unknown action {action:?}"))?;
        let token = hotkeys::token_from_dom_code(code).ok_or("That key can't be used.")?;
        let vk = hotkeys::vk_from_token(&token).ok_or("That key can't be used.")?;
        let mut mods = 0;
        for (on, bit) in m.into_iter().zip([
            hotkeys::MOD_CTRL,
            hotkeys::MOD_ALT,
            hotkeys::MOD_SHIFT,
            hotkeys::MOD_WIN,
        ]) {
            if on {
                mods |= bit;
            }
        }
        if !hotkeys::is_acceptable(hotkeys::Combo { mods, vk }) {
            return Err("Hold Ctrl, Alt, Shift or Win with the key.".into());
        }
        let keys = hotkeys::format(mods, vk).ok_or("That key can't be used.")?;
        let b = match a {
            Action::ToggleAll => &mut self.cfg.hotkeys.toggle_all,
            Action::CycleOrder => &mut self.cfg.hotkeys.cycle_order,
            Action::OpenSettings => &mut self.cfg.hotkeys.open_settings,
        };
        b.keys = keys.clone();
        b.enabled = true;
        Ok(json!(keys))
    }

    fn start_install(&mut self) {
        if self.install.state == "working" {
            return;
        }
        self.install = TaskView::working("Downloading…");
        let tx = self.tx.clone();
        let wake = self.wake_handle();
        std::thread::spawn(move || {
            let step = |t: &str| {
                let _ = tx.send(TaskMsg::InstallStep(t.into()));
                wake();
            };
            let run = || -> anyhow::Result<String> {
                // Parsec may move the file one day; there is always winget.
                let path = drv::download_installer(&drv::default_download_dir()).map_err(|e| {
                    anyhow::anyhow!(
                        "{e:#}. If this keeps failing, install the driver from a terminal \
                         with: winget install Parsec.ParsecVDD"
                    )
                })?;
                step("Checking the signature…");
                let signer = drv::verify_signature(&path)?;
                step("Starting the installer…");
                drv::launch_installer(&path)?;
                Ok(signer)
            };
            let r = run().map_err(|e| format!("{e:#}"));
            let _ = tx.send(TaskMsg::InstallDone(r));
            wake();
        });
    }

    fn start_register(&mut self) -> Result<(), String> {
        if self.register.state == "working" {
            return Ok(());
        }
        let (_, plan) = model::slot_plan(&self.cfg, &self.targets, &self.registered);
        if !plan.needs_write() {
            return Err("All resolutions are already available.".into());
        }
        self.register = TaskView::working("Waiting for the Windows prompt…");
        let list = plan.new_registry.clone();
        let tx = self.tx.clone();
        let wake = self.wake_handle();
        std::thread::spawn(move || {
            let r = modes::request_register(&list).map_err(|e| format!("{e:#}"));
            let _ = tx.send(TaskMsg::RegisterDone(r));
            wake();
        });
        Ok(())
    }

    /// A wake-up for worker threads.
    fn wake_handle(&self) -> impl Fn() + Send + 'static {
        let w = self.wake.clone();
        move || w()
    }

    fn diagnostics(&self) -> String {
        use std::fmt::Write;
        let mut s = String::new();
        let _ = writeln!(
            s,
            "{} {} on Windows build {}",
            crate::brand::NAME,
            env!("CARGO_PKG_VERSION"),
            super::window::windows_build().unwrap_or(0)
        );
        let _ = writeln!(
            s,
            "Driver: installed={} version={:?}; custom modes: {}",
            self.driver.installed,
            self.driver.version,
            modes_text(&self.registered).join(", ")
        );
        let _ = writeln!(
            s,
            "Most virtual displays the driver takes here: {}",
            crate::vdd::parsec::max_displays()
        );
        let _ = writeln!(s, "Background app running: {}", self.tray_running);
        // The newest crash report, if Panes ever crashed.
        if let Some(dir) = Config::dir().map(|d| d.join("logs")) {
            let mut crashes: Vec<_> = std::fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("crash-"))
                .collect();
            crashes.sort_by_key(|e| e.file_name());
            if let Some(last) = crashes.last() {
                let _ = writeln!(
                    s,
                    "Crash reports: {} (newest: {})",
                    crashes.len(),
                    last.file_name().to_string_lossy()
                );
                if let Ok(text) = std::fs::read_to_string(last.path()) {
                    // The message and the first frames are enough.
                    for l in text.lines().take(25) {
                        let _ = writeln!(s, "  {l}");
                    }
                }
            }
        }
        let _ = writeln!(s, "\nDisplays:");
        for t in &self.targets {
            let _ = writeln!(
                s,
                "  {} [{} {}] {}x{} at ({},{}){}{}",
                if t.friendly_name.is_empty() {
                    "(unnamed)"
                } else {
                    &t.friendly_name
                },
                t.display_id().unwrap_or_default(),
                t.display_instance().unwrap_or_default(),
                t.rect.w,
                t.rect.h,
                t.rect.x,
                t.rect.y,
                if t.primary { " primary" } else { "" },
                if t.is_virtual() { " virtual" } else { "" },
            );
        }
        let _ = writeln!(s, "\nconfig.toml:");
        s.push_str(&toml::to_string_pretty(&self.saved).unwrap_or_default());
        if let Some(st) = &self.status {
            let _ = writeln!(s, "\nstatus.json:");
            s.push_str(&serde_json::to_string_pretty(st).unwrap_or_default());
            s.push('\n');
        }
        let _ = writeln!(s, "\nRecent log:");
        for l in recent_log(80) {
            s.push_str(&l);
            s.push('\n');
        }
        s
    }

    // ---- the view -----------------------------------------------------------

    /// A state message when the view changed (or always with `force`).
    pub fn state(&mut self, force: bool) -> Vec<Effect> {
        let view = self.view();
        let text = match serde_json::to_string(&view) {
            Ok(t) => t,
            Err(e) => {
                tracing::error!("could not serialise the view: {e}");
                return Vec::new();
            }
        };
        if !force && text == self.last_sent {
            return Vec::new();
        }
        let msg = format!("{{\"type\":\"state\",\"view\":{text}}}");
        if std::env::var_os("PANES_SELFTEST").is_some() {
            // The real view, for checking the page against real data.
            let _ = std::fs::write(std::env::temp_dir().join("panes-selftest-view.json"), &text);
        }
        self.last_sent = text;
        vec![Effect::Send(msg)]
    }

    fn running_splits(&self) -> Vec<usize> {
        match &self.status {
            Some(s) if self.tray_running => s
                .splits
                .iter()
                .filter(|p| p.running)
                .map(|p| p.index)
                .collect(),
            _ => Vec::new(),
        }
    }

    fn view(&self) -> View {
        let (req, plan) = model::slot_plan(&self.cfg, &self.targets, &self.registered);
        let running = self.running_splits();
        // Keys of the displays whose split runs (by the SAVED config: the
        // tray runs what is on disk).
        let saved_found = displays::resolve_splits(&self.targets, &self.saved.splits);
        let running_keys: Vec<String> = running
            .iter()
            .filter_map(|&i| saved_found.get(i).copied().flatten())
            .map(key_string)
            .collect();
        let arranged = arrange(&self.targets, &running_keys);
        let find_arranged = |t: &TargetInfo| {
            arranged
                .iter()
                .find(|(a, _)| a.key == t.key)
                .map(|(a, _)| a.clone())
        };

        let found = displays::resolve_splits(&self.targets, &self.cfg.splits);
        let splits: Vec<SplitView> = self
            .cfg
            .splits
            .iter()
            .enumerate()
            .map(|(i, sc)| {
                let cur = found[i].and_then(find_arranged);
                let display_name = match &cur {
                    Some(t) => friendly_name(t),
                    None if sc.name_match.trim().is_empty() && sc.display_id.is_empty() => {
                        String::new()
                    }
                    None if sc.name_match.trim().is_empty() => sc.display_id.clone(),
                    None => sc.name_match.trim().to_string(),
                };
                let pieces = match &cur {
                    Some(t) => {
                        let order =
                            crate::geometry::repair_order(&sc.order, model::piece_count(sc));
                        model::piece_rows(
                            sc,
                            (t.rect.w, t.rect.h),
                            t.primary,
                            &self.registered,
                            &plan,
                        )
                        .into_iter()
                        .map(|p| {
                            let (status, fallback) = match p.status {
                                model::PieceStatus::Builtin => ("builtin", None),
                                model::PieceStatus::Registered => ("registered", None),
                                model::PieceStatus::NeedsSlot => ("needs", None),
                                model::PieceStatus::Overflow(m) => {
                                    ("overflow", Some(m.to_string()))
                                }
                            };
                            PieceView {
                                index: p.index,
                                cell: order.get(p.index).copied().unwrap_or(p.index),
                                x: p.rect.x,
                                y: p.rect.y,
                                w: p.rect.w,
                                h: p.rect.h,
                                mode: p.mode.to_string(),
                                status,
                                fallback,
                                main: p.main,
                            }
                        })
                        .collect()
                    }
                    None => Vec::new(),
                };
                SplitView {
                    index: i,
                    // An unnamed split is called after its display.
                    title: if sc.name.trim().is_empty() && !display_name.is_empty() {
                        display_name.clone()
                    } else {
                        split_title(i, sc)
                    },
                    display_key: cur.as_ref().map(key_string),
                    display_name,
                    connected: cur.is_some(),
                    size: cur.as_ref().map(|t| (t.rect.w, t.rect.h)),
                    primary: cur.as_ref().is_some_and(|t| t.primary),
                    running: running.contains(&i),
                    needs_setup: pieces.iter().any(|p: &PieceView| p.status == "needs"),
                    pieces,
                }
            })
            .collect();

        let displays = arranged
            .iter()
            .map(|(t, run)| DisplayView {
                key: key_string(t),
                name: friendly_name(t),
                id: t.display_id().unwrap_or_default(),
                instance: t.display_instance().unwrap_or_default(),
                x: t.rect.x,
                y: t.rect.y,
                w: t.rect.w,
                h: t.rect.h,
                primary: t.primary,
                split: found.iter().position(|x| x.is_some_and(|x| x.key == t.key)),
                running: *run,
            })
            .collect();

        let (state, message, since) = match (&self.status, self.tray_running) {
            (Some(s), true) => (s.state.clone(), s.message.clone(), s.since),
            (None, true) => ("idle".into(), String::new(), 0),
            _ => ("offline".into(), String::new(), 0),
        };

        View {
            app: AppInfo {
                name: crate::brand::NAME,
                tagline: crate::brand::TAGLINE,
                version: env!("CARGO_PKG_VERSION"),
            },
            seq: self.seq,
            first_run: self.first_run,
            cfg: self.cfg.clone(),
            dirty: self.dirty(),
            errors: model::validate(&self.cfg, &self.targets),
            displays,
            splits,
            total_pieces: model::total_pieces(&self.cfg),
            max_pieces: crate::vdd::parsec::max_displays(),
            service: ServiceView {
                running: self.tray_running,
                state,
                message,
                since,
            },
            driver: DriverView {
                installed: self.driver.installed,
                version: self.driver.version,
            },
            slots: SlotsView {
                used: self.registered.len(),
                max: modes::MAX_CUSTOM,
                needed: modes_text(&req),
                builtin: modes_text(&plan.builtin),
                ready: modes_text(&plan.registered),
                to_register: modes_text(&plan.to_register),
                overflow: modes_text(&plan.overflow),
                registered: modes_text(&self.registered),
                needs_write: plan.needs_write(),
            },
            install: self.install.clone(),
            register: self.register.clone(),
            hotkeys: Action::ALL
                .into_iter()
                .map(|a| self.hotkey_view(a))
                .collect(),
            autostart_actual: autostart::is_enabled(),
            paths: PathsView {
                config: Config::path()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
                logs: Config::dir()
                    .map(|d| d.join("logs").display().to_string())
                    .unwrap_or_default(),
            },
        }
    }

    fn hotkey_view(&self, a: Action) -> HotkeyView {
        let b = hotkeys::binding(&self.cfg.hotkeys, a);
        let (live, tone) = self.live_hotkey(a);
        HotkeyView {
            action: a.key(),
            label: match a {
                Action::ToggleAll => "Start or stop",
                Action::CycleOrder => "Rotate pieces",
                Action::OpenSettings => "Open Panes",
            },
            keys: b.keys.clone(),
            enabled: b.enabled,
            live,
            tone,
        }
    }

    /// Live state of one hotkey from the tray's status.json.
    fn live_hotkey(&self, a: Action) -> (String, &'static str) {
        if !self.tray_running {
            return ("Panes isn't running".into(), "muted");
        }
        let Some(h) = self
            .status
            .as_ref()
            .and_then(|s| s.hotkeys.iter().find(|h| h.action == a.key()))
        else {
            return (String::new(), "muted");
        };
        let cur = hotkeys::binding(&self.cfg.hotkeys, a);
        if h.keys != cur.keys || h.enabled != (self.cfg.hotkeys.enabled && cur.enabled) {
            return ("Save to use".into(), "muted");
        }
        if !h.enabled {
            ("Off".into(), "muted")
        } else if h.registered {
            ("Ready".into(), "ok")
        } else {
            let e = h.error.clone().unwrap_or_else(|| "not available".into());
            let e = if e == "in use by another app" {
                "Used by another app".to_string()
            } else {
                e
            };
            (e, "bad")
        }
    }
}

/// The name people know a display by: its friendly name, or "Built-in
/// display" for an internal panel (those usually have none).
fn friendly_name(t: &TargetInfo) -> String {
    if !t.friendly_name.trim().is_empty() {
        return t.friendly_name.trim().to_string();
    }
    "Built-in Display".into()
}

fn reply(id: Option<u64>, r: Result<Value, String>) -> Effect {
    let v = match r {
        Ok(data) => json!({ "type": "reply", "id": id, "ok": true, "data": data }),
        Err(e) => json!({ "type": "reply", "id": id, "ok": false, "error": e }),
    };
    Effect::Send(v.to_string())
}

fn toast(text: &str, tone: &str) -> Effect {
    Effect::Send(json!({ "type": "toast", "text": text, "tone": tone }).to_string())
}

/// The last `n` meaningful lines of the newest log file (retry noise dropped).
fn recent_log(n: usize) -> Vec<String> {
    let Some(dir) = Config::dir().map(|d| d.join("logs")) else {
        return Vec::new();
    };
    let newest = std::fs::read_dir(&dir).ok().and_then(|rd| {
        rd.filter_map(Result::ok)
            .filter(|e| e.path().is_file())
            .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())
    });
    let Some(f) = newest else {
        return Vec::new();
    };
    let text = std::fs::read_to_string(f.path()).unwrap_or_default();
    let lines: Vec<String> = text
        .lines()
        .filter(|l| !l.contains("not ready, retrying") && !l.contains("ioctl 0x22e010"))
        .map(str::to_string)
        .collect();
    lines[lines.len().saturating_sub(n)..].to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::displays::TargetKey;

    fn t(id: u32, rect: Rect, path: &str, primary: bool) -> TargetInfo {
        TargetInfo {
            key: TargetKey {
                luid_low: 1,
                luid_high: 0,
                target_id: id,
            },
            friendly_name: format!("Mon{id}"),
            device_path: format!(r"\\?\DISPLAY#{path}#x"),
            gdi_name: String::new(),
            rect,
            hmonitor: 0,
            primary,
        }
    }

    #[test]
    fn clusters_group_touching_rects() {
        let c = clusters(&[
            Rect::new(0, 0, 960, 1080),
            Rect::new(960, 0, 960, 1080),
            Rect::new(5000, 0, 100, 100),
        ]);
        assert_eq!(c.len(), 2);
        assert!(c.contains(&Rect::new(0, 0, 1920, 1080)));
        assert!(c.contains(&Rect::new(5000, 0, 100, 100)));
    }

    #[test]
    fn running_display_is_shown_where_its_pieces_are() {
        // Laptop panel parked above; its two virtual halves at the origin.
        let targets = vec![
            t(1, Rect::new(1920, -1080, 1920, 1080), "LGD0590", false),
            t(2, Rect::new(1920, 0, 1080, 1920), "DELA115", false),
            t(3, Rect::new(0, 0, 960, 1080), "PSCCDD0", true),
            t(4, Rect::new(960, 0, 960, 1080), "PSCCDD0", false),
        ];
        let keys = vec![key_string(&targets[0])];
        let a = arrange(&targets, &keys);
        assert_eq!(a.len(), 2, "virtual displays are not listed");
        assert_eq!(a[0].0.rect, Rect::new(0, 0, 1920, 1080));
        assert!(a[0].0.primary && a[0].1);
        assert_eq!(a[1].0.rect, Rect::new(1920, 0, 1080, 1920));
        assert!(!a[1].1);
        // Not running: positions untouched.
        let a = arrange(&targets, &[]);
        assert_eq!(a[0].0.rect, Rect::new(1920, -1080, 1920, 1080));
    }

    #[test]
    fn commands_parse_with_extra_fields() {
        let c: Cmd = serde_json::from_str(r#"{"id":3,"cmd":"ready"}"#).unwrap();
        assert!(matches!(c, Cmd::Ready));
        let c: Cmd = serde_json::from_str(
            r#"{"id":4,"cmd":"setHotkey","action":"toggle_all","ctrl":true,"alt":true,"shift":false,"win":false,"code":"KeyS"}"#,
        )
        .unwrap();
        assert!(matches!(c, Cmd::SetHotkey { ref code, .. } if code == "KeyS"));
        let c: Cmd = serde_json::from_str(r#"{"cmd":"draft","cfg":{"version":2}}"#).unwrap();
        assert!(matches!(c, Cmd::Draft { .. }));
        assert!(serde_json::from_str::<Cmd>(r#"{"cmd":"nope"}"#).is_err());
    }

    #[test]
    fn friendly_name_for_internal_panels() {
        let mut d = t(1, Rect::new(0, 0, 1, 1), "LGD0590", true);
        d.friendly_name.clear();
        assert_eq!(friendly_name(&d), "Built-in Display");
        d.friendly_name = " DELL P2219H ".into();
        assert_eq!(friendly_name(&d), "DELL P2219H");
    }
}
