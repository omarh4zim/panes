//! Is the driver healthy? Adds one virtual display, waits for Windows to
//! see it, removes it. Prints OK or the error.
use panes::displays;
use panes::vdd::parsec::ParsecVdd;
use panes::vdd::VirtualDisplays;
use std::time::{Duration, Instant};

fn main() {
    panes::set_dpi_aware();
    let r = (|| -> anyhow::Result<u128> {
        let mut vdd = ParsecVdd::open()?;
        let t = Instant::now();
        vdd.add(1)?;
        while !displays::enumerate()?.iter().any(|t| t.is_virtual()) {
            if t.elapsed() > Duration::from_secs(8) {
                anyhow::bail!("added, but Windows never showed it");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let ms = t.elapsed().as_millis();
        vdd.remove_all();
        Ok(ms)
    })();
    match r {
        Ok(ms) => println!("driver OK (display up in {ms} ms)"),
        Err(e) => println!("driver NOT OK: {e:#}"),
    }
}
