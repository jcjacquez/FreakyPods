//! FreakyPods tray app: shows AirPods battery from BLE advertisements.
//!
//! `freakypods --demo` replays a scripted sequence instead of scanning
//! (case opens, buds go in, battery drains, one bud comes out and goes back)
//! to test the popup, toasts and auto-pause. It pauses real media.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use freakypods::ble::{ScanEvent, Scanner};
use freakypods::keep_awake::KeepAwake;
use freakypods::link::{self, Link, LinkError, LinkEvent};
use freakypods::media::MediaController;
use freakypods::popup::{Click, ModeControls, Popup};
use freakypods::{driver, icon, instance, settings, startup, toast};
use freakypods_core::aap::{self, NoiseMode, Session};
use freakypods_core::tracker::TrackerConfig;
use freakypods_core::{
    Battery, EarSource, EarWatcher, LidWatcher, LowBatteryAlert, LowBatteryWatcher, Model, PodsStatus, Tracker,
    parse_proximity_pairing,
};
use tao::event::{ElementState, Event, MouseButton as WinMouseButton, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

enum AppEvent {
    Pods(PodsStatus, i16),
    ScannerStopped(String),
    Tick,
    Menu(MenuEvent),
    TrayLeftClick,
    /// The AAP channel opened, closed or received a packet.
    Link(LinkEvent),
    /// A newer copy of FreakyPods was started and takes over.
    Replaced,
}

struct Ui {
    tray: TrayIcon,
    title: MenuItem,
    left: MenuItem,
    right: MenuItem,
    case: MenuItem,
    noise: Submenu,
    modes: Vec<(NoiseMode, CheckMenuItem)>,
    conversation: CheckMenuItem,
    auto_pause: CheckMenuItem,
    low_latency: CheckMenuItem,
    startup: CheckMenuItem,
    open: MenuItem,
    quit: MenuItem,
}

impl Ui {
    fn new() -> Ui {
        let title = MenuItem::new("Looking for AirPods…", false, None);
        let left = MenuItem::new("Left: –", false, None);
        let right = MenuItem::new("Right: –", false, None);
        let case = MenuItem::new("Case: –", false, None);
        let modes: Vec<(NoiseMode, CheckMenuItem)> = NoiseMode::ALL
            .into_iter()
            .map(|m| (m, CheckMenuItem::new(m.label(), false, false, None)))
            .collect();
        let conversation = CheckMenuItem::new("Conversation awareness", false, false, None);
        let noise = Submenu::new("Noise control", false);
        for (_, item) in &modes {
            noise.append(item).expect("build noise menu");
        }
        noise.append(&PredefinedMenuItem::separator()).expect("build noise menu");
        noise.append(&conversation).expect("build noise menu");
        let auto_pause = CheckMenuItem::new(
            "Pause when a bud is taken out",
            true,
            settings::get_bool(settings::AUTO_PAUSE, true),
            None,
        );
        let low_latency = CheckMenuItem::new(
            "Low audio latency (uses more battery)",
            true,
            settings::get_bool(settings::LOW_LATENCY, false),
            None,
        );
        let startup = CheckMenuItem::new("Start with Windows", true, startup::is_enabled(), None);
        let open = MenuItem::new("Show battery", true, None);
        let quit = MenuItem::new("Quit FreakyPods", true, None);

        let menu = Menu::new();
        menu.append_items(&[
            &title,
            &PredefinedMenuItem::separator(),
            &left,
            &right,
            &case,
            &PredefinedMenuItem::separator(),
            &noise,
            &auto_pause,
            &low_latency,
            &startup,
            &open,
            &quit,
        ])
        .expect("build tray menu");

        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            // Left click opens the popup; right click opens the menu.
            .with_menu_on_left_click(false)
            .with_tooltip("FreakyPods: looking for AirPods")
            .with_icon(make_icon(None))
            .build()
            .expect("create tray icon");

        Ui { tray, title, left, right, case, noise, modes, conversation, auto_pause, low_latency, startup, open, quit }
    }

    /// Sync the Noise control submenu with what we know. Also undoes the
    /// tick a CheckMenuItem gives itself on click until the buds confirm.
    fn show_modes(&self, model: Option<Model>, session: &Session, link_error: Option<&LinkError>) {
        let available = model.map(Model::noise_modes).unwrap_or(&[]);
        let usable = link_error.is_none() && !available.is_empty();
        self.noise.set_text(match (link_error, model) {
            (Some(e), _) => format!("Noise control ({e})"),
            (None, Some(m)) if available.is_empty() => format!("Noise control (not on {})", m.display_name()),
            _ => "Noise control".to_owned(),
        });
        self.noise.set_enabled(usable);
        for (mode, item) in &self.modes {
            item.set_enabled(usable && available.contains(mode));
            item.set_checked(session.noise_mode == Some(*mode));
        }
        let ca = model.is_some_and(Model::has_conversation_awareness);
        self.conversation.set_enabled(usable && ca && session.conversation_awareness.is_some());
        self.conversation.set_checked(session.conversation_awareness == Some(true));
    }

    fn show(&self, status: Option<&PodsStatus>) {
        let Some(s) = status else {
            self.title.set_text("Looking for AirPods…");
            self.left.set_text("Left: –");
            self.right.set_text("Right: –");
            self.case.set_text("Case: –");
            let _ = self.tray.set_tooltip(Some("FreakyPods: looking for AirPods"));
            let _ = self.tray.set_icon(Some(make_icon(None)));
            return;
        };

        let name = s.model.display_name();
        self.title.set_text(&name);
        if s.model.is_single_battery() {
            self.left.set_text(format!("Battery: {}", fmt_battery(s.left, false)));
            self.right.set_text("");
            self.case.set_text("");
        } else {
            self.left.set_text(format!("Left: {}", fmt_battery(s.left, s.left_in_ear)));
            self.right.set_text(format!("Right: {}", fmt_battery(s.right, s.right_in_ear)));
            self.case.set_text(format!("Case: {}", fmt_battery(s.case, false)));
        }

        let tip = if s.model.is_single_battery() {
            format!("{name}\n{}", fmt_battery(s.left, false))
        } else {
            format!(
                "{name}\nL {}  R {}  Case {}",
                fmt_battery(s.left, false),
                fmt_battery(s.right, false),
                fmt_battery(s.case, false)
            )
        };
        let _ = self.tray.set_tooltip(Some(tip));
        let _ = self.tray.set_icon(Some(make_icon(s.lowest_bud())));
    }
}

fn fmt_battery(b: Option<Battery>, in_ear: bool) -> String {
    match b {
        None => "–".to_owned(),
        Some(b) => {
            let mut s = format!("{}%", b.percent);
            if b.charging {
                s.push_str(" ⚡");
            }
            if in_ear {
                s.push_str(" (in ear)");
            }
            s
        }
    }
}

fn make_icon(percent: Option<u8>) -> Icon {
    Icon::from_rgba(icon::battery_rgba(percent), icon::SIZE, icon::SIZE).expect("icon pixels")
}

fn low_battery_toast(status: &PodsStatus, alert: &LowBatteryAlert) {
    let title = format!("{} battery low", status.model.display_name());
    let body = if status.model.is_single_battery() {
        format!("{}% left.", alert.percent)
    } else {
        format!(
            "Left {} · Right {}. Put them in the case soon.",
            fmt_battery(status.left, false),
            fmt_battery(status.right, false)
        )
    };
    match toast::show(&title, &body) {
        Ok(()) => eprintln!("toast shown: {title}: {body}"),
        Err(e) => eprintln!("toast failed: {e}"),
    }
}

/// Wrap a proxy so it can live in the `Send + Sync` handlers tray-icon wants.
fn shared(proxy: EventLoopProxy<AppEvent>) -> Arc<Mutex<EventLoopProxy<AppEvent>>> {
    Arc::new(Mutex::new(proxy))
}

/// Scripted statuses for `--demo`: (seconds from start, status).
fn demo_script() -> Vec<(u64, PodsStatus)> {
    let b = |percent, charging| Some(Battery { percent, charging });
    let base = PodsStatus {
        model: Model::AirPodsPro3,
        left: b(90, true),
        right: b(90, true),
        case: b(80, false),
        left_in_ear: false,
        right_in_ear: false,
        lid_open: false,
        broadcaster_is_left: true,
        color: 0,
    };
    let worn = |l, r| PodsStatus {
        left: b(l, false),
        right: b(r, false),
        case: None,
        left_in_ear: true,
        right_in_ear: true,
        ..base.clone()
    };
    vec![
        (1, base.clone()),
        (2, PodsStatus { lid_open: true, ..base.clone() }), // popup
        (10, worn(60, 50)),
        (13, worn(30, 40)),
        (16, worn(20, 30)), // toast: 20 %
        (22, worn(10, 20)), // toast: 10 %
        (26, PodsStatus { left_in_ear: false, ..worn(10, 20) }), // pauses media
        (31, worn(10, 20)),
        (33, worn(10, 20)), // resumes it
    ]
}

fn mode_controls(status: Option<&PodsStatus>, session: &Session, link_error: Option<&LinkError>) -> ModeControls {
    let available = status.map(|s| s.model.noise_modes().to_vec()).unwrap_or_default();
    ModeControls {
        available,
        current: session.noise_mode,
        disabled_note: link_error.map(|e| match e {
            LinkError::DriverMissing => "Mode control needs the FreakyPods driver.".to_owned(),
            LinkError::NotConnected => "Connect the AirPods to this PC to change modes.".to_owned(),
            other => format!("Mode control unavailable: {other}"),
        }),
    }
}

/// Push the current noise-control state to both the menu and the popup.
fn refresh_modes(
    ui: Option<&Ui>,
    popup: Option<&mut Popup>,
    status: Option<&PodsStatus>,
    session: &Session,
    link: &Result<Box<dyn Link>, LinkError>,
) {
    let error = link.as_ref().err();
    if let Some(ui) = ui {
        ui.show_modes(status.map(|s| s.model), session, error);
    }
    if let Some(p) = popup {
        p.set_modes(mode_controls(status, session, error));
    }
}

/// Buds in ear: from the AirPods themselves if connected, else broadcasts.
fn ear_reading(tracker: &Tracker, session: &Session) -> Option<(EarSource, u8)> {
    if let Some(worn) = session.worn() {
        return Some((EarSource::Channel, worn));
    }
    let s = tracker.current()?;
    Some((EarSource::Broadcast, u8::from(s.left_in_ear) + u8::from(s.right_in_ear)))
}

fn send(link: &mut Result<Box<dyn Link>, LinkError>, packet: &[u8]) {
    if let Ok(l) = link {
        if let Err(e) = l.send(packet) {
            eprintln!("AAP send failed: {e}");
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let demo = args.iter().any(|a| a == "--demo");
    // `--demo --no-link` shows what users without the driver see.
    let demo_link = demo && !args.iter().any(|a| a == "--no-link");
    let event_loop = EventLoopBuilder::<AppEvent>::with_user_event().build();

    // Before touching the driver: only one copy can use it. The demo uses
    // nothing shared, so it may run next to the real thing.
    if !demo {
        let proxy = event_loop.create_proxy();
        match instance::take_over(move || {
            let _ = proxy.send_event(AppEvent::Replaced);
        }) {
            Ok(true) => {}
            Ok(false) => eprintln!("another FreakyPods is running and did not close"),
            Err(e) => eprintln!("could not check for another FreakyPods: {e}"),
        }
    }

    let proxy = event_loop.create_proxy();
    let on_event: link::OnEvent = Box::new(move |event| {
        let _ = proxy.send_event(AppEvent::Link(event));
    });
    let mut link = if demo_link {
        link::SimulatedLink::connect(on_event)
    } else {
        if !demo {
            driver::start(on_event);
        }
        // Until the driver thread reports otherwise.
        Err(LinkError::DriverMissing)
    };
    let mut session = Session::default();

    match toast::register().and_then(|()| toast::setting()) {
        Ok(setting) => eprintln!("notifications: {setting:?}"),
        Err(e) => eprintln!("could not register for notifications: {e}"),
    }

    let proxy = shared(event_loop.create_proxy());
    MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
        if let Ok(p) = proxy.lock() {
            let _ = p.send_event(AppEvent::Menu(e));
        }
    })));

    let proxy = shared(event_loop.create_proxy());
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
            if let Ok(p) = proxy.lock() {
                let _ = p.send_event(AppEvent::TrayLeftClick);
            }
        }
    }));

    let proxy = event_loop.create_proxy();
    let scanner = if demo {
        std::thread::spawn(move || {
            let start = Instant::now();
            for (at, status) in demo_script() {
                std::thread::sleep(Duration::from_secs(at).saturating_sub(start.elapsed()));
                if proxy.send_event(AppEvent::Pods(status, -40)).is_err() {
                    return;
                }
            }
        });
        None
    } else {
        Some(Scanner::start(move |event| match event {
            ScanEvent::Advert(ad) => {
                if let Ok(status) = parse_proximity_pairing(&ad.data) {
                    let _ = proxy.send_event(AppEvent::Pods(status, ad.rssi));
                }
            }
            ScanEvent::Stopped(reason) => {
                let _ = proxy.send_event(AppEvent::ScannerStopped(reason));
            }
        }))
    };

    // Expire AirPods that went out of range or back in the closed case.
    let proxy = event_loop.create_proxy();
    std::thread::spawn(move || {
        while proxy.send_event(AppEvent::Tick).is_ok() {
            std::thread::sleep(Duration::from_secs(5));
        }
    });

    let mut tracker = Tracker::new(TrackerConfig {
        // The demo's statuses stop arriving after the script ends.
        stale_after: if demo { Duration::from_secs(3600) } else { TrackerConfig::default().stale_after },
        ..TrackerConfig::default()
    });
    let mut lid = LidWatcher::default();
    let mut low = LowBatteryWatcher::default();
    let mut ear = EarWatcher::default();
    let media = MediaController::start();
    let keep_awake = KeepAwake::start(settings::get_bool(settings::LOW_LATENCY, false));
    let mut ui: Option<Ui> = None;
    let mut popup: Option<Popup> = None;
    let mut scanner = scanner;
    // What the UI shows now: broadcasts and channel reports combined.
    let mut shown: Option<PodsStatus> = None;

    event_loop.run(move |event, target, control_flow| {
        // Whether this event may have changed the AirPods' status.
        let mut news = false;
        match event {
            // Build the tray once the loop is running (required on macOS,
            // harmless on Windows, keeps the code portable).
            Event::NewEvents(StartCause::Init) => {
                let built = Ui::new();
                if let Some(Err(e)) = &scanner {
                    built.title.set_text(format!("Bluetooth unavailable: {e}"));
                }
                ui = Some(built);
                match Popup::new(target) {
                    Ok(p) => popup = Some(p),
                    Err(e) => eprintln!("could not create popup: {e}"),
                }
                refresh_modes(ui.as_ref(), popup.as_mut(), shown.as_ref(), &session, &link);
            }
            Event::UserEvent(AppEvent::Link(LinkEvent::Up { link: l, model })) => {
                eprintln!("AAP: connected");
                link = Ok(l);
                session = Session::new(model);
                news = true;
                refresh_modes(ui.as_ref(), popup.as_mut(), shown.as_ref(), &session, &link);
            }
            Event::UserEvent(AppEvent::Link(LinkEvent::Down(e))) => {
                eprintln!("AAP: {e}");
                // Dropping the old link closes our end of the channel.
                link = Err(e);
                session = Session::default();
                news = true;
                refresh_modes(ui.as_ref(), popup.as_mut(), shown.as_ref(), &session, &link);
            }
            Event::UserEvent(AppEvent::Link(LinkEvent::Packet(packet))) => {
                let (msg, changed) = session.on_packet(&packet);
                news = matches!(msg, Some(aap::Message::Battery(_) | aap::Message::EarDetection { .. }));
                match &msg {
                    // The contents can include serial numbers and Bluetooth
                    // addresses, and logs get pasted into bug reports.
                    Some(aap::Message::Other { opcode, payload }) => {
                        eprintln!("AAP <- opcode {opcode:#04x}, {} bytes", payload.len());
                    }
                    Some(m) => eprintln!("AAP <- {m:?}"),
                    None => eprintln!("AAP <- unreadable packet, {} bytes", packet.len()),
                }
                if changed {
                    refresh_modes(ui.as_ref(), popup.as_mut(), shown.as_ref(), &session, &link);
                }
            }
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => {
                if let Some(p) = &mut popup {
                    p.tick(Instant::now());
                }
                news = true; // a bud may have settled back in
            }
            Event::UserEvent(AppEvent::Pods(status, rssi)) => {
                tracker.observe(status, rssi, Instant::now());
                // Every advertisement, not just changes: resuming is timed.
                news = true;
            }
            Event::UserEvent(AppEvent::Tick) => {
                news = tracker.expire(Instant::now());
            }
            Event::UserEvent(AppEvent::ScannerStopped(reason)) => {
                if let Some(ui) = &ui {
                    ui.show(None);
                    ui.title.set_text(format!("Bluetooth scan stopped: {reason}"));
                }
            }
            Event::UserEvent(AppEvent::Replaced) => {
                eprintln!("a newer FreakyPods was started, quitting");
                scanner.take();
                popup.take();
                ui.take(); // removes the tray icon
                *control_flow = ControlFlow::Exit;
                return;
            }
            Event::UserEvent(AppEvent::TrayLeftClick) => {
                if let Some(p) = &mut popup {
                    p.toggle_from_tray();
                }
            }
            Event::UserEvent(AppEvent::Menu(e)) => {
                if let Some(u) = &ui {
                    if e.id == *u.open.id() {
                        if let Some(p) = &mut popup {
                            p.hide();
                            p.toggle_from_tray();
                        }
                    } else if e.id == *u.quit.id() {
                        scanner.take();
                        popup.take();
                        ui.take();
                        *control_flow = ControlFlow::Exit;
                        return;
                    } else if let Some((mode, _)) = u.modes.iter().find(|(_, item)| e.id == *item.id()) {
                        send(&mut link, &aap::set_noise_mode(*mode));
                    } else if e.id == *u.auto_pause.id() {
                        // Windows has already flipped the check mark.
                        if let Err(e) = settings::set_bool(settings::AUTO_PAUSE, u.auto_pause.is_checked()) {
                            eprintln!("could not save setting: {e}");
                        }
                    } else if e.id == *u.low_latency.id() {
                        let on = u.low_latency.is_checked();
                        keep_awake.set(on);
                        if let Err(e) = settings::set_bool(settings::LOW_LATENCY, on) {
                            eprintln!("could not save setting: {e}");
                        }
                    } else if e.id == *u.startup.id() {
                        if let Err(e) = startup::set_enabled(u.startup.is_checked()) {
                            eprintln!("could not change startup: {e}");
                        }
                        // Show what Windows will really do.
                        u.startup.set_checked(startup::is_enabled());
                    } else if e.id == *u.conversation.id() {
                        let on = session.conversation_awareness != Some(true);
                        send(&mut link, &aap::set_conversation_awareness(on));
                    }
                    // Check marks follow what the buds confirm, not the click.
                    refresh_modes(ui.as_ref(), popup.as_mut(), shown.as_ref(), &session, &link);
                }
            }
            Event::RedrawRequested(id) => {
                if let Some(p) = popup.as_ref().filter(|p| p.window_id() == id) {
                    p.paint();
                }
            }
            Event::WindowEvent { window_id, event, .. } => {
                if let Some(p) = popup.as_mut().filter(|p| p.window_id() == window_id) {
                    match event {
                        WindowEvent::Focused(false) => p.hide(),
                        WindowEvent::CursorMoved { position, .. } => p.cursor_moved(position),
                        WindowEvent::MouseInput { state: ElementState::Released, button: WinMouseButton::Left, .. } => {
                            match p.click() {
                                Click::Mode(mode) => {
                                    p.touched();
                                    send(&mut link, &aap::set_noise_mode(mode));
                                }
                                Click::Nothing => p.touched(),
                                Click::Background => p.hide(),
                            }
                        }
                        WindowEvent::CursorEntered { .. } => p.cursor_entered(),
                        WindowEvent::CursorLeft { .. } => p.cursor_left(),
                        // Never let Alt+F4 destroy the popup; just hide it.
                        WindowEvent::CloseRequested => p.hide(),
                        _ => {}
                    }
                }
            }
            _ => {}
        }

        if news {
            if let Some(action) = ear.update(ear_reading(&tracker, &session), Instant::now()) {
                if ui.as_ref().is_some_and(|ui| ui.auto_pause.is_checked()) {
                    media.send(action);
                }
            }
            let status = session.status(tracker.current());
            let same = match (&status, &shown) {
                (Some(a), Some(b)) => a.looks_like(b),
                (None, None) => true,
                _ => false,
            };
            if !same {
                shown = status;
                let status = shown.as_ref();
                if let Some(ui) = &ui {
                    ui.show(status);
                }
                let opened = lid.update(status);
                if let Some(p) = &mut popup {
                    p.set_status(status);
                    if opened {
                        p.show_passive();
                    }
                }
                if let (Some(s), Some(alert)) = (status, low.update(status)) {
                    low_battery_toast(s, &alert);
                }
                refresh_modes(ui.as_ref(), popup.as_mut(), status, &session, &link);
            }
        }

        let deadline = [popup.as_ref().and_then(Popup::deadline), ear.deadline()].into_iter().flatten().min();
        *control_flow = match deadline {
            Some(t) => ControlFlow::WaitUntil(t),
            None => ControlFlow::Wait,
        };
    });
}
