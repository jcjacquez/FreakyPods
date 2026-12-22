//! The battery popup: a small borderless window above the tray, drawn with
//! plain GDI (no extra UI toolkit). It shows the model name and one bar per
//! battery, and hides itself after a few seconds.

use std::time::{Duration, Instant};

use freakypods_core::aap::NoiseMode;
use freakypods_core::{Battery, PodsStatus};
use tao::dpi::{PhysicalPosition, PhysicalSize};
use tao::event_loop::EventLoopWindowTarget;
use tao::platform::windows::{WindowBuilderExtWindows, WindowExtWindows};
use tao::window::{Window, WindowBuilder};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, IsWindowVisible, SHOW_WINDOW_CMD, SPI_GETWORKAREA, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, ShowWindow, SystemParametersInfoW,
};
use windows::core::w;

/// Logical (96-DPI) size of the popup without the mode row.
const WIDTH: f64 = 300.0;
const HEIGHT: f64 = 168.0;
const MARGIN: f64 = 12.0;

/// The listening-mode buttons along the bottom.
const MODE_ROW_TOP: f32 = 166.0;
const MODE_ROW_HEIGHT: f32 = 32.0;
const MODE_ROW_LEFT: f32 = 14.0;
const MODE_ROW_RIGHT: f32 = 286.0;
const NOTE_HEIGHT: f32 = 24.0;

/// What the mode buttons show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModeControls {
    /// Modes this model supports; empty hides the row.
    pub available: Vec<NoiseMode>,
    pub current: Option<NoiseMode>,
    /// Set when the buttons cannot work, e.g. no driver. Greys them out.
    pub disabled_note: Option<String>,
}

/// What a click on the popup landed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Click {
    /// An enabled mode button.
    Mode(NoiseMode),
    /// The mode row, but nothing to do (disabled, or the current mode).
    Nothing,
    /// Anywhere else: dismisses the popup.
    Background,
}

/// How long the popup stays up after it is shown or the mouse leaves it.
pub const SHOW_FOR: Duration = Duration::from_secs(8);
const LINGER_AFTER_LEAVE: Duration = Duration::from_secs(3);

pub struct Popup {
    window: Window,
    status: Option<PodsStatus>,
    hide_at: Option<Instant>,
    hovered: bool,
    hidden_at: Option<Instant>,
    modes: ModeControls,
    /// Last cursor position over the popup, in logical pixels.
    cursor: Option<(f32, f32)>,
}

impl Popup {
    pub fn new<T: 'static>(target: &EventLoopWindowTarget<T>) -> Result<Popup, tao::error::OsError> {
        let window = WindowBuilder::new()
            .with_title("FreakyPods")
            .with_decorations(false)
            .with_resizable(false)
            .with_always_on_top(true)
            .with_visible(false)
            .with_skip_taskbar(true)
            .with_inner_size(tao::dpi::LogicalSize::new(WIDTH, HEIGHT))
            .build(target)?;

        let pref = DWMWCP_ROUND;
        // Rounded corners on Windows 11; silently ignored on Windows 10.
        let _ = unsafe {
            DwmSetWindowAttribute(
                hwnd(&window),
                DWMWA_WINDOW_CORNER_PREFERENCE,
                std::ptr::from_ref(&pref).cast(),
                std::mem::size_of_val(&pref) as u32,
            )
        };

