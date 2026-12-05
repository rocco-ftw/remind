//! Small 2D painter on top of tiny-skia.
//!
//! Everything takes *logical* CSS pixels and scales to device pixels internally,
//! so the same layout code works at any DPI. Paths are built in device space and
//! painted with an identity transform, which keeps gradient coordinates
//! predictable.

use tiny_skia::{
    Color, FillRule, GradientStop, LinearGradient, Mask, Paint, Path, PathBuilder, Pixmap, Point,
    Rect, SpreadMode, Stroke, Transform,
};

/// Axis-aligned rectangle in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl R {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> R {
        R { x, y, w, h }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn inset(&self, d: f32) -> R {
        R::new(self.x + d, self.y + d, self.w - 2.0 * d, self.h - 2.0 * d)
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }
    pub fn center_y(&self) -> f32 {
        self.y + self.h / 2.0
    }
}

pub struct Canvas {
    pub pixmap: Pixmap,
    pub scale: f32,
}

impl Canvas {
    pub fn new(w: u32, h: u32, scale: f32) -> Option<Canvas> {
        Some(Canvas { pixmap: Pixmap::new(w, h)?, scale })
    }

    pub fn from_pixmap(pixmap: Pixmap, scale: f32) -> Canvas {
        Canvas { pixmap, scale }
    }

    pub fn width(&self) -> u32 {
        self.pixmap.width()
    }
    pub fn height(&self) -> u32 {
        self.pixmap.height()
    }

    fn p(&self, v: f32) -> f32 {
        v * self.scale
    }

    fn rect(&self, r: R) -> Option<Rect> {
        Rect::from_xywh(self.p(r.x), self.p(r.y), self.p(r.w), self.p(r.h))
    }

    /// Rounded-rectangle path in device pixels.
    pub fn rr_path(&self, r: R, radius: f32) -> Option<Path> {
        let (x, y) = (self.p(r.x), self.p(r.y));
        let (w, h) = (self.p(r.w), self.p(r.h));
        if !(w > 0.0 && h > 0.0) {
            return None;
        }
        let rad = self.p(radius).min(w / 2.0).min(h / 2.0).max(0.0);
        let mut pb = PathBuilder::new();
        if rad <= 0.01 {
            pb.push_rect(Rect::from_xywh(x, y, w, h)?);
            return pb.finish();
        }
        let k = rad * 0.552_284_8;
        pb.move_to(x + rad, y);
        pb.line_to(x + w - rad, y);
        pb.cubic_to(x + w - rad + k, y, x + w, y + rad - k, x + w, y + rad);
        pb.line_to(x + w, y + h - rad);
        pb.cubic_to(x + w, y + h - rad + k, x + w - rad + k, y + h, x + w - rad, y + h);
        pb.line_to(x + rad, y + h);
        pb.cubic_to(x + rad - k, y + h, x, y + h - rad + k, x, y + h - rad);
        pb.line_to(x, y + rad);
        pb.cubic_to(x, y + rad - k, x + rad - k, y, x + rad, y);
        pb.close();
        pb.finish()
    }

    pub fn fill_all(&mut self, color: Color) {
        self.pixmap.fill(color);
    }

    /// `background: rgba(0,0,0,a)` over everything. tiny-skia stores
    /// premultiplied pixels, and scaling a premultiplied color by `1-a` is
    /// exactly the source-over result, so the alpha channel is left alone.
    pub fn dim(&mut self, a: f32) {
        let k = (1.0 - a).clamp(0.0, 1.0);
        let mut lut = [0u8; 256];
        for (i, v) in lut.iter_mut().enumerate() {
            *v = (i as f32 * k).round() as u8;
        }
        for px in self.pixmap.data_mut().chunks_exact_mut(4) {
            px[0] = lut[px[0] as usize];
            px[1] = lut[px[1] as usize];
            px[2] = lut[px[2] as usize];
        }
    }

