//! parsec-vdd backend. Faithful port of `core/parsec-vdd.h`
//! (https://github.com/nomi-san/parsec-vdd, BSD-2-Clause, (c) 2023 Nguyen Duy).
//!
//! Displays exist only while something sends UPDATE at least every ~100 ms,
//! so a keep-alive thread pings every 50 ms. Dropping `ParsecVdd` removes the
//! displays and stops the thread; if the process dies the driver unplugs them.
use super::VirtualDisplays;
use anyhow::{anyhow, bail, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::{GUID, PCSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsA,
    SetupDiGetDeviceInterfaceDetailA, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT,
    SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_A,
};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileA, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_NO_BUFFERING, FILE_FLAG_OVERLAPPED,
    FILE_FLAG_WRITE_THROUGH, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Threading::CreateEventA;
use windows::Win32::System::IO::{
    CancelIoEx, DeviceIoControl, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED,
};

/// Adapter interface GUID {00b41627-04c4-429e-a26e-0265cf50c8fa}.
pub const VDD_ADAPTER_GUID: GUID = GUID::from_u128(0x00b41627_04c4_429e_a26e_0265cf50c8fa);
/// Hardware id of the driver (for status queries).
pub const VDD_HARDWARE_ID: &str = "Root\\Parsec\\VDA";
/// Monitor friendly name shown by Windows.
pub const VDD_DISPLAY_NAME: &str = "ParsecVDA";
/// Display id seen in HKLM\SYSTEM\CurrentControlSet\Enum\DISPLAY.
pub const VDD_DISPLAY_ID: &str = "PSCCDD0";
/// Header uses 8 (driver supports 16) to avoid plugging lag.
pub const VDD_MAX_DISPLAYS: usize = 8;

pub const VDD_IOCTL_ADD: u32 = 0x0022e004;
pub const VDD_IOCTL_REMOVE: u32 = 0x0022a008;
pub const VDD_IOCTL_UPDATE: u32 = 0x0022a00c;
pub const VDD_IOCTL_VERSION: u32 = 0x0022e010;

const IOCTL_TIMEOUT_MS: u32 = 5000;
const KEEPALIVE: Duration = Duration::from_millis(50);
const ERROR_IO_PENDING: i32 = 997;

/// Owned device handle, usable from several threads (each IOCTL has its own
/// OVERLAPPED + event).
struct DevHandle(HANDLE);
unsafe impl Send for DevHandle {}
unsafe impl Sync for DevHandle {}
impl Drop for DevHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// `OpenDeviceHandle`: enumerate present interfaces of the adapter GUID and open the first that works.
fn open_device_handle() -> Result<DevHandle> {
    unsafe {
        let devinfo = SetupDiGetClassDevsA(
            Some(&VDD_ADAPTER_GUID),
            PCSTR::null(),
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
        .map_err(|e| anyhow!("SetupDiGetClassDevs failed: {e}"))?;

        let mut found: Option<HANDLE> = None;
        let mut i = 0u32;
        loop {
            let mut iface = SP_DEVICE_INTERFACE_DATA {
                cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiEnumDeviceInterfaces(devinfo, None, &VDD_ADAPTER_GUID, i, &mut iface).is_err()
            {
                break;
            }
            i += 1;

            let mut detail_size = 0u32;
            let _ = SetupDiGetDeviceInterfaceDetailA(
                devinfo,
                &iface,
                None,
                0,
                Some(&mut detail_size),
                None,
            );
            if detail_size == 0 {
                continue;
            }
            // u64 buffer for alignment.
            let mut buf = vec![0u64; (detail_size as usize).div_ceil(8)];
            let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_A;
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_A>() as u32;
            if SetupDiGetDeviceInterfaceDetailA(
                devinfo,
                &iface,
                Some(detail),
                detail_size,
                Some(&mut detail_size),
                None,
            )
            .is_err()
            {
                continue;
            }
            let path = PCSTR((*detail).DevicePath.as_ptr() as *const u8);
            if let Ok(h) = CreateFileA(
                path,
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL
                    | FILE_FLAG_NO_BUFFERING
                    | FILE_FLAG_OVERLAPPED
                    | FILE_FLAG_WRITE_THROUGH,
                None,
            ) {
                if !h.is_invalid() {
                    found = Some(h);
                    break;
                }
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(devinfo);
        found
            .map(DevHandle)
            .ok_or_else(|| anyhow!("parsec-vdd device interface not found (driver not installed?)"))
    }
}

/// `VddIoControl`: fixed 32-byte zero-padded input buffer, DWORD output, 5 s timeout.
/// Returns the output DWORD.
fn vdd_ioctl(dev: &DevHandle, code: u32, data: &[u8]) -> Result<u32> {
    let t0 = std::time::Instant::now();
    let r = vdd_ioctl_inner(dev, code, data);
    let ms = t0.elapsed().as_millis();
    // Keep-alive pings are too chatty to log unless slow.
    if code != VDD_IOCTL_UPDATE {
        tracing::info!("parsec-vdd ioctl {code:#x} took {ms} ms -> {r:?}");
    } else if ms > 500 {
        tracing::warn!("parsec-vdd keep-alive UPDATE took {ms} ms");
    }
    r
}

fn vdd_ioctl_inner(dev: &DevHandle, code: u32, data: &[u8]) -> Result<u32> {
    let mut in_buf = [0u8; 32];
    let n = data.len().min(in_buf.len());
    in_buf[..n].copy_from_slice(&data[..n]);
    let mut out: u32 = 0;
    let mut transferred: u32 = 0;
    unsafe {
        let event = CreateEventA(None, true, false, PCSTR::null())?;
        let mut ov = OVERLAPPED {
            hEvent: event,
            ..Default::default()
        };
        let res = DeviceIoControl(
            dev.0,
            code,
            Some(in_buf.as_ptr() as *const _),
            in_buf.len() as u32,
            Some(&mut out as *mut u32 as *mut _),
            size_of::<u32>() as u32,
            None,
            Some(&mut ov),
        );
        if let Err(e) = res {
            if e.code().0 & 0xFFFF != ERROR_IO_PENDING {
                let _ = CloseHandle(event);
                bail!("DeviceIoControl {code:#x} failed: {e}");
            }
        }
        if let Err(e) = GetOverlappedResultEx(dev.0, &ov, &mut transferred, IOCTL_TIMEOUT_MS, false)
        {
            // Make sure the kernel is done with our stack buffers before returning.
            let _ = CancelIoEx(dev.0, Some(&ov));
            let _ = GetOverlappedResult(dev.0, &ov, &mut transferred, true);
            let _ = CloseHandle(event);
            bail!("ioctl {code:#x} timed out or failed: {e}");
        }
        let _ = CloseHandle(event);
    }
    Ok(out)
}

fn vdd_update(dev: &DevHandle) {
    let _ = vdd_ioctl(dev, VDD_IOCTL_UPDATE, &[]);
}

/// Index encoding used by REMOVE: 16-bit big-endian.
pub fn remove_index_bytes(index: u32) -> [u8; 2] {
    let v: u16 = (((index & 0xFF) << 8) | ((index >> 8) & 0xFF)) as u16;
    v.to_le_bytes()
}

pub struct ParsecVdd {
    dev: Arc<DevHandle>,
    added: Vec<u32>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

fn spawn_keepalive(dev: Arc<DevHandle>) -> Result<(Arc<AtomicBool>, JoinHandle<()>)> {
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    let thread = std::thread::Builder::new()
        .name("vdd-keepalive".into())
        .spawn(move || {
            while !s.load(Ordering::Relaxed) {
                vdd_update(&dev);
                std::thread::sleep(KEEPALIVE);
            }
        })?;
    Ok((stop, thread))
}

impl ParsecVdd {
    /// Open the driver and start the keep-alive thread.
    pub fn open() -> Result<Self> {
        let dev = Arc::new(open_device_handle()?);
        let (stop, thread) = spawn_keepalive(dev.clone())?;
        Ok(Self {
            dev,
            added: Vec::new(),
            stop,
            thread: Some(thread),
        })
    }

    /// Minor driver version (VDD_IOCTL_VERSION).
    pub fn version(&self) -> Result<u32> {
        vdd_ioctl(&self.dev, VDD_IOCTL_VERSION, &[])
    }
}

// ---- how many displays the driver really takes --------------------------------

/// The driver refuses displays beyond a limit of its own, which can be lower
/// than `VDD_MAX_DISPLAYS` (5 on a test laptop): the refused ADD fails with
/// ERROR_GEN_FAILURE and the handle stops working. The limit is learned from
/// that failure and kept per driver version in `%APPDATA%\Panes\driver-limit.txt`.
fn limit_path() -> Option<std::path::PathBuf> {
    crate::config::Config::dir().map(|d| d.join("driver-limit.txt"))
}

/// The most virtual displays this PC's driver accepts (as far as known).
pub fn max_displays() -> usize {
    learned_limit()
        .unwrap_or(VDD_MAX_DISPLAYS)
        .min(VDD_MAX_DISPLAYS)
}

fn learned_limit() -> Option<usize> {
    let text = std::fs::read_to_string(limit_path()?).ok()?;
    let mut version = None;
    let mut limit = None;
    for part in text.split_whitespace() {
        if let Some(v) = part.strip_prefix("version=") {
            version = v.parse::<u32>().ok();
        } else if let Some(v) = part.strip_prefix("limit=") {
            limit = v.parse::<usize>().ok();
        }
    }
    // A different driver version may take more: forget the old limit.
    let now = driver_version();
    if version.is_some() && now.is_some() && version != now {
        return None;
    }
    limit.filter(|&l| l >= 1)
}

/// The driver's minor version, asked once per process (no keep-alive).
fn driver_version() -> Option<u32> {
    static V: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *V.get_or_init(|| probe_version().ok())
}

/// Is the driver there, and which minor version? Opens the device and asks
/// for the version only: no keep-alive. (A keep-alive here would keep any
/// virtual displays alive that a stopping session is letting go.)
pub fn probe_version() -> Result<u32> {
    let dev = open_device_handle()?;
    vdd_ioctl(&dev, VDD_IOCTL_VERSION, &[])
}

// ---- pacing --------------------------------------------------------------------
//
// Measured with driver 0.45 (examples/vdd_cycle.rs):
// * plug operations are at least ~3 s apart; an ADD waits for that by itself,
//   but a REMOVE sent sooner after an ADD is silently IGNORED (the display
//   stays);
// * after displays were removed, plugging again within ~2 s makes the driver
//   refuse the third display and stop answering; after 5 s it works.

/// Last plug or unplug, and last unplug, by any instance in this process.
static LAST_OP: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
static LAST_UNPLUG: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
const OP_GAP: Duration = Duration::from_millis(3300);
const REPLUG_COOLDOWN: Duration = Duration::from_secs(6);

fn wait_after(last: &std::sync::Mutex<Option<Instant>>, gap: Duration, why: &str) {
    let since = *last.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = since {
        let left = gap.saturating_sub(t.elapsed());
        if !left.is_zero() {
            tracing::info!("parsec-vdd: waiting {} ms ({why})", left.as_millis());
            std::thread::sleep(left);
        }
    }
}

fn mark(last: &std::sync::Mutex<Option<Instant>>) {
    *last.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
}

/// The driver refused a display after `got` worked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused {
    pub got: usize,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the display driver refused a virtual display after {} worked",
            self.got
        )
    }
}

impl std::error::Error for Refused {}

/// Remember that the driver takes at most `limit` displays here (it refused
/// one more twice in a row).
pub fn remember_limit(limit: usize) {
    learn_limit(limit, driver_version());
}

fn learn_limit(limit: usize, version: Option<u32>) {
    let Some(p) = limit_path() else { return };
    let text = format!("version={} limit={limit}\n", version.unwrap_or(0));
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    match std::fs::write(&p, text) {
        Ok(()) => {
            tracing::warn!("the display driver accepts at most {limit} virtual displays here")
        }
        Err(e) => tracing::warn!("could not save the driver limit: {e}"),
    }
}

impl VirtualDisplays for ParsecVdd {
    fn add(&mut self, n: usize) -> Result<Vec<u32>> {
        if self.added.len() + n > VDD_MAX_DISPLAYS {
            bail!("too many virtual displays (max {VDD_MAX_DISPLAYS})");
        }
        wait_after(
            &LAST_UNPLUG,
            REPLUG_COOLDOWN,
            "the driver settles after removals",
        );
        let mut out = Vec::new();
        for _ in 0..n {
            let r = vdd_ioctl(&self.dev, VDD_IOCTL_ADD, &[]);
            mark(&LAST_OP);
            let idx = match r {
                Ok(i) => i,
                Err(e) if !self.added.is_empty() => {
                    // Refused after some worked: a limit of the driver, or it
                    // is still busy with displays removed just before. The
                    // handle is unusable now; the caller decides.
                    let got = self.added.len();
                    tracing::warn!("parsec-vdd: refused display {} ({e:#})", got + 1);
                    return Err(anyhow::Error::new(Refused { got }));
                }
                Err(e) => return Err(e),
            };
            vdd_update(&self.dev);
            tracing::info!("parsec-vdd: added display index {idx}");
            self.added.push(idx);
            out.push(idx);
        }
        Ok(out)
    }

    fn remove_all(&mut self) {
        // Oldest first. (Newest first, as some docs suggest, leaves all but
        // one display plugged with this driver: tested.)
        let added = std::mem::take(&mut self.added);
        if !added.is_empty() {
            // Sooner than this after an add, the driver ignores the removal.
            wait_after(&LAST_OP, OP_GAP, "a removal right after an add is ignored");
        }
        for idx in &added {
            let idx = *idx;
            let r = vdd_ioctl(&self.dev, VDD_IOCTL_REMOVE, &remove_index_bytes(idx));
            mark(&LAST_OP);
            mark(&LAST_UNPLUG);
            if let Err(e) = r {
                tracing::warn!("parsec-vdd: remove {idx} failed: {e}");
            }
            vdd_update(&self.dev);
            tracing::info!("parsec-vdd: removed display index {idx}");
        }
    }
}

impl Drop for ParsecVdd {
    fn drop(&mut self) {
        self.remove_all();
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_index_is_big_endian_u16() {
        assert_eq!(remove_index_bytes(0), [0, 0]);
        assert_eq!(remove_index_bytes(1), [0, 1]);
        assert_eq!(remove_index_bytes(0x0102), [0x01, 0x02]);
    }

    #[test]
    fn guid_matches_header() {
        assert_eq!(
            format!("{:?}", VDD_ADAPTER_GUID).to_lowercase(),
            "00b41627-04c4-429e-a26e-0265cf50c8fa"
        );
    }
}
