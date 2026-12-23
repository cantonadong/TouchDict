// Floating "look up" button shown next to a text selection in any application.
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

/// Visible button size and corner radius, in 96-DPI pixels.
const WIDTH: f32 = 34.0;
const HEIGHT: f32 = 34.0;
const RADIUS: f32 = 8.0;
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
    static ORIGIN: Cell<(i32, i32, i32, i32)> = const { Cell::new((0, 0, 0, 0)) };
    static SCALE: Cell<f32> = const { Cell::new(1.0) };
}

/// Runs `f` with the thread in per-monitor-v2 DPI mode, so window coordinates are
/// physical pixels like the mouse hook's. Without this the button was created
/// DPI-virtualized: placed ~1.5x off the selection and its hit test never matched.
fn physical<T>(f: impl FnOnce() -> T) -> T {
    unsafe {
        let previous = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let value = f();
        if !previous.0.is_null() {
            SetThreadDpiAwarenessContext(previous);
        }
        value
    }
}

/// Finds the bottom-right corner of the highlighted selection around `point` (where
/// the selection gesture ended) from screen pixels, for apps such as Sublime Text
/// that do not report the selection through UI Automation. The highlight colour is
/// the most common colour just left of the point; the corner is where that colour
/// stops to the right and below. A double-click leaves the point mid-word, so the
/// pointer alone cannot place the button at the word's end.
pub fn highlight_corner(point: Point) -> Option<Point> {
    const LEFT: i32 = 40;
    const RIGHT: i32 = 900;
    const UP: i32 = 60;
    const DOWN: i32 = 80;
    let (left, top) = (point.x - LEFT, point.y - UP);
    let (width, height) = (LEFT + RIGHT, UP + DOWN);
    let pixels = physical(|| unsafe { grab(left, top, width, height) })?;
    save_debug_bitmap(&pixels, width, height, point.x - left, point.y - top);
    let at = |x: i32, y: i32| -> Option<[u8; 3]> {
        let (px, py) = (x - left, y - top);
        if px < 0 || py < 0 || px >= width || py >= height {
            return None;
        }
        let i = ((py * width + px) * 4) as usize;
        Some([pixels[i], pixels[i + 1], pixels[i + 2]])
    };
    let same = |a: [u8; 3], b: [u8; 3]| {
        a.iter().zip(b).map(|(x, y)| (*x as i32 - y as i32).abs()).sum::<i32>() <= 30
    };
    // Highlight colour: the most frequent colour in a small patch just left of the point.
    let mut counts: Vec<([u8; 3], u32)> = Vec::new();
    for y in point.y - 5..=point.y + 5 {
        for x in point.x - 8..point.x {
            let Some(c) = at(x, y) else { continue };
            match counts.iter_mut().find(|(k, _)| same(*k, c)) {
                Some((_, n)) => *n += 1,
                None => counts.push((c, 1)),
            }
        }
    }
    let (highlight, hits) = counts.into_iter().max_by_key(|(_, n)| *n)?;
    if hits < 30 {
        return None;
    }
    // Scans from `start` in `step` direction while `hit` holds, tolerating `slack`
    // misses in a row; returns the last hit, or None if it never stopped in range.
    let scan = |start: i32, end: i32, step: i32, slack: i32, hit: &dyn Fn(i32) -> bool| {
        let (mut last, mut gap, mut v) = (None, 0, start);
        while v != end {
            if hit(v) {
                last = Some(v);
                gap = 0;
            } else {
                gap += 1;
                if gap > slack {
                    return last;
                }
            }
            v += step;
        }
        // Ran off the scanned strip: the colour is the page background, not a selection.
        None
    };
    let is_highlight = |x: i32, y: i32| at(x, y).is_some_and(|c| same(c, highlight));
    // The selected line's top and bottom, from the patch left of the point; glyph
    // rows still show the highlight between strokes in some of those columns.
    let row = |y: i32| (point.x - 8..point.x).any(|x| is_highlight(x, y));
    let bottom = scan(point.y, point.y + DOWN, 1, 2, &row)?;
    let top = scan(point.y, point.y - UP, -1, 2, &row)?;
    if bottom - top < 6 {
        return None;
    }
    // Right edge: over the whole line height a selected column keeps the highlight
    // above and below its glyphs, even where a stroke covers the middle.
    let column = |x: i32| (top..=bottom).filter(|&y| is_highlight(x, y)).count() >= 3;
    let right = scan(point.x - 2, point.x + RIGHT, 1, 3, &column)?;
    crate::diagnostics::record(&format!(
        "bubble: highlight line {top}..{bottom}, right edge {right}"
    ));
    Some(Point {
        x: right + 1,
        y: bottom + 1,
    })
}

