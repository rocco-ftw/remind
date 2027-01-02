//! The 24×24 stroke icon set from `app/src/components/Icon.vue`.

use tiny_skia::{Color, Transform};

use crate::gfx::Canvas;
use crate::svg;

pub fn path_data(name: &str) -> Option<&'static str> {
    Some(match name {
        "check" => "M4 12.5l5 5L20 6.5",
        "pencil" => "M4 20h4L19 9l-4-4L4 16v4z",
        "copy" => "M9 9h11v11H9zM5 15V4h11",
        "trash" => "M4 7h16M10 7V4h4v3M6 7l1 13h10l1-13",
        "plus" => "M12 5v14M5 12h14",
        "search" => "M11 18a7 7 0 100-14 7 7 0 000 14zM20 20l-4.5-4.5",
        "sliders" => "M4 7h9M17 7h3M4 17h3M11 17h9M15 5v4M9 15v4",
        "chevUp" => "M6 15l6-6 6 6",
        "chevDown" => "M6 9l6 6 6-6",
        "chevLeft" => "M15 6l-6 6 6 6",
        "chevRight" => "M9 6l6 6-6 6",
        "text" => "M5 6h14M5 11h14M5 16h9",
        "calendar" => "M4 6h16v14H4zM4 10h16M8 3v4M16 3v4",
        "play" => "M8 5l11 7-11 7z",
        "pause" => "M9 5v14M15 5v14",
        "bell" => "M6 17v-6a6 6 0 1112 0v6l2 2H4zM10 21h4",
        "tag" => "M3 12V4h8l10 10-8 8zM7.5 8.5h.01",
        "snooze" => "M12 8v5l3 2M12 21a8 8 0 100-16 8 8 0 000 16zM4 4l3-2M20 4l-3-2",
        "grid" => "M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z",
        "layers" => "M12 3l9 5-9 5-9-5zM3 13l9 5 9-5",
        "clock" => "M12 21a9 9 0 100-18 9 9 0 000 18zM12 7v5l3 2",
        "alert" => "M12 4l9 16H3zM12 10v4M12 17h.01",
        "repeat" => "M17 2l3 3-3 3M4 11V9a4 4 0 014-4h12M7 22l-3-3 3-3M20 13v2a4 4 0 01-4 4H4",
        "export" => "M12 15V4M7.5 8L12 3.5 16.5 8M4 15v4a1 1 0 001 1h14a1 1 0 001-1v-4",
        // Feather "command": drawn as strokes because U+2318 text
        // shaping overlaps the following glyph in cosmic-text.
        "command" => "M18 3a3 3 0 0 0-3 3v12a3 3 0 0 0 3 3 3 3 0 0 0 3-3 3 3 0 0 0-3-3H6a3 3 0 0 0-3 3 3 3 0 0 0 3 3 3 3 0 0 0 3-3V6a3 3 0 0 0-3-3 3 3 0 0 0-3 3 3 3 0 0 0 3 3h12a3 3 0 0 0 3-3 3 3 0 0 0-3-3z",
        _ => return None,
    })
}

/// Draws an icon with its top-left corner at `(x, y)`.
pub fn draw(c: &mut Canvas, name: &str, x: f32, y: f32, size: f32, color: Color) {
    let Some(d) = path_data(name) else { return };
    let s = size * c.scale / 24.0;
    let Some(path) = svg::build(d, s) else { return };
    let Some(path) = path.transform(Transform::from_translate(x * c.scale, y * c.scale)) else {
        return;
    };
    c.stroke_path(&path, 1.6 * s, color);
}
