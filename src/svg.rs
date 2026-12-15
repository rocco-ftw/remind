//! Minimal SVG path parser.
//!
//! The icon set in the web app is a handful of `<path d="...">` strings with
//! `stroke-width: 1.6`, round caps and round joins. Rather than ship a whole SVG
//! stack, this parses the subset of path syntax those icons use (M L H V C S Q
//! T A Z, absolute and relative) and emits a tiny-skia path in device pixels.

use std::f32::consts::PI;

use tiny_skia::{Path, PathBuilder};

#[derive(Clone, Copy, Debug)]
enum Tok {
    Cmd(char),
    Num(f32),
}

/// SVG lets the two arc flags be written without separators, so `100-18` means
/// `large=1 sweep=0 x=0 y=-18`. Insert a space after each flag so the plain
/// number tokenizer sees one value per token.
fn normalize_arc_flags(d: &str) -> String {
    let ch: Vec<char> = d.chars().collect();
    let mut out = String::with_capacity(d.len() + 16);
    let mut i = 0usize;
    let mut cmd = ' ';
    let mut arg = 0usize;
    while i < ch.len() {
        let c = ch[i];
        if c.is_ascii_alphabetic() {
            cmd = c;
            arg = 0;
            out.push(c);
            i += 1;
            continue;
        }
        if c.is_whitespace() || c == ',' {
            out.push(c);
            i += 1;
            continue;
        }
        let upper = cmd.to_ascii_uppercase();
        if upper == 'A' && (arg == 3 || arg == 4) && (c == '0' || c == '1') {
            out.push(c);
            out.push(' ');
            i += 1;
            arg += 1;
            continue;
        }
        let start = i;
        if c == '-' || c == '+' {
            i += 1;
        }
        let mut seen_dot = false;
        while i < ch.len() {
            let c2 = ch[i];
            if c2.is_ascii_digit() {
                i += 1;
            } else if c2 == '.' && !seen_dot {
                seen_dot = true;
                i += 1;
            } else {
                break;
            }
        }
        if i < ch.len() && (ch[i] == 'e' || ch[i] == 'E') {
            let save = i;
            i += 1;
            if i < ch.len() && (ch[i] == '-' || ch[i] == '+') {
                i += 1;
            }
            let mut any = false;
            while i < ch.len() && ch[i].is_ascii_digit() {
                any = true;
                i += 1;
            }
            if !any {
                i = save;
            }
        }
        out.extend(&ch[start..i]);
        arg += 1;
        if upper == 'A' && arg >= 7 {
            arg = 0;
        }
    }
    out
}

fn tokenize(d: &str) -> Vec<Tok> {
    let bytes: Vec<char> = d.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_alphabetic() {
            out.push(Tok::Cmd(c));
            i += 1;
            continue;
        }
        if c.is_whitespace() || c == ',' {
            i += 1;
            continue;
        }
        if c == '-' || c == '+' || c == '.' || c.is_ascii_digit() {
            let start = i;
            if c == '-' || c == '+' {
                i += 1;
            }
            let mut seen_dot = false;
            while i < bytes.len() {
                let ch = bytes[i];
                if ch.is_ascii_digit() {
                    i += 1;
                } else if ch == '.' && !seen_dot {
                    seen_dot = true;
                    i += 1;
                } else {
                    break;
                }
            }
            if i < bytes.len() && (bytes[i] == 'e' || bytes[i] == 'E') {
                let save = i;
                i += 1;
                if i < bytes.len() && (bytes[i] == '-' || bytes[i] == '+') {
                    i += 1;
                }
                let mut digits = false;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    digits = true;
                    i += 1;
                }
                if !digits {
                    i = save;
                }
            }
            let s: String = bytes[start..i].iter().collect();
            if let Ok(v) = s.parse::<f32>() {
                out.push(Tok::Num(v));
            }
            continue;
        }
        i += 1;
    }
    out
}