/// Temporary placement diagnostics: keeps the last scanned strip (with the gesture
/// point marked red) as %LOCALAPPDATA%\TouchDict\highlight-debug.bmp.
fn save_debug_bitmap(pixels: &[u8], width: i32, height: i32, mark_x: i32, mark_y: i32) {
    let Some(root) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let mut data = pixels.to_vec();
    for (dx, dy) in (-3..=3).map(|d| (d, 0)).chain((-3..=3).map(|d| (0, d))) {
        let (x, y) = (mark_x + dx, mark_y + dy);
        if x >= 0 && y >= 0 && x < width && y < height {
            let i = ((y * width + x) * 4) as usize;
            data[i..i + 3].copy_from_slice(&[0, 0, 255]);
        }
    }
    let size = 54 + data.len() as u32;
    let mut file = Vec::with_capacity(size as usize);
    file.extend_from_slice(b"BM");
    file.extend_from_slice(&size.to_le_bytes());
    file.extend_from_slice(&0u32.to_le_bytes());
    file.extend_from_slice(&54u32.to_le_bytes());
    file.extend_from_slice(&40u32.to_le_bytes());
    file.extend_from_slice(&width.to_le_bytes());
    file.extend_from_slice(&(-height).to_le_bytes());
    file.extend_from_slice(&1u16.to_le_bytes());
    file.extend_from_slice(&32u16.to_le_bytes());
    file.extend_from_slice(&[0u8; 24]);
    file.extend_from_slice(&data);
    let path = std::path::PathBuf::from(root).join("TouchDict").join("highlight-debug.bmp");
    let _ = std::fs::write(path, file);
}

/// Copies a screen rectangle (physical pixels) as top-down BGRA.
unsafe fn grab(left: i32, top: i32, width: i32, height: i32) -> Option<Vec<u8>> {
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let result = match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(bitmap) => {
                let old = SelectObject(dc, bitmap.into());
                let copied = BitBlt(dc, 0, 0, width, height, Some(screen), left, top, SRCCOPY);
                let data = copied.is_ok().then(|| {
                    std::slice::from_raw_parts(bits as *const u8, (width * height * 4) as usize)
                        .to_vec()
                });
                SelectObject(dc, old);
                let _ = DeleteObject(bitmap.into());
                data
            }
            Err(_) => None,
        };
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        result
    }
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
            let hwnd = physical(|| CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("TouchDict.SpeakBubble"),
                w!("TouchDict 查词"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance),
                None,
            ))?;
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
            && physical(|| unsafe { GetWindowRect(self.hwnd, &mut rect) }).is_ok()
            && point.x >= rect.left
            && point.x < rect.right
            && point.y >= rect.top
            && point.y < rect.bottom
    }
    /// `anchor` is where the selection gesture ended (used to read the selection
    /// back); `corner` is the selection's bottom-right corner when the source app
    /// reports it through UI Automation.
    pub fn show(&mut self, anchor: Point, corner: Option<Point>) {
        self.anchor = anchor;
        // The process is DPI-unaware: outside `physical` this always reports 96 DPI,
        // which drew the button too small and blurry on scaled monitors.
        let scale = physical(|| unsafe {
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
        });
        // Whole-pixel button and padding, so the button's edges land on pixel boundaries.
        let pad = (SHADOW * scale).round() as i32;
        let width = (WIDTH * scale).round() as i32 + pad * 2;
        let height = (HEIGHT * scale).round() as i32 + pad * 2;
        let gap = |v: f32| (v * scale).round() as i32;
        // The visible button's top-left sits on the selection's bottom-right corner.
        // Without a reported corner, the gesture point is at the end of the text on
        // the line's vertical middle; half a typical line lower is its bottom.
        let (cx, cy) = match corner {
            Some(c) => (c.x, c.y),
            None => (anchor.x + gap(1.5), anchor.y + gap(6.5)),
        };
        let mut x = cx - pad;
        let mut y = cy - pad;
        if let Some(area) = physical(|| crate::native::work_area(anchor)) {
            if x + width > area.right {
                x = anchor.x - width - gap(6.0) + pad;
            }
            if y + height > area.bottom {
                y = anchor.y - height - gap(12.0) + pad;
            }
            x = x.clamp(area.left, (area.right - width).max(area.left));
            y = y.clamp(area.top, (area.bottom - height).max(area.top));
        }
        ORIGIN.set((x, y, width, height));
        SCALE.set(scale);
        HOVER.set(false);
        BUSY.set(false);
        crate::native::BUBBLE_VISIBLE.store(true, std::sync::atomic::Ordering::Relaxed);
        physical(|| unsafe {
            paint(self.hwnd);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            SetTimer(Some(self.hwnd), HIDE_TIMER, HIDE_AFTER_MS, None);
        });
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
                    physical(|| paint(hwnd));
                }
                return LRESULT(0);
            }
            WM_MOUSELEAVE => {
                HOVER.set(false);
                physical(|| paint(hwnd));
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

/// Draws the button into the layered window with per-pixel alpha.
unsafe fn paint(hwnd: HWND) {
    let (x, y, width, height) = ORIGIN.get();
    if width <= 0 || height <= 0 {
        return;
    }
    let hover = HOVER.get();
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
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
        let pixels =
            std::slice::from_raw_parts_mut(bits as *mut u8, (width * height * 4) as usize);
        render(pixels, width, height, SCALE.get(), hover);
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
            Some(&SIZE { cx: width, cy: height }),
            Some(dc),
            Some(&POINT { x: 0, y: 0 }),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        SelectObject(dc, old_bitmap);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
    }
}

