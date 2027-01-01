//! Text shaping and rasterization with cosmic-text.
//!
//! Fonts are embedded so the binary is self-contained. Text is shaped at the
//! device scale, which keeps glyphs crisp on high-DPI displays and makes the
//! metrics match the browser at 100% zoom.

use cosmic_text::{
    Attrs, Buffer, Color as CColor, Family, FontSystem, Metrics, Shaping, SwashCache, Weight,
};
use tiny_skia::Color;

use crate::gfx::Canvas;

const SERIF: &[u8] = include_bytes!("../assets/fonts/instrument-serif-400.ttf");
const SERIF_ITALIC: &[u8] = include_bytes!("../assets/fonts/instrument-serif-400-italic.ttf");
const INTER_400: &[u8] = include_bytes!("../assets/fonts/inter-400.ttf");
const INTER_450: &[u8] = include_bytes!("../assets/fonts/inter-450.ttf");
const INTER_500: &[u8] = include_bytes!("../assets/fonts/inter-500.ttf");
const INTER_600: &[u8] = include_bytes!("../assets/fonts/inter-600.ttf");
const INTER_700: &[u8] = include_bytes!("../assets/fonts/inter-700.ttf");
const MONO: &[u8] = include_bytes!("../assets/fonts/jetbrains-mono-400.ttf");

pub const SERIF_NAME: &str = "Instrument Serif";
pub const SANS_NAME: &str = "Inter";
/// Windows' native UI font, resolved from the system font database at
/// runtime for display roles (page titles). Never embedded: Microsoft
/// forbids redistributing Segoe UI in third-party binaries.
pub const SEGOE_NAME: &str = "Segoe UI";
pub const MONO_NAME: &str = "JetBrains Mono";

#[derive(Clone, Copy, Debug)]
pub struct TextMetrics {
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy)]
pub struct TextStyle<'a> {
    pub family: Family<'a>,
    pub size: f32,
    pub weight: Weight,
    pub color: Color,
    /// CSS `letter-spacing`, in logical pixels.
    pub letter_spacing: f32,
    /// CSS `line-height` multiplier.
    pub line_height: f32,
    pub max_width: Option<f32>,
    pub ellipsis: bool,
    pub wrap: bool,
}

impl<'a> TextStyle<'a> {
    pub fn new(family: Family<'a>, size: f32, color: Color) -> Self {
        TextStyle {
            family,
            size,
            weight: Weight::NORMAL,
            color,
            letter_spacing: 0.0,
            line_height: 1.5,
            max_width: None,
            ellipsis: false,
            wrap: false,
        }
    }

    pub fn weight(mut self, weight: Weight) -> Self {
        self.weight = weight;
        self
    }
    pub fn tracking(mut self, em: f32) -> Self {
        self.letter_spacing = em * self.size;
        self
    }
    /// CSS `letter-spacing` as an absolute pixel length. Inherited tracking is a
    /// computed length, so descendants keep the body's `-0.084px` whatever their
    /// own font size is.
    pub fn tracking_px(mut self, px: f32) -> Self {
        self.letter_spacing = px;
        self
    }
    pub fn line_height(mut self, lh: f32) -> Self {
        self.line_height = lh;
        self
    }
    pub fn max_width(mut self, w: f32) -> Self {
        self.max_width = Some(w);
        self
    }
    pub fn ellipsis(mut self, on: bool) -> Self {
        self.ellipsis = on;
        self
    }
    pub fn wrap(mut self, on: bool) -> Self {
        self.wrap = on;
        self
    }
}

/// Identity of a shaped string. Shaping is by far the most expensive part of a
/// frame, so buffers are kept alive and reused while the text and style stay
/// the same (the common case: hovering, typing elsewhere, countdown redraws).
#[derive(Clone, PartialEq, Eq, Hash)]
struct TextKey {
    text: String,
    family: u8,
    size: u32,
    weight: u16,
    letter_spacing: u32,
    line_height: u32,
    max_width: Option<u32>,
    wrap: bool,
    ellipsis: bool,
    scale: u32,
    color: [u8; 3],
    alpha: u8,
}

struct Cached {
    buffer: Buffer,
    metrics: TextMetrics,
    /// First run's `line_y` in logical pixels.
    line_y: f32,
}

const CACHE_MAX: usize = 4096;

pub struct TextSystem {
    fs: FontSystem,
    cache: SwashCache,
    shaped: std::collections::HashMap<TextKey, Cached>,
}

/// Font ascent/descent as a fraction of the em, straight from the `hhea` table.
fn font_ratios(family: Family) -> (f32, f32) {
    match family {
        Family::Name(SEGOE_NAME) => (2210.0 / 2048.0, 514.0 / 2048.0),
        Family::Name(SERIF_NAME) => (990.0 / 1000.0, 310.0 / 1000.0),
        Family::Name(MONO_NAME) => (1020.0 / 1000.0, 300.0 / 1000.0),
        _ => (1984.0 / 2048.0, 494.0 / 2048.0),
    }
}

