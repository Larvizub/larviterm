//! Informes de ratón para programas que lo capturan, y detección de enlaces.

use alacritty_terminal::grid::{Dimensions, Grid};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::{Cell, Flags};
use gpui::Modifiers;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left = 0,
    Middle = 1,
    Right = 2,
    None = 3,
    WheelUp = 64,
    WheelDown = 65,
}

/// Codifica un evento de ratón según el modo activo.
pub fn report(
    button: Button,
    row: usize,
    col: usize,
    pressed: bool,
    motion: bool,
    m: &Modifiers,
    mode: TermMode,
) -> Option<Vec<u8>> {
    if !mode.intersects(TermMode::MOUSE_MODE) {
        return None;
    }
    if motion {
        let allowed = mode.contains(TermMode::MOUSE_MOTION)
            || (mode.contains(TermMode::MOUSE_DRAG) && button != Button::None);
        if !allowed {
            return None;
        }
    }
    let mut code = button as u32;
    if motion {
        code += 32;
    }
    code += (m.shift as u32) * 4 + (m.alt as u32) * 8 + (m.control as u32) * 16;
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if pressed { 'M' } else { 'm' };
        return Some(format!("\x1b[<{code};{};{}{end}", col + 1, row + 1).into_bytes());
    }
    let code = if pressed { code } else { (code & !3) | 3 };
    // El formato clásico no puede expresar columnas más allá de 223.
    if row >= 223 || col >= 223 {
        return None;
    }
    Some(vec![
        0x1b,
        b'[',
        b'M',
        32 + code as u8,
        33 + col as u8,
        33 + row as u8,
    ])
}

/// Enlace bajo el puntero, con las celdas que ocupa (fila, columna).
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub url: String,
    start: (usize, usize),
    end: (usize, usize),
}

impl Link {
    pub fn contains(&self, row: usize, col: usize) -> bool {
        (row, col) >= self.start && (row, col) <= self.end
    }
}

