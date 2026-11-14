//! Orchestrates the whole pipeline for ALL running splits at once.
//!
//! Start: cover each split display with a still image of itself -> vdd add
//! (sum of all pieces) -> wait for the targets and make sure they are active
//! (never as a clone) -> match their scale -> sizes + layout in one step
//! (`layout::plan`) -> re-enumerate and settle -> one capture per piece -> one
//! cursor portal + one window rescue for everything -> one renderer per split,
//! under the cover -> lift the cover once the first frames are on screen.
//!
//! Stop: cover the displays again, stop rescue and portal, move the windows
//! from the virtual displays back onto the hidden displays, put the real
//! displays back where they were while the virtual ones are still attached
//! (parked aside), stop renderers and captures, lift the cover, REMOVE the
//! virtual displays and wait until they are gone, then restore the saved
//! layout if anything still differs. Nothing is saved to the display database
//! at any point, so after a crash Windows falls back to its stored layout.
use crate::capture::{init_winrt, FrameEvent, MonitorCapture};
use crate::config::Config;
use crate::cover::Cover;
use crate::cursor_portal::{CursorPortal, PortalSplit};
use crate::displays::{self, Rect, SavedLayout, TargetInfo, TargetKey};
use crate::geometry::{self, Spec};
use crate::layout::{self, DisplayGeom, SplitGeom};
use crate::modes::{self, Mode};
use crate::renderer::{create_device, D3d, Renderer};
use crate::vdd::parsec::ParsecVdd;
use crate::vdd::VirtualDisplays;
use crate::window_rescue::{self, RescueSplit, WindowRescue};
use anyhow::{anyhow, bail, Context, Result};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long a new renderer may take to show its first complete frame before
/// the cover is lifted anyway.
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_millis(2500);

/// Result of `Session::health`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Health {
    Ok,
    /// The displays cannot be read right now (lock screen, UAC prompt,
    /// another desktop): decide later, never stop because of this.
    Unknown(String),
    /// A split's own display is gone (unplugged): stop.
    Lost(String),
    /// The split is still wanted but no longer works (a virtual display
    /// vanished, the layout was changed, the graphics driver was reset):
    /// start it again.
    Broken(String),
}

/// Marker file that exists while a session has the displays rearranged.
/// Found at launch, it means the last run ended without putting the
/// displays back (a crash or a kill).
fn marker_path() -> Option<std::path::PathBuf> {
    Config::dir().map(|d| d.join("session.active"))
}

fn write_marker() {
    let Some(p) = marker_path() else { return };
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let text = format!(
        "pid={}\nsince={}\n",
        std::process::id(),
        crate::ipc::now_unix()
    );
    if let Err(e) = std::fs::write(&p, text) {
        tracing::warn!("could not write {}: {e}", p.display());
    }
}

/// The displays may still be rearranged by an earlier session (its stop
/// could not put them back, or the app crashed).
pub(crate) fn marker_exists() -> bool {
    marker_path().is_some_and(|p| p.exists())
}

pub(crate) fn clear_marker() {
    if let Some(p) = marker_path() {
        let _ = std::fs::remove_file(p);
    }
}