    /// Copies whole pixel rows from `src`, used to clip dialog content that
    /// scrolls past the panel's padding box.
    pub fn copy_rows(&mut self, src: &Pixmap, y0: u32, y1: u32) {
        self.copy_band(src, y0, y1, 0, self.pixmap.width());
    }

    /// Copies a horizontal band of pixels, leaving the rest of the canvas
    /// untouched. Used to clip the scrolling page under a fixed header.
    pub fn copy_band(&mut self, src: &Pixmap, y0: u32, y1: u32, x0: u32, x1: u32) {
        if src.width() != self.pixmap.width() || src.height() != self.pixmap.height() {
            return;
        }
        let w = self.pixmap.width();
        let y0 = y0.min(self.pixmap.height());
        let y1 = y1.min(self.pixmap.height());
        let x0 = x0.min(w);
        let x1 = x1.min(w);
        if y1 <= y0 || x1 <= x0 {
            return;
        }
        let stride = w as usize * 4;
        let dst = self.pixmap.data_mut();
        let src = src.data();
        for y in y0..y1 {
            let row = y as usize * stride;
            dst[row + x0 as usize * 4..row + x1 as usize * 4]
                .copy_from_slice(&src[row + x0 as usize * 4..row + x1 as usize * 4]);
        }
    }

    pub fn fill(&mut self, r: R, color: Color) {
        let Some(rect) = self.rect(r) else { return };
        let mut paint = Paint::default();
        paint.set_color(color);
        self.pixmap.fill_rect(rect, &paint, Transform::identity(), None);
    }

    pub fn fill_rr(&mut self, r: R, radius: f32, color: Color) {
        let Some(path) = self.rr_path(r, radius) else { return };
        let mut paint = Paint::default();
        paint.set_color(color);
        self.pixmap
            .fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }

    /// Vertical `linear-gradient(180deg, top, bottom)` clipped to a rounded rect.
    pub fn fill_rr_vgrad(&mut self, r: R, radius: f32, top: Color, bottom: Color) {
        let Some(path) = self.rr_path(r, radius) else { return };
        let (x0, y0, y1) = (self.p(r.x), self.p(r.y), self.p(r.bottom()));
        let Some(shader) = LinearGradient::new(
            Point::from_xy(x0, y0),
            Point::from_xy(x0, y1),
            vec![GradientStop::new(0.0, top), GradientStop::new(1.0, bottom)],
            SpreadMode::Pad,
            Transform::identity(),
        ) else {
            return;
        };
        let mut paint = Paint::default();
        paint.shader = shader;
        self.pixmap
            .fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }

    /// Horizontal gradient clipped to a rounded rect.
    pub fn fill_rr_hgrad(&mut self, r: R, radius: f32, left: Color, right: Color) {
        let Some(path) = self.rr_path(r, radius) else { return };
        let (x0, x1, y0) = (self.p(r.x), self.p(r.right()), self.p(r.y));
        let Some(shader) = LinearGradient::new(
            Point::from_xy(x0, y0),
            Point::from_xy(x1, y0),
            vec![GradientStop::new(0.0, left), GradientStop::new(1.0, right)],
            SpreadMode::Pad,
            Transform::identity(),
        ) else {
            return;
        };
        let mut paint = Paint::default();
        paint.shader = shader;
        self.pixmap
            .fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }

    /// Even-odd fill of `outer` minus `inner`, i.e. a 1px ring with rounded corners.
    pub fn fill_ring_rr(
        &mut self,
        outer: R,
        outer_radius: f32,
        inner: R,
        inner_radius: f32,
        color: Color,
    ) {
        let (Some(o), Some(i)) = (self.rr_path(outer, outer_radius), self.rr_path(inner, inner_radius))
        else {
            return;
        };
        let mut pb = PathBuilder::new();
        pb.push_path(&o);
        pb.push_path(&i);
        let Some(path) = pb.finish() else { return };
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        self.pixmap
            .fill_path(&path, &paint, FillRule::EvenOdd, Transform::identity(), None);
    }

