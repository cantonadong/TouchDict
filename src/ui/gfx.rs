//! Drawing with Direct2D and DirectWrite, rendered by the CPU: no browser and no graphics driver in the process.
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use windows::Win32::Graphics::{
    Direct2D::{Common::*, *},
    DirectWrite::*,
    Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
    Gdi::*,
    Imaging::*,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{Result, w};
use windows_numerics::{Matrix3x2, Vector2};

/// 0xAARRGGBB.
pub type Color = u32;
pub fn fade(color: Color, alpha: f32) -> Color {
    let own = (color >> 24) as f32;
    color & 0xff_ffff | ((own * alpha.clamp(0.0, 1.0)).round() as u32) << 24
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
pub const fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}
impl Rect {
    pub fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    pub fn grow(&self, by: f32) -> Self {
        rect(self.x - by, self.y - by, self.w + 2.0 * by, self.h + 2.0 * by)
    }
    /// The common part, empty when there is none.
    pub fn cut(&self, o: &Rect) -> Self {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        let (r, b) = ((self.x + self.w).min(o.x + o.w), (self.y + self.h).min(o.y + o.h));
        rect(x, y, (r - x).max(0.0), (b - y).max(0.0))
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
}

/// Font of a text: size in pixels, weight and line height in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Font {
    pub px: f32,
    pub weight: i32,
    pub line: f32,
}
pub const fn font(px: f32, weight: i32, line: f32) -> Font {
    Font { px, weight, line }
}

type Key = (String, [u32; 4], bool, Vec<(u32, u32)>);
/// A laid out text with its size; `marks` are highlighted UTF-16 ranges.
pub struct Text {
    layout: IDWriteTextLayout,
    pub w: f32,
    pub h: f32,
    marks: Vec<(u32, u32)>,
}
impl Text {
    /// UTF-16 position nearest to a point relative to the text.
    pub fn position(&self, x: f32, y: f32) -> u32 {
        let (mut trailing, mut inside, mut m) = Default::default();
        unsafe {
            let _ = self.layout.HitTestPoint(x, y, &mut trailing, &mut inside, &mut m);
        }
        m.textPosition + if trailing.as_bool() { m.length } else { 0 }
    }
    fn rects(&self, start: u32, length: u32) -> Vec<Rect> {
        let mut found = vec![DWRITE_HIT_TEST_METRICS::default(); 64];
        let mut count = 0;
        unsafe {
            let _ = self.layout.HitTestTextRange(start, length, 0.0, 0.0, Some(&mut found), &mut count);
        }
        found.iter().take(count as usize).map(|m| rect(m.left, m.top, m.width, m.height)).collect()
    }
}

pub struct Gfx {
    factory: ID2D1Factory,
    dwrite: IDWriteFactory,
    round: ID2D1StrokeStyle,
    icons: RefCell<HashMap<&'static str, ID2D1PathGeometry>>,
    texts: RefCell<HashMap<Key, Rc<Text>>>,
}

impl Gfx {
    pub fn new() -> Result<Rc<Self>> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let round = factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_FLAT,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 10.0,
                    dashStyle: D2D1_DASH_STYLE_SOLID,
                    dashOffset: 0.0,
                },
                None,
            )?;
            let dwrite = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            Ok(Rc::new(Self { factory, dwrite, round, icons: RefCell::default(), texts: RefCell::default() }))
        }
    }

    /// Wrapped at `width`, or one line cut with an ellipsis when `single`.
    pub fn text(&self, text: &str, f: Font, width: f32, single: bool, marks: &[(u32, u32)]) -> Rc<Text> {
        let key = (
            text.to_string(),
            [f.px.to_bits(), f.weight as u32, f.line.to_bits(), width.to_bits()],
            single,
            marks.to_vec(),
        );
        if let Some(t) = self.texts.borrow().get(&key) {
            return t.clone();
        }
        let t = Rc::new(self.lay_out(text, f, width.max(1.0), single, marks).expect("text layout"));
        let mut cache = self.texts.borrow_mut();
        if cache.len() >= 400 {
            cache.clear();
        }
        cache.insert(key, t.clone());
        t
    }
    fn lay_out(&self, text: &str, f: Font, width: f32, single: bool, marks: &[(u32, u32)]) -> Result<Text> {
        unsafe {
            let format = self.dwrite.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT(f.weight),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                f.px,
                w!("zh-CN"),
            )?;
            // The baseline CSS would use, whichever fallback font a script needs.
            format.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, f.line, f.line / 2.0 + f.px * 0.414)?;
            if single {
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let sign = self.dwrite.CreateEllipsisTrimmingSign(&format)?;
                let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
                format.SetTrimming(&trim, &sign)?;
            } else {
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
            }
            let wide: Vec<u16> = text.encode_utf16().collect();
            let layout = self.dwrite.CreateTextLayout(&wide, &format, width, 1e6)?;
            for &(start, length) in marks {
                layout.SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_RANGE { startPosition: start, length })?;
            }
            let mut m = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut m)?;
            let h = m.lineCount.max(1) as f32 * f.line;
            Ok(Text { layout, w: m.widthIncludingTrailingWhitespace.min(width), h, marks: marks.to_vec() })
        }
    }
    pub fn width(&self, text: &str, f: Font) -> f32 {
        self.text(text, f, 1e5, true, &[]).w
    }

    pub fn surface(&self, width: i32, height: i32) -> Result<Surface> {
        unsafe {
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let bitmap = wic.CreateBitmap(width as u32, height as u32, &GUID_WICPixelFormat32bppBGR, WICBitmapCacheOnLoad)?;
            let target = self.factory.CreateWicBitmapRenderTarget(
                &bitmap,
                &D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                    pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    usage: D2D1_RENDER_TARGET_USAGE_NONE,
                    minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
                },
            )?;
            Ok(Surface { target, bitmap, width, height })
        }
    }

    fn icon(&self, data: &'static str) -> Result<ID2D1PathGeometry> {
        if let Some(g) = self.icons.borrow().get(data) {
            return Ok(g.clone());
        }
        let g = unsafe {
            let g = self.factory.CreatePathGeometry()?;
            let sink = g.Open()?;
            svg_path(data, &sink);
            sink.Close()?;
            g
        };
        self.icons.borrow_mut().insert(data, g.clone());
        Ok(g)
    }
}

