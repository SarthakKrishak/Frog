//! Drawing. Direct2D's software rasterizer into a temporary bitmap, only when something
//! changed: no GPU context, no swap chain and no retained back buffer in this process.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use windows::core::{w, Interface, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows_numerics::{Matrix3x2, Vector2};

use crate::theme::{rgb, Color};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    pub fn inset(&self, dx: f32, dy: f32) -> Self {
        Self::new(self.x + dx, self.y + dy, (self.w - 2.0 * dx).max(0.0), (self.h - 2.0 * dy).max(0.0))
    }
    /// A `w` by `h` rectangle centred in this one.
    pub fn center(&self, w: f32, h: f32) -> Self {
        Self::new(self.x + (self.w - w) / 2.0, self.y + (self.h - h) / 2.0, w, h)
    }
    pub fn to_px(self, dpi: u32) -> RECT {
        let s = dpi as f32 / 96.0;
        let p = |v: f32| (v * s).round() as i32;
        RECT { left: p(self.x), top: p(self.y), right: p(self.right()), bottom: p(self.bottom()) }
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.right(), bottom: self.bottom() }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Font {
    Body,
    Strong,
    Small,
    Input,
    /// An editorial serif for greetings and headings.
    Display,
    /// Large numbers.
    Figure,
    /// The serif, at the size of a menu's heading.
    Title,
    Icon,
    IconSmall,
}

#[derive(Clone, Copy, PartialEq, Hash)]
pub enum Align {
    Left,
    Center,
    Right,
}

pub struct Gfx {
    dwrite: IDWriteFactory,
    wic: IWICImagingFactory,
    target: ID2D1DCRenderTarget,
    formats: HashMap<Font, IDWriteTextFormat>,
    /// Lines of text as laid out before, with their widths. Working that out takes longer than
    /// drawing them, and most stay the same from one frame to the next.
    lines: RefCell<HashMap<u64, (IDWriteTextLayout, f32)>>,
}

pub struct Canvas<'a> {
    gfx: &'a Gfx,
    /// What's being drawn. Anything outside it is skipped.
    area: Rect,
}

