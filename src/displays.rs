//! Display enumeration, mode setting and layout (QueryDisplayConfig / SetDisplayConfig).
use crate::config::SplitConfig;
use crate::vdd::parsec::VDD_DISPLAY_NAME;
use anyhow::{anyhow, bail, Result};
use std::time::{Duration, Instant};
use windows::core::BOOL;
use windows::core::PCWSTR;
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo, GetDisplayConfigBufferSizes,
    QueryDisplayConfig, SetDisplayConfig, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
    DISPLAYCONFIG_DEVICE_INFO_TYPE, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME,
    QDC_ALL_PATHS, QDC_ONLY_ACTIVE_PATHS, QUERY_DISPLAY_CONFIG_FLAGS, SDC_ALLOW_CHANGES, SDC_APPLY,
    SDC_TOPOLOGY_EXTEND, SDC_USE_DATABASE_CURRENT, SDC_USE_SUPPLIED_DISPLAY_CONFIG,
};
use windows::Win32::Foundation::{LPARAM, LUID, POINTL, RECT};
use windows::Win32::Graphics::Gdi::{
    ChangeDisplaySettingsExW, EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW, CDS_TYPE,
    DEVMODEW, DEVMODEW_0, DEVMODEW_0_1, DISP_CHANGE_SUCCESSFUL, DM_DISPLAYFREQUENCY, DM_PELSHEIGHT,
    DM_PELSWIDTH, DM_POSITION, ENUM_CURRENT_SETTINGS, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
    pub fn intersects(&self, o: &Rect) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }
}

/// Stable identity of a display target: (adapter LUID, target id).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TargetKey {
    pub luid_low: u32,
    pub luid_high: i32,
    pub target_id: u32,
}

#[derive(Debug, Clone)]
pub struct TargetInfo {
    pub key: TargetKey,
    pub friendly_name: String,
    pub device_path: String,
    /// `\\.\DISPLAYn`
    pub gdi_name: String,
    pub rect: Rect,
    /// HMONITOR as an integer (0 if not found).
    pub hmonitor: isize,
    pub primary: bool,
}

fn wide_to_string(w: &[u16]) -> String {
    let n = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..n])
}

fn luid_key(luid: LUID, target_id: u32) -> TargetKey {
    TargetKey {
        luid_low: luid.LowPart,
        luid_high: luid.HighPart,
        target_id,
    }
}

/// DISPLAYCONFIG_PATH_ACTIVE / DISPLAYCONFIG_PATH_MODE_IDX_INVALID (wingdi.h).
const PATH_ACTIVE: u32 = 0x1;
const MODE_IDX_INVALID: u32 = 0xFFFF_FFFF;

/// Active display config arrays.
#[derive(Clone)]
pub struct DisplayConfig {
    pub paths: Vec<DISPLAYCONFIG_PATH_INFO>,
    pub modes: Vec<DISPLAYCONFIG_MODE_INFO>,
}

/// Query the currently active topology.
pub fn query_active_config() -> Result<DisplayConfig> {
    query_config(QDC_ONLY_ACTIVE_PATHS)
}

/// QueryDisplayConfig with the given flags (ACTIVE or ALL paths).
pub fn query_config(flags: QUERY_DISPLAY_CONFIG_FLAGS) -> Result<DisplayConfig> {
    // The topology can change between the size query and the query itself.
    for _ in 0..4 {
        let (mut np, mut nm) = (0u32, 0u32);
        unsafe { GetDisplayConfigBufferSizes(flags, &mut np, &mut nm).ok()? };
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        let r = unsafe {
            QueryDisplayConfig(
                flags,
                &mut np,
                paths.as_mut_ptr(),
                &mut nm,
                modes.as_mut_ptr(),
                None,
            )
        };
        if r.0 == 122 {
            continue; // ERROR_INSUFFICIENT_BUFFER
        }
        r.ok()?;
        paths.truncate(np as usize);
        modes.truncate(nm as usize);
        return Ok(DisplayConfig { paths, modes });
    }
    bail!("QueryDisplayConfig: topology kept changing")
}

fn target_names(path: &DISPLAYCONFIG_PATH_INFO) -> (String, String) {
    let mut t = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
            adapterId: path.targetInfo.adapterId,
            id: path.targetInfo.id,
        },
        ..Default::default()
    };
    let r = unsafe { DisplayConfigGetDeviceInfo(&mut t.header) };
    if r != 0 {
        return (String::new(), String::new());
    }
    (
        wide_to_string(&t.monitorFriendlyDeviceName),
        wide_to_string(&t.monitorDevicePath),
    )
}

fn source_gdi_name(path: &DISPLAYCONFIG_PATH_INFO) -> String {
    let mut s = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
            adapterId: path.sourceInfo.adapterId,
            id: path.sourceInfo.id,
        },
        ..Default::default()
    };
    let r = unsafe { DisplayConfigGetDeviceInfo(&mut s.header) };
    if r != 0 {
        return String::new();
    }
    wide_to_string(&s.viewGdiDeviceName)
}

struct MonitorEntry {
    hmonitor: isize,
    device: String,
    rect: Rect,
    primary: bool,
}

fn enum_monitors() -> Vec<MonitorEntry> {
    unsafe extern "system" fn cb(hm: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
        let out = &mut *(lp.0 as *mut Vec<MonitorEntry>);
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hm, &mut mi as *mut _ as *mut MONITORINFO).as_bool() {
            let r = mi.monitorInfo.rcMonitor;
            out.push(MonitorEntry {
                hmonitor: hm.0 as isize,
                device: wide_to_string(&mi.szDevice),
                rect: Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top),
                primary: mi.monitorInfo.dwFlags & 1 != 0,
            });
        }
        BOOL(1)
    }
    let mut v: Vec<MonitorEntry> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