pub fn link_at(grid: &Grid<Cell>, row: usize, col: usize) -> Option<Link> {
    let offset = grid.display_offset() as i32;
    let line = Line(row as i32 - offset);
    let columns = grid.columns();

    if let Some(h) = grid[line][Column(col)].hyperlink()
        && !super::blocks::is_internal_uri(h.uri())
    {
        let same = |c: usize| grid[line][Column(c)].hyperlink().as_ref() == Some(&h);
        let mut from = col;
        while from > 0 && same(from - 1) {
            from -= 1;
        }
        let mut to = col;
        while to + 1 < columns && same(to + 1) {
            to += 1;
        }
        return openable(h.uri()).then(|| Link {
            url: h.uri().to_string(),
            start: (row, from),
            end: (row, to),
        });
    }

    // Une las filas partidas por el ancho de la ventana en una línea lógica.
    let wraps = |l: Line| grid[l][Column(columns - 1)].flags.contains(Flags::WRAPLINE);
    let mut first = line;
    while first > grid.topmost_line() && line - first < 8i32 && wraps(first - 1i32) {
        first -= 1i32;
    }
    let mut last = line;
    while last < grid.bottommost_line() && last - line < 8i32 && wraps(last) {
        last += 1i32;
    }
    let mut text: Vec<char> = Vec::new();
    let mut cells: Vec<(i32, usize)> = Vec::new();
    let mut l = first;
    while l <= last {
        for c in 0..columns {
            let cell = &grid[l][Column(c)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            text.push(cell.c);
            cells.push((l.0, c));
        }
        l += 1i32;
    }
    let target = cells.iter().position(|p| *p == (line.0, col))?;
    let range = url_range(&text, target)?;
    let place = |i: usize| ((cells[i].0 + offset).max(0) as usize, cells[i].1);
    Some(Link {
        url: text[range.clone()].iter().collect(),
        start: place(range.start),
        end: place(range.end - 1),
    })
}

fn openable(url: &str) -> bool {
    ["http://", "https://", "file://", "mailto:"]
        .iter()
        .any(|p| url.starts_with(p))
}

fn url_range(text: &[char], target: usize) -> Option<std::ops::Range<usize>> {
    let stop = |c: char| c.is_whitespace() || "<>\"'`│{}|\\^".contains(c) || c.is_control();
    if stop(text[target]) {
        return None;
    }
    let mut start = target;
    while start > 0 && !stop(text[start - 1]) {
        start -= 1;
    }
    let mut end = target + 1;
    while end < text.len() && !stop(text[end]) {
        end += 1;
    }
    let word: String = text[start..end].iter().collect();
    let byte = ["https://", "http://"]
        .iter()
        .filter_map(|p| word.find(p))
        .min()?;
    let begin = start + word[..byte].chars().count();
    // Quita puntuación final y paréntesis de cierre sin pareja.
    while end > begin {
        let c = text[end - 1];
        let count = |x: char| text[begin..end].iter().filter(|c| **c == x).count();
        let unbalanced =
            (c == ')' && count(')') > count('(')) || (c == ']' && count(']') > count('['));
        if ".,;:!?".contains(c) || unbalanced {
            end -= 1;
        } else {
            break;
        }
    }
    (target >= begin && target < end && end - begin > 8).then_some(begin..end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::testing::Harness;

    const SGR: TermMode = TermMode::SGR_MOUSE.union(TermMode::MOUSE_REPORT_CLICK);

    #[test]
    fn encodes_reports() {
        let m = Modifiers::default();
        let s = |b, p, mo, mode| {
            report(b, 4, 9, p, mo, &m, mode).map(|v| String::from_utf8(v).unwrap())
        };
        assert_eq!(s(Button::Left, true, false, SGR).unwrap(), "\x1b[<0;10;5M");
        assert_eq!(s(Button::Left, false, false, SGR).unwrap(), "\x1b[<0;10;5m");
        assert_eq!(
            s(Button::WheelUp, true, false, SGR).unwrap(),
            "\x1b[<64;10;5M"
        );
        assert_eq!(s(Button::Left, true, true, SGR), None);
        assert_eq!(
            s(Button::None, true, true, SGR | TermMode::MOUSE_MOTION).unwrap(),
            "\x1b[<35;10;5M"
        );
        assert_eq!(s(Button::Left, true, false, TermMode::NONE), None);
        let classic = report(
            Button::Left,
            0,
            0,
            false,
            false,
            &m,
            TermMode::MOUSE_REPORT_CLICK,
        );
        assert_eq!(classic.unwrap(), vec![0x1b, b'[', b'M', 35, 33, 33]);
        assert!(
            report(
                Button::Left,
                0,
                300,
                true,
                false,
                &m,
                TermMode::MOUSE_REPORT_CLICK
            )
            .is_none()
        );
    }

    #[test]
    fn finds_plain_and_wrapped_urls() {
        let mut h = Harness::new(30, 5);
        h.feed("ver (https://a.bc/x_(1)). fin\r\n");
        h.feed("https://ejemplo.com/una/ruta/bastante/larga?q=1 ya\r\n");
        let grid = h.term.grid();
        assert_eq!(link_at(grid, 0, 8).unwrap().url, "https://a.bc/x_(1)");
        assert!(link_at(grid, 0, 1).is_none());
        let l = link_at(grid, 2, 3).unwrap();
        assert_eq!(l.url, "https://ejemplo.com/una/ruta/bastante/larga?q=1");
        assert!(l.contains(1, 0) && l.contains(2, 10) && !l.contains(2, 20));
    }

    #[test]
    fn osc8_links_and_unsafe_schemes() {
        let mut h = Harness::new(30, 5);
        h.feed("\x1b]8;;https://x.yz\x07texto\x1b]8;;\x07 \x1b]8;;sms:1\x07malo\x1b]8;;\x07");
        let grid = h.term.grid();
        let l = link_at(grid, 0, 2).unwrap();
        assert_eq!(l.url, "https://x.yz");
        assert!(l.contains(0, 4) && !l.contains(0, 5));
        assert!(link_at(grid, 0, 7).is_none());
    }

    #[test]
    fn prompt_tags_are_not_links() {
        let mut h = Harness::new(30, 5);
        h.command("ls", "", 0);
        assert!(link_at(h.term.grid(), 0, 1).is_none());
    }
}
