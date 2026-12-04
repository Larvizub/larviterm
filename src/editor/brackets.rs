//! Pares de corchetes: el que toca el cursor o, si no, el más cercano que lo
//! encierra. Con él se resaltan los dos corchetes y se dibuja la guía del bloque.

use super::buffer::{Pos, pos};

const OPEN: &[u8] = b"([{";
const CLOSE: &[u8] = b")]}";
/// Líneas que se recorren como mucho buscando un par.
const REACH: usize = 3_000;
/// Líneas que se recorren como mucho contando los pares que lo rodean.
const DEPTH_REACH: usize = 10_000;
/// Bytes que se leen como mucho en cada recorrido: un archivo minificado
/// tiene líneas de megas y esto se calcula en cada cuadro.
const BUDGET: usize = 512 * 1024;
/// Corchetes sin cerrar (se está escribiendo) que se saltan antes de rendirse.
const TRIES: usize = 4;

/// Dice si el corchete de (línea, byte) no cuenta: está en una cadena o un comentario.
pub type Skip<'a> = &'a dyn Fn(usize, usize) -> bool;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pair {
    pub open: Pos,
    pub close: Pos,
    /// Cuántos pares lo rodean: de ahí sale su color.
    pub depth: usize,
    /// El cursor está junto a uno de los dos corchetes.
    pub touching: bool,
}

pub fn active_pair(lines: &[String], head: Pos, skip: Skip) -> Option<Pair> {
    let text = lines.get(head.line)?.as_bytes();
    let touch = |col: usize| {
        let c = *text.get(col)?;
        if skip(head.line, col) {
            return None;
        }
        let here = pos(head.line, col);
        match kind(OPEN, c) {
            Some(k) => Some((here, closing(lines, here, k, skip)?)),
            None => Some((opening(lines, here, kind(CLOSE, c)?, skip)?, here)),
        }
    };
    let touched = touch(head.col).or_else(|| touch(head.col.checked_sub(1)?));
    let (open, close) = match touched {
        Some(found) => found,
        None => unclosed(lines, head, REACH, skip)
            .take(TRIES)
            .find_map(|(open, k)| Some((open, closing(lines, open, k, skip)?)))?,
    };
    Some(Pair {
        open,
        close,
        depth: unclosed(lines, open, DEPTH_REACH, skip).count(),
        touching: touched.is_some(),
    })
}

fn kind(set: &[u8], c: u8) -> Option<usize> {
    set.iter().position(|&b| b == c)
}

fn is_bracket(c: u8) -> bool {
    OPEN.contains(&c) || CLOSE.contains(&c)
}

/// Corchetes desde `from` (incluido) hacia el final.
fn after<'a>(
    lines: &'a [String],
    from: Pos,
    reach: usize,
    skip: Skip<'a>,
) -> impl Iterator<Item = (Pos, u8)> + 'a {
    let mut left = BUDGET;
    (from.line..lines.len().min(from.line + reach))
        .map_while(move |i| {
            let start = if i == from.line { from.col } else { 0 };
            let part = lines[i].as_bytes().get(start..)?;
            left = left.checked_sub(part.len())?;
            Some((i, start, part))
        })
        .flat_map(|(i, start, part)| {
            part.iter()
                .enumerate()
                .filter(|(_, c)| is_bracket(**c))
                .map(move |(j, &c)| (pos(i, start + j), c))
        })
        .filter(move |(p, _)| !skip(p.line, p.col))
}

/// Corchetes antes de `from` (sin incluirlo), del más cercano al más lejano.
fn before<'a>(
    lines: &'a [String],
    from: Pos,
    reach: usize,
    skip: Skip<'a>,
) -> impl Iterator<Item = (Pos, u8)> + 'a {
    let mut left = BUDGET;
    let first = from.line.saturating_sub(reach);
    (first..=from.line.min(lines.len().saturating_sub(1)))
        .rev()
        .map_while(move |i| {
            let line = lines[i].as_bytes();
            let part = if i == from.line {
                &line[..from.col.min(line.len())]
            } else {
                line
            };
            left = left.checked_sub(part.len())?;
            Some((i, part))
        })
        .flat_map(|(i, part)| {
            part.iter()
                .enumerate()
                .rev()
                .filter(|(_, c)| is_bracket(**c))
                .map(move |(j, &c)| (pos(i, j), c))
        })
        .filter(move |(p, _)| !skip(p.line, p.col))
}

