# FreakyPods

Open-source AirPods companion for Windows. Phase 1: battery levels in the
system tray, read from Bluetooth LE advertisements. No driver, no pairing
changes, nothing sent to the buds.

*Not affiliated with Apple. "AirPods" is a trademark of Apple Inc. and is used
here only to say which devices this works with.*

## Run

```powershell
cargo run --release --bin freakypods        # tray app
cargo run --bin freakypods -- --demo        # scripted popup, toasts and simulated noise control
cargo run --bin freakypods -- --demo --no-link   # same, as seen without the driver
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
| `crates/core/src/aap.rs` | AAP packets (noise mode, conversation awareness, battery, ear detection), session state, simulated AirPods. Unit-tested. |
| `crates/app/src/link.rs` | AAP transport: driver connection (stub until the driver exists) and the simulator |
| `crates/core/src/ear.rs` | When removing or returning a bud should pause or resume. Unit-tested. |
| `crates/app/src/media.rs` | Pauses and resumes Windows media sessions |
| `crates/app/src/settings.rs` | Saved settings (registry, per user) |
| `crates/core/src/alerts.rs` | When to pop up (lid opened) and when to warn (20 %, then 10 %). Unit-tested. |
| `crates/app/src/main.rs` | Tray icon + menu (tao + tray-icon), event loop, `--demo` |
| `crates/app/src/popup.rs` | Battery popup window, drawn with GDI |
| `crates/app/src/toast.rs` | Windows toast notifications (per-user AUMID registration) |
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

## Popup and notifications

- **Left-click** the tray icon to show or hide the popup; right-click for the menu.
- The popup also appears, without taking focus, when you **open the case** with
  the buds inside. It hides after 8 s, or 3 s after the mouse leaves it.
- A **toast** warns when the lowest bud that is not charging reaches 20 %, and
  again at 10 %. It re-arms after charging or recovering 10 points.
- Toasts need an AppUserModelID: FreakyPods writes one per-user under
  `HKCU\Software\Classes\AppUserModelId\FreakyPods.FreakyPods` (no admin).
  If toasts never appear, check Settings → System → Notifications → FreakyPods.

## Auto-pause

Taking a bud out pauses whatever is playing; putting one back in resumes it.

- Only when Windows' default output is headphones or a headset, so buds playing
  from your phone do not pause the PC's speakers.
- Resumes only what FreakyPods paused, after the bud has been in for a second,
  and only within 5 minutes.
- Works with apps that show up in the Windows media flyout (browsers, Spotify...).
  Games and apps without media controls are not paused.
- Turn it off with **Pause when a bud is taken out** in the tray menu. The
  choice is saved under `HKCU\Software\FreakyPods`.

`--demo` takes a bud out at 26 s and puts it back at 31 s, and pauses real media.

## Noise control

The tray menu has a **Noise control** submenu (Off, Noise Cancellation,
Transparency, Adaptive, plus Conversation awareness), and the popup has a row
of mode buttons. Only the modes your model supports are offered. Check marks
follow what the AirPods confirm, not the click.

Mode changes travel over AAP on an L2CAP channel (PSM `0x1001`). Windows gives
apps no L2CAP API, so this needs a kernel driver, the same approach MagicPods
takes with its signed MagicAAP driver. **The FreakyPods driver is not written
yet**, so in a normal run the controls are shown greyed out with a note.
`--demo` swaps in simulated AirPods that answer like real ones.

Packet layouts follow the reverse-engineering notes in LibrePods'
`docs/AAP Definitions.md` (GPL-3.0 project; FreakyPods implements the
documented byte layouts independently and copies no code).

## Roadmap

- [x] Phase 1: BLE battery tray
- [x] Battery popup (tray left-click, or when the case lid opens) and low-battery toasts
- [ ] Start with Windows, settings (pin model, RSSI, toast levels), app icon for toasts
- [x] Phase 2: auto pause/resume on ear removal
- [x] AAP protocol and noise-control UI (works with `--demo`)
- [ ] KMDF L2CAP bridge driver, so the controls work on real AirPods (needs test-signing to develop, attestation signing to ship)
- [ ] Use AAP's exact 1 % battery and ear detection once connected

## References

- LibrePods (AAP protocol reference): https://github.com/kavishdevar/librepods
- AirPodsDesktop (BLE parsing on Windows): https://github.com/SpriteOvO/AirPodsDesktop
- OpenPods (Android): https://github.com/adolfintel/OpenPods

Work from public documentation and your own captures; do not decompile
closed-source tools.

## License

MIT OR Apache-2.0.
