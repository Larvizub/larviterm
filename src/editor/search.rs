//! Buscar en el texto.

use super::buffer::{Pos, pos};

const MAX: usize = 5_000;

/// Coincidencias por línea. Sin mayúsculas en lo buscado, no se distinguen.
pub fn find_all(lines: &[String], query: &str) -> Vec<(Pos, Pos)> {
    if query.is_empty() {
        return Vec::new();
    }
    let exact = query.chars().any(char::is_uppercase);
    let needle: Vec<char> = if exact {
        query.chars().collect()
    } else {
        query.chars().flat_map(char::to_lowercase).collect()
    };
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let mut from = 0;
        while let Some((a, b)) = find(&line[from..], &needle, exact) {
            out.push((pos(i, from + a), pos(i, from + b)));
            if out.len() >= MAX {
                return out;
            }
            from += b;
        }
    }
    out
}

/// Compara carácter a carácter: al pasar a minúsculas un texto puede cambiar de
/// longitud, y las posiciones deben ser las del original.
fn find(text: &str, needle: &[char], exact: bool) -> Option<(usize, usize)> {
    'start: for (at, _) in text.char_indices() {
        let mut chars = text[at..].char_indices();
        let mut k = 0;
        let mut end = at;
        while k < needle.len() {
            let (i, c) = chars.next()?;
            end = at + i + c.len_utf8();
            if exact {
                if c != needle[k] {
                    continue 'start;
                }
                k += 1;
            } else {
                for l in c.to_lowercase() {
                    if needle.get(k) != Some(&l) {
                        continue 'start;
                    }
                    k += 1;
                }
            }
        }
        return Some((at, end));
    }
    None
}

/// Índice de la coincidencia en `from` o después (o antes, hacia atrás).
pub fn nearest(found: &[(Pos, Pos)], from: Pos, back: bool) -> Option<usize> {
    if found.is_empty() {
        return None;
    }
    Some(if back {
        found
            .iter()
            .rposition(|m| m.0 < from)
            .unwrap_or(found.len() - 1)
    } else {
        found.iter().position(|m| m.0 >= from).unwrap_or(0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(t: &str) -> Vec<String> {
        t.split('\n').map(String::from).collect()
    }

    #[test]
    fn smart_case_and_positions() {
        let l = lines("Hola hola\nİstanbul HOLA\nñHoLa");
        let at = |q: &str| find_all(&l, q);
        assert_eq!(at("hola").len(), 4);
        assert_eq!(at("Hola"), vec![(pos(0, 0), pos(0, 4))]);
        assert_eq!(at("hola")[3], (pos(2, 2), pos(2, 6)));
        assert!(at("").is_empty() && at("zzz").is_empty());
        assert_eq!(find_all(&lines("aaaa"), "aa").len(), 2, "sin solaparse");
        assert_eq!(find_all(&lines("a.b a+b"), "a.b").len(), 1, "literal");
    }

    #[test]
    fn next_and_previous_wrap() {
        let f = find_all(&lines("x x\nx"), "x");
        assert_eq!(nearest(&f, pos(0, 1), false), Some(1));
        assert_eq!(nearest(&f, pos(1, 1), false), Some(0));
        assert_eq!(nearest(&f, pos(0, 2), true), Some(0));
        assert_eq!(nearest(&f, pos(0, 0), true), Some(2));
        assert_eq!(nearest(&[], pos(0, 0), true), None);
    }
}