impl TextSystem {
    pub fn new() -> TextSystem {
        let mut fs = FontSystem::new();
        for font in [
            SERIF,
            SERIF_ITALIC,
            INTER_400,
            INTER_450,
            INTER_500,
            INTER_600,
            INTER_700,
            MONO,
        ] {
            fs.db_mut().load_font_data(font.to_vec());
        }
        TextSystem {
            fs,
            cache: SwashCache::new(),
            shaped: std::collections::HashMap::new(),
        }
    }

    fn key(text: &str, s: &TextStyle, scale: f32) -> TextKey {
        let family = match s.family {
            Family::Name(SERIF_NAME) => 0,
            Family::Name(SANS_NAME) => 1,
            Family::Name(SEGOE_NAME) => 9,
            Family::Name(MONO_NAME) => 2,
            Family::Serif => 3,
            Family::SansSerif => 4,
            Family::Monospace => 5,
            Family::Cursive => 6,
            Family::Fantasy => 7,
            Family::Name(_) => 8,
        };
        let c = s.color.to_color_u8();
        TextKey {
            text: text.to_string(),
            family,
            size: s.size.to_bits(),
            weight: s.weight.0,
            letter_spacing: s.letter_spacing.to_bits(),
            line_height: s.line_height.to_bits(),
            max_width: s.max_width.map(f32::to_bits),
            wrap: s.wrap,
            ellipsis: s.ellipsis,
            scale: scale.to_bits(),
            color: [c.red(), c.green(), c.blue()],
            // `buffer()` currently forces alpha to 255 when shaping, but key
            // it anyway so a future alpha-aware path cannot hit a stale entry.
            alpha: c.alpha(),
        }
    }

    /// Returns a shaped buffer for `text`, reusing a cached one when possible.
    /// The caller hands it back through `store` once done drawing.
    fn shaped(&mut self, text: &str, s: &TextStyle, scale: f32) -> (TextKey, Cached) {
        let key = Self::key(text, s, scale);
        let cached = match self.shaped.remove(&key) {
            Some(c) => c,
            None => self.build(text, s, scale),
        };
        (key, cached)
    }

    fn store(&mut self, key: TextKey, cached: Cached) {
        if self.shaped.len() >= CACHE_MAX {
            self.shaped.clear();
        }
        self.shaped.insert(key, cached);
    }

    fn build(&mut self, text: &str, s: &TextStyle, scale: f32) -> Cached {
        let mut b = self.buffer(text, s, scale);
        let mut m = Self::runs_metrics(&b, scale);

        if s.ellipsis {
            if let Some(max) = s.max_width {
                if m.width > max + 0.5 {
                    // Width grows with `keep` (the ellipsis is fixed), so
                    // binary-search for the largest fitting `keep` in
                    // `0..chars.len()` instead of re-shaping while walking
                    // down one char at a time. Mirrors `clamp_lines` in ui.rs.
                    let chars: Vec<char> = text.chars().collect();
                    let mut lo = 0usize;
                    let mut hi = chars.len().saturating_sub(1);
                    let mut best: Option<(Buffer, TextMetrics)> = None;
                    while lo < hi {
                        let mid = (lo + hi).div_ceil(2);
                        let mut t: String = chars[..mid].iter().collect();
                        t.push('…');
                        let cand = self.buffer(&t, s, scale);
                        let cm = Self::runs_metrics(&cand, scale);
                        if cm.width <= max + 0.5 {
                            best = Some((cand, cm));
                            lo = mid;
                        } else {
                            hi = mid - 1;
                        }
                    }
                    match best {
                        Some((cand, cm)) => {
                            b = cand;
                            m = cm;
                        }
                        None => {
                            // No non-empty prefix fits (or `keep == 0` was
                            // never probed): like the old loop, end on the
                            // bare-ellipsis candidate even if it overflows.
                            let cand = self.buffer("…", s, scale);
                            m = Self::runs_metrics(&cand, scale);
                            b = cand;
                        }
                    }
                }
            }
        }

        let line_y = b.layout_runs().next().map_or(0.0, |r| r.line_y) / scale;
        Cached {
            buffer: b,
            metrics: m,
            line_y,
        }
    }

    fn buffer(&mut self, text: &str, s: &TextStyle, scale: f32) -> Buffer {
        let size = (s.size * scale).max(0.1);
        let lh = size * s.line_height;
        let mut b = Buffer::new(&mut self.fs, Metrics::new(size, lh));
        let width = if s.wrap {
            s.max_width.map(|w| (w * scale).max(0.1))
        } else {
            None
        };
        b.set_size(width, None);
        let color = s.color.to_color_u8();
        // cosmic-text stores advances in em units and adds `letter_spacing` to
        // them before scaling by the font size, so the value it wants is the
        // CSS tracking expressed in em, not in pixels.
        let tracking_em = if s.size > 0.0 {
            s.letter_spacing / s.size
        } else {
            0.0
        };
        let attrs = Attrs::new()
            .family(s.family)
            .weight(s.weight)
            .color(CColor::rgba(color.red(), color.green(), color.blue(), 255))
            .letter_spacing(tracking_em);
        b.set_text(text, &attrs, Shaping::Advanced, None);
        b.shape_until_scroll(&mut self.fs, false);
        b
    }

