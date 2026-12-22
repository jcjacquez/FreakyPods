//! Prints every Apple proximity-pairing advertisement in range, raw and parsed.
//! Use it to verify the parser against your own AirPods:
//!
//!   cargo run --bin freakypods-dump            # proximity pairing only
//!   cargo run --bin freakypods-dump -- --all   # every Apple Continuity message
//!
//! Then take a bud out, open the lid, put one in your ear, and watch the bytes.

use std::time::Instant;

use freakypods::ble::{ScanEvent, Scanner};
use freakypods_core::parse_proximity_pairing;
use freakypods_core::proximity::MSG_TYPE_PROXIMITY_PAIRING;

fn main() -> windows::core::Result<()> {
    let all = std::env::args().any(|a| a == "--all");
    let started = Instant::now();

    let _scanner = Scanner::start(move |event| match event {
        ScanEvent::Advert(ad) => {
            let is_pp = ad.data.first() == Some(&MSG_TYPE_PROXIMITY_PAIRING);
            if !is_pp && !all {
                return;
            }
            let hex: Vec<String> = ad.data.iter().map(|b| format!("{b:02X}")).collect();
            println!(
                "{:8.2}s  {:4} dBm  {:012X}  {}",
                started.elapsed().as_secs_f32(),
                ad.rssi,
                ad.address,
                hex.join(" ")
            );
            if is_pp {
                match parse_proximity_pairing(&ad.data) {
                    Ok(s) => println!("            {s:?}"),
                    Err(e) => println!("            parse error: {e}"),
                }
            }
        }
        ScanEvent::Stopped(reason) => {
            eprintln!("scanner stopped: {reason} (is Bluetooth on?)");
            std::process::exit(1);
        }
    })?;

    eprintln!("Scanning for Apple advertisements. Ctrl+C to stop.");
    loop {
        std::thread::park();
    }
}