/// Appends an SVG elliptical arc as cubic Béziers, in scaled coordinates.
#[allow(clippy::too_many_arguments)]
fn arc_to(
    pb: &mut PathBuilder,
    x1: f32,
    y1: f32,
    rx: f32,
    ry: f32,
    rot_deg: f32,
    large: bool,
    sweep: bool,
    x2: f32,
    y2: f32,
) {
    let mut rx = rx.abs();
    let mut ry = ry.abs();
    if rx < 1e-6 || ry < 1e-6 {
        pb.line_to(x2, y2);
        return;
    }
    let phi = rot_deg.to_radians();
    let (sin_phi, cos_phi) = phi.sin_cos();

    let dx2 = (x1 - x2) / 2.0;
    let dy2 = (y1 - y2) / 2.0;
    let x1p = cos_phi * dx2 + sin_phi * dy2;
    let y1p = -sin_phi * dx2 + cos_phi * dy2;

    let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
    }

    let rx2 = rx * rx;
    let ry2 = ry * ry;
    let num = rx2 * ry2 - rx2 * y1p * y1p - ry2 * x1p * x1p;
    let den = rx2 * y1p * y1p + ry2 * x1p * x1p;
    let coef = if den <= 0.0 {
        0.0
    } else {
        let sign = if large == sweep { -1.0 } else { 1.0 };
        sign * (num / den).max(0.0).sqrt()
    };
    let cxp = coef * rx * y1p / ry;
    let cyp = -coef * ry * x1p / rx;
    let cx = cos_phi * cxp - sin_phi * cyp + (x1 + x2) / 2.0;
    let cy = sin_phi * cxp + cos_phi * cyp + (y1 + y2) / 2.0;

    let ang = |ux: f32, uy: f32, vx: f32, vy: f32| {
        let dot = ux * vx + uy * vy;
        let len = (ux * ux + uy * uy).sqrt() * (vx * vx + vy * vy).sqrt();
        if len <= 0.0 {
            return 0.0;
        }
        let mut a = (dot / len).clamp(-1.0, 1.0).acos();
        if ux * vy - uy * vx < 0.0 {
            a = -a;
        }
        a
    };

    let ux = (x1p - cxp) / rx;
    let uy = (y1p - cyp) / ry;
    let vx = (-x1p - cxp) / rx;
    let vy = (-y1p - cyp) / ry;
    let theta1 = ang(1.0, 0.0, ux, uy);
    let mut dtheta = ang(ux, uy, vx, vy);
    if !sweep && dtheta > 0.0 {
        dtheta -= 2.0 * PI;
    } else if sweep && dtheta < 0.0 {
        dtheta += 2.0 * PI;
    }

    let segments = (dtheta.abs() / (PI / 2.0)).ceil().max(1.0) as usize;
    let delta = dtheta / segments as f32;
    let t = 4.0 / 3.0 * (delta / 4.0).tan();

    let mut theta = theta1;
    let mut px = x1;
    let mut py = y1;
    for _ in 0..segments {
        let theta2 = theta + delta;
        let (s1, c1) = theta.sin_cos();
        let (s2, c2) = theta2.sin_cos();

        let e2x = cx + rx * cos_phi * c2 - ry * sin_phi * s2;
        let e2y = cy + rx * sin_phi * c2 + ry * cos_phi * s2;

        let d1x = -rx * cos_phi * s1 - ry * sin_phi * c1;
        let d1y = -rx * sin_phi * s1 + ry * cos_phi * c1;
        let d2x = -rx * cos_phi * s2 - ry * sin_phi * c2;
        let d2y = -rx * sin_phi * s2 + ry * cos_phi * c2;

        pb.cubic_to(
            px + t * d1x,
            py + t * d1y,
            e2x - t * d2x,
            e2y - t * d2y,
            e2x,
            e2y,
        );

        px = e2x;
        py = e2y;
        theta = theta2;
    }
}