/// Dónde se cierra el corchete de clase `k` abierto en `open`.
fn closing(lines: &[String], open: Pos, k: usize, skip: Skip) -> Option<Pos> {
    let mut depth = 0isize;
    for (p, c) in after(lines, open, REACH, skip) {
        if c == OPEN[k] {
            depth += 1;
        } else if c == CLOSE[k] {
            depth -= 1;
            if depth == 0 {
                return Some(p);
            }
        }
    }
    None
}

/// Dónde se abre el corchete de clase `k` cerrado en `close`.
fn opening(lines: &[String], close: Pos, k: usize, skip: Skip) -> Option<Pos> {
    let mut depth = 0isize;
    for (p, c) in before(lines, pos(close.line, close.col + 1), REACH, skip) {
        if c == CLOSE[k] {
            depth += 1;
        } else if c == OPEN[k] {
            depth -= 1;
            if depth == 0 {
                return Some(p);
            }
        }
    }
    None
}

/// Corchetes abiertos antes de `from` que siguen abiertos en `from`, del más
/// cercano al más lejano, con su clase.
fn unclosed<'a>(
    lines: &'a [String],
    from: Pos,
    reach: usize,
    skip: Skip<'a>,
) -> impl Iterator<Item = (Pos, usize)> + 'a {
    let mut pending = [0usize; 3];
    before(lines, from, reach, skip).filter_map(move |(p, c)| {
        if let Some(k) = kind(CLOSE, c) {
            pending[k] += 1;
            return None;
        }
        let k = kind(OPEN, c)?;
        match pending[k] {
            0 => Some((p, k)),
            _ => {
                pending[k] -= 1;
                None
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.split('\n').map(String::from).collect()
    }

    fn pair(text: &str, line: usize, col: usize) -> Option<(Pos, Pos, usize, bool)> {
        active_pair(&lines(text), pos(line, col), &|_, _| false)
            .map(|p| (p.open, p.close, p.depth, p.touching))
    }

    #[test]
    fn touching_brackets_match_across_lines() {
        let text = "fn a(x) {\n  {}\n}";
        let block = Some((pos(0, 8), pos(2, 0), 0, true));
        assert_eq!(pair(text, 0, 8), block);
        assert_eq!(pair(text, 0, 9), block);
        assert_eq!(pair(text, 2, 1), block);
        // Junto a la apertura gana el corchete que sigue al cursor.
        assert_eq!(pair(text, 0, 4), Some((pos(0, 4), pos(0, 6), 0, true)));
        assert_eq!(pair(text, 0, 1), None);
    }

    #[test]
    fn the_cursor_inside_takes_the_nearest_pair() {
        let text = "fn a() {\n  let v = [\n    1,\n  ];\n}";
        assert_eq!(pair(text, 2, 5), Some((pos(1, 10), pos(3, 2), 1, false)));
        assert_eq!(pair(text, 1, 4), Some((pos(0, 7), pos(4, 0), 0, false)));
        // Un par cerrado antes del cursor no lo encierra.
        assert_eq!(
            pair("f(a) + g(b)", 0, 5),
            None,
            "entre dos pares no hay ninguno activo"
        );
    }

    #[test]
    fn depth_counts_every_kind() {
        let text = "a({[\n  x\n]})";
        assert_eq!(pair(text, 1, 2), Some((pos(0, 3), pos(2, 0), 2, false)));
    }

    #[test]
    fn unclosed_brackets_are_stepped_over() {
        // Se está escribiendo `g(` dentro del bloque: el bloque sigue activo.
        let text = "{\n  f(a, g(\n}";
        assert_eq!(pair(text, 1, 11), Some((pos(0, 0), pos(2, 0), 0, false)));
    }

    #[test]
    fn skipped_brackets_do_not_count() {
        let text = "{ \"}\" x }";
        let lines = lines(text);
        let in_string = |_: usize, col: usize| (2..5).contains(&col);
        let found = active_pair(&lines, pos(0, 6), &in_string).unwrap();
        assert_eq!((found.open, found.close), (pos(0, 0), pos(0, 8)));
        // Sin saber de la cadena, el `}` de dentro cerraría el par.
        let naive = active_pair(&lines, pos(0, 6), &|_, _| false);
        assert_eq!(naive, None);
    }

    #[test]
    fn huge_lines_are_not_read() {
        let long = format!("{{{}", "x".repeat(BUDGET + 1));
        let text = format!("{long}\n}}");
        assert_eq!(pair(&text, 1, 0), None);
    }
}
