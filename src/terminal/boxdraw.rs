//! Dibujo geométrico de caracteres de caja, bloques y separadores Powerline.
//!
//! Con un interlineado holgado, los glifos de la fuente dejan huecos entre
//! filas; dibujarlos a medida de la celda los une sin costuras.

use gpui::{Bounds, Hsla, PathBuilder, Pixels, Window, fill, point, px, size};

/// Grosor de cada brazo: izquierda, derecha, arriba, abajo.
/// 0 = nada, 1 = fino, 2 = grueso, 3 = doble.
type Arms = [u8; 4];

fn arms(c: char) -> Option<Arms> {
    Some(match c {
        '─' => [1, 1, 0, 0],
        '━' => [2, 2, 0, 0],
        '│' => [0, 0, 1, 1],
        '┃' => [0, 0, 2, 2],
        '┌' => [0, 1, 0, 1],
        '┍' => [0, 2, 0, 1],
        '┎' => [0, 1, 0, 2],
        '┏' => [0, 2, 0, 2],
        '┐' => [1, 0, 0, 1],
        '┑' => [2, 0, 0, 1],
        '┒' => [1, 0, 0, 2],
        '┓' => [2, 0, 0, 2],
        '└' => [0, 1, 1, 0],
        '┕' => [0, 2, 1, 0],
        '┖' => [0, 1, 2, 0],
        '┗' => [0, 2, 2, 0],
        '┘' => [1, 0, 1, 0],
        '┙' => [2, 0, 1, 0],
        '┚' => [1, 0, 2, 0],
        '┛' => [2, 0, 2, 0],
        '├' => [0, 1, 1, 1],
        '┝' => [0, 2, 1, 1],
        '┠' => [0, 1, 2, 2],
        '┣' => [0, 2, 2, 2],
        '┤' => [1, 0, 1, 1],
        '┥' => [2, 0, 1, 1],
        '┨' => [1, 0, 2, 2],
        '┫' => [2, 0, 2, 2],
        '┬' => [1, 1, 0, 1],
        '┯' => [2, 2, 0, 1],
        '┰' => [1, 1, 0, 2],
        '┳' => [2, 2, 0, 2],
        '┴' => [1, 1, 1, 0],
        '┷' => [2, 2, 1, 0],
        '┸' => [1, 1, 2, 0],
        '┻' => [2, 2, 2, 0],
        '┼' => [1, 1, 1, 1],
        '┿' => [2, 2, 1, 1],
        '╂' => [1, 1, 2, 2],
        '╋' => [2, 2, 2, 2],
        '╴' => [1, 0, 0, 0],
        '╵' => [0, 0, 1, 0],
        '╶' => [0, 1, 0, 0],
        '╷' => [0, 0, 0, 1],
        '╸' => [2, 0, 0, 0],
        '╹' => [0, 0, 2, 0],
        '╺' => [0, 2, 0, 0],
        '╻' => [0, 0, 0, 2],
        '═' => [3, 3, 0, 0],
        '║' => [0, 0, 3, 3],
        '╔' => [0, 3, 0, 3],
        '╗' => [3, 0, 0, 3],
        '╚' => [0, 3, 3, 0],
        '╝' => [3, 0, 3, 0],
        '╠' => [0, 3, 3, 3],
        '╣' => [3, 0, 3, 3],
        '╦' => [3, 3, 0, 3],
        '╩' => [3, 3, 3, 0],
        '╬' => [3, 3, 3, 3],
        _ => return None,
    })
}

