# FreakyPods

Open-source AirPods companion for Windows. Phase 1: battery levels in the
system tray, read from Bluetooth LE advertisements. No driver, no pairing
changes, nothing sent to the buds.

*Not affiliated with Apple. "AirPods" is a trademark of Apple Inc. and is used
here only to say which devices this works with.*

## Run

```powershell
cargo run --release --bin freakypods        # tray app
cargo run --bin freakypods-dump             # raw + parsed advertisements
cargo run --bin freakypods-dump -- --all    # every Apple Continuity message
cargo test
```

Needs Windows 10 1803+ with a Bluetooth LE adapter, and Rust (MSVC toolchain).

## Layout

| Path | What |
|---|---|
| `crates/core` | Platform-independent: proximity-pairing parser, model table, device tracker. Unit-tested. |
| `crates/app/src/ble.rs` | WinRT `BluetoothLEAdvertisementWatcher` wrapper |
| `crates/app/src/main.rs` | Tray icon + menu (tao + tray-icon) |
| `crates/app/src/bin/freakypods-dump.rs` | Debug tool for verifying the protocol against real hardware |

## How it works

AirPods broadcast an Apple "proximity pairing" message (manufacturer data,
company `0x004C`, type `0x07`) with model, battery nibbles (10 % steps),
charging and in-ear bits. See `crates/core/src/proximity.rs` for the byte
layout. Fields marked **UNVERIFIED** in the source come from community notes;
confirm them with `freakypods-dump` and add a captured-payload test when you do.

Broadcasts use rotating random addresses, so `Tracker` picks your device by
signal strength and sticks to it. Exact identity (and 1 % battery from the
encrypted block) needs keys obtained over AAP, which is phase 3.

## Roadmap

- [x] Phase 1: BLE battery tray
- [ ] Phase 1.5: battery popup window, low-battery toast, start with Windows, settings (pin model, RSSI)
- [ ] Phase 2: auto pause/resume on ear removal (`GlobalSystemMediaTransportControlsSessionManager`)
- [ ] Phase 3: KMDF L2CAP bridge driver + AAP (noise control, conversation awareness, exact battery)

## References

- LibrePods (AAP protocol reference): https://github.com/kavishdevar/librepods
- AirPodsDesktop (BLE parsing on Windows): https://github.com/SpriteOvO/AirPodsDesktop
- OpenPods (Android): https://github.com/adolfintel/OpenPods

Work from public documentation and your own captures; do not decompile
closed-source tools.

## License

MIT OR Apache-2.0.