fn point(x: f64, y: f64) -> Vector2 {
    Vector2 { X: x as f32, Y: y as f32 }
}
fn color(c: Color) -> D2D1_COLOR_F {
    let part = |s: u32| (c >> s & 255) as f32 / 255.0;
    D2D1_COLOR_F { r: part(16), g: part(8), b: part(0), a: part(24) }
}
/// Feeds the path syntax our icons use (M L H V C Q A Z, absolute and relative) to a geometry.
fn svg_path(data: &str, sink: &ID2D1GeometrySink) {
    let b = data.as_bytes();
    let mut i = 0;
    let mut number = |flag: bool| -> Option<f64> {
        while i < b.len() && (b[i] == b' ' || b[i] == b',') { i += 1; }
        let start = i;
        if flag { i += 1; return Some((*b.get(start)? == b'1') as u8 as f64); }
        if i < b.len() && b[i] == b'-' { i += 1; }
        let mut dot = false;
        while i < b.len() && (b[i].is_ascii_digit() || (b[i] == b'.' && !dot)) { dot |= b[i] == b'.'; i += 1; }
        if i == start && i < b.len() && b[i].is_ascii_alphabetic() { i += 1; return Some(-1e9 - b[start] as f64); }
        data[start..i].parse().ok()
    };
    // A command letter comes back as a number below -1e9.
    let (mut command, mut at, mut start, mut open) = (b'M', (0.0, 0.0), (0.0, 0.0), false);
    let mut pending = number(false);
    unsafe {
        while let Some(first) = pending {
            let mut value = Some(first);
            if first <= -1e9 {
                command = (-1e9 - first) as u8;
                if command | 32 == b'z' {
                    if open { sink.EndFigure(D2D1_FIGURE_END_CLOSED); open = false; }
                    at = start;
                    pending = number(false);
                    continue;
                }
                value = number(false);
            }
            let Some(a) = value else { break };
            let base = if command.is_ascii_lowercase() { at } else { (0.0, 0.0) };
            let kind = command.to_ascii_uppercase();
            if kind != b'M' && !open {
                sink.BeginFigure(point(at.0, at.1), D2D1_FIGURE_BEGIN_FILLED);
                open = true;
                start = at;
            }
            let next = match kind {
                b'H' => Some((base.0 + a, at.1)).inspect(|p| sink.AddLine(point(p.0, p.1))),
                b'V' => Some((at.0, base.1 + a)).inspect(|p| sink.AddLine(point(p.0, p.1))),
                b'A' => (|| {
                    let (ry, turn, large, sweep) = (number(false)?, number(false)?, number(true)?, number(true)?);
                    let p = (base.0 + number(false)?, base.1 + number(false)?);
                    sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: point(p.0, p.1), size: D2D_SIZE_F { width: a as f32, height: ry as f32 }, rotationAngle: turn as f32,
                        sweepDirection: if sweep == 1.0 { D2D1_SWEEP_DIRECTION_CLOCKWISE } else { D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE },
                        arcSize: if large == 1.0 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
                    });
                    Some(p)
                })(),
                b'C' | b'Q' => (|| {
                    let (x1, y1) = (base.0 + a, base.1 + number(false)?);
                    let (x2, y2) = (base.0 + number(false)?, base.1 + number(false)?);
                    if kind == b'Q' {
                        sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT { point1: point(x1, y1), point2: point(x2, y2) });
                        return Some((x2, y2));
                    }
                    let p = (base.0 + number(false)?, base.1 + number(false)?);
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: point(x1, y1), point2: point(x2, y2), point3: point(p.0, p.1) });
                    Some(p)
                })(),
                _ => number(false).map(|y| (base.0 + a, base.1 + y)).inspect(|p| {
                    if kind == b'M' {
                        if open { sink.EndFigure(D2D1_FIGURE_END_OPEN); }
                        sink.BeginFigure(point(p.0, p.1), D2D1_FIGURE_BEGIN_FILLED);
                        open = true;
                        start = *p;
                    } else { sink.AddLine(point(p.0, p.1)); }
                }),
            };
            let Some(next) = next else { break };
            at = next;
            // More pairs after a move are lines.
            command = match command { b'M' => b'L', b'm' => b'l', c => c };
            pending = number(false);
        }
        if open { sink.EndFigure(D2D1_FIGURE_END_OPEN); }
    }
}

