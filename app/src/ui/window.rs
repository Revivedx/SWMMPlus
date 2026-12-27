//! The window's size and place, kept in ui.json from one start to the next (#36).
//!
//! On Windows the place is kept too, in pixels. Elsewhere only the size is, and the window opens in the middle of the
//! screen: Wayland doesn't say where a window is, and nothing there tells whether a place is still on a screen.

use serde::{Deserialize, Serialize};
use swmm_widgets::egui::{self, ViewportCommand};

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowState {
    /// Left, top, width and height of the window when it is neither maximized nor in fullscreen: pixels of the whole
    /// desktop on Windows, points elsewhere (with 0, 0 for the place).
    normal: Option<[i32; 4]>,
    maximized: bool,
    fullscreen: bool,
}

/// `rect` moved and cut to fit in `area` (left, top, right, bottom). None if it is too small to be a window's.
fn fit(rect: [i32; 4], area: [i32; 4]) -> Option<[i32; 4]> {
    let [x, y, w, h] = rect;
    let (aw, ah) = (area[2].checked_sub(area[0])?, area[3].checked_sub(area[1])?);
    if w < 200 || h < 200 || aw < 200 || ah < 200 {
        return None;
    }
    let (w, h) = (w.min(aw), h.min(ah));
    Some([x.clamp(area[0], area[2] - w), y.clamp(area[1], area[3] - h), w, h])
}

/// The window as `track` last saw it, for `save_tracked`.
#[cfg(windows)]
static TRACKED: parking_lot::Mutex<Option<WindowState>> = parking_lot::Mutex::new(None);

/// Puts it in ui.json when SWMM+ is closed from the taskbar while minimized, which ends it without `on_exit`.
#[cfg(windows)]
pub fn save_tracked(ui_json: &std::path::Path) {
    let Some(window) = TRACKED.try_lock().and_then(|w| *w) else { return };
    let mut ui = std::fs::read_to_string(ui_json)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    if let (Some(ui), Ok(window)) = (ui.as_object_mut(), serde_json::to_value(window)) {
        ui.insert("window".into(), window);
    }
    if let Ok(text) = serde_json::to_string_pretty(&ui) {
        std::fs::write(ui_json, text).unwrap_or(());
    }
}

impl WindowState {
    /// Notes how the window is now. Called each frame that isn't minimized.
    pub fn track(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let (maximized, fullscreen) =
            ctx.input(|i| (i.viewport().maximized.unwrap_or(false), i.viewport().fullscreen.unwrap_or(false)));
        if !maximized && !fullscreen {
            if let Some(rect) = current_rect(ctx, frame) {
                self.normal = Some(rect);
            }
        }
        // (fullscreen covers the window without ending its maximized state)
        self.maximized = maximized;
        self.fullscreen = fullscreen;
        #[cfg(windows)]
        {
            *TRACKED.lock() = Some(*self);
        }
    }

    /// The size to create the window with, in points. On Windows `restore` sets it, in pixels.
    pub fn initial_size(&self, default: egui::Vec2, min: egui::Vec2) -> egui::Vec2 {
        match self.normal.filter(|_| !cfg!(windows)).and_then(|r| fit(r, [0, 0, 16_000, 16_000])) {
            Some([_, _, w, h]) => egui::vec2(w as f32, h as f32).max(min),
            None => default,
        }
    }

    /// Puts the new window as it was, before it is shown. If its screen is gone it stays in the middle of the main one.
    pub fn restore(&self, cc: &eframe::CreationContext) {
        #[cfg(windows)]
        if let (Some(rect), Some(hwnd)) = (self.normal, win::handle(cc)) {
            if let Some(rect) = win::work_area(rect).and_then(|area| fit(rect, area)) {
                win::place(hwnd, rect);
            }
        }
        if self.maximized {
            cc.egui_ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
        }
        if self.fullscreen {
            cc.egui_ctx.send_viewport_cmd(ViewportCommand::Fullscreen(true));
        }
    }
}