        Ok(Popup {
            window,
            status: None,
            hide_at: None,
            hovered: false,
            hidden_at: None,
            modes: ModeControls::default(),
            cursor: None,
        })
    }

    fn shows_modes(&self) -> bool {
        self.status.is_some() && !self.modes.available.is_empty()
    }

    /// Logical height for the current content.
    fn height(&self) -> f64 {
        if !self.shows_modes() {
            return HEIGHT;
        }
        let note = if self.modes.disabled_note.is_some() { NOTE_HEIGHT } else { 0.0 };
        f64::from(MODE_ROW_TOP + MODE_ROW_HEIGHT + note + 14.0)
    }

    pub fn set_modes(&mut self, modes: ModeControls) {
        if self.modes == modes {
            return;
        }
        self.modes = modes;
        if self.is_visible() {
            self.place();
            self.window.request_redraw();
        }
    }

    /// Logical rectangles of the mode buttons: (mode, left, top, right, bottom).
    fn mode_buttons(&self) -> Vec<(NoiseMode, f32, f32, f32, f32)> {
        if !self.shows_modes() {
            return Vec::new();
        }
        let n = self.modes.available.len() as f32;
        let gap = 4.0;
        let w = (MODE_ROW_RIGHT - MODE_ROW_LEFT - gap * (n - 1.0)) / n;
        self.modes
            .available
            .iter()
            .enumerate()
            .map(|(i, &m)| {
                let l = MODE_ROW_LEFT + i as f32 * (w + gap);
                (m, l, MODE_ROW_TOP, l + w, MODE_ROW_TOP + MODE_ROW_HEIGHT)
            })
            .collect()
    }

    pub fn cursor_moved(&mut self, pos: PhysicalPosition<f64>) {
        let s = self.window.scale_factor();
        self.cursor = Some(((pos.x / s) as f32, (pos.y / s) as f32));
    }

    /// Cursor position now, in logical client pixels. Asks Windows rather
    /// than trusting the last move event, which never arrives if you click
    /// without moving after the popup appears under the pointer.
    fn cursor_now(&self) -> Option<(f32, f32)> {
        let mut p = POINT::default();
        let ok = unsafe { GetCursorPos(&mut p).is_ok() && ScreenToClient(hwnd(&self.window), &mut p).as_bool() };
        if !ok {
            return self.cursor;
        }
        let s = self.window.scale_factor() as f32;
        Some((p.x as f32 / s, p.y as f32 / s))
    }

    /// Where a left click landed.
    pub fn click(&self) -> Click {
        let Some((x, y)) = self.cursor_now() else { return Click::Background };
        for (m, l, t, r, b) in self.mode_buttons() {
            if x >= l && x < r && y >= t && y < b {
                return if self.modes.disabled_note.is_none() && self.modes.current != Some(m) {
                    Click::Mode(m)
                } else {
                    Click::Nothing
                };
            }
        }
        if self.shows_modes() && y >= MODE_ROW_TOP {
            return Click::Nothing; // the note under the buttons
        }
        Click::Background
    }

    /// A click counts as interaction: keep the popup up a little longer.
    pub fn touched(&mut self) {
        if !self.hovered {
            self.hide_at = Some(Instant::now() + LINGER_AFTER_LEAVE);
        }
    }

    pub fn window_id(&self) -> tao::window::WindowId {
        self.window.id()
    }

    /// Asks Windows directly: we show the window with `SW_SHOWNOACTIVATE`,
    /// which tao's own visibility flag does not see.
    pub fn is_visible(&self) -> bool {
        unsafe { IsWindowVisible(hwnd(&self.window)).as_bool() }
    }

    fn set_shown(&self, cmd: SHOW_WINDOW_CMD) {
        unsafe {
            let _ = ShowWindow(hwnd(&self.window), cmd);
        }
    }

    /// When the event loop should wake up to hide the popup.
    pub fn deadline(&self) -> Option<Instant> {
        self.hide_at
    }

    pub fn set_status(&mut self, status: Option<&PodsStatus>) {
        let had_modes = self.shows_modes();
        self.status = status.cloned();
        if self.is_visible() {
            if had_modes != self.shows_modes() {
                self.place();
            }
            self.window.request_redraw();
        }
    }

    /// Show without taking focus (lid opened): never steals your typing.
    pub fn show_passive(&mut self) {
        self.place();
        self.set_shown(SW_SHOWNOACTIVATE);
        self.window.request_redraw();
        self.hide_at = (!self.hovered).then(|| Instant::now() + SHOW_FOR);
    }

    /// Tray click: show and focus, or hide if it is already up.
    pub fn toggle_from_tray(&mut self) {
        // Clicking the tray icon first takes focus away from the popup, which
        // hides it; don't immediately show it again on the same click.
        let just_hidden = self.hidden_at.is_some_and(|t| t.elapsed() < Duration::from_millis(400));
        if self.is_visible() {
            self.hide();
        } else if !just_hidden {
            self.place();
            self.set_shown(SW_SHOW);
            self.window.set_focus();
            self.window.request_redraw();
            self.hide_at = Some(Instant::now() + SHOW_FOR);
        }
    }

    pub fn hide(&mut self) {
        if self.is_visible() {
            self.set_shown(SW_HIDE);
            self.hidden_at = Some(Instant::now());
        }
        self.hide_at = None;
    }

    /// Called when the deadline passes.
    pub fn tick(&mut self, now: Instant) {
        if self.hide_at.is_some_and(|t| now >= t) {
            self.hide();
        }
    }

    pub fn cursor_entered(&mut self) {
        self.hovered = true;
        self.hide_at = None;
    }

    pub fn cursor_left(&mut self) {
        self.hovered = false;
        if self.is_visible() {
            self.hide_at = Some(Instant::now() + LINGER_AFTER_LEAVE);
        }
    }

    /// Bottom-right of the work area (above the taskbar), like system flyouts.
    fn place(&self) {
        let mut work = RECT::default();
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some((&mut work as *mut RECT).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        };
        if ok.is_err() {
            return;
        }
        let s = self.window.scale_factor();
        let logical = tao::dpi::LogicalSize::new(WIDTH, self.height());
        self.window.set_inner_size(logical);
        let size: PhysicalSize<i32> = logical.to_physical(s);
        let m = (MARGIN * s) as i32;
        self.window.set_outer_position(PhysicalPosition::new(
            work.right - size.width - m,
            work.bottom - size.height - m,
        ));
    }

    /// Draw the whole popup. Call on `RedrawRequested`.
    pub fn paint(&self) {
        let size = self.window.inner_size();
        let s = self.window.scale_factor() as f32;
        let mut c = Canvas::begin(hwnd(&self.window), size.width as i32, size.height as i32);
        let px = |v: f32| (v * s).round() as i32;

        c.fill(0, 0, size.width as i32, size.height as i32, BG);

        let title = match &self.status {
            Some(st) => st.model.display_name(),
            None => "Looking for AirPods…".to_owned(),
        };
        c.text(&title, px(18.0), px(14.0), px(282.0), px(40.0), px(17.0), true, FG);

        let Some(st) = &self.status else {
            c.text(
                "Wear your AirPods or open the case near this PC.",
                px(18.0), px(56.0), px(282.0), px(80.0), px(13.0), false, DIM,
            );
            c.end();
            return;
        };

        let rows: Vec<(&str, Option<Battery>, bool)> = if st.model.is_single_battery() {
            vec![("Battery", st.left, false)]
        } else {
            vec![
                ("Left", st.left, st.left_in_ear),
                ("Right", st.right, st.right_in_ear),
                ("Case", st.case, false),
            ]
        };

        for (i, (label, battery, in_ear)) in rows.into_iter().enumerate() {
            let y = 50.0 + i as f32 * 36.0;
            c.text(label, px(18.0), px(y), px(80.0), px(y + 24.0), px(13.0), false, DIM);

            // Track, then fill.
            let (bx, bw, bh) = (80.0, 120.0, 8.0);
            let by = y + 8.0;
            c.round_rect(px(bx), px(by), px(bx + bw), px(by + bh), px(bh), TRACK);
            if let Some(b) = battery {
                let fill = bw * f32::from(b.percent.min(100)) / 100.0;
                if fill > 0.0 {
                    c.round_rect(px(bx), px(by), px(bx + fill.max(bh)), px(by + bh), px(bh), level_color(b));
                }
            }

            let value = match battery {
                None => "–".to_owned(),
                Some(b) => {
                    let mut v = format!("{}%", b.percent);
                    if b.charging {
                        v.push_str(" charging");
                    } else if in_ear {
                        v.push_str(" in ear");
                    }
                    v
                }
            };
            c.text(&value, px(210.0), px(y), px(296.0), px(y + 24.0), px(12.0), false, FG);
        }

        let disabled = self.modes.disabled_note.is_some();
        for (mode, l, t, r, b) in self.mode_buttons() {
            let selected = self.modes.current == Some(mode);
            let (bg, fg) = match (selected, disabled) {
                (true, false) => (ACCENT, rgb(255, 255, 255)),
                (true, true) => (rgb(50, 60, 80), DIM),
                (false, false) => (TRACK, FG),
                (false, true) => (rgb(44, 44, 48), rgb(110, 110, 116)),
            };
            c.round_rect(px(l), px(t), px(r), px(b), px(10.0), bg);
            c.text_centered(mode.short_label(), px(l), px(t), px(r), px(b), px(12.0), selected, fg);
        }
        if let (true, Some(note)) = (self.shows_modes(), &self.modes.disabled_note) {
            let t = MODE_ROW_TOP + MODE_ROW_HEIGHT + 4.0;
            c.text(note, px(18.0), px(t), px(282.0), px(t + NOTE_HEIGHT), px(11.0), false, DIM);
        }
        c.end();
    }
}

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