pub struct Painter {
    pub gfx: Rc<Gfx>,
    target: ID2D1RenderTarget,
    brush: ID2D1SolidColorBrush,
    mark: ID2D1SolidColorBrush,
}
impl Painter {
    pub fn new(gfx: &Rc<Gfx>, surface: &Surface) -> Result<Self> {
        let brush = |c| unsafe { surface.target.CreateSolidColorBrush(&color(c), None) };
        Ok(Self { gfx: gfx.clone(), target: surface.target.clone(), brush: brush(0xff00_0000)?, mark: brush(0xff2f_6bff)? })
    }
    fn ink(&self, c: Color) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&color(c)) };
        &self.brush
    }
    pub fn clear(&self, c: Color) {
        unsafe { self.target.Clear(Some(&color(c))) }
    }
    pub fn clip(&self, r: Rect) {
        unsafe { self.target.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_ALIASED) }
    }
    pub fn unclip(&self) {
        unsafe { self.target.PopAxisAlignedClip() }
    }
    pub fn fill(&self, r: Rect, radius: f32, c: Color) {
        unsafe {
            if radius <= 0.0 {
                self.target.FillRectangle(&r.d2d(), self.ink(c));
            } else {
                let r = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
                self.target.FillRoundedRectangle(&r, self.ink(c));
            }
        }
    }
    /// A border drawn inside `r`, as CSS does.
    pub fn border(&self, r: Rect, radius: f32, width: f32, c: Color) {
        let radius = (radius - width / 2.0).max(0.0);
        let r = D2D1_ROUNDED_RECT { rect: r.grow(-width / 2.0).d2d(), radiusX: radius, radiusY: radius };
        unsafe { self.target.DrawRoundedRectangle(&r, self.ink(c), width, None::<&ID2D1StrokeStyle>) }
    }
    /// A soft shadow of a few rings instead of a blur, which would need a bitmap.
    pub fn shadow(&self, r: Rect, radius: f32, dy: f32, blur: f32, c: Color) {
        let rings = 12;
        for i in 0..rings {
            let by = blur * (1.0 - 2.0 * (i as f32 + 0.5) / rings as f32) / 2.0;
            let moved = rect(r.x, r.y + dy, r.w, r.h).grow(by);
            self.fill(moved, (radius + by).max(2.0), fade(c, 1.0 / rings as f32));
        }
    }
    pub fn dot(&self, x: f32, y: f32, radius: f32, c: Color) {
        let e = D2D1_ELLIPSE { point: Vector2 { X: x, Y: y }, radiusX: radius, radiusY: radius };
        unsafe { self.target.FillEllipse(&e, self.ink(c)) }
    }
    /// A quarter ring of the loading spinner over its full ring; `turn` goes from 0 to 1.
    pub fn spinner(&self, r: Rect, turn: f32, ring: Color, c: Color) {
        let (x, y, radius) = (r.x + r.w / 2.0, r.y + r.h / 2.0, r.w / 2.0 - 1.0);
        let e = D2D1_ELLIPSE { point: Vector2 { X: x, Y: y }, radiusX: radius, radiusY: radius };
        unsafe {
            self.target.DrawEllipse(&e, self.ink(ring), 2.0, None::<&ID2D1StrokeStyle>);
            let at = |part: f32| {
                let a = (turn + part) * std::f32::consts::TAU;
                Vector2 { X: x + radius * a.cos(), Y: y + radius * a.sin() }
            };
            for i in 0..8 {
                let (a, b) = (at(0.625 + i as f32 / 32.0), at(0.625 + (i + 1) as f32 / 32.0));
                self.target.DrawLine(a, b, self.ink(c), 2.0, &self.gfx.round);
            }
        }
    }
    /// An icon of `units` by `units` in a square of `size`, stroked `width` units wide.
    pub fn icon(&self, icon: (&'static str, f32), x: f32, y: f32, size: f32, width: f32, c: Color) {
        let scale = size / icon.1;
        let Ok(g) = self.gfx.icon(icon.0) else { return };
        let by = Matrix3x2 { M11: scale, M12: 0.0, M21: 0.0, M22: scale, M31: x, M32: y };
        unsafe {
            if let Ok(g) = self.gfx.factory.CreateTransformedGeometry(&g, &by) {
                self.target.DrawGeometry(&g, self.ink(c), width * scale, &self.gfx.round);
            }
        }
    }
    pub fn text(&self, t: &Text, x: f32, y: f32, c: Color) {
        self.selected(t, x, y, c, 0, 0);
    }
    /// Draws a text with the UTF-16 range `from..to` selected.
    pub fn selected(&self, t: &Text, x: f32, y: f32, c: Color, from: u32, to: u32) {
        let area = |r: &Rect, trim: f32| rect(x + r.x, y + r.y + trim, r.w, r.h - 2.0 * trim);
        for &(start, length) in &t.marks {
            for r in t.rects(start, length) {
                self.fill(area(&r, 2.0), 4.0, 0xffea_f1ff);
            }
            let range = DWRITE_TEXT_RANGE { startPosition: start, length };
            unsafe {
                let _ = t.layout.SetDrawingEffect(&self.mark, range);
            }
        }
        if to > from {
            for r in t.rects(from, to - from) {
                self.fill(area(&r, 0.0), 0.0, 0xffdc_e7ff);
            }
        }
        let options = D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT;
        unsafe { self.target.DrawTextLayout(Vector2 { X: x, Y: y }, &t.layout, self.ink(c), options) }
    }
}