/// Enumerate all active display targets with names, rects and HMONITORs.
pub fn enumerate() -> Result<Vec<TargetInfo>> {
    tracing::trace!("enumerate: QueryDisplayConfig");
    let cfg = query_active_config()?;
    tracing::trace!("enumerate: EnumDisplayMonitors ({} paths)", cfg.paths.len());
    let monitors = enum_monitors();
    tracing::trace!("enumerate: {} monitors", monitors.len());
    let mut out = Vec::new();
    for p in &cfg.paths {
        let (friendly_name, device_path) = target_names(p);
        let gdi_name = source_gdi_name(p);
        let m = monitors
            .iter()
            .find(|m| m.device.eq_ignore_ascii_case(&gdi_name));
        out.push(TargetInfo {
            key: luid_key(p.targetInfo.adapterId, p.targetInfo.id),
            friendly_name,
            device_path,
            gdi_name,
            rect: m.map(|m| m.rect).unwrap_or(Rect::new(0, 0, 0, 0)),
            hmonitor: m.map(|m| m.hmonitor).unwrap_or(0),
            primary: m.map(|m| m.primary).unwrap_or(false),
        });
    }
    Ok(out)
}

/// Find the physical display whose friendly name contains `needle` (case-insensitive).
pub fn find_physical<'a>(targets: &'a [TargetInfo], needle: &str) -> Option<&'a TargetInfo> {
    let n = needle.to_lowercase();
    targets
        .iter()
        .find(|t| t.friendly_name.to_lowercase().contains(&n))
}

impl TargetInfo {
    /// EDID manufacturer + product id from the device path, e.g.
    /// `\\?\DISPLAY#RTK4707#5&..` gives "RTK4707".
    pub fn display_id(&self) -> Option<String> {
        display_id_from_path(&self.device_path)
    }

    /// Device instance from the device path, e.g. "5&1a2b&0&UID4352".
    pub fn display_instance(&self) -> Option<String> {
        display_instance_from_path(&self.device_path)
    }

    /// True for displays created by the virtual display driver (ours).
    pub fn is_virtual(&self) -> bool {
        self.friendly_name.contains(VDD_DISPLAY_NAME)
            || self
                .display_id()
                .is_some_and(|id| id.to_ascii_uppercase().starts_with("PSCCDD"))
    }
}

/// Parse "RTK4707" out of `\\?\DISPLAY#RTK4707#...`.
pub fn display_id_from_path(path: &str) -> Option<String> {
    let mut it = path.split('#');
    let head = it.next()?;
    if !head.to_ascii_uppercase().ends_with("DISPLAY") {
        return None;
    }
    let id = it.next()?;
    (!id.is_empty()).then(|| id.to_string())
}

/// Parse "5&1a2b&0&UID4352" out of `\\?\DISPLAY#RTK4707#5&1a2b&0&UID4352#{...}`.
pub fn display_instance_from_path(path: &str) -> Option<String> {
    display_id_from_path(path)?;
    let inst = path.split('#').nth(2)?;
    (!inst.is_empty()).then(|| inst.to_string())
}

/// Find the real display of every split, in the order of `splits`.
///
/// A split that knows its display's instance gets exactly that display. The
/// others match `display_id` exactly (case insensitive), then `name_match` as a
/// case-insensitive substring of the friendly name, among the displays not
/// taken by an exact match. So two displays of the same model stay apart, and
/// a split whose display is unplugged doesn't fall onto its twin. Two splits
/// without an instance can still land on the same display (callers report or
/// skip that). Virtual displays are never returned.
pub fn resolve_splits<'a>(
    targets: &'a [TargetInfo],
    splits: &[SplitConfig],
) -> Vec<Option<&'a TargetInfo>> {
    let real: Vec<&TargetInfo> = targets.iter().filter(|t| !t.is_virtual()).collect();
    let same_id =
        |t: &TargetInfo, id: &str| t.display_id().is_some_and(|d| d.eq_ignore_ascii_case(id));
    let exact: Vec<Option<&TargetInfo>> = splits
        .iter()
        .map(|sc| {
            let inst = sc.display_instance.trim();
            let id = sc.display_id.trim();
            if inst.is_empty() {
                return None;
            }
            real.iter().copied().find(|t| {
                t.display_instance()
                    .is_some_and(|i| i.eq_ignore_ascii_case(inst))
                    && (id.is_empty() || same_id(t, id))
            })
        })
        .collect();
    let taken: Vec<TargetKey> = exact.iter().flatten().map(|t| t.key).collect();
    let free = || real.iter().copied().filter(|t| !taken.contains(&t.key));
    splits
        .iter()
        .zip(exact)
        .map(|(sc, e)| {
            e.or_else(|| {
                let id = sc.display_id.trim();
                if !id.is_empty() {
                    if let Some(t) = free().find(|t| same_id(t, id)) {
                        return Some(t);
                    }
                }
                let n = sc.name_match.trim().to_lowercase();
                if n.is_empty() {
                    return None;
                }
                free().find(|t| t.friendly_name.to_lowercase().contains(&n))
            })
        })
        .collect()
}

/// Current refresh rate of a GDI display (`\\.\DISPLAYn`), if known.
pub fn current_refresh(gdi_name: &str) -> Option<u32> {
    let name: Vec<u16> = gdi_name.encode_utf16().chain(Some(0)).collect();
    let mut cur = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    unsafe {
        EnumDisplaySettingsW(PCWSTR(name.as_ptr()), ENUM_CURRENT_SETTINGS, &mut cur)
            .as_bool()
            .then_some(cur.dmDisplayFrequency)
    }
}

/// Targets in `after` that were not in `before`.
pub fn new_targets(before: &[TargetInfo], after: &[TargetInfo]) -> Vec<TargetInfo> {
    after
        .iter()
        .filter(|a| !before.iter().any(|b| b.key == a.key))
        .cloned()
        .collect()
}