    fn runs_metrics(b: &Buffer, scale: f32) -> TextMetrics {
        let mut width: f32 = 0.0;
        let mut height: f32 = 0.0;
        for run in b.layout_runs() {
            width = width.max(run.line_w);
            height = height.max(run.line_top + run.line_height);
        }
        TextMetrics {
            width: width / scale,
            height: height / scale,
        }
    }

    fn empty_metrics(s: &TextStyle) -> TextMetrics {
        TextMetrics {
            width: 0.0,
            height: s.size * s.line_height,
        }
    }

    pub fn measure(&mut self, text: &str, s: &TextStyle, scale: f32) -> TextMetrics {
        if text.is_empty() {
            return Self::empty_metrics(s);
        }
        let (key, cached) = self.shaped(text, s, scale);
        let m = cached.metrics;
        self.store(key, cached);
        m
    }

    /// Draws text with its line box top at `(x, y)`. Returns the painted size.
    pub fn draw(
        &mut self,
        c: &mut Canvas,
        x: f32,
        y: f32,
        text: &str,
        s: &TextStyle,
    ) -> TextMetrics {
        if text.is_empty() {
            return Self::empty_metrics(s);
        }
        let scale = c.scale;
        let (key, mut cached) = self.shaped(text, s, scale);
        let m = cached.metrics;

        let lh = s.size * s.line_height;
        // Chrome places the baseline with integer-rounded font metrics, so the
        // half-leading differs from cosmic-text's fractional ascent by a fraction
        // of a pixel. Shift the buffer so the baseline lands where Chrome puts it.
        let (a_em, d_em) = font_ratios(s.family);
        let ascent = (a_em * s.size).round();
        let descent = (d_em * s.size).round();
        let baseline = (lh - (ascent + descent)) / 2.0 + ascent;
        let line_y = cached.line_y;

        let ox = (x * scale).round() as i32;
        let oy = ((y + baseline - line_y) * scale).round() as i32;
        let base = CColor::rgba(255, 255, 255, 255);
        let debug = std::env::var_os("REMIND_TEXT_DEBUG").is_some();
        let mut min_gy = i32::MAX;
        let mut min_gx = i32::MAX;
        cached.buffer.draw(
            &mut self.fs,
            &mut self.cache,
            base,
            |gx, gy, _gw, _gh, col| {
                if debug {
                    min_gy = min_gy.min(gy);
                    min_gx = min_gx.min(gx);
                }
                c.blend_u8(ox + gx, oy + gy, col.r(), col.g(), col.b(), col.a());
            },
        );
        if debug {
            eprintln!(
                "[text] {:?} size={} y={} lh={} a={} d={} base={} line_y={} oy={} gx={} gy={} w={}",
                text,
                s.size,
                y,
                lh,
                ascent,
                descent,
                baseline,
                line_y,
                oy as f32 / scale,
                min_gx,
                min_gy,
                m.width
            );
        }
        self.store(key, cached);
        m
    }

    /// Right-aligned single line: `x` is the right edge.
    pub fn draw_right(
        &mut self,
        c: &mut Canvas,
        x: f32,
        y: f32,
        text: &str,
        s: &TextStyle,
    ) -> TextMetrics {
        let m = self.measure(text, s, c.scale);
        self.draw(c, x - m.width, y, text, s)
    }

    /// Draws a single line vertically centered on the *cap height* of
    /// the text within rect `r`, not the line box. Line boxes include
    /// descender space the visible glyphs may not use, so line-box
    /// centering makes labels sit ~1px low. Cap height ≈ 0.7 × size.
    pub fn draw_centered_cap(
        &mut self,
        c: &mut Canvas,
        x: f32,
        r: crate::gfx::R,
        text: &str,
        s: &TextStyle,
    ) -> TextMetrics {
        let lh = s.size * s.line_height;
        let cap = 0.7 * s.size;
        // Line box top such that the cap band centers in the rect.
        let y = r.y + (r.h - cap) / 2.0 - (lh - cap) / 2.0;
        self.draw(c, x, y, text, s)
    }

    /// Horizontally centered single line within `[x, x + w]`.
    pub fn draw_center(
        &mut self,
        c: &mut Canvas,
        x: f32,
        w: f32,
        y: f32,
        text: &str,
        s: &TextStyle,
    ) -> TextMetrics {
        let m = self.measure(text, s, c.scale);
        self.draw(c, x + (w - m.width) / 2.0, y, text, s)
    }
}