/// Call once at launch, before any session starts: if the previous run left
/// the displays rearranged (it crashed or was killed), let Windows put back
/// the user's stored layout. The virtual displays die with the process.
pub fn recover_after_crash() {
    let Some(p) = marker_path() else { return };
    if !p.exists() {
        return;
    }
    tracing::warn!("the last session did not end cleanly; restoring the display layout");
    // The driver drops the old virtual displays once their keep-alive stops.
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(3) {
        let left = displays::enumerate()
            .map(|v| v.iter().any(|t| t.is_virtual()))
            .unwrap_or(false);
        if !left {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    match displays::reset_to_database() {
        Ok(()) => tracing::info!("display layout restored"),
        Err(e) => tracing::warn!("could not restore the display layout: {e:#}"),
    }
    clear_marker();
}

/// A configured split whose display is present.
#[derive(Debug, Clone)]
pub struct ResolvedSplit {
    /// Index into `Config::splits`.
    pub index: usize,
    pub physical: TargetInfo,
    /// Pieces relative to the physical display, in virtual display order.
    pub pieces_rel: Vec<Rect>,
    pub refresh: u32,
}

/// Resolve every enabled split of `cfg` whose display is among `targets`
/// (ParsecVDA displays are never matched; a display is used by one split only).
pub fn resolve_all(cfg: &Config, targets: &[TargetInfo]) -> Vec<ResolvedSplit> {
    let mut out: Vec<ResolvedSplit> = Vec::new();
    let found = displays::resolve_splits(targets, &cfg.splits);
    for (index, (sc, t)) in cfg.splits.iter().zip(found).enumerate() {
        if !sc.enabled {
            continue;
        }
        let Some(t) = t else {
            tracing::info!("split {:?}: display not connected", sc.name);
            continue;
        };
        if t.rect.w <= 0 || t.rect.h <= 0 {
            tracing::warn!("split {:?}: display has no size", sc.name);
            continue;
        }
        if out.iter().any(|r| r.physical.key == t.key) {
            tracing::warn!(
                "split {:?}: display {} is already used by another split; skipped",
                sc.name,
                t.friendly_name
            );
            continue;
        }
        out.push(ResolvedSplit {
            index,
            physical: t.clone(),
            pieces_rel: geometry::pieces(t.rect.w, t.rect.h, &sc.spec()),
            refresh: sc.refresh_hz.max(1),
        });
    }
    out
}

/// Runtime state of one split.
struct SplitRt {
    index: usize,
    spec: Spec,
    /// Geometric cell that becomes the primary origin (primary display only).
    main_cell: usize,
    refresh: u32,
    /// The physical display as it was before the session.
    orig: TargetInfo,
    /// Virtual targets, per piece (virtual display order).
    virt: Vec<TargetKey>,
    /// The physical display after the last layout (fresh after every pipeline start).
    physical: TargetInfo,
}

impl SplitRt {
    fn pieces(&self) -> Vec<Rect> {
        geometry::pieces(self.orig.rect.w, self.orig.rect.h, &self.spec)
    }

    fn order(&self) -> Vec<usize> {
        geometry::repair_order(&self.spec.order, geometry::piece_count(&self.spec))
    }

    /// Rotate the piece order; false if there is nothing to rotate.
    fn rotate(&mut self) -> bool {
        let n = geometry::piece_count(&self.spec);
        if n < 2 {
            return false;
        }
        self.spec.order = geometry::rotate_order(&self.spec.order, n);
        true
    }

    fn physical_key(&self) -> TargetKey {
        self.orig.key
    }
}

/// Planned final state of a target: position and (virtual displays only) size.
type Expected = (TargetKey, (i32, i32), Option<(i32, i32)>);

/// An active, settled split.
struct SettledSplit {
    physical: TargetInfo,
    virt: Vec<TargetInfo>,
    caps: Vec<Arc<MonitorCapture>>,
}

/// One attempt: re-enumerate, require every planned target to be active at its
/// planned position (virtual ones at their piece size) with valid HMONITORs,
/// then start all captures. Any failure (including CreateForMonitor
/// E_INVALIDARG on a not-yet-attached monitor) returns Err so the caller can
/// retry.
fn try_capture(
    splits: &[SplitRt],
    pieces: &[Vec<Rect>],
    expect: &[Expected],
    d3d: &D3d,
    events: &[Arc<FrameEvent>],
) -> Result<Vec<SettledSplit>> {
    tracing::debug!("try_capture: enumerate");
    let after = displays::enumerate()?;
    tracing::debug!("try_capture: {} targets", after.len());
    let find = |k: TargetKey| -> Result<TargetInfo> {
        let (_, pos, size) = expect
            .iter()
            .find(|(ek, _, _)| *ek == k)
            .ok_or_else(|| anyhow!("target {k:?} not in the layout plan"))?;
        let t = after
            .iter()
            .find(|t| t.key == k)
            .ok_or_else(|| anyhow!("target {k:?} not active yet"))?;
        if t.hmonitor == 0 {
            return Err(anyhow!("target {k:?} has no HMONITOR yet"));
        }
        if (t.rect.x, t.rect.y) != *pos || size.is_some_and(|sz| (t.rect.w, t.rect.h) != sz) {
            return Err(anyhow!("target {k:?} at {:?}, expected {pos:?}", t.rect));
        }
        Ok(t.clone())
    };
    // Everything else in the plan (unsplit real displays) must be in place too.
    for (k, pos, _) in expect {
        match after.iter().find(|t| t.key == *k) {
            Some(t) if (t.rect.x, t.rect.y) == *pos => {}
            Some(t) => return Err(anyhow!("target {k:?} at {:?}, expected {pos:?}", t.rect)),
            None => return Err(anyhow!("target {k:?} not active yet")),
        }
    }
    let mut out = Vec::new();
    for (si, s) in splits.iter().enumerate() {
        let physical = find(s.physical_key())?;
        let mut virt = Vec::new();
        let mut caps = Vec::new();
        for k in &s.virt {
            virt.push(find(*k)?);
        }
        for v in &virt {
            caps.push(Arc::new(MonitorCapture::start(
                &d3d.device,
                &d3d.context,
                v.hmonitor,
                events[si].clone(),
            )?));
        }
        debug_assert_eq!(pieces[si].len(), virt.len());
        out.push(SettledSplit {
            physical,
            virt,
            caps,
        });
    }
    Ok(out)
}

/// True once every virtual display has its wanted size (or the time is up).
fn wait_sizes(want: &[(TargetKey, Mode)], timeout: Duration) -> Result<bool> {
    let start = Instant::now();
    loop {
        let now = displays::enumerate()?;
        let ok = want.iter().all(|(k, m)| {
            now.iter()
                .any(|t| t.key == *k && (t.rect.w, t.rect.h) == (m.w as i32, m.h as i32))
        });
        if ok {
            return Ok(true);
        }
        if start.elapsed() > timeout {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub struct Session {
    rescue: Option<WindowRescue>,
    portal: Option<CursorPortal>,
    renderers: Vec<Renderer>,
    captures: Vec<Arc<MonitorCapture>>,
    saved_layout: Option<SavedLayout>,
    vdd: Option<ParsecVdd>,
    d3d: Option<D3d>,
    /// All real displays before the session (layout inputs).
    real: Vec<DisplayGeom>,
    /// The same displays as they were before the session, in full.
    originals: Vec<TargetInfo>,
    splits: Vec<SplitRt>,
    /// Still images over the split displays during start and stop (per split).
    covers: Vec<Option<Cover>>,
    /// The window mapping of the running pipeline (for returning windows on stop).
    mapping: Vec<RescueSplit>,
    /// Where every split display and virtual display ended up after the last
    /// pipeline start: (target, rect, is a split's own display).
    settled: Vec<(TargetKey, Rect, bool)>,
    /// Displays were put back to the user's layout on stop (false: the next
    /// start should repair it first).
    restored_ok: bool,
}

impl Session {
    /// Start all `splits` in one session. `cfg` supplies the geometry of each
    /// (by `ResolvedSplit::index`).
    pub fn start(cfg: &Config, splits: Vec<ResolvedSplit>) -> Result<Self> {
        init_winrt();
        // The last stop may still be unplugging its virtual displays.
        wait_pending_release();
        if splits.is_empty() {
            bail!("no configured split matches a connected display");
        }
        let total: usize = splits.iter().map(|s| s.pieces_rel.len()).sum();
        if total == 0 {
            bail!("the splits have no pieces");
        }
        let max = crate::vdd::parsec::max_displays();
        if total > max {
            bail!(
                "the splits need {total} virtual displays; the display driver takes at most {max} \
                 on this PC. Use fewer pieces"
            );
        }

        let snap = displays::snapshot().context("enumerate displays")?;
        let before = snap.active.clone();
        for t in &before {
            tracing::info!("before: {} {} {:?}", t.friendly_name, t.gdi_name, t.rect);
        }
        let real: Vec<DisplayGeom> = before
            .iter()
            .filter(|t| !t.is_virtual())
            .map(|t| DisplayGeom {
                key: t.key,
                rect: t.rect,
                primary: t.primary,
            })
            .collect();
        let mut rts = Vec::new();
        for rs in &splits {
            let sc = cfg
                .splits
                .get(rs.index)
                .ok_or_else(|| anyhow!("split index {} not in the config", rs.index))?;
            // Use the freshest physical info from the snapshot.
            let orig = before
                .iter()
                .find(|t| t.key == rs.physical.key)
                .ok_or_else(|| {
                    anyhow!("display {} is no longer active", rs.physical.friendly_name)
                })?
                .clone();
            rts.push(SplitRt {
                index: rs.index,
                spec: sc.spec(),
                main_cell: sc.main_piece,
                refresh: rs.refresh,
                physical: orig.clone(),
                orig,
                virt: Vec::new(),
            });
        }
        let saved = displays::save_layout().context("save layout")?;
        for r in &rts {
            tracing::info!(
                "split {}: {} {:?} -> {} pieces",
                r.index,
                r.orig.friendly_name,
                r.orig.rect,
                r.pieces().len()
            );
        }

        // Open the driver first: without it there is nothing to cover.
        let mut vdd = ParsecVdd::open().context("open parsec-vdd")?;
        tracing::info!("parsec-vdd minor version: {:?}", vdd.version().ok());

        // A still image of each split display hides the topology changes. The
        // driver adds a display about every 3 s; the cover outlasts a normal
        // start but never a stuck one.
        let cover_time = Duration::from_secs(16 + 3 * total as u64);
        let covers = rts
            .iter()
            .map(
                |r| match Cover::show(r.orig.rect, "Splitting your display\u{2026}", cover_time) {
                    Ok(c) => Some(c),
                    Err(e) => {
                        tracing::warn!("no screen cover for split {}: {e:#}", r.index);
                        None
                    }
                },
            )
            .collect();

        tracing::info!("step 1: adding {total} virtual displays");
        // From here on, a failure must still unwind cleanly: build a partial
        // Session and let `Drop` do the cleanup.
        let mut s = Session {
            rescue: None,
            portal: None,
            renderers: Vec::new(),
            captures: Vec::new(),
            saved_layout: Some(saved),
            vdd: None,
            d3d: None,
            real,
            originals: before.iter().filter(|t| !t.is_virtual()).cloned().collect(),
            splits: rts,
            covers,
            mapping: Vec::new(),
            settled: Vec::new(),
            restored_ok: true,
        };
        // Refuse a layout that cannot work before plugging anything.
        let registered = modes::read_custom_modes().unwrap_or_default();
        s.size_and_plan(&registered, false)?;
        write_marker();
        let added = vdd.add(total);
        s.vdd = Some(vdd);
        added?;

        tracing::info!("step 2: waiting for new targets and activating them");
        let new = displays::bring_up_new_targets(&snap, total, Duration::from_secs(10))?;
        for t in &new {
            tracing::info!(
                "new target: {} {} {}",
                t.friendly_name,
                t.gdi_name,
                t.device_path
            );
        }
        // Partition by ascending target id in split / piece order.
        let mut it = new.iter();
        for (rt, rs) in s.splits.iter_mut().zip(&splits) {
            for _ in 0..rs.pieces_rel.len() {
                let t = it.next().ok_or_else(|| anyhow!("not enough new targets"))?;
                rt.virt.push(t.key);
            }
        }

        // Same text size in the pieces as on the display itself.
        if cfg.match_scale {
            for rt in &s.splits {
                if let Err(e) = displays::copy_scale(rt.orig.key, &rt.virt) {
                    tracing::warn!("split {}: could not match the scale: {e:#}", rt.index);
                }
            }
        }

        s.d3d = Some(create_device()?);
        let below: Vec<Option<isize>> = s
            .covers
            .iter()
            .map(|c| c.as_ref().map(Cover::hwnd))
            .collect();
        s.run_pipeline(&below)?;
        s.lift_covers();
        tracing::info!(
            "session running: {} split(s), {total} virtual display(s)",
            s.splits.len()
        );
        Ok(s)
    }

    /// Wait for the first frames of every renderer, then remove the covers.
    fn lift_covers(&mut self) {
        for r in &self.renderers {
            if !r.wait_ready(FIRST_FRAME_TIMEOUT) {
                tracing::warn!("renderer showed no complete frame in time; uncovering anyway");
            }
        }
        self.covers.clear();
    }

    /// Sizes + layout. One SetDisplayConfig for everything when possible; the
    /// older per-display path (ChangeDisplaySettingsEx per virtual display,
    /// then the layout) when that is refused or does not take.
    fn apply_modes_and_layout(
        &self,
        want: &[(TargetKey, Mode)],
        positions: &[(TargetKey, (i32, i32))],
    ) -> Result<()> {
        let sizes: Vec<(TargetKey, u32, u32)> = want.iter().map(|(k, m)| (*k, m.w, m.h)).collect();
        match displays::apply_modes_and_layout(&sizes, positions) {
            Ok(()) if wait_sizes(want, Duration::from_millis(1500))? => {
                // The refresh rate is the driver's choice for the size; fix it
                // where it differs (set_mode does nothing when it matches).
                let now = displays::enumerate()?;
                for (k, m) in want {
                    if let Some(t) = now.iter().find(|t| t.key == *k) {
                        if displays::current_refresh(&t.gdi_name) != Some(m.hz) {
                            displays::set_mode(&t.gdi_name, m.w, m.h, m.hz, (t.rect.x, t.rect.y))?;
                        }
                    }
                }
                return Ok(());
            }
            Ok(()) => tracing::warn!("the one-step layout did not set the sizes; per display"),
            Err(e) => tracing::warn!("one-step layout failed ({e:#}); per display"),
        }
        let now = displays::enumerate()?;
        for (k, m) in want {
            let t = now
                .iter()
                .find(|t| t.key == *k)
                .ok_or_else(|| anyhow!("virtual target {k:?} not active"))?;
            // Never change a real display: a virtual display that shares its
            // GDI source with one is a clone.
            if now.iter().any(|o| {
                o.key != *k && !o.is_virtual() && o.gdi_name.eq_ignore_ascii_case(&t.gdi_name)
            }) {
                bail!(
                    "a virtual display is mirroring a real display ({}); set Windows to \
                     \"Extend these displays\" (Win+P) and try again",
                    t.gdi_name
                );
            }
            displays::set_mode(&t.gdi_name, m.w, m.h, m.hz, (t.rect.x, t.rect.y))?;
        }
        displays::apply_layout(positions)
    }

    /// The size of every virtual display (its exact mode when the driver has
    /// it, else the nearest larger mode, which the renderer stretches), their
    /// rects relative to each display, and the layout. Refused when a larger
    /// stand-in would overlap another display. Needs no virtual display yet,
    /// so `start` checks it before plugging any (that takes seconds).
    fn size_and_plan(
        &self,
        registered: &[Mode],
        log: bool,
    ) -> Result<(Vec<Mode>, Vec<Vec<Rect>>, layout::LayoutPlan)> {
        let mut sizes_out: Vec<Mode> = Vec::new();
        let mut inexact: Vec<Mode> = Vec::new();
        let mut vrects: Vec<Vec<Rect>> = Vec::new();
        for s in &self.splits {
            let ps = s.pieces();
            let mut sizes = Vec::new();
            for p in &ps {
                let wanted = Mode::new(p.w as u32, p.h as u32, s.refresh);
                let (got, exact) = modes::actual_for(wanted, registered);
                if !exact {
                    if log {
                        tracing::warn!(
                            "split {}: mode {wanted} is not registered; using {got} and stretching",
                            s.index
                        );
                    }
                    inexact.push(wanted);
                }
                sizes_out.push(got);
                sizes.push((got.w as i32, got.h as i32));
            }
            vrects.push(layout::tile_virtual(&ps, &sizes));
        }
        let geoms: Vec<SplitGeom> = self
            .splits
            .iter()
            .zip(&vrects)
            .map(|(s, ps)| {
                let n = ps.len();
                SplitGeom {
                    physical_key: s.orig.key,
                    physical_rect: s.orig.rect,
                    pieces_rel: ps.clone(),
                    is_primary: s.orig.primary,
                    main_piece: geometry::virtual_index_of_cell(&s.order(), s.main_cell.min(n - 1)),
                }
            })
            .collect();
        let plan = layout::plan(&self.real, &geoms);
        // Larger stand-ins can still run into a neighbouring display; Windows
        // would shove it aside. Refuse with a clear reason instead.
        let mut planned: Vec<Rect> = Vec::new();
        for (poss, ps) in plan.virtual_positions.iter().zip(&vrects) {
            for (pos, p) in poss.iter().zip(ps) {
                planned.push(Rect::new(pos.0, pos.1, p.w, p.h));
            }
        }
        for (k, pos) in &plan.real {
            if let Some(r) = self.real.iter().find(|r| r.key == *k) {
                planned.push(Rect::new(pos.0, pos.1, r.rect.w, r.rect.h));
            }
        }
        if layout::first_overlap(&planned).is_some() {
            let list = inexact
                .iter()
                .map(|m| m.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            bail!(
                "the resolution {list} is not available and the larger stand-in would overlap \
                 another display; add it on the Display Driver page"
            );
        }
        Ok((sizes_out, vrects, plan))
    }

    /// Modes + layout + settle + capture + portal + rescue + renderers, for
    /// the current piece orders. Everything is by POSITION: the display placed
    /// at a piece's offset is captured into that piece. `below[i]`: a window
    /// the renderer of split `i` starts under (a cover, or the frozen renderer
    /// it replaces) until its first frame is on screen.
    fn run_pipeline(&mut self, below: &[Option<isize>]) -> Result<()> {
        let d3d = self.d3d.clone().ok_or_else(|| anyhow!("no D3D device"))?;
        let pieces: Vec<Vec<Rect>> = self.splits.iter().map(|s| s.pieces()).collect();

        tracing::info!("step 3: sizes and layout");
        // Exact mode if the driver has it (built-in or registered right now);
        // else the nearest larger built-in mode, which the renderer stretches.
        let registered = modes::read_custom_modes().unwrap_or_else(|e| {
            tracing::warn!("cannot read the custom modes: {e:#}");
            Vec::new()
        });
        let (sizes, vrects, plan) = self.size_and_plan(&registered, true)?;
        let virt_keys: Vec<Vec<TargetKey>> = self.splits.iter().map(|s| s.virt.clone()).collect();
        let want: Vec<(TargetKey, Mode)> = virt_keys
            .iter()
            .flatten()
            .copied()
            .zip(sizes.iter().copied())
            .collect();
        let positions = plan.positions(&virt_keys);

        tracing::info!("applying sizes and layout: {positions:?}");
        self.apply_modes_and_layout(&want, &positions)?;

        // Keep each cover on its display, wherever the display was parked.
        for (s, cover) in self.splits.iter().zip(&self.covers) {
            if let (Some(c), Some((_, pos))) =
                (cover, plan.parked.iter().find(|(k, _)| *k == s.orig.key))
            {
                c.move_to(pos.0, pos.1);
            }
        }

        // Expected final state: positions from the plan, sizes for virtual displays.
        let mut expect: Vec<Expected> = Vec::new();
        for ((keys, poss), ps) in virt_keys.iter().zip(&plan.virtual_positions).zip(&vrects) {
            for ((k, pos), p) in keys.iter().zip(poss).zip(ps) {
                expect.push((*k, *pos, Some((p.w, p.h))));
            }
        }
        expect.extend(plan.parked.iter().map(|(k, pos)| (*k, *pos, None)));
        expect.extend(plan.real.iter().map(|(k, pos)| (*k, *pos, None)));

        tracing::info!("waiting for the topology to settle, then capture");
        // One frame event per split: it is an auto-reset event, so renderers
        // must not share one.
        let events: Vec<Arc<FrameEvent>> = self
            .splits
            .iter()
            .map(|_| FrameEvent::new())
            .collect::<Result<_>>()?;
        let deadline = Instant::now() + Duration::from_secs(8);
        let settled = loop {
            match try_capture(&self.splits, &pieces, &expect, &d3d, &events) {
                Ok(v) => break v,
                Err(e) if Instant::now() < deadline => {
                    tracing::info!("not ready, retrying: {e:#}");
                    std::thread::sleep(Duration::from_millis(200));
                }
                Err(e) => return Err(e),
            }
        };

        let mut portal_splits = Vec::new();
        let mut rescue_splits = Vec::new();
        let mut caps_per_split = Vec::new();
        self.settled.clear();
        for ((s, st), ps) in self.splits.iter_mut().zip(settled).zip(&pieces) {
            s.physical = st.physical;
            self.settled.push((s.physical.key, s.physical.rect, true));
            self.settled
                .extend(st.virt.iter().map(|v| (v.key, v.rect, false)));
            tracing::info!(
                "split {}: physical {:?}, virtual {:?}",
                s.index,
                s.physical.rect,
                st.virt.iter().map(|v| v.rect).collect::<Vec<_>>()
            );
            self.captures.extend(st.caps.iter().cloned());
            let pieces_pair: Vec<(Rect, Rect)> = ps
                .iter()
                .copied()
                .zip(st.virt.iter().map(|v| v.rect))
                .collect();
            portal_splits.push(PortalSplit {
                physical: s.physical.rect,
                pieces: pieces_pair.clone(),
            });
            rescue_splits.push(RescueSplit {
                physical_hmon: s.physical.hmonitor,
                physical: s.physical.rect,
                pieces: pieces_pair,
            });
            caps_per_split.push(st.caps);
        }

        // Windows that followed the display to its parking spot go onto the
        // virtual displays now, still behind the cover, before the first frame.
        tracing::info!("starting cursor portal + window rescue");
        self.portal = Some(CursorPortal::start(portal_splits)?);
        self.rescue = Some(WindowRescue::start(rescue_splits.clone(), Vec::new())?);
        self.mapping = rescue_splits;

        for (i, ((s, caps), ps)) in self
            .splits
            .iter()
            .zip(caps_per_split)
            .zip(&pieces)
            .enumerate()
        {
            tracing::info!("starting renderer for split {}", s.index);
            let renderer = Renderer::start(
                &d3d,
                s.physical.rect,
                caps.into_iter().zip(ps.iter().copied()).collect(),
                events[i].clone(),
                below.get(i).copied().flatten(),
            )?;
            self.renderers.push(renderer);
        }
        Ok(())
    }

    /// Rebuild the pipeline after an order change. The old renderers freeze
    /// and stay on screen until the new ones show their first frames. On
    /// failure the whole session is stopped cleanly (virtual displays
    /// removed, layout restored).
    fn rebuild(&mut self) -> Result<()> {
        if let Some(mut r) = self.rescue.take() {
            r.stop();
        }
        if let Some(mut p) = self.portal.take() {
            p.stop();
        }
        let old: Vec<Renderer> = std::mem::take(&mut self.renderers);
        for r in &old {
            r.freeze();
        }
        let below: Vec<Option<isize>> = old.iter().map(|r| Some(r.hwnd())).collect();
        let old_caps = std::mem::take(&mut self.captures);
        let result = self.run_pipeline(&below);
        if result.is_ok() {
            for r in &self.renderers {
                r.wait_ready(FIRST_FRAME_TIMEOUT);
            }
        }
        if let Err(e) = result {
            // Keep the frozen old renderers on screen through the stop, so it
            // runs under a cover instead of showing the raw rearrangement.
            self.renderers.extend(old);
            self.captures.extend(old_caps);
            self.stop();
            return Err(e);
        }
        drop(old);
        drop(old_caps);
        Ok(())
    }

    /// Switch the running session to new splits that need the SAME number
    /// of virtual displays, keeping those displays: no unplugging and
    /// plugging again, which the driver allows only once every 3 s. Used
    /// when the settings change while splitting. `Ok(false)`: not possible
    /// this way (another count, or a display this session did not know);
    /// nothing was changed. On `Err` the session has stopped itself.
    pub fn reconfigure(&mut self, cfg: &Config, splits: Vec<ResolvedSplit>) -> Result<bool> {
        let total: usize = splits.iter().map(|s| s.pieces_rel.len()).sum();
        let pool: Vec<TargetKey> = self
            .splits
            .iter()
            .flat_map(|s| s.virt.iter().copied())
            .collect();
        if splits.is_empty() || total != pool.len() || self.renderers.is_empty() {
            return Ok(false);
        }
        let mut rts = Vec::new();
        for rs in &splits {
            let (Some(sc), Some(orig)) = (
                cfg.splits.get(rs.index),
                self.originals.iter().find(|t| t.key == rs.physical.key),
            ) else {
                return Ok(false);
            };
            rts.push(SplitRt {
                index: rs.index,
                spec: sc.spec(),
                main_cell: sc.main_piece,
                refresh: rs.refresh,
                physical: orig.clone(),
                orig: orig.clone(),
                virt: Vec::new(),
            });
        }
        // Check the new layout before touching the running one.
        let registered = modes::read_custom_modes().unwrap_or_default();
        let old_splits = std::mem::replace(&mut self.splits, rts);
        let check = self.size_and_plan(&registered, false);
        let mut rts = std::mem::replace(&mut self.splits, old_splits);
        if let Err(e) = check {
            tracing::info!("the new layout cannot switch in place: {e:#}");
            return Ok(false);
        }
        tracing::info!("reconfiguring the running session, keeping its {total} virtual displays");

        if let Some(mut r) = self.rescue.take() {
            r.stop();
        }
        if let Some(mut p) = self.portal.take() {
            p.stop();
        }
        // What is on screen stays there until the new pictures are ready: the
        // frozen renderers, and a still image over a display split only now.
        let old: Vec<Renderer> = std::mem::take(&mut self.renderers);
        for r in &old {
            r.freeze();
        }
        let old_keys: Vec<TargetKey> = self.splits.iter().map(|s| s.orig.key).collect();
        let now = displays::enumerate().unwrap_or_default();
        let mut below = Vec::new();
        let mut covers = Vec::new();
        for rt in &rts {
            match old_keys.iter().position(|k| *k == rt.orig.key) {
                Some(i) => {
                    below.push(old.get(i).map(Renderer::hwnd));
                    covers.push(None);
                }
                None => {
                    let rect = now
                        .iter()
                        .find(|t| t.key == rt.orig.key)
                        .map_or(rt.orig.rect, |t| t.rect);
                    let c = Cover::show(rect, "", Duration::from_secs(15)).ok();
                    below.push(c.as_ref().map(Cover::hwnd));
                    covers.push(c);
                }
            }
        }
        let mut it = pool.into_iter();
        for (rt, rs) in rts.iter_mut().zip(&splits) {
            for _ in 0..rs.pieces_rel.len() {
                rt.virt.push(
                    it.next()
                        .ok_or_else(|| anyhow!("not enough virtual displays"))?,
                );
            }
        }
        self.splits = rts;
        self.covers = covers;
        let old_caps = std::mem::take(&mut self.captures);
        if cfg.match_scale {
            for rt in &self.splits {
                if let Err(e) = displays::copy_scale(rt.orig.key, &rt.virt) {
                    tracing::warn!("split {}: could not match the scale: {e:#}", rt.index);
                }
            }
        }
        let result = self.run_pipeline(&below);
        if result.is_ok() {
            for r in &self.renderers {
                r.wait_ready(FIRST_FRAME_TIMEOUT);
            }
        }
        if let Err(e) = result {
            self.renderers.extend(old);
            self.captures.extend(old_caps);
            self.stop();
            return Err(e);
        }
        drop(old);
        drop(old_caps);
        self.covers.clear();
        Ok(true)
    }

    /// Rotate the piece order of the split with config index `split_index`
    /// (a swap for two pieces) and rebuild the pipeline.
    pub fn cycle_order(&mut self, split_index: usize) -> Result<()> {
        let mut changed = false;
        for s in self.splits.iter_mut().filter(|s| s.index == split_index) {
            changed |= s.rotate();
        }
        if !changed {
            return Ok(());
        }
        tracing::info!("cycle split {split_index}: rebuilding the pipeline");
        self.rebuild()
    }

    /// Rotate the piece order of every running split with 2 or more pieces.
    pub fn cycle_all(&mut self) -> Result<()> {
        let mut changed = false;
        for s in self.splits.iter_mut() {
            changed |= s.rotate();
        }
        if !changed {
            return Ok(());
        }
        tracing::info!("cycle all splits: rebuilding the pipeline");
        self.rebuild()
    }

    /// Current piece order per running split: (config index, order).
    pub fn orders(&self) -> Vec<(usize, Vec<usize>)> {
        self.splits.iter().map(|s| (s.index, s.order())).collect()
    }

    /// Config indices of the running splits.
    pub fn split_indices(&self) -> Vec<usize> {
        self.splits.iter().map(|s| s.index).collect()
    }

    fn all_keys(&self) -> Vec<TargetKey> {
        let mut v = Vec::new();
        for s in &self.splits {
            v.push(s.orig.key);
            v.extend(s.virt.iter().copied());
        }
        v
    }

    /// Is the running session still intact? Checks that every split display
    /// and virtual display is active where it was put, and that every
    /// renderer and capture is still alive.
    pub fn health(&self) -> Health {
        let now = match displays::enumerate() {
            Ok(v) => v,
            Err(e) => return Health::Unknown(format!("{e:#}")),
        };
        if now.is_empty() {
            // No active display at all: the console is not ours right now.
            return Health::Unknown("no active display".into());
        }
        for s in &self.splits {
            if !now.iter().any(|t| t.key == s.orig.key) {
                return Health::Lost(format!("{} was disconnected", s.orig.friendly_name));
            }
        }
        for k in self.all_keys() {
            if !now.iter().any(|t| t.key == k) {
                return Health::Broken("a virtual display disappeared".into());
            }
        }
        // A display Windows could not match to a monitor handle has no rect
        // to compare (mid-change, or the secure desktop): look again later.
        let keys = self.all_keys();
        if now.iter().any(|t| keys.contains(&t.key) && t.hmonitor == 0) {
            return Health::Unknown("a display has no monitor handle right now".into());
        }
        for (k, want, own) in &self.settled {
            if let Some(t) = now.iter().find(|t| t.key == *k) {
                // A virtual display may change its size on its own (a game
                // or player switching resolution): the capture and the
                // renderer follow that. Only a move breaks the split.
                let changed = if *own {
                    t.rect != *want
                } else {
                    (t.rect.x, t.rect.y) != (want.x, want.y)
                };
                if changed {
                    let what = if *own {
                        "a split display was moved or resized"
                    } else {
                        "a virtual display was moved"
                    };
                    return Health::Broken(format!("{what} ({:?} instead of {want:?})", t.rect));
                }
            }
        }
        if self.renderers.iter().any(|r| !r.is_alive()) {
            return Health::Broken(
                "drawing stopped (the graphics driver may have been reset)".into(),
            );
        }
        if self.captures.iter().any(|c| !c.is_alive()) {
            return Health::Broken("Windows stopped capturing a virtual display".into());
        }
        Health::Ok
    }

    /// False if the last stop could not put the user's layout back (for
    /// example on the lock screen, where Windows refuses display changes).
    pub fn restored_ok(&self) -> bool {
        self.restored_ok
    }

    /// Stop everything and put the displays back.
    pub fn stop(&mut self) {
        let running = !self.renderers.is_empty();
        // Cover the split displays with what they show right now (only when
        // the pipeline ran: before that, a start cover may still be up).
        if running && self.covers.iter().all(Option::is_none) {
            let total: usize = self.splits.iter().map(|s| s.virt.len()).sum();
            let life = Duration::from_secs(10 + 3 * total as u64);
            self.covers = self
                .splits
                .iter()
                .map(|s| Cover::show(s.physical.rect, "", life).ok())
                .collect();
        }
        if let Some(mut r) = self.rescue.take() {
            tracing::info!("stopping window rescue");
            r.stop();
        }
        if let Some(mut p) = self.portal.take() {
            tracing::info!("stopping cursor portal");
            p.stop();
        }
        for r in &self.renderers {
            r.freeze();
        }
        let virt: Vec<TargetKey> = self
            .splits
            .iter()
            .flat_map(|s| s.virt.iter().copied())
            .collect();

        // Real displays back while the virtual ones are still attached: the
        // windows come along, nothing is left to migrate when they vanish.
        let mut restored = false;
        if self.vdd.is_some() && !virt.is_empty() {
            if let Some(saved) = &self.saved_layout {
                if !self.mapping.is_empty() {
                    window_rescue::return_windows(&self.mapping);
                    // The moves are asynchronous; give the apps a moment.
                    std::thread::sleep(Duration::from_millis(200));
                }
                match displays::restore_with_virtual_aside(saved, &virt) {
                    Ok(()) => {
                        restored = true;
                        for (s, cover) in self.splits.iter().zip(&self.covers) {
                            if let Some(c) = cover {
                                c.move_to(s.orig.rect.x, s.orig.rect.y);
                            }
                        }
                    }
                    Err(e) => tracing::warn!("could not put the displays back first: {e:#}"),
                }
            }
        }
        self.mapping.clear();
        if !self.renderers.is_empty() {
            tracing::info!("stopping renderers");
            for mut r in self.renderers.drain(..) {
                r.stop();
            }
        }
        if !self.captures.is_empty() {
            tracing::info!("stopping captures");
            self.captures.clear();
        }
        if restored {
            // The displays show the real desktop again: lift the covers before
            // the slow removal of the (now invisible) virtual displays.
            std::thread::sleep(Duration::from_millis(120));
            self.covers.clear();
        }

        let vdd = self.vdd.take();
        let saved = self.saved_layout.take();
        self.settled.clear();
        if restored {
            // The screens already show the real desktop: unplug the
            // (invisible, parked) virtual displays in the background, so the
            // app is ready again right away. A new start waits for it.
            let spawned = std::thread::Builder::new()
                .name("vdd-release".into())
                .spawn(move || {
                    finish_stop(vdd, &virt, saved, true);
                });
            match spawned {
                Ok(h) => *PENDING_RELEASE.lock().unwrap_or_else(|e| e.into_inner()) = Some(h),
                Err(e) => tracing::error!("could not finish the stop in the background: {e}"),
            }
        } else {
            self.restored_ok = finish_stop(vdd, &virt, saved, false);
        }
        self.covers.clear();
    }
}

/// The background end of a stop (see `Session::stop`), if one is running.
static PENDING_RELEASE: std::sync::Mutex<Option<std::thread::JoinHandle<()>>> =
    std::sync::Mutex::new(None);

/// A stop is still letting its virtual displays go in the background.
pub fn release_pending() -> bool {
    PENDING_RELEASE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|h| !h.is_finished())
}

/// Wait until the virtual displays of the last stop are gone and the layout
/// is final. Call before starting again and before the app exits.
pub fn wait_pending_release() {
    let h = PENDING_RELEASE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    if let Some(h) = h {
        let t0 = Instant::now();
        let _ = h.join();
        tracing::info!(
            "previous stop finished ({} ms wait)",
            t0.elapsed().as_millis()
        );
    }
}

/// Unplug the virtual displays, one by one: the driver takes one plug or
/// unplug about every 3 s. (Letting the driver drop them by no longer
/// pinging it is not safe: with displays in use it can leave the driver
/// refusing new displays for a while.)
fn release_virtual(mut v: ParsecVdd, virt: &[TargetKey]) {
    tracing::info!("removing virtual displays");
    v.remove_all();
    drop(v);
    let gone = displays::wait_targets_gone(virt, Duration::from_secs(8));
    tracing::info!("virtual targets gone: {gone}");
}

/// Last part of a stop: unplug the virtual displays, then make sure the
/// user's layout is in place. True when it is (the session marker is
/// removed then).
fn finish_stop(
    vdd: Option<ParsecVdd>,
    virt: &[TargetKey],
    saved: Option<SavedLayout>,
    restored: bool,
) -> bool {
    if let Some(v) = vdd {
        release_virtual(v, virt);
    }
    let Some(l) = saved else {
        return true;
    };
    // Already as it was: nothing to do. Otherwise let Windows apply the
    // layout it has stored for the displays connected NOW. Panes never saves
    // to that store, so it is the user's own arrangement, including any
    // change they made meanwhile (Win+P "PC screen only", a monitor plugged
    // in or out, a display turned off in Settings). Re-applying the snapshot
    // from the start would undo such a change and switch a display back on.
    let ok = if restored && displays::layout_matches(&l) {
        tracing::info!("original layout already in place");
        true
    } else {
        tracing::info!("putting back the Windows layout for the connected displays");
        match displays::reset_to_database() {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("{e:#}; restoring the layout from before the split");
                displays::restore_layout(&l)
                    .map_err(|e| tracing::error!("restore layout failed: {e:#}"))
                    .is_ok()
            }
        }
    };
    if ok {
        clear_marker();
    }
    ok
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}
