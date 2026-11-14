//! How long do removed virtual displays linger as Windows devices?
//! `vdd_cycle N`: add N displays, remove them (newest first), then time how
//! long until Windows has no present Parsec monitor device left, and try N
//! again right after that.
use panes::displays;
use panes::vdd::parsec::ParsecVdd;
use panes::vdd::VirtualDisplays;
use std::time::{Duration, Instant};
use windows::core::GUID;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
    SetupDiGetDeviceInstanceIdW, DIGCF_PRESENT, SP_DEVINFO_DATA,
};

const MONITOR_CLASS: GUID = GUID::from_u128(0x4d36e96e_e325_11ce_bfc1_08002be10318);

/// Present monitor devices of the Parsec driver.
fn present_parsec_monitors() -> usize {
    let mut n = 0;
    unsafe {
        let Ok(set) = SetupDiGetClassDevsW(Some(&MONITOR_CLASS), None, None, DIGCF_PRESENT) else {
            return 0;
        };
        let mut i = 0;
        loop {
            let mut d = SP_DEVINFO_DATA {
                cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiEnumDeviceInfo(set, i, &mut d).is_err() {
                break;
            }
            i += 1;
            let mut buf = [0u16; 512];
            if SetupDiGetDeviceInstanceIdW(set, &d, Some(&mut buf), None).is_ok() {
                let id = String::from_utf16_lossy(&buf);
                if id.to_ascii_uppercase().contains("PSCCDD") {
                    n += 1;
                }
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
    }
    n
}

fn active_virtual() -> usize {
    displays::enumerate()
        .map(|v| v.iter().filter(|t| t.is_virtual()).count())
        .unwrap_or(0)
}

fn round(n: usize) -> anyhow::Result<()> {
    let mut vdd = ParsecVdd::open()?;
    let t = Instant::now();
    let r = vdd.add(n);
    println!(
        "  add {n}: {:?} after {} ms",
        r.as_ref().map(|v| v.len()),
        t.elapsed().as_millis()
    );
    let t = Instant::now();
    while active_virtual() < n && t.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(100));
    }
    println!(
        "  windows shows {} (devices present {}) after {} ms",
        active_virtual(),
        present_parsec_monitors(),
        t.elapsed().as_millis()
    );
    // The driver ignores a plug operation within ~3 s of the previous one.
    std::thread::sleep(Duration::from_secs(4));
    let t = Instant::now();
    vdd.remove_all();
    println!("  removed after {} ms", t.elapsed().as_millis());
    let t = Instant::now();
    while active_virtual() > 0 && t.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(50));
    }
    println!(
        "  gone from the layout after {} ms",
        t.elapsed().as_millis()
    );
    let t = Instant::now();
    let mut last = usize::MAX;
    while t.elapsed() < Duration::from_secs(60) {
        let p = present_parsec_monitors();
        if p != last {
            println!(
                "    {} ms: {p} Parsec monitor devices present",
                t.elapsed().as_millis()
            );
            last = p;
        }
        if p == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    drop(vdd);
    r.map(|_| ())
}

fn main() -> anyhow::Result<()> {
    panes::set_dpi_aware();
    let n: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(4);
    println!("devices present at start: {}", present_parsec_monitors());
    let pause: u64 = std::env::args()
        .nth(2)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    for k in 1..=2 {
        if k > 1 && pause > 0 {
            println!("pausing {pause} s");
            std::thread::sleep(Duration::from_secs(pause));
        }
        println!("round {k}:");
        if let Err(e) = round(n) {
            println!("  FAILED: {e:#}");
        }
    }
    Ok(())
}
