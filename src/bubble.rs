// Floating "read aloud" button shown next to a text selection in any application.
// It is a layered, non-activating window so the source app keeps focus and selection.
use crate::native::Point;
use std::{cell::Cell, sync::OnceLock};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::w,
};

const DIAMETER: f32 = 30.0;
const SHADOW: f32 = 5.0;
const HIDE_TIMER: usize = 1;
const WM_MOUSELEAVE: u32 = 0x02a3;
const HIDE_AFTER_MS: u32 = 5000;
const BLUE: [f32; 3] = [0x2f as f32, 0x6b as f32, 0xff as f32];
const WHITE: [f32; 3] = [255.0, 255.0, 255.0];
const BORDER: [f32; 3] = [0xc9 as f32, 0xd7 as f32, 0xee as f32];

static ON_CLICK: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
thread_local! {
    static HOVER: Cell<bool> = const { Cell::new(false) };
    /// Clicked and waiting for speech to start: stays visible and ignores clicks.
    static BUSY: Cell<bool> = const { Cell::new(false) };
    static ORIGIN: Cell<(i32, i32, i32)> = const { Cell::new((0, 0, 0)) };
}

pub struct Bubble {
    hwnd: HWND,
    anchor: Point,
}

impl Bubble {
    pub fn new(on_click: impl Fn() + Send + Sync + 'static) -> anyhow::Result<Self> {
        let _ = ON_CLICK.set(Box::new(on_click));
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_HAND)?,
                lpszClassName: w!("TouchDict.SpeakBubble"),
                ..Default::default()
            };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("TouchDict.SpeakBubble"),
                w!("TouchDict 朗读"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance),
                None,
            )?;
            Ok(Self {
                hwnd,
                anchor: Point::default(),
            })
        }
    }
    /// The point where the selection ended; used to read the selection back.
    pub fn anchor(&self) -> Point {
        self.anchor
    }
    pub fn visible(&self) -> bool {
        crate::native::BUBBLE_VISIBLE.load(std::sync::atomic::Ordering::Relaxed)
    }
    pub fn contains(&self, point: Point) -> bool {
        let mut rect = RECT::default();
        self.visible()
            && unsafe { GetWindowRect(self.hwnd, &mut rect) }.is_ok()
            && point.x >= rect.left
            && point.x < rect.right
            && point.y >= rect.top
            && point.y < rect.bottom
    }
    pub fn show(&mut self, anchor: Point) {
        self.anchor = anchor;
        let scale = unsafe {
            let monitor = MonitorFromPoint(
                POINT {
                    x: anchor.x,
                    y: anchor.y,
                },
                MONITOR_DEFAULTTONEAREST,
            );
            let (mut x, mut y) = (96, 96);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y);
            x as f32 / 96.0
        };
        let size = ((DIAMETER + SHADOW * 2.0) * scale).round() as i32;
        // Below and to the right of the selection end, kept inside the work area.
        let mut x = anchor.x + (8.0 * scale) as i32;
        let mut y = anchor.y + (10.0 * scale) as i32;
        if let Some(area) = crate::native::work_area(anchor) {
            if x + size > area.right {
                x = anchor.x - size - (8.0 * scale) as i32;
            }
            if y + size > area.bottom {
                y = anchor.y - size - (14.0 * scale) as i32;
            }
            x = x.clamp(area.left, (area.right - size).max(area.left));
            y = y.clamp(area.top, (area.bottom - size).max(area.top));
        }
        ORIGIN.set((x, y, size));
        HOVER.set(false);
        BUSY.set(false);
        crate::native::BUBBLE_VISIBLE.store(true, std::sync::atomic::Ordering::Relaxed);
        unsafe {
            paint(self.hwnd);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                size,
                size,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            SetTimer(Some(self.hwnd), HIDE_TIMER, HIDE_AFTER_MS, None);
        }
    }
    /// Keeps the button on screen (no auto-hide) until `hide`, e.g. while a
    /// long selection is being synthesized.
    pub fn hold(&self) {
        if self.visible() {
            BUSY.set(true);
            unsafe {
                let _ = KillTimer(Some(self.hwnd), HIDE_TIMER);
            }
        }
    }
    pub fn held(&self) -> bool {
        self.visible() && BUSY.get()
    }
    pub fn hide(&self) {
        BUSY.set(false);
        if !self.visible() {
            return;
        }
        crate::native::BUBBLE_VISIBLE.store(false, std::sync::atomic::Ordering::Relaxed);
        unsafe {
            let _ = KillTimer(Some(self.hwnd), HIDE_TIMER);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_MOUSEMOVE => {
                if !HOVER.replace(true) {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut track);
                    paint(hwnd);
                }
                return LRESULT(0);
            }
            WM_MOUSELEAVE => {
                HOVER.set(false);
                paint(hwnd);
                // Give the user a moment after leaving before the button disappears.
                if !BUSY.get() {
                    SetTimer(Some(hwnd), HIDE_TIMER, 1500, None);
                }
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                if BUSY.get() {
                    return LRESULT(0);
                }
                if let Some(click) = ON_CLICK.get() {
                    click();
                }
                return LRESULT(0);
            }
            WM_TIMER if wp.0 == HIDE_TIMER => {
                if !HOVER.get() && !BUSY.get() {
                    let _ = KillTimer(Some(hwnd), HIDE_TIMER);
                    let _ = ShowWindow(hwnd, SW_HIDE);
                    crate::native::BUBBLE_VISIBLE
                        .store(false, std::sync::atomic::Ordering::Relaxed);
                }
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

/// Renders the anti-aliased circle, shadow and speaker glyph with per-pixel alpha.
unsafe fn paint(hwnd: HWND) {
    let (x, y, size) = ORIGIN.get();
    if size <= 0 {
        return;
    }
    let hover = HOVER.get();
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen);
            return;
        };
        let old_bitmap = SelectObject(dc, bitmap.into());
        let scale = size as f32 / (DIAMETER + SHADOW * 2.0);
        let mut face = [0u16; 32];
        for (slot, unit) in face.iter_mut().zip("Segoe MDL2 Assets".encode_utf16()) {
            *slot = unit;
        }
        let font = CreateFontIndirectW(&LOGFONTW {
            lfHeight: -((DIAMETER * 0.5 * scale).round() as i32),
            lfQuality: ANTIALIASED_QUALITY,
            lfFaceName: face,
            ..Default::default()
        });
        let old_font = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00ff_ffff));
        // Draw the glyph white-on-black first; its luminance becomes the glyph coverage.
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: size,
            bottom: size,
        };
        let mut glyph = [0xE767u16];
        DrawTextW(
            dc,
            &mut glyph,
            &mut rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        let _ = GdiFlush();
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, (size * size * 4) as usize);
        let center = size as f32 / 2.0;
        let radius = DIAMETER * scale / 2.0;
        let border = scale.max(1.0);
        let (fill, ink) = if hover { (BLUE, WHITE) } else { (WHITE, BLUE) };
        for py in 0..size {
            for px in 0..size {
                let i = ((py * size + px) * 4) as usize;
                let coverage = pixels[i + 2] as f32 / 255.0;
                let dx = px as f32 + 0.5 - center;
                let dy = py as f32 + 0.5 - center;
                let d = (dx * dx + dy * dy).sqrt();
                let circle = (radius - d + 0.5).clamp(0.0, 1.0);
                let inner = (radius - border - d + 0.5).clamp(0.0, 1.0);
                // Soft drop shadow, offset slightly downward.
                let sd = (dx * dx + (dy - scale * 1.5).powi(2)).sqrt();
                let shadow = ((radius + SHADOW * scale - sd) / (SHADOW * scale)).clamp(0.0, 1.0);
                let shadow = 0.22 * shadow * shadow;
                let edge = if hover { fill } else { BORDER };
                let mut color = [0.0; 3];
                for c in 0..3 {
                    let base = if circle > 0.0 {
                        (fill[c] * inner + edge[c] * (circle - inner)) / circle
                    } else {
                        0.0
                    };
                    color[c] = base + (ink[c] - base) * coverage * inner;
                }
                let alpha = circle + shadow * (1.0 - circle);
                // Premultiplied BGRA; the shadow is black so it adds no colour.
                pixels[i] = (color[2] * circle) as u8;
                pixels[i + 1] = (color[1] * circle) as u8;
                pixels[i + 2] = (color[0] * circle) as u8;
                pixels[i + 3] = (alpha * 255.0) as u8;
            }
        }
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = UpdateLayeredWindow(
            hwnd,
            Some(screen),
            Some(&POINT { x, y }),
            Some(&SIZE { cx: size, cy: size }),
            Some(dc),
            Some(&POINT { x: 0, y: 0 }),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        SelectObject(dc, old_font);
        SelectObject(dc, old_bitmap);
        let _ = DeleteObject(font.into());
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
    }
}