/// Builds a path from SVG path data, scaling every coordinate.
pub fn build(d: &str, scale: f32) -> Option<Path> {
    let toks = tokenize(&normalize_arc_flags(d));
    let mut pb = PathBuilder::new();
    let mut i = 0usize;

    let mut cx = 0.0f32;
    let mut cy = 0.0f32;
    let mut sx = 0.0f32;
    let mut sy = 0.0f32;
    let mut last_cubic: Option<(f32, f32)> = None;
    let mut last_quad: Option<(f32, f32)> = None;

    let num = |i: &mut usize| -> Option<f32> {
        match toks.get(*i) {
            Some(Tok::Num(v)) => {
                *i += 1;
                Some(*v * scale)
            }
            _ => None,
        }
    };

    // Angles and flags are not lengths, so they must not be scaled.
    let num_raw = |i: &mut usize| -> Option<f32> {
        match toks.get(*i) {
            Some(Tok::Num(v)) => {
                *i += 1;
                Some(*v)
            }
            _ => None,
        }
    };

    while i < toks.len() {
        let cmd = match toks[i] {
            Tok::Cmd(c) => {
                i += 1;
                c
            }
            Tok::Num(_) => return None,
        };
        let rel = cmd.is_ascii_lowercase();
        let up = cmd.to_ascii_uppercase();
        let mut first = true;

        loop {
            let before = i;
            match up {
                'M' => {
                    let (Some(x), Some(y)) = (num(&mut i), num(&mut i)) else {
                        return None;
                    };
                    let (x, y) = if rel && !first {
                        (cx + x, cy + y)
                    } else {
                        (x, y)
                    };
                    if first {
                        pb.move_to(x, y);
                        sx = x;
                        sy = y;
                    } else {
                        pb.line_to(x, y);
                    }
                    cx = x;
                    cy = y;
                    last_cubic = None;
                    last_quad = None;
                }
                'L' => {
                    let (Some(x), Some(y)) = (num(&mut i), num(&mut i)) else {
                        return None;
                    };
                    let (x, y) = if rel { (cx + x, cy + y) } else { (x, y) };
                    pb.line_to(x, y);
                    cx = x;
                    cy = y;
                    last_cubic = None;
                    last_quad = None;
                }
                'H' => {
                    let x = num(&mut i)?;
                    let x = if rel { cx + x } else { x };
                    pb.line_to(x, cy);
                    cx = x;
                    last_cubic = None;
                    last_quad = None;
                }
                'V' => {
                    let y = num(&mut i)?;
                    let y = if rel { cy + y } else { y };
                    pb.line_to(cx, y);
                    cy = y;
                    last_cubic = None;
                    last_quad = None;
                }
                'C' => {
                    let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x), Some(y)) = (
                        num(&mut i),
                        num(&mut i),
                        num(&mut i),
                        num(&mut i),
                        num(&mut i),
                        num(&mut i),
                    ) else {
                        return None;
                    };
                    let (x1, y1, x2, y2, x, y) = if rel {
                        (cx + x1, cy + y1, cx + x2, cy + y2, cx + x, cy + y)
                    } else {
                        (x1, y1, x2, y2, x, y)
                    };
                    pb.cubic_to(x1, y1, x2, y2, x, y);
                    last_cubic = Some((x2, y2));
                    last_quad = None;
                    cx = x;
                    cy = y;
                }
                'S' => {
                    let (Some(x2), Some(y2), Some(x), Some(y)) =
                        (num(&mut i), num(&mut i), num(&mut i), num(&mut i))
                    else {
                        return None;
                    };
                    let (x2, y2, x, y) = if rel {
                        (cx + x2, cy + y2, cx + x, cy + y)
                    } else {
                        (x2, y2, x, y)
                    };
                    let (x1, y1) = match last_cubic {
                        Some((px, py)) => (2.0 * cx - px, 2.0 * cy - py),
                        None => (cx, cy),
                    };
                    pb.cubic_to(x1, y1, x2, y2, x, y);
                    last_cubic = Some((x2, y2));
                    last_quad = None;
                    cx = x;
                    cy = y;
                }
                'Q' => {
                    let (Some(x1), Some(y1), Some(x), Some(y)) =
                        (num(&mut i), num(&mut i), num(&mut i), num(&mut i))
                    else {
                        return None;
                    };
                    let (x1, y1, x, y) = if rel {
                        (cx + x1, cy + y1, cx + x, cy + y)
                    } else {
                        (x1, y1, x, y)
                    };
                    pb.quad_to(x1, y1, x, y);
                    last_quad = Some((x1, y1));
                    last_cubic = None;
                    cx = x;
                    cy = y;
                }
                'T' => {
                    let (Some(x), Some(y)) = (num(&mut i), num(&mut i)) else {
                        return None;
                    };
                    let (x, y) = if rel { (cx + x, cy + y) } else { (x, y) };
                    let (x1, y1) = match last_quad {
                        Some((px, py)) => (2.0 * cx - px, 2.0 * cy - py),
                        None => (cx, cy),
                    };
                    pb.quad_to(x1, y1, x, y);
                    last_quad = Some((x1, y1));
                    last_cubic = None;
                    cx = x;
                    cy = y;
                }
                'A' => {
                    let (Some(rx), Some(ry), Some(rot), Some(large), Some(sweep), Some(x), Some(y)) = (
                        num(&mut i),
                        num(&mut i),
                        num_raw(&mut i),
                        num_raw(&mut i),
                        num_raw(&mut i),
                        num(&mut i),
                        num(&mut i),
                    ) else {
                        return None;
                    };
                    let (x, y) = if rel { (cx + x, cy + y) } else { (x, y) };
                    arc_to(
                        &mut pb,
                        cx,
                        cy,
                        rx,
                        ry,
                        rot,
                        large != 0.0,
                        sweep != 0.0,
                        x,
                        y,
                    );
                    last_cubic = None;
                    last_quad = None;
                    cx = x;
                    cy = y;
                }
                'Z' => {
                    pb.close();
                    cx = sx;
                    cy = sy;
                    last_cubic = None;
                    last_quad = None;
                }
                _ => return None,
            }
            first = false;

            // Implicit repetition: another number after the parameters repeats
            // the command (M repeats as L).
            if matches!(up, 'Z') {
                break;
            }
            if i == before || i >= toks.len() || matches!(toks[i], Tok::Cmd(_)) {
                break;
            }
            if up == 'M' {
                // Subsequent pairs are lineto.
            }
        }
    }

    pb.finish()
}
