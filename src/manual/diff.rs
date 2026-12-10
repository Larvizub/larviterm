//! Diferencias por líneas entre un archivo y lo que propone el agente.

use crate::git::diff::{Line, LineKind};

/// Líneas de contexto alrededor de cada cambio, como `git diff`.
pub const CONTEXT: usize = 3;
/// Pasado este número de líneas distintas se da el tramo por reescrito entero:
/// el coste de Myers crece con el cuadrado de las diferencias.
const MAX_EDITS: i32 = 1_500;

#[derive(Clone, Debug, PartialEq)]
pub struct Hunk {
    pub header: String,
    pub lines: Vec<Line>,
}

/// Cuántas líneas añade y quita.
pub fn totals(hunks: &[Hunk]) -> (usize, usize) {
    let count = |kind| {
        hunks
            .iter()
            .flat_map(|h| &h.lines)
            .filter(|l| l.kind == kind)
            .count()
    };
    (count(LineKind::Added), count(LineKind::Removed))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    Same,
    Removed,
    Added,
}

/// Bloques con lo que cambia de `before` a `after`.
pub fn diff(before: &str, after: &str) -> Vec<Hunk> {
    let a: Vec<&str> = before.split_inclusive('\n').collect();
    let b: Vec<&str> = after.split_inclusive('\n').collect();
    hunks(&a, &b, &script(&a, &b))
}

