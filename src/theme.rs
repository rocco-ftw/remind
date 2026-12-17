//! Design tokens ported 1:1 from `app/src/styles.css`.
//!
//! Every value here has a matching CSS custom property in the web app. Keeping
//! them in one place is what makes a pixel-level comparison possible.

use tiny_skia::Color;

// CSS design tokens kept 1:1 with app/src/styles.css. Currently unused:
// surface, raise, btn_hover, brand_hi, green, blue_bg, green_bg, amber_bg,
// ring. Kept deliberately for token parity; delete here as the CSS drops them.
#[allow(dead_code)]
#[derive(Clone, Copy)]
pub struct Theme {
    pub dark: bool,

    pub bg: Color,
    pub surface: Color,
    pub raise: Color,
    pub panel_top: Color,
    pub panel_bottom: Color,
    pub surface_fade: Color,

    pub hover: Color,
    pub select: Color,
    pub line: Color,
    pub line_strong: Color,

    pub ink: Color,
    pub muted: Color,
    pub faint: Color,

    pub btn_bg: Color,
    pub btn_fg: Color,
    pub btn_hover: Color,

    pub brand: Color,
    pub brand_hi: Color,
    pub brand_bg: Color,
    pub brand_line: Color,

    pub blue: Color,
    pub green: Color,
    pub red: Color,
    pub amber: Color,

    pub blue_bg: Color,
    pub green_bg: Color,
    pub red_bg: Color,
    pub amber_bg: Color,

    pub ring: Color,
    pub focus_soft: Color,
}

/// `#rrggbb` to an opaque color.
pub fn rgb(hex: u32) -> Color {
    Color::from_rgba8(
        ((hex >> 16) & 0xff) as u8,
        ((hex >> 8) & 0xff) as u8,
        (hex & 0xff) as u8,
        255,
    )
}

/// `rgba(r, g, b, a)` with `a` in 0..=1, matching the CSS notation.
pub fn rgba(r: u8, g: u8, b: u8, a: f32) -> Color {
    Color::from_rgba8(r, g, b, (a.clamp(0.0, 1.0) * 255.0).round() as u8)
}

impl Theme {
    pub fn dark() -> Theme {
        Theme {
            dark: true,
            bg: rgb(0x000000),
            surface: rgb(0x08080a),
            raise: rgb(0x101012),
            panel_top: rgb(0x121214),
            panel_bottom: rgb(0x08080a),
            surface_fade: rgba(16, 16, 19, 0.97),
            hover: rgba(255, 255, 255, 0.045),
            select: rgba(255, 255, 255, 0.075),
            line: rgba(255, 255, 255, 0.075),
            line_strong: rgba(255, 255, 255, 0.16),
            ink: rgb(0xf0f0f0),
            muted: rgb(0xa1a4a5),
            faint: rgb(0x74777a),
            btn_bg: rgb(0xf5f5f5),
            btn_fg: rgb(0x0a0a0a),
            btn_hover: rgb(0xdedede),
            brand: rgb(0x2f7cf6),
            brand_hi: rgb(0x3fb6f7),
            brand_bg: rgba(47, 124, 246, 0.14),
            brand_line: rgba(70, 140, 255, 0.3),
            blue: rgb(0x8fb9ff),
            green: rgb(0x8ae0b0),
            red: rgb(0xff8f93),
            amber: rgb(0xe8c88a),
            blue_bg: rgba(47, 124, 246, 0.13),
            green_bg: rgba(90, 220, 150, 0.11),
            red_bg: rgba(255, 110, 115, 0.12),
            amber_bg: rgba(240, 190, 110, 0.12),
            ring: rgba(96, 165, 250, 0.62),
            focus_soft: rgba(47, 124, 246, 0.16),
        }
    }