/// Renders the rounded rectangle, shadow and magnifier as premultiplied BGRA. Everything
/// is computed from shape distances at the target resolution, so it is sharp at any DPI.
fn render(pixels: &mut [u8], width: i32, height: i32, scale: f32, hover: bool) {
    let (center_x, center_y) = (width as f32 / 2.0, height as f32 / 2.0);
    let half_w = (WIDTH * scale).round() / 2.0;
    let half_h = (HEIGHT * scale).round() / 2.0;
    let radius = RADIUS * scale;
    // Signed distance from the rounded rectangle's edge (negative inside).
    let outside = |dx: f32, dy: f32| {
        let qx = dx.abs() - (half_w - radius);
        let qy = dy.abs() - (half_h - radius);
        (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - radius
    };
    // Magnifier: lens at the upper right, handle to the lower left. Stroke and lens
    // are snapped so the lens's outermost edges fall on pixel boundaries.
    let stroke = (2.0 * scale).round().max(1.0);
    let lens = (2.0 * scale).round();
    let snap = half_w.fract();
    let ring = (6.5 * scale - snap).round() + snap - stroke / 2.0;
    let near = ring * std::f32::consts::FRAC_1_SQRT_2 - lens;
    let far = 7.0 * scale;
    let magnifier = |dx: f32, dy: f32| {
        let circle = ((dx - lens).hypot(dy + lens) - ring).abs();
        // Closest point on the diagonal handle, from (-near, near) to (-far, far).
        let t = ((dy - dx) / 2.0).clamp(near, far);
        circle.min((dx + t).hypot(dy - t)) - stroke / 2.0
    };
    let border = scale.floor().max(1.0);
    let (fill, ink) = if hover { (BLUE, WHITE) } else { (WHITE, BLUE) };
    let edge = if hover { fill } else { BORDER };
    for py in 0..height {
        for px in 0..width {
            let i = ((py * width + px) * 4) as usize;
            let dx = px as f32 + 0.5 - center_x;
            let dy = py as f32 + 0.5 - center_y;
            let d = outside(dx, dy);
            let body = (0.5 - d).clamp(0.0, 1.0);
            let inner = (0.5 - border - d).clamp(0.0, 1.0);
            let coverage = (0.5 - magnifier(dx, dy)).clamp(0.0, 1.0);
            // Soft drop shadow, offset slightly downward.
            let sd = outside(dx, dy - scale * 1.5);
            let shadow = (1.0 - sd / (SHADOW * scale)).clamp(0.0, 1.0);
            let shadow = 0.22 * shadow * shadow;
            let mut color = [0.0; 3];
            for c in 0..3 {
                let base = if body > 0.0 {
                    (fill[c] * inner + edge[c] * (body - inner)) / body
                } else {
                    0.0
                };
                color[c] = base + (ink[c] - base) * coverage * inner;
            }
            let alpha = body + shadow * (1.0 - body);
            // Premultiplied BGRA; the shadow is black so it adds no colour.
            pixels[i] = (color[2] * body).round() as u8;
            pixels[i + 1] = (color[1] * body).round() as u8;
            pixels[i + 2] = (color[0] * body).round() as u8;
            pixels[i + 3] = (alpha * 255.0).round() as u8;
        }
    }
}