const BG: COLORREF = rgb(32, 32, 36);
const FG: COLORREF = rgb(240, 240, 240);
const DIM: COLORREF = rgb(160, 160, 168);
const TRACK: COLORREF = rgb(60, 60, 66);
const ACCENT: COLORREF = rgb(10, 120, 230);

fn level_color(b: Battery) -> COLORREF {
    match b.percent {
        _ if b.charging => rgb(70, 200, 90),
        0..=20 => rgb(230, 70, 60),
        21..=50 => rgb(240, 170, 40),
        _ => rgb(70, 200, 90),
    }
}

fn hwnd(window: &Window) -> HWND {
    HWND(window.hwnd() as *mut _)
}

/// Double-buffered GDI drawing: paint into a memory bitmap, then blit once,
/// so updates never flicker.
struct Canvas {
    hwnd: HWND,
    screen: HDC,
    mem: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    w: i32,
    h: i32,
}

impl Canvas {
    fn begin(hwnd: HWND, w: i32, h: i32) -> Canvas {
        unsafe {
            let screen = GetDC(Some(hwnd));
            let mem = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(mem, bitmap.into());
            SetBkMode(mem, TRANSPARENT);
            Canvas { hwnd, screen, mem, bitmap, old, w, h }
        }
    }

    fn fill(&mut self, l: i32, t: i32, r: i32, b: i32, color: COLORREF) {
        unsafe {
            let brush = CreateSolidBrush(color);
            FillRect(self.mem, &RECT { left: l, top: t, right: r, bottom: b }, brush);
            let _ = DeleteObject(brush.into());
        }
    }