/// Connected (available) targets according to QDC_ALL_PATHS, deduplicated.
/// Unlike the active-path query this also sees targets Windows has attached
/// but left inactive (e.g. because a stale persisted topology says so).
pub fn available_targets() -> Result<Vec<TargetKey>> {
    let cfg = query_config(QDC_ALL_PATHS)?;
    let mut v: Vec<TargetKey> = Vec::new();
    for p in &cfg.paths {
        if p.targetInfo.targetAvailable.as_bool() {
            let k = luid_key(p.targetInfo.adapterId, p.targetInfo.id);
            if !v.contains(&k) {
                v.push(k);
            }
        }
    }
    Ok(v)
}

/// State before adding virtual displays.
pub struct Snapshot {
    pub active: Vec<TargetInfo>,
    pub available: Vec<TargetKey>,
}

pub fn snapshot() -> Result<Snapshot> {
    Ok(Snapshot {
        active: enumerate()?,
        available: available_targets()?,
    })
}

/// Fallback activation: append inactive-but-available paths for `new` to the
/// current active config (mode indices invalid, Windows picks the modes).
fn activate_manually(new: &[TargetKey]) -> Result<()> {
    let active = query_active_config()?;
    let all = query_config(QDC_ALL_PATHS)?;
    let mut paths = active.paths.clone();
    let mut used: Vec<(u32, i32, u32)> = paths
        .iter()
        .map(|p| {
            (
                p.sourceInfo.adapterId.LowPart,
                p.sourceInfo.adapterId.HighPart,
                p.sourceInfo.id,
            )
        })
        .collect();
    for key in new {
        if paths
            .iter()
            .any(|p| luid_key(p.targetInfo.adapterId, p.targetInfo.id) == *key)
        {
            continue;
        }
        let cand = all.paths.iter().find(|p| {
            luid_key(p.targetInfo.adapterId, p.targetInfo.id) == *key
                && !used.contains(&(
                    p.sourceInfo.adapterId.LowPart,
                    p.sourceInfo.adapterId.HighPart,
                    p.sourceInfo.id,
                ))
        });
        let Some(cand) = cand else {
            bail!("no free source path for target {key:?}");
        };
        let mut p = *cand;
        p.flags |= PATH_ACTIVE;
        p.sourceInfo.Anonymous.modeInfoIdx = MODE_IDX_INVALID;
        p.targetInfo.Anonymous.modeInfoIdx = MODE_IDX_INVALID;
        used.push((
            p.sourceInfo.adapterId.LowPart,
            p.sourceInfo.adapterId.HighPart,
            p.sourceInfo.id,
        ));
        paths.push(p);
    }
    let r = unsafe {
        SetDisplayConfig(
            Some(&paths),
            Some(&active.modes),
            SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES,
        )
    };
    if r != 0 {
        bail!("SetDisplayConfig(manual activation) failed: {r}");
    }
    Ok(())
}

