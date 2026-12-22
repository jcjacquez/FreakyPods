//! FreakyPods tray app: shows AirPods battery from BLE advertisements.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::time::{Duration, Instant};

use freakypods::ble::{ScanEvent, Scanner};
use freakypods::icon;
use freakypods_core::tracker::TrackerConfig;
use freakypods_core::{Battery, PodsStatus, Tracker, parse_proximity_pairing};
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

#[derive(Debug)]
enum AppEvent {
    Pods(PodsStatus, i16),
    ScannerStopped(String),
    Tick,
    Menu(MenuEvent),
}

struct Ui {
    tray: TrayIcon,
    title: MenuItem,
    left: MenuItem,
    right: MenuItem,
    case: MenuItem,
    quit: MenuItem,
}

impl Ui {
    fn new() -> Ui {
        let title = MenuItem::new("Looking for AirPods…", false, None);
        let left = MenuItem::new("Left: –", false, None);
        let right = MenuItem::new("Right: –", false, None);
        let case = MenuItem::new("Case: –", false, None);
        let quit = MenuItem::new("Quit FreakyPods", true, None);

        let menu = Menu::new();
        menu.append_items(&[
            &title,
            &PredefinedMenuItem::separator(),
            &left,
            &right,
            &case,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .expect("build tray menu");

        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("FreakyPods: looking for AirPods")
            .with_icon(make_icon(None))
            .build()
            .expect("create tray icon");

        Ui { tray, title, left, right, case, quit }
    }

    fn show(&self, status: Option<&PodsStatus>) {
        let Some(s) = status else {
            self.title.set_text("Looking for AirPods…");
            for item in [&self.left, &self.right, &self.case] {
                item.set_text(format!("{}: –", label_of(item)));
            }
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

fn label_of(item: &MenuItem) -> String {
    item.text().split(':').next().unwrap_or_default().to_owned()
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

fn main() {
    let event_loop = EventLoopBuilder::<AppEvent>::with_user_event().build();

    let proxy = event_loop.create_proxy();
    let proxy = std::sync::Mutex::new(proxy);
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
        if let Ok(p) = proxy.lock() {
            let _ = p.send_event(AppEvent::Menu(e));
        }
    })));

    let proxy = event_loop.create_proxy();
    let scanner = Scanner::start(move |event| match event {
        ScanEvent::Advert(ad) => {
            if let Ok(status) = parse_proximity_pairing(&ad.data) {
                let _ = proxy.send_event(AppEvent::Pods(status, ad.rssi));
            }
        }
        ScanEvent::Stopped(reason) => {
            let _ = proxy.send_event(AppEvent::ScannerStopped(reason));
        }
    });

    // Expire AirPods that went out of range or back in the closed case.
    let proxy = event_loop.create_proxy();
    std::thread::spawn(move || {
        while proxy.send_event(AppEvent::Tick).is_ok() {
            std::thread::sleep(Duration::from_secs(5));
        }
    });

    let mut tracker = Tracker::new(TrackerConfig::default());
    let mut ui: Option<Ui> = None;
    let mut scanner = Some(scanner);

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            // Build the tray once the loop is running (required on macOS,
            // harmless on Windows, keeps the code portable).
            Event::NewEvents(StartCause::Init) => {
                let built = Ui::new();
                if let Some(Err(e)) = &scanner {
                    built.title.set_text(format!("Bluetooth unavailable: {e}"));
                }
                ui = Some(built);
            }
            Event::UserEvent(AppEvent::Pods(status, rssi)) => {
                if tracker.observe(status, rssi, Instant::now()) {
                    if let Some(ui) = &ui {
                        ui.show(tracker.current());
                    }
                }
            }
            Event::UserEvent(AppEvent::Tick) => {
                if tracker.expire(Instant::now()) {
                    if let Some(ui) = &ui {
                        ui.show(None);
                    }
                }
            }
            Event::UserEvent(AppEvent::ScannerStopped(reason)) => {
                if let Some(ui) = &ui {
                    ui.show(None);
                    ui.title.set_text(format!("Bluetooth scan stopped: {reason}"));
                }
            }
            Event::UserEvent(AppEvent::Menu(e)) => {
                if ui.as_ref().is_some_and(|ui| e.id == *ui.quit.id()) {
                    scanner.take();
                    ui.take();
                    *control_flow = ControlFlow::Exit;
                }
            }
            _ => {}
        }
    });
}