    fn round_rect(&mut self, l: i32, t: i32, r: i32, b: i32, radius: i32, color: COLORREF) {
        unsafe {
            let brush = CreateSolidBrush(color);
            let old_brush = SelectObject(self.mem, brush.into());
            let old_pen = SelectObject(self.mem, GetStockObject(NULL_PEN));
            let _ = RoundRect(self.mem, l, t, r + 1, b + 1, radius, radius);
            SelectObject(self.mem, old_pen);
            SelectObject(self.mem, old_brush);
            let _ = DeleteObject(brush.into());
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, s: &str, l: i32, t: i32, r: i32, b: i32, height: i32, bold: bool, color: COLORREF) {
        self.text_aligned(s, l, t, r, b, height, bold, color, DT_LEFT);
    }

    #[allow(clippy::too_many_arguments)]
    fn text_centered(&mut self, s: &str, l: i32, t: i32, r: i32, b: i32, height: i32, bold: bool, color: COLORREF) {
        self.text_aligned(s, l, t, r, b, height, bold, color, DT_CENTER);
    }

    #[allow(clippy::too_many_arguments)]
    fn text_aligned(
        &mut self,
        s: &str,
        l: i32,
        t: i32,
        r: i32,
        b: i32,
        height: i32,
        bold: bool,
        color: COLORREF,
        align: DRAW_TEXT_FORMAT,
    ) {
        let mut wide: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let font = CreateFontW(
                -height,
                0,
                0,
                0,
                if bold { FW_SEMIBOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
                w!("Segoe UI"),
            );
            let old = SelectObject(self.mem, font.into());
            SetTextColor(self.mem, color);
            let mut rect = RECT { left: l, top: t, right: r, bottom: b };
            DrawTextW(
                self.mem,
                &mut wide,
                &mut rect,
                align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SelectObject(self.mem, old);
            let _ = DeleteObject(font.into());
        }
    }

    fn end(self) {
        unsafe {
            let _ = BitBlt(self.screen, 0, 0, self.w, self.h, Some(self.mem), 0, 0, SRCCOPY);
            SelectObject(self.mem, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.mem);
            ReleaseDC(Some(self.hwnd), self.screen);
        }
    }
}