impl Gfx {
    pub fn new() -> Result<Self> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let target = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                ..Default::default()
            })?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);

            let mut fonts = None;
            dwrite.GetSystemFontCollection(&mut fonts, false)?;
            let pick = |names: &[PCWSTR]| -> PCWSTR {
                for &name in names {
                    let (mut index, mut exists) = (0, false.into());
                    if let Some(f) = &fonts {
                        if f.FindFamilyName(name, &mut index, &mut exists).is_ok() && exists.as_bool() {
                            return name;
                        }
                    }
                }
                names[names.len() - 1]
            };
            let ui = pick(&[w!("Segoe UI Variable Text"), w!("Segoe UI")]);
            let serif = pick(&[w!("Sitka Display"), w!("Sitka Text"), w!("Georgia")]);
            let icons = pick(&[w!("Segoe Fluent Icons"), w!("Segoe MDL2 Assets")]);

            let mut formats = HashMap::new();
            for (font, family, weight, size) in [
                (Font::Body, ui, DWRITE_FONT_WEIGHT_NORMAL, 13.0),
                (Font::Strong, ui, DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.0),
                (Font::Small, ui, DWRITE_FONT_WEIGHT_NORMAL, 11.5),
                (Font::Input, ui, DWRITE_FONT_WEIGHT_NORMAL, 16.0),
                (Font::Display, serif, DWRITE_FONT_WEIGHT_NORMAL, 38.0),
                (Font::Figure, serif, DWRITE_FONT_WEIGHT_NORMAL, 29.0),
                (Font::Title, serif, DWRITE_FONT_WEIGHT_NORMAL, 20.0),
                (Font::Icon, icons, DWRITE_FONT_WEIGHT_NORMAL, 14.0),
                (Font::IconSmall, icons, DWRITE_FONT_WEIGHT_NORMAL, 10.0),
            ] {
                let f = dwrite.CreateTextFormat(family, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!(""))?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                formats.insert(font, f);
            }
            Ok(Self { dwrite, wic, target, formats, lines: RefCell::default() })
        }
    }

    /// Draws what needs drawing of a window after `BeginPaint`, piece by piece: the page is
    /// another process's window, so what it covers isn't drawn at all.
    pub fn paint_visible(&self, hwnd: HWND, hdc: HDC, dirty: RECT, dpi: u32, f: impl Fn(&Canvas)) -> Result<()> {
        for r in visible(hwnd, hdc).unwrap_or_else(|| vec![dirty]) {
            self.paint(hdc, r, dpi, &f)?;
        }
        Ok(())
    }

    /// Draws the area `dirty` (in pixels) of a window through `f`, which works in DIPs.
    pub fn paint(&self, hdc: HDC, dirty: RECT, dpi: u32, f: impl FnOnce(&Canvas)) -> Result<()> {
        let (w, h) = (dirty.right - dirty.left, dirty.bottom - dirty.top);
        if w <= 0 || h <= 0 {
            return Ok(());
        }
        unsafe {
            let mem = CreateCompatibleDC(Some(hdc));
            let bmp = CreateCompatibleBitmap(hdc, w, h);
            let old = SelectObject(mem, bmp.into());
            let result = (|| {
                self.target.BindDC(mem, &RECT { left: 0, top: 0, right: w, bottom: h })?;
                self.target.SetDpi(dpi as f32, dpi as f32);
                self.target.BeginDraw();
                let s = 96.0 / dpi as f32;
                self.target.SetTransform(&Matrix3x2::translation(-dirty.left as f32 * s, -dirty.top as f32 * s));
                let area = Rect::new(dirty.left as f32 * s, dirty.top as f32 * s, w as f32 * s, h as f32 * s);
                f(&Canvas { gfx: self, area });
                self.target.EndDraw(None, None)?;
                BitBlt(hdc, dirty.left, dirty.top, w, h, Some(mem), 0, 0, SRCCOPY)
            })();
            SelectObject(mem, old);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem);
            result
        }
    }

    /// One line laid out and aligned in a space of `w` by `h`, and how wide it is.
    fn line(&self, s: &str, font: Font, w: f32, h: f32, align: Align) -> Result<(IDWriteTextLayout, f32)> {
        let mut key = DefaultHasher::new();
        (s, font, w.to_bits(), h.to_bits(), align).hash(&mut key);
        let key = key.finish();
        if let Some((layout, width)) = self.lines.borrow().get(&key) {
            return Ok((layout.clone(), *width));
        }
        let layout = self.layout(s, font, w, h)?;
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            layout.GetMetrics(&mut m)?;
            let fits = m.widthIncludingTrailingWhitespace <= w + 0.5;
            layout.SetTextAlignment(match align {
                Align::Center if fits => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right if fits => DWRITE_TEXT_ALIGNMENT_TRAILING,
                _ => DWRITE_TEXT_ALIGNMENT_LEADING,
            })?;
        }
        let mut lines = self.lines.borrow_mut();
        if lines.len() >= 400 {
            lines.clear();
        }
        lines.insert(key, (layout.clone(), m.widthIncludingTrailingWhitespace));
        Ok((layout, m.widthIncludingTrailingWhitespace))
    }

    /// Decodes a PNG, scaled down to at most `max` pixels so large icons don't stay in memory.
    pub fn decode(&self, png: &[u8], max: u32) -> Result<ID2D1Bitmap> {
        unsafe {
            let stream = self.wic.CreateStream()?;
            stream.InitializeFromMemory(png)?;
            let decoder = self.wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
            let frame = decoder.GetFrame(0)?;
            let (mut w, mut h) = (0, 0);
            frame.GetSize(&mut w, &mut h)?;
            let mut source: IWICBitmapSource = frame.cast()?;
            if w.max(h) > max {
                let k = max as f32 / w.max(h) as f32;
                let scaler = self.wic.CreateBitmapScaler()?;
                scaler.Initialize(&source, ((w as f32 * k) as u32).max(1), ((h as f32 * k) as u32).max(1), WICBitmapInterpolationModeFant)?;
                source = scaler.cast()?;
            }
            let converter = self.wic.CreateFormatConverter()?;
            converter.Initialize(&source, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
            self.target.CreateBitmapFromWicBitmap(&converter, None)
        }
    }

    /// The part of a photo that covers `w` by `h` pixels, with its hues turned by `turn` degrees
    /// and its colour and light scaled. The top `shade` rows darken towards the edge, for what's
    /// written there. Made at the size it's shown, so drawing it costs a copy.
    pub fn photo(&self, jpg: &[u8], w: u32, h: u32, (turn, colour): (f32, f32), light: f32, shade: u32) -> Result<ID2D1Bitmap> {
        unsafe {
            let stream = self.wic.CreateStream()?;
            stream.InitializeFromMemory(jpg)?;
            let frame = self.wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?.GetFrame(0)?;
            let (mut fw, mut fh) = (0, 0);
            frame.GetSize(&mut fw, &mut fh)?;
            let k = (w as f32 / fw as f32).max(h as f32 / fh as f32);
            let (sw, sh) = (((fw as f32 * k).ceil() as u32).max(w), ((fh as f32 * k).ceil() as u32).max(h));
            let scaler = self.wic.CreateBitmapScaler()?;
            scaler.Initialize(&frame, sw, sh, if k < 1.0 { WICBitmapInterpolationModeFant } else { WICBitmapInterpolationModeCubic })?;
            let converter = self.wic.CreateFormatConverter()?;
            converter.Initialize(&scaler, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
            let mut px = vec![0u8; (w * h * 4) as usize];
            converter.CopyPixels(&WICRect { X: ((sw - w) / 2) as i32, Y: ((sh - h) / 3) as i32, Width: w as i32, Height: h as i32 }, w * 4, &mut px)?;
            if turn != 0.0 || colour != 1.0 || light != 1.0 {
                let m = turn_hues(turn, colour, light);
                for p in px.chunks_exact_mut(4) {
                    let (b, g, r) = (p[0] as i32, p[1] as i32, p[2] as i32);
                    for (i, row) in [2, 1, 0].into_iter().enumerate() {
                        p[i] = ((m[row][0] * r + m[row][1] * g + m[row][2] * b) >> 10).clamp(0, 255) as u8;
                    }
                }
            }
            for (y, row) in px.chunks_exact_mut((w * 4) as usize).take(shade as usize).enumerate() {
                let left = 1.0 - y as f32 / shade as f32;
                let k = (256.0 * (1.0 - 0.5 * left * left)) as u32;
                row.iter_mut().for_each(|v| *v = ((*v as u32 * k) >> 8) as u8);
            }
            self.target.CreateBitmap(
                D2D_SIZE_U { width: w, height: h },
                Some(px.as_ptr() as *const _),
                w * 4,
                &D2D1_BITMAP_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0 },
            )
        }
    }

    fn layout(&self, text: &str, font: Font, w: f32, h: f32) -> Result<IDWriteTextLayout> {
        let wide: Vec<u16> = text.chars().take(512).collect::<String>().encode_utf16().collect();
        unsafe { self.dwrite.CreateTextLayout(&wide, &self.formats[&font], w, h) }
    }

    pub fn measure(&self, text: &str, font: Font) -> f32 {
        let mut m = DWRITE_TEXT_METRICS::default();
        match self.layout(text, font, 4000.0, 40.0) {
            Ok(l) if unsafe { l.GetMetrics(&mut m) }.is_ok() => m.widthIncludingTrailingWhitespace,
            _ => 0.0,
        }
    }
}