    /// Light palette. Deliberately diverges from the stylesheet's pure-white
    /// canvas: a soft gray canvas (#f3f3f3, matched in `paint_chrome`) lets
    /// white cards and panels separate from the background, with stronger
    /// hairlines and darker secondary text than the CSS tokens.
    pub fn light() -> Theme {
        Theme {
            dark: false,
            bg: rgb(0xf3f3f3),
            surface: rgb(0xfbfbfb),
            raise: rgb(0xf4f4f5),
            panel_top: rgb(0xffffff),
            panel_bottom: rgb(0xe9eaea),
            surface_fade: rgba(243, 243, 243, 0.97),
            hover: rgba(0, 0, 0, 0.055),
            select: rgba(0, 0, 0, 0.10),
            line: rgba(0, 0, 0, 0.13),
            line_strong: rgba(0, 0, 0, 0.26),
            ink: rgb(0x0a0a0a),
            muted: rgb(0x5f6366),
            faint: rgb(0x666b6f),
            btn_bg: rgb(0x0a0a0a),
            btn_fg: rgb(0xffffff),
            btn_hover: rgb(0x2a2a2a),
            brand: rgb(0x2563eb),
            brand_hi: rgb(0x0ea5e9),
            brand_bg: rgba(37, 99, 235, 0.1),
            brand_line: rgba(37, 99, 235, 0.28),
            blue: rgb(0x2b5fd9),
            green: rgb(0x157a4d),
            red: rgb(0xc62828),
            amber: rgb(0x8a5d00),
            blue_bg: rgba(37, 99, 235, 0.09),
            green_bg: rgba(21, 122, 77, 0.09),
            red_bg: rgba(198, 40, 40, 0.08),
            amber_bg: rgba(160, 110, 10, 0.1),
            ring: rgba(37, 99, 235, 0.55),
            focus_soft: rgba(37, 99, 235, 0.12),
        }
    }

    fn duo<T>(&self, dark: T, light: T) -> T {
        if self.dark {
            dark
        } else {
            light
        }
    }

    /// `linear-gradient(180deg, #2f7cf6 0%, #1d55d8 100%)`; the top stop is
    /// exactly the `brand` token in both modes.
    pub fn primary_top(&self) -> Color {
        self.brand
    }
    pub fn primary_bottom(&self) -> Color {
        self.duo(rgb(0x1d55d8), rgb(0x1d4ed8))
    }
    pub fn primary_border(&self) -> Color {
        rgba(130, 180, 255, 0.45)
    }

    /// The stylesheet's translucent white overlays. In light mode the same
    /// alphas become black so hover, pressed and filled states stay visible.
    pub fn wash(&self, a: f32) -> Color {
        self.duo(rgba(255, 255, 255, a), rgba(0, 0, 0, a))
    }

    /// Opaque floating surface (date picker, dropdown menu).
    pub fn popover(&self) -> Color {
        self.duo(rgb(0x101012), self.panel_top)
    }

    /// `.card.selected` gradient. The reference hardcodes dark stops; in light
    /// mode use a raised panel so the selected row is still legible.
    pub fn card_select(&self) -> (Color, Color) {
        self.duo(
            (rgb(0x16161a), rgb(0x0a0a0c)),
            (rgb(0xffffff), rgb(0xe2e3e3)),
        )
    }

    /// Dialog panel gradient. The reference hardcodes `#131316 -> #08080a`
    /// even in light mode, which makes dark ink unreadable; follow the panel
    /// tokens there instead.
    pub fn dialog_grad(&self) -> (Color, Color) {
        self.duo(
            (rgb(0x131316), rgb(0x08080a)),
            (self.panel_top, self.panel_bottom),
        )
    }

    /// Popup notification card gradient.
    pub fn toast_grad(&self) -> (Color, Color) {
        self.duo(
            (rgba(24, 24, 27, 0.97), rgba(10, 10, 12, 0.98)),
            (rgba(255, 255, 255, 0.985), rgba(246, 246, 248, 0.99)),
        )
    }

    /// In-window toast banner gradient.
    pub fn toast_banner(&self) -> (Color, Color) {
        self.duo(
            (rgba(28, 28, 31, 0.96), rgba(12, 12, 14, 0.97)),
            (rgba(255, 255, 255, 0.98), rgba(244, 244, 246, 0.99)),
        )
    }

    /// `inset 0 1px 0` highlight on panels and popups.
    pub fn inset_highlight(&self) -> Color {
        self.duo(rgba(255, 255, 255, 0.05), rgba(255, 255, 255, 0.9))
    }
}