/// Rectángulos de los elementos de bloque, en fracciones de celda (x, y, w, h).
fn block_rects(c: char) -> Option<Vec<[f32; 4]>> {
    let code = c as u32;
    let ul = [0.0, 0.0, 0.5, 0.5];
    let ur = [0.5, 0.0, 0.5, 0.5];
    let ll = [0.0, 0.5, 0.5, 0.5];
    let lr = [0.5, 0.5, 0.5, 0.5];
    Some(match code {
        0x2580 => vec![[0.0, 0.0, 1.0, 0.5]],
        0x2581..=0x2588 => {
            let h = (code - 0x2580) as f32 / 8.0;
            vec![[0.0, 1.0 - h, 1.0, h]]
        }
        0x2589..=0x258f => vec![[0.0, 0.0, (0x2590 - code) as f32 / 8.0, 1.0]],
        0x2590 => vec![[0.5, 0.0, 0.5, 1.0]],
        0x2591..=0x2593 => vec![[0.0, 0.0, 1.0, 1.0]],
        0x2594 => vec![[0.0, 0.0, 1.0, 0.125]],
        0x2595 => vec![[0.875, 0.0, 0.125, 1.0]],
        0x2596 => vec![ll],
        0x2597 => vec![lr],
        0x2598 => vec![ul],
        0x2599 => vec![ul, ll, lr],
        0x259a => vec![ul, lr],
        0x259b => vec![ul, ur, ll],
        0x259c => vec![ul, ur, lr],
        0x259d => vec![ur],
        0x259e => vec![ur, ll],
        0x259f => vec![ur, ll, lr],
        _ => return None,
    })
}

pub fn is_drawable(c: char) -> bool {
    match c as u32 {
        0x2500..=0x257f => arms(c).is_some() || matches!(c, '╭' | '╮' | '╯' | '╰'),
        0x2580..=0x259f => true,
        0xe0b0..=0xe0b4 | 0xe0b6 | 0xe0b8 | 0xe0ba | 0xe0bc | 0xe0be => true,
        _ => false,
    }
}