#[cfg(windows)]
fn current_rect(_: &egui::Context, frame: &eframe::Frame) -> Option<[i32; 4]> {
    win::rect(win::handle(frame)?)
}

#[cfg(not(windows))]
fn current_rect(ctx: &egui::Context, _: &eframe::Frame) -> Option<[i32; 4]> {
    // (without SWMM+'s own zoom, which isn't set yet when the window is made)
    let size = ctx.screen_rect().size() * ctx.zoom_factor();
    Some([0, 0, size.x.round() as i32, size.y.round() as i32])
}

#[cfg(windows)]
mod win {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use super::super::chrome::{GetMonitorInfoW, GetWindowRect, IsIconic, IsZoomed, MonitorInfo, WinRect};

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetWindowPos(hwnd: isize, after: isize, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32;
        fn MonitorFromRect(rect: *const WinRect, flags: u32) -> isize;
    }

    pub fn handle(window: &impl HasWindowHandle) -> Option<isize> {
        match window.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
            _ => None,
        }
    }

    /// Left, top, width and height; None while it is maximized or minimized (egui may know of it a frame later).
    pub fn rect(hwnd: isize) -> Option<[i32; 4]> {
        let mut r = WinRect::default();
        let ok = unsafe { IsZoomed(hwnd) == 0 && IsIconic(hwnd) == 0 && GetWindowRect(hwnd, &mut r) != 0 };
        ok.then(|| [r.left, r.top, r.right - r.left, r.bottom - r.top])
    }

    /// The screen a window there would be on, without the taskbar. None if it would be on none.
    pub fn work_area([x, y, w, h]: [i32; 4]) -> Option<[i32; 4]> {
        const DEFAULT_TO_NULL: u32 = 0;
        let rect = WinRect { left: x, top: y, right: x.checked_add(w)?, bottom: y.checked_add(h)? };
        let mut info = MonitorInfo::default();
        info.size = size_of::<MonitorInfo>() as u32;
        let monitor = unsafe { MonitorFromRect(&rect, DEFAULT_TO_NULL) };
        let known = monitor != 0 && unsafe { GetMonitorInfoW(monitor, &mut info) } != 0;
        known.then(|| [info.work.left, info.work.top, info.work.right, info.work.bottom])
    }

    pub fn place(hwnd: isize, [x, y, w, h]: [i32; 4]) {
        const NOZORDER_NOACTIVATE: u32 = 0x4 | 0x10;
        // Twice: moved to a screen with another scale, the window changes its size by itself the first time.
        for _ in 0..2 {
            unsafe { SetWindowPos(hwnd, 0, x, y, w, h, NOZORDER_NOACTIVATE) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: [i32; 4] = [0, 0, 1920, 1040];

    #[test]
    fn a_window_that_fits_stays_as_it_was() {
        assert_eq!(fit([100, 50, 1400, 900], SCREEN), Some([100, 50, 1400, 900]));
        // a second screen on the left of the main one
        assert_eq!(fit([-1800, 20, 1200, 700], [-1920, 0, 0, 1080]), Some([-1800, 20, 1200, 700]));
    }

    #[test]
    fn a_window_too_big_or_partly_outside_comes_back_in() {
        assert_eq!(fit([200, 100, 2500, 1500], SCREEN), Some([0, 0, 1920, 1040]));
        assert_eq!(fit([1500, 900, 1180, 740], SCREEN), Some([740, 300, 1180, 740]));
        assert_eq!(fit([-300, -40, 1180, 740], SCREEN), Some([0, 0, 1180, 740]));
    }

    #[test]
    fn nonsense_is_left_out() {
        assert_eq!(fit([0, 0, 0, 0], SCREEN), None);
        assert_eq!(fit([0, 0, -5, 700], SCREEN), None);
        assert_eq!(fit([0, 0, 1180, 740], [0, 0, 0, 0]), None);
    }

    #[test]
    fn an_older_ui_json_has_no_window() {
        assert_eq!(serde_json::from_str::<WindowState>("{}").unwrap(), WindowState::default());
    }
}