    /// Horizontal gradient with explicit stops, clipped to a rounded rect.
    pub fn fill_rr_hgrad_stops(&mut self, r: R, radius: f32, stops: &[(f32, Color)]) {
        let Some(path) = self.rr_path(r, radius) else { return };
        let (x0, x1, y0) = (self.p(r.x), self.p(r.right()), self.p(r.y));
        let stops: Vec<GradientStop> =
            stops.iter().map(|(p, c)| GradientStop::new(*p, *c)).collect();
        let Some(shader) = LinearGradient::new(
            Point::from_xy(x0, y0),
            Point::from_xy(x1, y0),
            stops,
            SpreadMode::Pad,
            Transform::identity(),
        ) else {
            return;
        };
        let mut paint = Paint::default();
        paint.shader = shader;
        self.pixmap
            .fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }

    /// A mask the size of the canvas filled with a rounded rect, for clipping.
    pub fn rr_mask(&self, r: R, radius: f32) -> Option<Mask> {
        let mut mask = Mask::new(self.width(), self.height())?;
        let path = self.rr_path(r, radius)?;
        mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
        Some(mask)
    }

    /// Fills a rounded rect only where `mask` is opaque.
    pub fn fill_rr_masked(&mut self, r: R, radius: f32, color: Color, mask: &Mask) {
        let Some(path) = self.rr_path(r, radius) else { return };
        let mut paint = Paint::default();
        paint.set_color(color);
        self.pixmap
            .fill_path(&path, &paint, FillRule::Winding, Transform::identity(), Some(mask));
    }

    /// Vertical gradient over an arbitrary span, clipped to a rounded rect.
    pub fn fill_rr_vgrad_span(
        &mut self,
        r: R,
        radius: f32,
        y0: f32,
        y1: f32,
        top: Color,
        bottom: Color,
    ) {
        let Some(path) = self.rr_path(r, radius) else { return };
        let Some(shader) = LinearGradient::new(
            Point::from_xy(0.0, self.p(y0)),
            Point::from_xy(0.0, self.p(y1)),
            vec![GradientStop::new(0.0, top), GradientStop::new(1.0, bottom)],
            SpreadMode::Pad,
            Transform::identity(),
        ) else {
            return;
        };
        let mut paint = Paint::default();
        paint.shader = shader;
        self.pixmap
            .fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }

    /// 1px (logical) CSS border drawn inside the rounded rect.
    pub fn stroke_rr(&mut self, r: R, radius: f32, width: f32, color: Color) {
        let w = width.max(0.01);
        let inner = R::new(r.x + w / 2.0, r.y + w / 2.0, r.w - w, r.h - w);
        if inner.w <= 0.0 || inner.h <= 0.0 {
            return;
        }
        let Some(path) = self.rr_path(inner, (radius - w / 2.0).max(0.0)) else {
            return;
        };
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        let stroke = Stroke {
            width: self.p(w),
            line_cap: tiny_skia::LineCap::Round,
            line_join: tiny_skia::LineJoin::Round,
            ..Stroke::default()
        };
        self.pixmap
            .stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }

    pub fn circle(&mut self, cx: f32, cy: f32, radius: f32, color: Color) {
        let Some(path) = PathBuilder::from_circle(self.p(cx), self.p(cy), self.p(radius)) else {
            return;
        };
        let mut paint = Paint::default();
        paint.set_color(color);
        self.pixmap
            .fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }

    /// Filled path already in device pixels.
    pub fn fill_path(&mut self, path: &Path, color: Color) {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        self.pixmap
            .fill_path(path, &paint, FillRule::Winding, Transform::identity(), None);
    }

    /// Stroked path already in device pixels.
    pub fn stroke_path(&mut self, path: &Path, width: f32, color: Color) {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        let stroke = Stroke {
            width,
            line_cap: tiny_skia::LineCap::Round,
            line_join: tiny_skia::LineJoin::Round,
            ..Stroke::default()
        };
        self.pixmap
            .stroke_path(path, &paint, &stroke, Transform::identity(), None);
    }