pub struct Surface {
    target: ID2D1RenderTarget,
    bitmap: IWICBitmap,
    pub width: i32,
    pub height: i32,
}
impl Surface {
    pub fn draw(&self, gfx: &Rc<Gfx>, draw: impl FnOnce(&Painter)) -> Result<()> {
        let painter = Painter::new(gfx, self)?;
        unsafe {
            self.target.BeginDraw();
            draw(&painter);
            self.target.EndDraw(None, None)
        }
    }
    fn pixels<T>(&self, read: impl FnOnce(&[u8]) -> T) -> Result<T> {
        unsafe {
            let lock = self.bitmap.Lock(std::ptr::null(), WICBitmapLockRead.0 as u32)?;
            let (mut size, mut data) = (0, std::ptr::null_mut());
            lock.GetDataPointer(&mut size, &mut data)?;
            Ok(read(std::slice::from_raw_parts(data, size as usize)))
        }
    }
    /// Copies the finished picture to a device context.
    pub fn show(&self, dc: HDC) -> Result<()> {
        let head = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: self.width,
                biHeight: -self.height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        self.pixels(|p| unsafe {
            let (w, h) = (self.width as u32, self.height as u32);
            SetDIBitsToDevice(dc, 0, 0, w, h, 0, 0, 0, h, p.as_ptr().cast(), &head, DIB_RGB_COLORS);
        })
    }
    /// RGB rows, for checking a picture without a window.
    #[allow(dead_code)]
    pub fn rgb(&self) -> Result<Vec<u8>> {
        self.pixels(|p| p.chunks_exact(4).flat_map(|c| [c[2], c[1], c[0]]).collect())
    }
}