/// The matrix CSS uses for hue-rotate, after one for saturate, in 1024ths.
fn turn_hues(degrees: f32, colour: f32, light: f32) -> [[i32; 3]; 3] {
    let (s, c) = degrees.to_radians().sin_cos();
    let grey = [0.213, 0.715, 0.072];
    let by_sin = [[-0.213, -0.715, 0.928], [0.143, 0.140, -0.283], [-0.787, 0.715, 0.072]];
    let mut m = [[0; 3]; 3];
    for (y, row) in m.iter_mut().enumerate() {
        for (x, v) in row.iter_mut().enumerate() {
            let same = if x == y { 1.0 } else { 0.0 };
            let turned = grey[x] + c * (same - grey[x]) + s * by_sin[y][x];
            *v = ((grey[x] + colour * (turned - grey[x])) * light * 1024.0).round() as i32;
        }
    }
    m
}

/// The parts of a window that `hdc`, from `BeginPaint`, can draw on.
fn visible(hwnd: HWND, hdc: HDC) -> Option<Vec<RECT>> {
    const SYSRGN: i32 = 4;
    const HEAD: usize = std::mem::size_of::<RGNDATAHEADER>();
    unsafe {
        let region = CreateRectRgn(0, 0, 0, 0);
        let got = GetRandomRgn(hdc, region, SYSRGN);
        let size = GetRegionData(region, 0, None) as usize;
        // Whole u64s, for the alignment the header wants.
        let mut data = vec![0u64; size.div_ceil(8)];
        let read = got == 1 && size > HEAD && GetRegionData(region, size as u32, Some(data.as_mut_ptr() as *mut RGNDATA)) != 0;
        let _ = DeleteObject(region.into());
        if !read {
            return None;
        }
        let count = (*(data.as_ptr() as *const RGNDATAHEADER)).nCount as usize;
        let rects = std::slice::from_raw_parts((data.as_ptr() as *const u8).add(HEAD) as *const RECT, count);
        let mut origin = POINT::default();
        let _ = ClientToScreen(hwnd, &mut origin);
        let moved = rects.iter().map(|r| RECT { left: r.left - origin.x, top: r.top - origin.y, right: r.right - origin.x, bottom: r.bottom - origin.y });
        Some(join(moved.collect()))
    }
}