    /// Device-pixel vertical hairline, snapped to the pixel grid.
    pub fn vline(&mut self, x: f32, y: f32, h: f32, color: Color) {
        let dx = self.p(x).round();
        let dy = self.p(y).round();
        let dw = (self.scale).round().max(1.0);
        let dh = self.p(h).round();
        if let Some(rect) = Rect::from_xywh(dx, dy, dw, dh) {
            let mut paint = Paint::default();
            paint.set_color(color);
            self.pixmap.fill_rect(rect, &paint, Transform::identity(), None);
        }
    }

    /// Device-pixel horizontal hairline, snapped to the pixel grid.
    pub fn hline(&mut self, x: f32, y: f32, w: f32, color: Color) {
        let dx = self.p(x).round();
        let dy = self.p(y).round();
        let dw = self.p(w).round();
        let dh = (self.scale).round().max(1.0);
        if let Some(rect) = Rect::from_xywh(dx, dy, dw, dh) {
            let mut paint = Paint::default();
            paint.set_color(color);
            self.pixmap.fill_rect(rect, &paint, Transform::identity(), None);
        }
    }

    /// CSS `box-shadow: dx dy blur spread color` composited over what is
    /// already painted. Spreads at least as large as the corner radius leave
    /// sharp corners, which is true for every shadow in the design, so the
    /// blur of a rectangle is exact: a separable Gaussian per axis.
    pub fn drop_shadow(&mut self, r: R, dx: f32, dy: f32, blur: f32, spread: f32, color: Color) {
        let s = R::new(
            r.x + dx - spread,
            r.y + dy - spread,
            r.w + 2.0 * spread,
            r.h + 2.0 * spread,
        );
        let alpha = color.alpha();
        if s.w <= 0.0 || s.h <= 0.0 || alpha <= 0.0 {
            return;
        }
        let sigma = (blur * 0.5).max(0.01);
        let k = 1.0 / (sigma * std::f32::consts::SQRT_2);
        let reach = (3.2 * sigma * self.scale).ceil() as i32;
        let x0 = (self.p(s.x)).floor() as i32 - reach;
        let x1 = (self.p(s.right())).ceil() as i32 + reach;
        let y0 = (self.p(s.y)).floor() as i32 - reach;
        let y1 = (self.p(s.bottom())).ceil() as i32 + reach;
        let (w, h) = (self.pixmap.width() as i32, self.pixmap.height() as i32);
        let (red, green, blue) = (
            (color.red() * 255.0).round() as u8,
            (color.green() * 255.0).round() as u8,
            (color.blue() * 255.0).round() as u8,
        );
        let (sx0, sx1) = (self.p(s.x), self.p(s.right()));
        let (sy0, sy1) = (self.p(s.y), self.p(s.bottom()));
        let xa = x0.max(0);
        let xb = x1.min(w - 1);
        if xb < xa {
            return;
        }
        // The blur is separable, so the horizontal factor only depends on the
        // column: compute it once instead of once per pixel.
        let mut cx = Vec::with_capacity((xb - xa + 1) as usize);
        for px in xa..=xb {
            cx.push(0.5 * (erf((px as f32 + 0.5 - sx0) * k) - erf((px as f32 + 0.5 - sx1) * k)));
        }
        let data = self.pixmap.data_mut();
        for py in y0.max(0)..=y1.min(h - 1) {
            let cy = 0.5 * (erf((py as f32 + 0.5 - sy0) * k) - erf((py as f32 + 0.5 - sy1) * k));
            if cy <= 0.0 {
                continue;
            }
            let row = py as usize * w as usize * 4;
            for (i, px) in (xa..=xb).enumerate() {
                let a = alpha * cx[i] * cy;
                if a <= 0.001 {
                    continue;
                }
                let a8 = (a * 255.0).round() as u32;
                if a8 == 0 {
                    continue;
                }
                let inv = 255 - a8;
                let idx = row + px as usize * 4;
                let (sr, sg, sb) = (red as u32 * a8, green as u32 * a8, blue as u32 * a8);
                data[idx] = ((sr + data[idx] as u32 * inv + 127) / 255) as u8;
                data[idx + 1] = ((sg + data[idx + 1] as u32 * inv + 127) / 255) as u8;
                data[idx + 2] = ((sb + data[idx + 2] as u32 * inv + 127) / 255) as u8;
                data[idx + 3] = ((a8 * 255 + data[idx + 3] as u32 * inv + 127) / 255) as u8;
            }
        }
    }