pub fn paint(c: char, cell: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let scale = window.scale_factor();
    let snap = |v: f32| (v * scale).round() / scale;
    let (x, y) = (f32::from(cell.origin.x), f32::from(cell.origin.y));
    let (w, h) = (f32::from(cell.size.width), f32::from(cell.size.height));
    let mut rect = |x0: f32, y0: f32, x1: f32, y1: f32, color: Hsla| {
        window.paint_quad(fill(
            Bounds::new(
                point(px(snap(x0)), px(snap(y0))),
                size(px(snap(x1) - snap(x0)), px(snap(y1) - snap(y0))),
            ),
            color,
        ));
    };

    if let Some(rects) = block_rects(c) {
        let color = match c {
            '░' => color.opacity(0.25),
            '▒' => color.opacity(0.5),
            '▓' => color.opacity(0.75),
            _ => color,
        };
        for [rx, ry, rw, rh] in rects {
            rect(
                x + rx * w,
                y + ry * h,
                x + (rx + rw) * w,
                y + (ry + rh) * h,
                color,
            );
        }
        return;
    }

    let light = (w / 8.0).max(1.0 / scale);
    let light = (light * scale).round().max(1.0) / scale;
    let cx = snap(x + w / 2.0 - light / 2.0) + light / 2.0;
    let cy = snap(y + h / 2.0 - light / 2.0) + light / 2.0;

    if let Some([l, r, u, d]) = arms(c) {
        let heavy = light * 2.0;
        let thick = |kind: u8| match kind {
            0 => 0.0,
            2 => heavy,
            _ => light,
        };
        if [l, r, u, d].contains(&3) {
            let o = light * 1.5;
            let half = light / 2.0;
            // Cada brazo doble son dos trazos; dónde empiezan depende de si hay
            // un brazo perpendicular de ese lado.
            let begin = |same: u8, opposite: u8| match (same > 0, opposite > 0) {
                (true, _) => o,
                (false, true) => -o,
                (false, false) => 0.0,
            };
            for (sign, near, far) in [(-1.0, u, d), (1.0, d, u)] {
                let ly = cy + sign * o;
                if r > 0 {
                    rect(
                        cx + begin(near, far) - half,
                        ly - half,
                        x + w,
                        ly + half,
                        color,
                    );
                }
                if l > 0 {
                    rect(x, ly - half, cx - begin(near, far) + half, ly + half, color);
                }
            }
            for (sign, near, far) in [(-1.0, l, r), (1.0, r, l)] {
                let lx = cx + sign * o;
                if d > 0 {
                    rect(
                        lx - half,
                        cy + begin(near, far) - half,
                        lx + half,
                        y + h,
                        color,
                    );
                }
                if u > 0 {
                    rect(lx - half, y, lx + half, cy - begin(near, far) + half, color);
                }
            }
            return;
        }
        let joint_v = thick(l.max(r)).max(light) / 2.0;
        let joint_h = thick(u.max(d)).max(light) / 2.0;
        if l > 0 {
            let t = thick(l) / 2.0;
            rect(x, cy - t, cx + joint_h, cy + t, color);
        }
        if r > 0 {
            let t = thick(r) / 2.0;
            rect(cx - joint_h, cy - t, x + w, cy + t, color);
        }
        if u > 0 {
            let t = thick(u) / 2.0;
            rect(cx - t, y, cx + t, cy + joint_v, color);
        }
        if d > 0 {
            let t = thick(d) / 2.0;
            rect(cx - t, cy - joint_v, cx + t, y + h, color);
        }
        return;
    }

    let p = |px_: f32, py_: f32| point(px(px_), px(py_));
    let mut path = match c {
        '╭' | '╮' | '╯' | '╰' => PathBuilder::stroke(px(light)),
        '\u{e0b1}' | '\u{e0b3}' => PathBuilder::stroke(px(light)),
        _ => PathBuilder::fill(),
    };
    match c {
        '╭' | '╮' | '╯' | '╰' => {
            let radius = (w / 2.0).min(h / 2.0);
            let (hx, sx) = if matches!(c, '╭' | '╰') {
                (x + w, 1.0)
            } else {
                (x, -1.0)
            };
            let (vy, sy) = if matches!(c, '╭' | '╮') {
                (y + h, 1.0)
            } else {
                (y, -1.0)
            };
            path.move_to(p(hx, cy));
            path.line_to(p(cx + sx * radius, cy));
            path.curve_to(p(cx, cy + sy * radius), p(cx, cy));
            path.line_to(p(cx, vy));
        }
        '\u{e0b0}' => path.add_polygon(&[p(x, y), p(x + w, y + h / 2.0), p(x, y + h)], true),
        '\u{e0b2}' => path.add_polygon(&[p(x + w, y), p(x, y + h / 2.0), p(x + w, y + h)], true),
        '\u{e0b1}' => path.add_polygon(&[p(x, y), p(x + w, y + h / 2.0), p(x, y + h)], false),
        '\u{e0b3}' => path.add_polygon(&[p(x + w, y), p(x, y + h / 2.0), p(x + w, y + h)], false),
        '\u{e0b4}' => {
            path.move_to(p(x, y));
            path.curve_to(p(x + w, y + h / 2.0), p(x + w, y + h * 0.06));
            path.curve_to(p(x, y + h), p(x + w, y + h * 0.94));
            path.close();
        }
        '\u{e0b6}' => {
            path.move_to(p(x + w, y));
            path.curve_to(p(x, y + h / 2.0), p(x, y + h * 0.06));
            path.curve_to(p(x + w, y + h), p(x, y + h * 0.94));
            path.close();
        }
        '\u{e0b8}' => path.add_polygon(&[p(x, y), p(x + w, y + h), p(x, y + h)], true),
        '\u{e0ba}' => path.add_polygon(&[p(x + w, y), p(x + w, y + h), p(x, y + h)], true),
        '\u{e0bc}' => path.add_polygon(&[p(x, y), p(x + w, y), p(x, y + h)], true),
        '\u{e0be}' => path.add_polygon(&[p(x, y), p(x + w, y), p(x + w, y + h)], true),
        _ => return,
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_glyphs_are_covered() {
        for c in "─│┌┐└┘├┤┬┴┼╭╮╯╰═║╔╗╚╝█▀▄▌▐░▒▓▖▗▘▝\u{e0b0}\u{e0b2}\u{e0b4}\u{e0b6}".chars()
        {
            assert!(is_drawable(c), "{c}");
        }
        for c in "añ ┄╱é\u{e0a0}".chars() {
            assert!(!is_drawable(c), "{c}");
        }
    }

    #[test]
    fn block_rects_stay_inside_the_cell() {
        for code in 0x2580..=0x259fu32 {
            let c = char::from_u32(code).unwrap();
            for [x, y, w, h] in block_rects(c).unwrap() {
                assert!(x >= 0.0 && y >= 0.0 && x + w <= 1.0 && y + h <= 1.0, "{c}");
            }
        }
    }
}