/// Operaciones para pasar de `a` a `b`. Lo común del principio y del final no
/// pasa por Myers. También lo usan las marcas del editor.
pub(crate) fn script<T: PartialEq>(a: &[T], b: &[T]) -> Vec<Op> {
    let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let end = a[start..]
        .iter()
        .rev()
        .zip(b[start..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (mid_a, mid_b) = (&a[start..a.len() - end], &b[start..b.len() - end]);
    let mut out = vec![Op::Same; start];
    out.extend(myers(mid_a, mid_b).unwrap_or_else(|| {
        let mut all = vec![Op::Removed; mid_a.len()];
        all.extend(std::iter::repeat_n(Op::Added, mid_b.len()));
        all
    }));
    out.extend(std::iter::repeat_n(Op::Same, end));
    out
}

/// Valores de la diagonal `k` en una vuelta, de `-(d+1)` a `d+1`.
struct Round {
    low: i32,
    x: Vec<i32>,
}

impl Round {
    fn get(&self, k: i32) -> i32 {
        self.x[(k - self.low) as usize]
    }
}

/// Algoritmo de Myers. `None` si hay demasiadas diferencias.
fn myers<T: PartialEq>(a: &[T], b: &[T]) -> Option<Vec<Op>> {
    let (n, m) = (a.len() as i32, b.len() as i32);
    if n == 0 || m == 0 {
        let mut out = vec![Op::Removed; a.len()];
        out.extend(std::iter::repeat_n(Op::Added, b.len()));
        return Some(out);
    }
    let max = (n + m).min(MAX_EDITS);
    let offset = max + 1;
    let mut v = vec![0i32; 2 * offset as usize + 1];
    let mut trace: Vec<Round> = Vec::new();
    for d in 0..=max {
        let low = -(d + 1);
        trace.push(Round {
            low,
            x: v[(offset + low) as usize..=(offset + d + 1) as usize].to_vec(),
        });
        for k in (-d..=d).step_by(2) {
            let at = (offset + k) as usize;
            let mut x = if k == -d || (k != d && v[at - 1] < v[at + 1]) {
                v[at + 1]
            } else {
                v[at - 1] + 1
            };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[at] = x;
            if x >= n && y >= m {
                return Some(backtrack(&trace, n, m));
            }
        }
    }
    None
}

fn backtrack(trace: &[Round], n: i32, m: i32) -> Vec<Op> {
    let (mut x, mut y) = (n, m);
    let mut out = Vec::new();
    for (d, v) in trace.iter().enumerate().rev() {
        let d = d as i32;
        let k = x - y;
        let prev_k = if k == -d || (k != d && v.get(k - 1) < v.get(k + 1)) {
            k + 1
        } else {
            k - 1
        };
        let prev_x = v.get(prev_k);
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            out.push(Op::Same);
            x -= 1;
            y -= 1;
        }
        if d > 0 {
            out.push(if x == prev_x { Op::Added } else { Op::Removed });
        }
        x = prev_x;
        y = prev_y;
    }
    out.reverse();
    out
}

fn hunks(a: &[&str], b: &[&str], ops: &[Op]) -> Vec<Hunk> {
    // Cada operación con su número de línea en cada lado (desde 0).
    let mut rows = Vec::with_capacity(ops.len());
    let (mut i, mut j) = (0usize, 0usize);
    for op in ops {
        rows.push((*op, i, j));
        match op {
            Op::Same => {
                i += 1;
                j += 1;
            }
            Op::Removed => i += 1,
            Op::Added => j += 1,
        }
    }
    let changed: Vec<usize> = (0..rows.len()).filter(|r| rows[*r].0 != Op::Same).collect();
    // Tramos de filas: cada cambio con su contexto, juntando los que se tocan.
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for &r in &changed {
        let from = r.saturating_sub(CONTEXT);
        let to = (r + CONTEXT + 1).min(rows.len());
        match spans.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => spans.push((from, to)),
        }
    }
    spans
        .into_iter()
        .map(|(from, to)| {
            let mut lines = Vec::new();
            let (mut old_count, mut new_count) = (0, 0);
            for &(op, i, j) in &rows[from..to] {
                let (kind, text, old, new) = match op {
                    Op::Same => (LineKind::Context, a[i], Some(i), Some(j)),
                    Op::Removed => (LineKind::Removed, a[i], Some(i), None),
                    Op::Added => (LineKind::Added, b[j], None, Some(j)),
                };
                old_count += usize::from(old.is_some());
                new_count += usize::from(new.is_some());
                lines.push(Line {
                    kind,
                    old: old.map(|n| n as u32 + 1),
                    new: new.map(|n| n as u32 + 1),
                    text: text.trim_end_matches('\n').trim_end_matches('\r').into(),
                });
                // Sin salto al final: solo importa si es lo que cambia.
                if op != Op::Same && !text.ends_with('\n') {
                    lines.push(Line {
                        kind: LineKind::Note,
                        old: None,
                        new: None,
                        text: String::new(),
                    });
                }
            }
            let (_, i, j) = rows[from];
            let start = |line: usize, count: usize| if count == 0 { line } else { line + 1 };
            Hunk {
                header: format!(
                    "@@ -{},{old_count} +{},{new_count} @@",
                    start(i, old_count),
                    start(j, new_count)
                ),
                lines,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reconstruye los dos textos a partir de los bloques, sin el contexto.
    fn signs(hunks: &[Hunk]) -> Vec<String> {
        hunks
            .iter()
            .flat_map(|h| {
                std::iter::once(h.header.clone()).chain(h.lines.iter().map(|l| {
                    let sign = match l.kind {
                        LineKind::Added => "+",
                        LineKind::Removed => "-",
                        LineKind::Context => " ",
                        LineKind::Note => "\\",
                    };
                    format!("{sign}{}", l.text)
                }))
            })
            .collect()
    }

    #[test]
    fn identical_texts_have_no_hunks() {
        assert!(diff("a\nb\n", "a\nb\n").is_empty());
        assert!(diff("", "").is_empty());
    }

    #[test]
    fn one_changed_line_with_context() {
        let before = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
        let after = "1\n2\n3\n4\nCINCO\n6\n7\n8\n9\n";
        let h = diff(before, after);
        assert_eq!(
            signs(&h),
            [
                "@@ -2,7 +2,7 @@",
                " 2",
                " 3",
                " 4",
                "-5",
                "+CINCO",
                " 6",
                " 7",
                " 8"
            ]
        );
        assert_eq!(totals(&h), (1, 1));
        let five = &h[0].lines[3];
        assert_eq!((five.old, five.new), (Some(5), None));
        let cinco = &h[0].lines[4];
        assert_eq!((cinco.old, cinco.new), (None, Some(5)));
    }

    #[test]
    fn distant_changes_make_separate_hunks() {
        let before: String = (1..=30).map(|n| format!("{n}\n")).collect();
        let after: String = (1..=30)
            .filter(|n| *n != 27)
            .map(|n| {
                if n == 3 {
                    "tres\n".into()
                } else {
                    format!("{n}\n")
                }
            })
            .collect();
        let h = diff(&before, &after);
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].header, "@@ -1,6 +1,6 @@");
        assert_eq!(h[1].header, "@@ -24,7 +24,6 @@");
        assert_eq!(totals(&h), (1, 2));
    }

    #[test]
    fn new_and_deleted_files() {
        let h = diff("", "uno\ndos\n");
        assert_eq!(signs(&h), ["@@ -0,0 +1,2 @@", "+uno", "+dos"]);
        let h = diff("uno\n", "");
        assert_eq!(signs(&h), ["@@ -1,1 +0,0 @@", "-uno"]);
    }

    #[test]
    fn missing_final_newline_is_noted() {
        let h = diff("a\nb", "a\nb\n");
        assert_eq!(signs(&h), ["@@ -1,2 +1,2 @@", " a", "-b", "\\", "+b"]);
    }

    #[test]
    fn insertions_keep_the_original_order() {
        let h = diff("a\nc\n", "a\nb\nc\nd\n");
        assert_eq!(signs(&h), ["@@ -1,2 +1,4 @@", " a", "+b", " c", "+d"]);
    }

    #[test]
    fn rewrites_beyond_the_limit_are_whole() {
        let before: String = (0..2_000).map(|n| format!("a{n}\n")).collect();
        let after: String = (0..2_000).map(|n| format!("b{n}\n")).collect();
        let h = diff(&before, &after);
        assert_eq!(totals(&h), (2_000, 2_000));
    }

    #[test]
    fn script_matches_both_texts() {
        // Aplicar el guion a `a` debe dar `b`.
        let cases = [
            ("x\ny\nz\n", "y\nz\nw\n"),
            ("a\nb\nc\nd\ne\n", "a\nc\nX\ne\nf\n"),
            ("1\n1\n1\n", "1\n2\n1\n"),
            ("", "a\n"),
        ];
        for (before, after) in cases {
            let a: Vec<&str> = before.split_inclusive('\n').collect();
            let b: Vec<&str> = after.split_inclusive('\n').collect();
            let ops = script(&a, &b);
            let (mut i, mut j) = (0, 0);
            let mut rebuilt = String::new();
            for op in ops {
                match op {
                    Op::Same => {
                        assert_eq!(a[i], b[j]);
                        rebuilt.push_str(b[j]);
                        i += 1;
                        j += 1;
                    }
                    Op::Removed => i += 1,
                    Op::Added => {
                        rebuilt.push_str(b[j]);
                        j += 1;
                    }
                }
            }
            assert_eq!((i, j), (a.len(), b.len()));
            assert_eq!(rebuilt, after);
        }
    }
}