    /// Source-over blend of a straight-alpha color onto a premultiplied pixel.
    #[inline]
    pub fn blend_u8(&mut self, x: i32, y: i32, r: u8, g: u8, b: u8, a: u8) {
        if a == 0 {
            return;
        }
        let (w, h) = (self.pixmap.width() as i32, self.pixmap.height() as i32);
        if x < 0 || y < 0 || x >= w || y >= h {
            return;
        }
        let idx = ((y as u32 * self.pixmap.width() + x as u32) * 4) as usize;
        let data = self.pixmap.data_mut();
        let sa = a as u32;
        let inv = 255 - sa;
        data[idx] = ((r as u32 * sa + data[idx] as u32 * inv + 127) / 255) as u8;
        data[idx + 1] = ((g as u32 * sa + data[idx + 1] as u32 * inv + 127) / 255) as u8;
        data[idx + 2] = ((b as u32 * sa + data[idx + 2] as u32 * inv + 127) / 255) as u8;
        data[idx + 3] = ((sa * 255 + data[idx + 3] as u32 * inv + 127) / 255) as u8;
    }

    /// Blits a premultiplied RGBA pixmap at a device-pixel position.
    pub fn blit(&mut self, src: &Pixmap, dx: i32, dy: i32) {
        self.blit_alpha(src, dx, dy, 1.0);
    }

    /// Blits a premultiplied pixmap with a group opacity, matching CSS `opacity`.
    pub fn blit_alpha(&mut self, src: &Pixmap, dx: i32, dy: i32, alpha: f32) {
        if alpha <= 0.0 {
            return;
        }
        let k = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
        if k == 0 {
            return;
        }
        let (sw, sh) = (src.width() as i32, src.height() as i32);
        let (dw, dh) = (self.pixmap.width() as i32, self.pixmap.height() as i32);
        let sdata = src.data();
        let ddata = self.pixmap.data_mut();
        for sy in 0..sh {
            let ty = dy + sy;
            if ty < 0 || ty >= dh {
                continue;
            }
            for sx in 0..sw {
                let tx = dx + sx;
                if tx < 0 || tx >= dw {
                    continue;
                }
                let si = ((sy * sw + sx) * 4) as usize;
                let sa = (sdata[si + 3] as u32 * k + 127) / 255;
                if sa == 0 {
                    continue;
                }
                let di = ((ty * dw + tx) * 4) as usize;
                let inv = 255 - sa;
                ddata[di] =
                    ((sdata[si] as u32 * k + ddata[di] as u32 * inv + 127) / 255) as u8;
                ddata[di + 1] =
                    ((sdata[si + 1] as u32 * k + ddata[di + 1] as u32 * inv + 127) / 255) as u8;
                ddata[di + 2] =
                    ((sdata[si + 2] as u32 * k + ddata[di + 2] as u32 * inv + 127) / 255) as u8;
                ddata[di + 3] = ((sa * 255 + ddata[di + 3] as u32 * inv + 127) / 255) as u8;
            }
        }
    }
}

/// Abramowitz & Stegun 7.1.26, |error| < 1.5e-7.
fn erf(x: f32) -> f32 {
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let x = x.abs();
    let t = 1.0 / (1.0 + 0.327_591_1 * x);
    let y = 1.0
        - (((((1.061_405_429 * t - 1.453_152_027) * t) + 1.421_413_741) * t - 0.284_496_736) * t
            + 0.254_829_592)
            * t
            * (-x * x).exp();
    sign * y
}