/// Puts together strips that lie right above one another, and gives up on very ragged areas.
fn join(rects: Vec<RECT>) -> Vec<RECT> {
    let mut out: Vec<RECT> = Vec::new();
    for r in rects {
        match out.iter_mut().find(|o| o.left == r.left && o.right == r.right && o.bottom == r.top) {
            Some(o) => o.bottom = r.bottom,
            None => out.push(r),
        }
    }
    if out.len() > 8 {
        let whole = out.iter().fold(out[0], |a, r| RECT { left: a.left.min(r.left), top: a.top.min(r.top), right: a.right.max(r.right), bottom: a.bottom.max(r.bottom) });
        return vec![whole];
    }
    out
}

impl Canvas<'_> {
    /// Whether any of `r` is being drawn.
    pub fn sees(&self, r: &Rect) -> bool {
        r.x < self.area.right() && r.right() > self.area.x && r.y < self.area.bottom() && r.bottom() > self.area.y
    }

    fn rt(&self) -> &ID2D1DCRenderTarget {
        &self.gfx.target
    }

    fn brush(&self, c: Color) -> Option<ID2D1SolidColorBrush> {
        unsafe { self.rt().CreateSolidColorBrush(&c.d2d(), None).ok() }
    }

    fn gradient(&self, from: (Vector2, Color), to: (Vector2, Color)) -> Option<ID2D1LinearGradientBrush> {
        unsafe {
            let stops = self.rt().CreateGradientStopCollection(
                &[D2D1_GRADIENT_STOP { position: 0.0, color: from.1.d2d() }, D2D1_GRADIENT_STOP { position: 1.0, color: to.1.d2d() }],
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            );
            self.rt().CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: from.0, endPoint: to.0 }, None, &stops.ok()?).ok()
        }
    }

    pub fn fill(&self, r: Rect, c: Color) {
        if !self.sees(&r) {
            return;
        }
        if let Some(b) = self.brush(c) {
            unsafe { self.rt().FillRectangle(&r.d2d(), &b) }
        }
    }

    pub fn fill_vertical(&self, r: Rect, top: Color, bottom: Color) {
        if let Some(b) = self.gradient((Vector2 { X: 0.0, Y: r.y }, top), (Vector2 { X: 0.0, Y: r.bottom() }, bottom)) {
            unsafe { self.rt().FillRectangle(&r.d2d(), &b) }
        }
    }

    pub fn round(&self, r: Rect, radius: f32, c: Color) {
        if !self.sees(&r) {
            return;
        }
        if let Some(b) = self.brush(c) {
            unsafe { self.rt().FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius }, &b) }
        }
    }

    /// A picture made for exactly this place, with rounded corners.
    pub fn photo(&self, bmp: &ID2D1Bitmap, r: Rect, radius: f32) {
        if !self.sees(&r) {
            return;
        }
        unsafe {
            let size = bmp.GetSize();
            let props = D2D1_BRUSH_PROPERTIES { opacity: 1.0, transform: Matrix3x2 { M11: r.w / size.width, M22: r.h / size.height, M31: r.x, M32: r.y, ..Default::default() } };
            if let Ok(b) = self.rt().CreateBitmapBrush(bmp, Some(&D2D1_BITMAP_BRUSH_PROPERTIES { interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, ..Default::default() }), Some(&props)) {
                self.rt().FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius }, &b);
            }
        }
    }

    /// A soft shadow for something resting on the page.
    pub fn lift(&self, r: Rect, radius: f32, strength: f32) {
        if !self.sees(&r.inset(-8.0, -8.0)) {
            return;
        }
        for i in 1..=5 {
            let i = i as f32;
            self.round(Rect { y: r.y + 1.0 + i * 0.6, ..r }.inset(-i * 0.9, -i * 0.9), radius + i * 0.9, rgb(0x06180F).alpha(0.05 * strength));
        }
    }

    /// The website's button: a soft gradient, a lit top edge and a darker outline.
    pub fn main_button(&self, r: Rect, label: &str, font: Font, (top, bottom): (Color, Color), hover: bool) {
        let radius = (r.h * 0.28).min(14.0);
        let up = |c: Color| if hover { c.mix(rgb(0xFFFFFF), 0.09) } else { c };
        self.round(Rect { y: r.y + 1.5, ..r }, radius, rgb(0x06180F).alpha(0.22));
        if let Some(b) = self.gradient((Vector2 { X: 0.0, Y: r.y }, up(top)), (Vector2 { X: 0.0, Y: r.bottom() }, up(bottom))) {
            unsafe { self.rt().FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius }, &b) }
        }
        self.outline(r, radius, bottom.mix(rgb(0), 0.28));
        self.fill(Rect::new(r.x + radius, r.y + 1.0, r.w - 2.0 * radius, 1.0), rgb(0xFFFFFF).alpha(0.26));
        self.text(label, r, font, rgb(0xFFFFFF), Align::Center);
    }

    /// A switch, 38 by 22.
    pub fn switch(&self, r: Rect, on: bool, main: Color, off: Color) {
        self.round(r, r.h / 2.0, if on { main } else { off });
        let d = r.h - 6.0;
        let x = if on { r.right() - d - 3.0 } else { r.x + 3.0 };
        self.round(Rect::new(x, r.y + 3.5, d, d), d / 2.0, rgb(0x06180F).alpha(0.25));
        self.round(Rect::new(x, r.y + 3.0, d, d), d / 2.0, rgb(0xFFFFFF));
    }

    pub fn ellipse(&self, r: Rect, c: Color, filled: bool) {
        let (rx, ry) = (r.w / 2.0, r.h / 2.0);
        let e = D2D1_ELLIPSE { point: Vector2 { X: r.x + rx, Y: r.y + ry }, radiusX: rx, radiusY: ry };
        if let Some(b) = self.brush(c) {
            unsafe {
                if filled { self.rt().FillEllipse(&e, &b) } else { self.rt().DrawEllipse(&e, &b, 1.0, None) }
            }
        }
    }

    pub fn outline(&self, r: Rect, radius: f32, c: Color) {
        if !self.sees(&r) {
            return;
        }
        if let Some(b) = self.brush(c) {
            let r = r.inset(0.5, 0.5);
            unsafe { self.rt().DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius }, &b, 1.0, None) }
        }
    }

    pub fn clip(&self, r: Rect, f: impl FnOnce()) {
        unsafe {
            self.rt().PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_ALIASED);
            f();
            self.rt().PopAxisAlignedClip();
        }
    }

    pub fn image(&self, bmp: &ID2D1Bitmap, r: Rect, opacity: f32) {
        if !self.sees(&r) {
            return;
        }
        unsafe { self.rt().DrawBitmap(bmp, Some(&r.d2d()), opacity, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None) }
    }

    /// Draws one frame of a strip of `count` pictures side by side.
    pub fn frame(&self, strip: &ID2D1Bitmap, count: u32, i: u32, r: Rect) {
        unsafe {
            let size = strip.GetSize();
            let w = size.width / count as f32;
            let from = Rect::new(w * (i % count) as f32, 0.0, w, size.height).d2d();
            self.rt().DrawBitmap(strip, Some(&r.d2d()), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, Some(&from));
        }
    }

    /// Draws one line, centred vertically. Text that doesn't fit fades out instead of
    /// ending in an ellipsis. Returns the width drawn.
    pub fn text(&self, s: &str, r: Rect, font: Font, c: Color, align: Align) -> f32 {
        // What's to the left still counts, as something may be placed after it.
        if s.is_empty() || r.w <= 1.0 || r.y >= self.area.bottom() || r.bottom() <= self.area.y || r.x >= self.area.right() {
            return 0.0;
        }
        let Ok((layout, width)) = self.gfx.line(s, font, r.w, r.h, align) else { return 0.0 };
        if r.right() <= self.area.x {
            return width.min(r.w);
        }
        unsafe {
            let fits = width <= r.w + 0.5;
            let brush: Option<ID2D1Brush> = if fits {
                self.brush(c).and_then(|b| b.cast().ok())
            } else {
                let at = |x: f32| Vector2 { X: x, Y: r.y };
                self.gradient((at((r.right() - 26.0).max(r.x)), c), (at(r.right()), c.alpha(0.0))).and_then(|b| b.cast().ok())
            };
            if let Some(brush) = brush {
                self.rt().DrawTextLayout(Vector2 { X: r.x, Y: r.y }, &layout, &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
            }
        }
        width.min(r.w)
    }

    pub fn icon(&self, glyph: &str, r: Rect, c: Color) {
        self.text(glyph, r, Font::Icon, c, Align::Center);
    }

    pub fn icon_small(&self, glyph: &str, r: Rect, c: Color) {
        self.text(glyph, r, Font::IconSmall, c, Align::Center);
    }

    pub fn measure(&self, s: &str, font: Font) -> f32 {
        self.gfx.measure(s, font)
    }
}

/// Fills a small per-pixel-alpha window with everything outside a rounded corner, to round
/// off the bottom of the page, which is another process's window and can't be clipped smoothly.
pub fn paint_corner(hwnd: HWND, size: i32, right: bool, c: Color) -> Result<()> {
    use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};
    unsafe {
        let mem = CreateCompatibleDC(None);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bmp = CreateDIBSection(Some(mem), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let px = std::slice::from_raw_parts_mut(bits as *mut u32, (size * size) as usize);
        let radius = size as f32;
        for y in 0..size {
            for x in 0..size {
                let dx = if right { x as f32 + 0.5 } else { radius - x as f32 - 0.5 };
                let dy = y as f32 + 0.5;
                let a = ((dx * dx + dy * dy).sqrt() - radius + 0.5).clamp(0.0, 1.0);
                let m = |v: u8| (v as f32 * a).round() as u32;
                px[(y * size + x) as usize] = ((a * 255.0).round() as u32) << 24 | m(c.r) << 16 | m(c.g) << 8 | m(c.b);
            }
        }
        let old = SelectObject(mem, bmp.into());
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
        let r = UpdateLayeredWindow(hwnd, None, None, Some(&SIZE { cx: size, cy: size }), Some(mem), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA);
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        r
    }
}