/// Poll until every key is an ACTIVE target; returns their info (sorted by target id).
fn wait_active(keys: &[TargetKey], timeout: Duration) -> Result<Option<Vec<TargetInfo>>> {
    let start = Instant::now();
    loop {
        let now = enumerate()?;
        if keys.iter().all(|k| now.iter().any(|t| t.key == *k)) {
            let mut v: Vec<TargetInfo> =
                now.into_iter().filter(|t| keys.contains(&t.key)).collect();
            v.sort_by_key(|t| t.key.target_id);
            return Ok(Some(v));
        }
        if start.elapsed() > timeout {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// (adapter LUID, source id) of a path.
type SourceId = (u32, i32, u32);

fn source_id(p: &DISPLAYCONFIG_PATH_INFO) -> SourceId {
    (
        p.sourceInfo.adapterId.LowPart,
        p.sourceInfo.adapterId.HighPart,
        p.sourceInfo.id,
    )
}

fn target_key(p: &DISPLAYCONFIG_PATH_INFO) -> TargetKey {
    luid_key(p.targetInfo.adapterId, p.targetInfo.id)
}

fn adapter_of(k: &TargetKey) -> (u32, i32) {
    (k.luid_low, k.luid_high)
}

/// `\\?\DISPLAY#PSCCDD0#...`: a Parsec VDD monitor.
fn is_vdd_device(device_path: &str) -> bool {
    display_id_from_path(device_path)
        .is_some_and(|id| id.to_ascii_uppercase().starts_with("PSCCDD"))
}

/// Adapters that drove a real display before the session. A virtual
/// monitor's target on one of them is a cross-adapter CLONE alias (seen on
/// this laptop: iGPU target 0x04000100 showing Parsec UID256).
fn real_adapters(before: &Snapshot) -> Vec<(u32, i32)> {
    let mut v: Vec<(u32, i32)> = Vec::new();
    for t in before.active.iter().filter(|t| !t.is_virtual()) {
        if !v.contains(&adapter_of(&t.key)) {
            v.push(adapter_of(&t.key));
        }
    }
    v
}

/// New virtual monitors (one per device path, sorted by it), each with the
/// target to drive it with: its own (Parsec adapter) target when available,
/// else an alias. Other displays that connect meanwhile are ignored.
fn new_vdd_monitors(before: &Snapshot, real: &[(u32, i32)]) -> Result<Vec<(String, TargetKey)>> {
    let all = query_config(QDC_ALL_PATHS)?;
    let mut seen: Vec<TargetKey> = Vec::new();
    let mut out: Vec<(String, TargetKey)> = Vec::new();
    for p in all
        .paths
        .iter()
        .filter(|p| p.targetInfo.targetAvailable.as_bool())
    {
        let k = target_key(p);
        if seen.contains(&k) || before.available.contains(&k) {
            continue;
        }
        seen.push(k);
        let dev = target_names(p).1;
        if !is_vdd_device(&dev) {
            continue;
        }
        let own = !real.contains(&adapter_of(&k));
        match out.iter_mut().find(|(d, _)| d.eq_ignore_ascii_case(&dev)) {
            Some(e) if own => e.1 = k,
            Some(_) => {}
            None => out.push((dev, k)),
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// Active paths showing virtual monitor `dev` as a CLONE: the path shares
/// its source with another active path, or its target is on a real adapter.
fn clone_paths(cfg: &DisplayConfig, dev: &str, real: &[(u32, i32)]) -> Vec<TargetKey> {
    cfg.paths
        .iter()
        .filter(|p| {
            let shared = cfg
                .paths
                .iter()
                .filter(|q| source_id(q) == source_id(p))
                .count()
                > 1;
            (shared || real.contains(&adapter_of(&target_key(p))))
                && target_names(p).1.eq_ignore_ascii_case(dev)
        })
        .map(target_key)
        .collect()
}

/// Keep only the modes `paths` reference and renumber the indices, so a
/// supplied config never carries orphaned modes after paths were dropped.
fn compact_modes(
    paths: &mut [DISPLAYCONFIG_PATH_INFO],
    modes: &[DISPLAYCONFIG_MODE_INFO],
) -> Vec<DISPLAYCONFIG_MODE_INFO> {
    let mut out: Vec<DISPLAYCONFIG_MODE_INFO> = Vec::new();
    let mut map: Vec<(u32, u32)> = Vec::new();
    let mut remap = |idx: u32, out: &mut Vec<DISPLAYCONFIG_MODE_INFO>| -> u32 {
        if idx == MODE_IDX_INVALID || idx as usize >= modes.len() {
            return MODE_IDX_INVALID;
        }
        if let Some(&(_, n)) = map.iter().find(|(o, _)| *o == idx) {
            return n;
        }
        out.push(modes[idx as usize]);
        let n = out.len() as u32 - 1;
        map.push((idx, n));
        n
    };
    for p in paths.iter_mut() {
        let (s, t) = unsafe {
            (
                p.sourceInfo.Anonymous.modeInfoIdx,
                p.targetInfo.Anonymous.modeInfoIdx,
            )
        };
        p.sourceInfo.Anonymous.modeInfoIdx = remap(s, &mut out);
        p.targetInfo.Anonymous.modeInfoIdx = remap(t, &mut out);
    }
    out
}

fn set_config(
    paths: &[DISPLAYCONFIG_PATH_INFO],
    modes: &[DISPLAYCONFIG_MODE_INFO],
    what: &str,
) -> Result<()> {
    let r = unsafe {
        SetDisplayConfig(
            Some(paths),
            Some(modes),
            SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES,
        )
    };
    if r != 0 {
        bail!("SetDisplayConfig({what}) failed: {r}");
    }
    Ok(())
}

/// Drop every clone path of `mons` in ONE SetDisplayConfig; all other
/// paths stay as they are. True if anything was dropped.
fn drop_clone_paths(mons: &[(String, TargetKey)], real: &[(u32, i32)]) -> Result<bool> {
    let cfg = query_active_config()?;
    let clones: Vec<TargetKey> = mons
        .iter()
        .flat_map(|(dev, _)| clone_paths(&cfg, dev, real))
        .collect();
    if clones.is_empty() {
        return Ok(false);
    }
    tracing::warn!("virtual display(s) attached as a clone: {clones:?}; re-attaching extended");
    let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> = cfg
        .paths
        .iter()
        .filter(|p| !clones.contains(&target_key(p)))
        .copied()
        .collect();
    let modes = compact_modes(&mut paths, &cfg.modes);
    set_config(&paths, &modes, "drop clone paths")?;
    if !wait_targets_gone(&clones, Duration::from_secs(3)) {
        tracing::warn!("clone paths still active: {clones:?}");
    }
    Ok(true)
}

/// After a clone path was dropped: the same monitors again, each with its
/// own (Parsec adapter) target if it shows up within 3 s, else the alias.
/// None if a monitor does not come back within 5 s.
fn reacquire(
    before: &Snapshot,
    real: &[(u32, i32)],
    mons: &[(String, TargetKey)],
) -> Result<Option<Vec<(String, TargetKey)>>> {
    let t1 = Instant::now();
    loop {
        let m = new_vdd_monitors(before, real)?;
        let picked: Vec<(String, TargetKey)> = mons
            .iter()
            .filter_map(|(dev, _)| m.iter().find(|(d, _)| d.eq_ignore_ascii_case(dev)).cloned())
            .collect();
        let own = picked.iter().all(|(_, k)| !real.contains(&adapter_of(k)));
        if picked.len() == mons.len() && (own || t1.elapsed() > Duration::from_secs(3)) {
            return Ok(Some(picked));
        }
        if t1.elapsed() > Duration::from_secs(5) {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Make `keys` active: give Windows a moment, else inject their paths. No
/// global SDC_TOPOLOGY_EXTEND here: it costs seconds and would re-enable
/// displays the user had turned off.
fn activate(keys: &[TargetKey]) -> Result<Vec<TargetInfo>> {
    let mut result = wait_active(keys, Duration::from_millis(200))?;
    if result.is_none() {
        tracing::info!("injecting virtual display paths: {keys:?}");
        activate_manually(keys)?;
        result = wait_active(keys, Duration::from_secs(5))?;
    }
    result.ok_or_else(|| anyhow!("new display targets could not be activated"))
}

/// One of `keys` shares its source with another active path (a clone).
fn shares_a_source(keys: &[TargetKey]) -> Result<bool> {
    let cfg = query_active_config()?;
    Ok(keys.iter().any(|k| {
        cfg.paths
            .iter()
            .find(|p| target_key(p) == *k)
            .is_some_and(|p| {
                cfg.paths
                    .iter()
                    .filter(|q| source_id(q) == source_id(p))
                    .count()
                    > 1
            })
    }))
}

/// Windows' own "Extend these displays" for everything connected: the last
/// resort when a virtual display insists on mirroring. Stop restores the
/// saved layout, so displays it turned on go back off.
fn force_extend() -> Result<()> {
    let r = unsafe { SetDisplayConfig(None, None, SDC_APPLY | SDC_TOPOLOGY_EXTEND) };
    if r != 0 {
        bail!("SetDisplayConfig(extend) failed: {r}");
    }
    std::thread::sleep(Duration::from_millis(1500));
    Ok(())
}

/// After ADD: wait for `count` new virtual monitors (ALL_PATHS, matched by
/// device path), let Windows attach them, undo any CLONE attachment, then
/// inject whatever is not active. Returns the active targets sorted by id.
pub fn bring_up_new_targets(
    before: &Snapshot,
    count: usize,
    timeout: Duration,
) -> Result<Vec<TargetInfo>> {
    let real = real_adapters(before);
    let start = Instant::now();
    let mut mons = loop {
        let m = new_vdd_monitors(before, &real)?;
        if m.len() >= count {
            break m;
        }
        if start.elapsed() > timeout {
            bail!(
                "timed out waiting for {count} new virtual displays (saw {})",
                m.len()
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    mons.truncate(count);
    tracing::info!("new virtual displays: {mons:?}");

    // Give Windows a moment to attach them itself (extend, or clone).
    let attached = |mons: &[(String, TargetKey)]| -> Result<bool> {
        let now = enumerate()?;
        Ok(mons
            .iter()
            .all(|(dev, _)| now.iter().any(|t| t.device_path.eq_ignore_ascii_case(dev))))
    };
    let t0 = Instant::now();
    while !attached(&mons)? && t0.elapsed() < Duration::from_millis(1500) {
        std::thread::sleep(Duration::from_millis(100));
    }

    // A clone shares a real display's source: set_mode / apply_layout would
    // change the REAL display. Drop it; the monitor's own target then becomes
    // available again (an alias is accepted only as a last resort).
    if drop_clone_paths(&mons, &real)? {
        mons = match reacquire(before, &real, &mons)? {
            Some(m) => m,
            None => {
                tracing::warn!(
                    "a cloned virtual display did not come back; extending all displays"
                );
                force_extend()?;
                reacquire(before, &real, &mons)?
                    .ok_or_else(|| anyhow!("a virtual display could not be attached on its own"))?
            }
        };
        tracing::info!("virtual displays after clone fix: {mons:?}");
    }

    let mut keys: Vec<TargetKey> = mons.iter().map(|(_, k)| *k).collect();
    let mut result = activate(&keys)?;
    // Last line of defence: never hand out a target that still shares a source.
    if shares_a_source(&keys)? {
        tracing::warn!("a virtual display still mirrors another display; extending all displays");
        force_extend()?;
        if let Some(m) = reacquire(before, &real, &mons)? {
            keys = m.iter().map(|(_, k)| *k).collect();
        }
        result = activate(&keys)?;
        if shares_a_source(&keys)? {
            bail!(
                "Windows keeps mirroring a virtual display onto another display; set Windows to \
                 \"Extend these displays\" (Win+P) and try again"
            );
        }
    }
    let now = enumerate()?;
    for t in &now {
        if !before.active.iter().any(|b| b.key == t.key) && !keys.contains(&t.key) {
            tracing::warn!(
                "unexpected newly active target: {} {:?}",
                t.friendly_name,
                t.key
            );
        }
    }
    for b in &before.active {
        if !now.iter().any(|t| t.key == b.key) {
            tracing::warn!(
                "previously active target deactivated: {} {:?}",
                b.friendly_name,
                b.key
            );
        }
    }
    Ok(result)
}

/// Poll until none of `keys` is an active target any more, then (briefly)
/// until none is even connected: the driver reuses target ids, and a start
/// right after a stop must not mistake a departing display for a new one.
pub fn wait_targets_gone(keys: &[TargetKey], timeout: Duration) -> bool {
    let start = Instant::now();
    loop {
        match enumerate() {
            Ok(now) if !keys.iter().any(|k| now.iter().any(|t| t.key == *k)) => break,
            Err(_) => return false,
            _ => {}
        }
        if start.elapsed() > timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let t0 = Instant::now();
    loop {
        match available_targets() {
            Ok(av) if !keys.iter().any(|k| av.contains(k)) => return true,
            Err(_) => return true,
            _ => {}
        }
        if t0.elapsed() > Duration::from_secs(3) {
            tracing::info!("virtual targets inactive but still listed as connected");
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Let Windows apply the layout it has stored for the connected displays
/// (the user's own arrangement: this app never saves to that database).
pub fn reset_to_database() -> Result<()> {
    let r = unsafe { SetDisplayConfig(None, None, SDC_APPLY | SDC_USE_DATABASE_CURRENT) };
    if r != 0 {
        bail!("SetDisplayConfig(database) failed: {r}");
    }
    Ok(())
}

/// Set `gdi_name` to width x height @ hz if not already.
pub fn set_mode(gdi_name: &str, width: u32, height: u32, hz: u32, pos: (i32, i32)) -> Result<()> {
    let name: Vec<u16> = gdi_name.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let mut cur = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        if EnumDisplaySettingsW(PCWSTR(name.as_ptr()), ENUM_CURRENT_SETTINGS, &mut cur).as_bool()
            && cur.dmPelsWidth == width
            && cur.dmPelsHeight == height
            && cur.dmDisplayFrequency == hz
        {
            return Ok(());
        }
        let dm = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            dmFields: DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY,
            Anonymous1: DEVMODEW_0 {
                Anonymous2: DEVMODEW_0_1 {
                    dmPosition: POINTL { x: pos.0, y: pos.1 },
                    ..Default::default()
                },
            },
            dmPelsWidth: width,
            dmPelsHeight: height,
            dmDisplayFrequency: hz,
            ..Default::default()
        };
        let r = ChangeDisplaySettingsExW(
            PCWSTR(name.as_ptr()),
            Some(&dm),
            None,
            // Dynamic change (no CDS_UPDATEREGISTRY); DM_POSITION attaches a
            // source that was injected without a desktop position.
            CDS_TYPE(0),
            None,
        );
        tracing::info!(
            "ChangeDisplaySettingsExW({gdi_name}, {width}x{height}@{hz} at {pos:?}) -> {}",
            r.0
        );
        if r != DISP_CHANGE_SUCCESSFUL {
            bail!(
                "ChangeDisplaySettingsExW({gdi_name}, {width}x{height}@{hz}) failed: {}",
                r.0
            );
        }
    }
    Ok(())
}

/// True if every key is currently an active target.
pub fn all_present(keys: &[TargetKey]) -> Result<bool> {
    let now = enumerate()?;
    Ok(keys.iter().all(|k| now.iter().any(|t| t.key == *k)))
}

fn position_of(cfg: &mut DisplayConfig, key: TargetKey) -> Result<&mut DISPLAYCONFIG_MODE_INFO> {
    let p = cfg
        .paths
        .iter()
        .find(|p| luid_key(p.targetInfo.adapterId, p.targetInfo.id) == key)
        .ok_or_else(|| anyhow!("target {key:?} not in active config"))?;
    let idx = unsafe { p.sourceInfo.Anonymous.modeInfoIdx } as usize;
    let m = cfg
        .modes
        .get_mut(idx)
        .ok_or_else(|| anyhow!("source mode index {idx} out of range"))?;
    if m.infoType != DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
        bail!("mode {idx} is not a source mode");
    }
    Ok(m)
}

/// Apply a supplied config WITHOUT SDC_SAVE_TO_DATABASE: the moved position is
/// then not persisted, so if the process is killed Windows falls back to the
/// stored layout for the original monitor set once the virtual displays vanish.
fn apply_config(cfg: &DisplayConfig) -> Result<()> {
    let r = unsafe {
        SetDisplayConfig(
            Some(&cfg.paths),
            Some(&cfg.modes),
            SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES,
        )
    };
    if r != 0 {
        bail!("SetDisplayConfig failed: {r}");
    }
    Ok(())
}

/// Two keys whose paths share a source cannot be positioned apart.
fn check_no_shared_sources(cfg: &DisplayConfig, keys: &[TargetKey]) -> Result<()> {
    let mut used: Vec<(SourceId, TargetKey)> = Vec::new();
    for key in keys {
        if let Some(p) = cfg.paths.iter().find(|p| target_key(p) == *key) {
            if let Some((_, other)) = used.iter().find(|(s, _)| *s == source_id(p)) {
                bail!("{key:?} shares its source with {other:?} (a clone); they cannot be placed apart");
            }
            used.push((source_id(p), *key));
        }
    }
    Ok(())
}

/// Apply desktop positions by editing the source-mode positions of the
/// active config. Every key must be an active target.
pub fn apply_layout(positions: &[(TargetKey, (i32, i32))]) -> Result<()> {
    let mut cfg = query_active_config()?;
    let keys: Vec<TargetKey> = positions.iter().map(|(k, _)| *k).collect();
    check_no_shared_sources(&cfg, &keys)?;
    for (key, (x, y)) in positions {
        let m = position_of(&mut cfg, *key)?;
        m.Anonymous.sourceMode.position.x = *x;
        m.Anonymous.sourceMode.position.y = *y;
    }
    apply_config(&cfg)
}

/// Sizes AND positions in ONE SetDisplayConfig (replaces one
/// ChangeDisplaySettingsExW per virtual display + apply_layout). The target
/// mode index is invalidated so Windows picks the driver timing for the new
/// source size (Parsec offers one refresh per size).
pub fn apply_modes_and_layout(
    sizes: &[(TargetKey, u32, u32)],
    positions: &[(TargetKey, (i32, i32))],
) -> Result<()> {
    let mut cfg = query_active_config()?;
    let keys: Vec<TargetKey> = positions.iter().map(|(k, _)| *k).collect();
    check_no_shared_sources(&cfg, &keys)?;
    for (key, w, h) in sizes {
        {
            let m = position_of(&mut cfg, *key)?;
            m.Anonymous.sourceMode.width = *w;
            m.Anonymous.sourceMode.height = *h;
        }
        if let Some(p) = cfg.paths.iter_mut().find(|p| target_key(p) == *key) {
            p.targetInfo.Anonymous.modeInfoIdx = MODE_IDX_INVALID;
        }
    }
    for (key, (x, y)) in positions {
        let m = position_of(&mut cfg, *key)?;
        m.Anonymous.sourceMode.position = POINTL { x: *x, y: *y };
    }
    let mut paths = cfg.paths.clone();
    let modes = compact_modes(&mut paths, &cfg.modes);
    set_config(&paths, &modes, "modes + layout")
}

/// Stop, step 1: every real display back to its saved source mode (size and
/// position, so the original primary is at (0,0) again) and the still
/// attached virtual displays to the right of that layout, in ONE
/// SetDisplayConfig. They stay ACTIVE: nothing migrates off them and no
/// "inactive" state exists to be remembered. Remove them afterwards.
pub fn restore_with_virtual_aside(saved: &SavedLayout, virt: &[TargetKey]) -> Result<()> {
    let mut cur = query_active_config()?;
    // A virtual display mirroring a real one shares its source: moving it
    // aside would move the real display too. The caller then falls back to
    // removing the virtual displays first.
    let shared = virt.iter().any(|k| {
        cur.paths
            .iter()
            .find(|p| target_key(p) == *k)
            .is_some_and(|p| {
                cur.paths
                    .iter()
                    .filter(|q| source_id(q) == source_id(p))
                    .count()
                    > 1
            })
    });
    if shared {
        bail!("a virtual display shares its source with another display");
    }
    let (mut right, mut top) = (i32::MIN, i32::MAX);
    for sp in &saved.0.paths {
        let idx = unsafe { sp.sourceInfo.Anonymous.modeInfoIdx } as usize;
        let Some(sm) = saved.0.modes.get(idx) else {
            continue;
        };
        if sm.infoType != DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
            continue;
        }
        let src = unsafe { sm.Anonymous.sourceMode };
        right = right.max(src.position.x + src.width as i32);
        top = top.min(src.position.y);
        if let Ok(m) = position_of(&mut cur, target_key(sp)) {
            m.Anonymous.sourceMode = src;
        }
    }
    if right == i32::MIN {
        bail!("saved layout has no source modes");
    }
    let mut x = right;
    for k in virt {
        if let Ok(m) = position_of(&mut cur, *k) {
            let w = unsafe { m.Anonymous.sourceMode.width } as i32;
            m.Anonymous.sourceMode.position = POINTL { x, y: top };
            x += w;
        }
    }
    apply_config(&cur)
}

// ---- per-monitor scale (undocumented DISPLAYCONFIG types -3 / -4) ----------

#[repr(C)]
struct DpiGet {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    min_rel: i32,
    cur_rel: i32,
    max_rel: i32,
}

#[repr(C)]
struct DpiSet {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    rel: i32,
}

const DPI_STEPS: [u32; 12] = [100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500];

fn dpi_header(
    p: &DISPLAYCONFIG_PATH_INFO,
    ty: i32,
    size: usize,
) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE(ty),
        size: size as u32,
        adapterId: p.sourceInfo.adapterId,
        id: p.sourceInfo.id,
    }
}

/// (current %, min_rel, max_rel, path) of the source driving `key`.
fn scale_info(
    cfg: &DisplayConfig,
    key: TargetKey,
) -> Result<(u32, i32, i32, DISPLAYCONFIG_PATH_INFO)> {
    let p = *cfg
        .paths
        .iter()
        .find(|p| target_key(p) == key)
        .ok_or_else(|| anyhow!("target {key:?} not active"))?;
    let mut g = DpiGet {
        header: dpi_header(&p, -3, size_of::<DpiGet>()),
        min_rel: 0,
        cur_rel: 0,
        max_rel: 0,
    };
    let r = unsafe { DisplayConfigGetDeviceInfo(&mut g.header) };
    if r != 0 {
        bail!("get scale of {key:?} failed: {r}");
    }
    let idx = (g.cur_rel - g.min_rel).clamp(0, DPI_STEPS.len() as i32 - 1) as usize;
    Ok((DPI_STEPS[idx], g.min_rel, g.max_rel, p))
}

/// Give `virt` the same scale (%) as `physical`. Windows persists it per
/// monitor, so later sessions find it already set.
pub fn copy_scale(physical: TargetKey, virt: &[TargetKey]) -> Result<()> {
    let cfg = query_active_config()?;
    let (want, _, _, _) = scale_info(&cfg, physical)?;
    let want_idx = DPI_STEPS.iter().position(|s| *s == want).unwrap_or(0) as i32;
    for k in virt {
        let (cur, min_rel, max_rel, p) = scale_info(&cfg, *k)?;
        if cur == want {
            continue;
        }
        let s = DpiSet {
            header: dpi_header(&p, -4, size_of::<DpiSet>()),
            rel: (want_idx + min_rel).clamp(min_rel, max_rel),
        };
        let r = unsafe { DisplayConfigSetDeviceInfo(&s.header) };
        tracing::info!("scale of {k:?}: {cur}% -> {want}% ({r})");
    }
    Ok(())
}

#[cfg(test)]
mod compact_tests {
    use super::*;

    fn path(src: u32, tgt: u32, sm: u32, tm: u32) -> DISPLAYCONFIG_PATH_INFO {
        let mut p = DISPLAYCONFIG_PATH_INFO::default();
        p.sourceInfo.id = src;
        p.targetInfo.id = tgt;
        p.sourceInfo.Anonymous.modeInfoIdx = sm;
        p.targetInfo.Anonymous.modeInfoIdx = tm;
        p
    }

    #[test]
    fn compact_drops_orphans_and_renumbers() {
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); 4];
        for (i, m) in modes.iter_mut().enumerate() {
            m.id = i as u32 + 10;
        }
        // panel: source 0 / target mode 1; its dropped clone used target mode 2.
        let mut paths = vec![path(0, 1, 0, 1), path(1, 2, 3, MODE_IDX_INVALID)];
        let out = compact_modes(&mut paths, &modes);
        assert_eq!(
            out.iter().map(|m| m.id).collect::<Vec<_>>(),
            vec![10, 11, 13]
        );
        unsafe {
            assert_eq!(paths[0].sourceInfo.Anonymous.modeInfoIdx, 0);
            assert_eq!(paths[0].targetInfo.Anonymous.modeInfoIdx, 1);
            assert_eq!(paths[1].sourceInfo.Anonymous.modeInfoIdx, 2);
            assert_eq!(paths[1].targetInfo.Anonymous.modeInfoIdx, MODE_IDX_INVALID);
        }
    }
}

/// Snapshot of the topology, to restore on stop.
pub struct SavedLayout(DisplayConfig);

pub fn save_layout() -> Result<SavedLayout> {
    Ok(SavedLayout(query_active_config()?))
}

pub fn restore_layout(saved: &SavedLayout) -> Result<()> {
    apply_config(&saved.0)
}

/// The active layout already equals `saved`: the same targets with the same
/// source sizes and positions (so restoring it would change nothing).
pub fn layout_matches(saved: &SavedLayout) -> bool {
    let Ok(mut cur) = query_active_config() else {
        return false;
    };
    let mut want: Vec<TargetKey> = saved.0.paths.iter().map(target_key).collect();
    let mut have: Vec<TargetKey> = cur.paths.iter().map(target_key).collect();
    want.sort_by_key(|k| (k.luid_low, k.luid_high, k.target_id));
    have.sort_by_key(|k| (k.luid_low, k.luid_high, k.target_id));
    if want != have {
        return false;
    }
    saved.0.paths.iter().all(|sp| {
        let idx = unsafe { sp.sourceInfo.Anonymous.modeInfoIdx } as usize;
        let Some(sm) = saved.0.modes.get(idx) else {
            return false;
        };
        if sm.infoType != DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
            return false;
        }
        let a = unsafe { sm.Anonymous.sourceMode };
        let Ok(m) = position_of(&mut cur, target_key(sp)) else {
            return false;
        };
        let b = unsafe { m.Anonymous.sourceMode };
        (a.width, a.height, a.position.x, a.position.y)
            == (b.width, b.height, b.position.x, b.position.y)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(n: &str, id: u32, path: &str) -> TargetInfo {
        TargetInfo {
            key: TargetKey {
                luid_low: 1,
                luid_high: 0,
                target_id: id,
            },
            friendly_name: n.into(),
            device_path: path.into(),
            gdi_name: String::new(),
            rect: Rect::new(0, 0, 1, 1),
            hmonitor: 0,
            primary: false,
        }
    }

    fn split(id: &str, name: &str) -> SplitConfig {
        SplitConfig {
            display_id: id.into(),
            name_match: name.into(),
            ..SplitConfig::default()
        }
    }

    #[test]
    fn display_id_parsing() {
        assert_eq!(
            display_id_from_path(r"\\?\DISPLAY#RTK4707#5&1a2b&0&UID4352#{e6f07b5f}"),
            Some("RTK4707".into())
        );
        assert_eq!(display_id_from_path("garbage"), None);
        assert_eq!(display_id_from_path(""), None);
        assert_eq!(display_id_from_path(r"\\?\DISPLAY##x"), None);
    }

    fn setup() -> Vec<TargetInfo> {
        vec![
            mk("VG34VQL3A", 1, r"\\?\DISPLAY#AUS1234#5&aa&0&UID1#{g}"),
            mk("FlipGo-H", 2, r"\\?\DISPLAY#RTK4707#5&bb&0&UID2#{g}"),
            mk("ParsecVDA", 3, r"\\?\DISPLAY#PSCCDD0#5&cc&0&UID3#{g}"),
        ]
    }

    #[test]
    fn virtual_detection() {
        let t = setup();
        assert!(!t[0].is_virtual() && !t[1].is_virtual() && t[2].is_virtual());
        // by id alone
        assert!(mk("Generic", 4, r"\\?\DISPLAY#PSCCDD1#x").is_virtual());
    }

    fn resolve_split<'a>(t: &'a [TargetInfo], s: &SplitConfig) -> Option<&'a TargetInfo> {
        resolve_splits(t, std::slice::from_ref(s))[0]
    }

    #[test]
    fn display_instance_parsing() {
        assert_eq!(
            display_instance_from_path(r"\\?\DISPLAY#RTK4707#5&1a2b&0&UID4352#{e6f07b5f}"),
            Some("5&1a2b&0&UID4352".into())
        );
        assert_eq!(display_instance_from_path(r"\\?\DISPLAY#RTK4707"), None);
        assert_eq!(display_instance_from_path(r"\\?\DISPLAY#RTK4707##x"), None);
        assert_eq!(display_instance_from_path("a#b#c"), None);
    }

    #[test]
    fn same_model_displays_stay_apart() {
        let t = vec![
            mk("SyncMaster", 1, r"\\?\DISPLAY#SAM0100#5&aa&0&UID1#{g}"),
            mk("SyncMaster", 2, r"\\?\DISPLAY#SAM0100#5&aa&0&UID2#{g}"),
        ];
        let with = |inst: &str| SplitConfig {
            display_instance: inst.into(),
            ..split("SAM0100", "SyncMaster")
        };
        let ids = |s: &[SplitConfig]| -> Vec<Option<u32>> {
            resolve_splits(&t, s)
                .iter()
                .map(|x| x.map(|x| x.key.target_id))
                .collect()
        };
        assert_eq!(
            ids(&[with("5&aa&0&UID1"), with("5&AA&0&uid2")]),
            [Some(1), Some(2)]
        );
        // An exact match claims its display; the split without one gets the other.
        assert_eq!(ids(&[with(""), with("5&aa&0&UID1")]), [Some(2), Some(1)]);
        // Without instances both land on the first (validation reports it).
        assert_eq!(ids(&[with(""), with("")]), [Some(1), Some(1)]);
        // Moved to another connector: falls back to the id.
        assert_eq!(ids(&[with("5&zz&0&UID9")]), [Some(1)]);
        // Same instance but another model on that connector: no exact match.
        let other = SplitConfig {
            display_instance: "5&aa&0&UID2".into(),
            ..split("DEL0001", "")
        };
        assert_eq!(ids(&[other]), [None]);

        // Display 2 unplugged: its split must not fall onto display 1.
        let one = &t[..1];
        let r = resolve_splits(one, &[with("5&aa&0&UID1"), with("5&aa&0&UID2")]);
        assert_eq!(
            r.iter()
                .map(|x| x.map(|x| x.key.target_id))
                .collect::<Vec<_>>(),
            [Some(1), None]
        );
    }

    #[test]
    fn resolve_by_id_then_name() {
        let t = setup();
        let id = |s: &SplitConfig| resolve_split(&t, s).map(|x| x.key.target_id);
        assert_eq!(id(&split("rtk4707", "")), Some(2));
        // id wins over a name that matches another display
        assert_eq!(id(&split("RTK4707", "vg34")), Some(2));
        // unknown id falls back to the name
        assert_eq!(id(&split("XXX0000", "flipgo")), Some(2));
        assert_eq!(id(&split("", "VG34")), Some(1));
        assert_eq!(id(&split("XXX0000", "")), None);
        assert_eq!(id(&split("", "")), None);
    }

    #[test]
    fn never_resolves_virtual() {
        let t = setup();
        assert!(resolve_split(&t, &split("PSCCDD0", "")).is_none());
        assert!(resolve_split(&t, &split("", "parsec")).is_none());
    }

    #[test]
    fn find_physical_by_substring() {
        let t = setup();
        assert_eq!(find_physical(&t, "flipgo").unwrap().key.target_id, 2);
        let mut after = t.clone();
        after.push(mk("New", 9, ""));
        assert_eq!(new_targets(&t, &after).len(), 1);
    }
}