/// Box-filtered downscale, used for the brand mark.
pub fn downscale(src: &Pixmap, tw: u32, th: u32) -> Option<Pixmap> {
    if tw == 0 || th == 0 {
        return None;
    }
    let mut out = Pixmap::new(tw, th)?;
    let (sw, sh) = (src.width(), src.height());
    let sdata = src.data();
    let odata = out.data_mut();
    for ty in 0..th {
        let y0 = (ty as u64 * sh as u64 / th as u64) as u32;
        let y1 = (((ty as u64 + 1) * sh as u64 / th as u64) as u32).max(y0 + 1).min(sh);
        for tx in 0..tw {
            let x0 = (tx as u64 * sw as u64 / tw as u64) as u32;
            let x1 = (((tx as u64 + 1) * sw as u64 / tw as u64) as u32).max(x0 + 1).min(sw);
            let (mut r, mut g, mut b, mut a, mut n) = (0u32, 0u32, 0u32, 0u32, 0u32);
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let i = ((sy * sw + sx) * 4) as usize;
                    r += sdata[i] as u32;
                    g += sdata[i + 1] as u32;
                    b += sdata[i + 2] as u32;
                    a += sdata[i + 3] as u32;
                    n += 1;
                }
            }
            if n == 0 {
                continue;
            }
            let o = ((ty * tw + tx) * 4) as usize;
            odata[o] = (r / n) as u8;
            odata[o + 1] = (g / n) as u8;
            odata[o + 2] = (b / n) as u8;
            odata[o + 3] = (a / n) as u8;
        }
    }
    Some(out)
}

/// Separable three-pass box blur, the usual fast approximation of the
/// `backdrop-filter: blur(6px)` Gaussian. Premultiplied data, so alpha edges
/// stay correct.
pub fn blur(src: &Pixmap, radius: u32) -> Pixmap {
    let (w, h) = (src.width() as usize, src.height() as usize);
    let mut cur: Vec<u8> = src.data().to_vec();
    let mut tmp: Vec<u8> = vec![0; cur.len()];
    let r = radius as usize;
    let n = (2 * r + 1) as u64;
    // Exact division by the (runtime) window size via reciprocal multiply:
    // sums stay below 255 * 15, far from the range where this can round down.
    let mul = (1u64 << 32) / n + 1;
    let mut sums = vec![0u32; w * 4];
    for _ in 0..3 {
        // Horizontal: sliding window along each row, all channels at once.
        for y in 0..h {
            let row = y * w * 4;
            let mut s = [0u32; 4];
            for i in 0..=2 * r {
                let x = i.saturating_sub(r).min(w - 1);
                for c in 0..4 {
                    s[c] += cur[row + x * 4 + c] as u32;
                }
            }
            for x in 0..w {
                for c in 0..4 {
                    tmp[row + x * 4 + c] = ((s[c] as u64 * mul) >> 32) as u8;
                }
                let add = (x + r + 1).min(w - 1);
                let sub = x.saturating_sub(r);
                for c in 0..4 {
                    s[c] += cur[row + add * 4 + c] as u32;
                    s[c] -= cur[row + sub * 4 + c] as u32;
                }
            }
        }
        // Vertical: keep one running sum per pixel column and walk the rows in
        // order, so the pass stays cache-friendly instead of striding columns.
        sums.fill(0);
        for i in 0..=2 * r {
            let y = i.saturating_sub(r).min(h - 1);
            let row = y * w * 4;
            for k in 0..w * 4 {
                sums[k] += tmp[row + k] as u32;
            }
        }
        for y in 0..h {
            let row = y * w * 4;
            for k in 0..w * 4 {
                cur[row + k] = ((sums[k] as u64 * mul) >> 32) as u8;
            }
            let add = (y + r + 1).min(h - 1);
            let sub = y.saturating_sub(r);
            let arow = add * w * 4;
            let srow = sub * w * 4;
            for k in 0..w * 4 {
                sums[k] += tmp[arow + k] as u32;
                sums[k] -= tmp[srow + k] as u32;
            }
        }
    }
    let mut out = Pixmap::new(w as u32, h as u32).unwrap_or_else(|| Pixmap::new(1, 1).unwrap());
    out.data_mut().copy_from_slice(&cur);
    out
}
