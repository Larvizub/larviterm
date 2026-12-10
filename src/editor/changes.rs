//! Lo que cambió un archivo desde el último commit, para marcarlo en el margen
//! del editor. Se compara con el texto del editor, guardado o no.

use std::ops::Range;
use std::path::{Path, PathBuf};

use super::buffer::{Buffer, Pos, pos};
use super::document::{self, Stamp};
use crate::git::Git;
use crate::manual::diff::{Op, script};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Added,
    Modified,
    /// Se quitaron líneas justo antes de `Hunk::lines.start`.
    Deleted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub kind: Kind,
    /// Líneas del texto actual. Vacío si solo se quitaron.
    pub lines: Range<usize>,
    /// Las líneas que había en el último commit en su lugar.
    pub old: Range<usize>,
}

/// Líneas que añade y que quita, como `git diff --stat`.
pub fn totals(hunks: &[Hunk]) -> (usize, usize) {
    hunks.iter().fold((0, 0), |(added, removed), h| {
        (added + h.lines.len(), removed + h.old.len())
    })
}

/// Un archivo dentro de su repositorio.
#[derive(Clone, Debug, PartialEq)]
pub struct Tracked {
    git: Git,
    /// Ruta dentro del repositorio, con `/`.
    rel: String,
    /// Archivos de git que cambian con un commit, un cambio de rama o al preparar.
    watch: Vec<PathBuf>,
}

/// Huella de los archivos de git vigilados.
pub type Watch = Vec<Option<Stamp>>;

impl Tracked {
    /// El repositorio del archivo, si lo hay. Lanza git: en segundo plano.
    pub fn locate(path: &Path) -> Option<Self> {
        let parent = crate::platform::canonicalize(path.parent()?).ok()?;
        let git = Git::discover(&parent).ok()??;
        Self::within(git, path)
    }

    fn within(git: Git, path: &Path) -> Option<Self> {
        // Un enlace se edita con el contenido de su destino; git guarda el enlace.
        if std::fs::symlink_metadata(path)
            .ok()?
            .file_type()
            .is_symlink()
        {
            return None;
        }
        let parent = crate::platform::canonicalize(path.parent()?).ok()?;
        let root = crate::platform::canonicalize(git.root()).ok()?;
        let rel = parent.strip_prefix(&root).ok()?.join(path.file_name()?);
        let rel = rel.to_str()?.replace('\\', "/");
        let dir = git.git_dir()?;
        // El historial de HEAD cambia con cada commit, cambio de rama o reset.
        let watch = vec![
            dir.join("HEAD"),
            dir.join("logs").join("HEAD"),
            dir.join("index"),
        ];
        Some(Self { git, rel, watch })
    }

    /// Barato: se puede mirar a menudo.
    pub fn watch(&self) -> Watch {
        self.watch.iter().map(|p| Stamp::of(p)).collect()
    }

    /// Líneas del archivo en el último commit; vacío si el archivo es nuevo.
    /// `None` si git lo ignora, no es texto o no se pudo leer.
    pub fn base(&self) -> Option<Vec<String>> {
        let spec = format!("HEAD:{}", self.rel);
        match self.git.run_bytes(&["cat-file", "blob", &spec]) {
            Ok(bytes) => {
                if bytes.len() as u64 > document::MAX_SIZE {
                    return None;
                }
                let text = document::decode_text(bytes)?;
                Some(if text.is_empty() {
                    Vec::new()
                } else {
                    text.split('\n').map(str::to_string).collect()
                })
            }
            // No está en el último commit: es nuevo, salvo que git lo ignore.
            Err(_) => {
                let listed = self
                    .git
                    .run_bytes(&[
                        "--literal-pathspecs",
                        "ls-files",
                        "--cached",
                        "--others",
                        "--exclude-standard",
                        "--",
                        &self.rel,
                    ])
                    .ok()?;
                (!listed.is_empty()).then(Vec::new)
            }
        }
    }
}

/// Lo común al principio y al final de los dos textos, sin solaparse.
pub fn trim(base: &[String], now: &[String]) -> (usize, usize) {
    let start = base.iter().zip(now).take_while(|(a, b)| a == b).count();
    let end = base[start..]
        .iter()
        .rev()
        .zip(now[start..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    (start, end)
}

/// Bloques de cambios entre el último commit y el texto actual.
pub fn hunks(base: &[String], now: &[String]) -> Vec<Hunk> {
    if base.is_empty() {
        return new_file(now);
    }
    let (start, end) = trim(base, now);
    between(
        &base[start..base.len() - end],
        &now[start..now.len() - end],
        start,
    )
}

/// Bloques entre dos tramos que empiezan en la línea `start` de ambos textos.
/// Con muchas diferencias, Myers se rinde y el tramo cuenta como reescrito.
pub fn between(base: &[String], now: &[String], start: usize) -> Vec<Hunk> {
    let ops = script(base, now);
    let (mut i, mut j) = (start, start);
    let mut out = Vec::new();
    let mut k = 0;
    while k < ops.len() {
        if ops[k] == Op::Same {
            (i, j, k) = (i + 1, j + 1, k + 1);
            continue;
        }
        let (i0, j0) = (i, j);
        while k < ops.len() && ops[k] != Op::Same {
            match ops[k] {
                Op::Removed => i += 1,
                Op::Added => j += 1,
                Op::Same => {}
            }
            k += 1;
        }
        let kind = match (i > i0, j > j0) {
            (false, _) => Kind::Added,
            (true, false) => Kind::Deleted,
            (true, true) => Kind::Modified,
        };
        out.push(Hunk {
            kind,
            lines: j0..j,
            old: i0..i,
        });
    }
    out
}

/// Todo es nuevo, salvo la línea vacía tras el último salto.
fn new_file(now: &[String]) -> Vec<Hunk> {
    let n = now.len() - usize::from(now.last().is_some_and(String::is_empty));
    if n == 0 {
        return Vec::new();
    }
    vec![Hunk {
        kind: Kind::Added,
        lines: 0..n,
        old: 0..0,
    }]
}

/// Qué se dibuja en una fila del editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// Una línea del texto.
    Line(usize),
    /// La línea `index` de lo que quitó el bloque `hunk`.
    Old { hunk: usize, index: usize },
}

/// Las líneas quitadas de un bloque, en su sitio: justo antes de `line`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Block {
    line: usize,
    hunk: usize,
    count: usize,
    /// Filas de líneas quitadas de los bloques anteriores.
    before: usize,
}

impl Block {
    fn row(&self) -> usize {
        self.line + self.before
    }
}

/// Filas del editor cuando las líneas quitadas se ven entre las del texto. Sin
/// bloques, cada línea es su fila.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    blocks: Vec<Block>,
    extra: usize,
}

impl Layout {
    /// `len` es el número de líneas del texto: unos bloques calculados antes de
    /// la última edición no pasan de ahí.
    pub fn new(hunks: &[Hunk], len: usize) -> Self {
        let mut blocks = Vec::new();
        let mut before = 0;
        for (hunk, h) in hunks.iter().enumerate() {
            if h.old.is_empty() {
                continue;
            }
            blocks.push(Block {
                line: h.lines.start.min(len),
                hunk,
                count: h.old.len(),
                before,
            });
            before += h.old.len();
        }
        Self {
            blocks,
            extra: before,
        }
    }

    pub fn rows(&self, len: usize) -> usize {
        len + self.extra
    }

    /// Fila de una línea del texto (sus líneas quitadas van encima).
    pub fn row_of(&self, line: usize) -> usize {
        let k = self.blocks.partition_point(|b| b.line <= line);
        line + k
            .checked_sub(1)
            .map_or(0, |k| self.blocks[k].before + self.blocks[k].count)
    }

    /// Primera fila de un bloque: la de sus líneas quitadas, si tiene.
    pub fn first_row(&self, h: &Hunk) -> usize {
        self.row_of(h.lines.start)
            .saturating_sub(if self.extra > 0 { h.old.len() } else { 0 })
    }

    pub fn at(&self, row: usize) -> Row {
        let k = self.blocks.partition_point(|b| b.row() + b.count <= row);
        match self.blocks.get(k) {
            Some(b) if b.row() <= row => Row::Old {
                hunk: b.hunk,
                index: row - b.row(),
            },
            _ => {
                let above = k.checked_sub(1).map_or(0, |k| {
                    let b = &self.blocks[k];
                    b.before + b.count
                });
                Row::Line(row - above)
            }
        }
    }
}

/// Lo que difiere entre una línea y su nueva versión (en bytes de cada una),
/// para resaltarlo más. `None` si no comparten nada más que la sangría.
pub fn emphasis(old: &str, new: &str) -> Option<(Range<usize>, Range<usize>)> {
    let prefix: usize = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let suffix: usize = old[prefix..]
        .chars()
        .rev()
        .zip(new[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let shared = old[..prefix].trim().len() + old[old.len() - suffix..].trim().len();
    let (o, n) = (prefix..old.len() - suffix, prefix..new.len() - suffix);
    (shared > 0 && !(o.is_empty() && n.is_empty())).then_some((o, n))
}

/// Deja las líneas `lines` del texto como estaban en el último commit (`old`).
/// Es una edición más: se deshace con ⌘Z.
pub fn restore(b: &mut Buffer, lines: Range<usize>, old: &[String]) {
    let joined = old.join("\n");
    let (a, z, text) = if lines.end < b.len() {
        // Líneas enteras, con su salto.
        let text = if old.is_empty() {
            String::new()
        } else {
            joined + "\n"
        };
        (pos(lines.start, 0), pos(lines.end, 0), text)
    } else if lines.start > 0 {
        // Hasta el final: el salto que se toca es el de la línea anterior.
        let prev = lines.start - 1;
        let text = if old.is_empty() {
            String::new()
        } else {
            format!("\n{joined}")
        };
        (pos(prev, b.line(prev).len()), b.end(), text)
    } else {
        (Pos::default(), b.end(), joined)
    };
    b.replace(a, z, &text);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::language;
    use crate::git::testing::Repo;

    fn lines(text: &str) -> Vec<String> {
        text.split('\n').map(str::to_string).collect()
    }

    fn kinds(base: &str, now: &str) -> Vec<(Kind, Range<usize>, Range<usize>)> {
        hunks(&lines(base), &lines(now))
            .into_iter()
            .map(|h| (h.kind, h.lines, h.old))
            .collect()
    }

    #[test]
    fn added_modified_and_deleted_blocks() {
        let base = "a\nb\nc\nd\ne\nf\n";
        assert!(kinds(base, base).is_empty());
        assert_eq!(
            kinds(base, "a\nnueva\nb\nc\nd\ne\nf\n"),
            [(Kind::Added, 1..2, 1..1)]
        );
        assert_eq!(
            kinds(base, "a\nB\nC\nd\ne\nf\n"),
            [(Kind::Modified, 1..3, 1..3)]
        );
        // Lo quitado se marca antes de la línea que queda debajo.
        assert_eq!(kinds(base, "a\nd\ne\nf\n"), [(Kind::Deleted, 1..1, 1..3)]);
        assert_eq!(
            kinds(base, "X\nb\nc\nd\nf\ng\n"),
            [
                (Kind::Modified, 0..1, 0..1),
                (Kind::Deleted, 4..4, 4..5),
                (Kind::Added, 5..6, 6..6),
            ]
        );
        assert_eq!(totals(&hunks(&lines(base), &lines("a\nB\nd\n"))).1, 4);
    }

    #[test]
    fn the_end_of_the_file() {
        // Sin salto final: añadir una línea no cambia la anterior.
        assert_eq!(kinds("a\nb", "a\nb\nc"), [(Kind::Added, 2..3, 2..2)]);
        // Quitar el salto final se marca al final.
        assert_eq!(kinds("a\nb\n", "a\nb"), [(Kind::Deleted, 2..2, 2..3)]);
        assert_eq!(kinds("a\nb\nc", "a\nb"), [(Kind::Deleted, 2..2, 2..3)]);
    }

    #[test]
    fn new_files_are_all_added() {
        let new = |now: &str| hunks(&[], &lines(now));
        assert!(new("").is_empty());
        assert_eq!(new("a\nb\n")[0].lines, 0..2);
        assert_eq!(new("a\nb")[0].lines, 0..2);
        assert_eq!(new("\n")[0].lines, 0..1);
    }

    #[test]
    fn huge_rewrites_are_one_block() {
        let base: Vec<String> = (0..3_000).map(|n| format!("a{n}")).collect();
        let now: Vec<String> = (0..3_000).map(|n| format!("b{n}")).collect();
        let h = hunks(&base, &now);
        assert_eq!(
            h,
            [Hunk {
                kind: Kind::Modified,
                lines: 0..3_000,
                old: 0..3_000,
            }]
        );
    }

    #[test]
    fn removed_lines_take_rows_above_their_place() {
        // Base a b c d e f; ahora: a B d e f g (b→B, c quitada, g nueva al final).
        let base = lines("a\nb\nc\nd\ne\nf");
        let now = lines("a\nB\nd\ne\nf\ng");
        let h = hunks(&base, &now);
        let layout = Layout::new(&h, now.len());
        let shown: Vec<Row> = (0..layout.rows(now.len())).map(|r| layout.at(r)).collect();
        use Row::{Line, Old};
        assert_eq!(
            shown,
            [
                Line(0),
                Old { hunk: 0, index: 0 },
                Old { hunk: 0, index: 1 },
                Line(1),
                Line(2),
                Line(3),
                Line(4),
                Line(5),
            ]
        );
        for (row, at) in shown.iter().enumerate() {
            if let Line(l) = at {
                assert_eq!(layout.row_of(*l), row);
            }
        }
        assert_eq!(layout.first_row(&h[0]), 1);
        assert_eq!(layout.first_row(&h[1]), 7);
        // Quitado al final del archivo: filas después de la última línea.
        let h = hunks(&lines("a\nb\nc"), &lines("a"));
        let layout = Layout::new(&h, 1);
        assert_eq!(layout.rows(1), 3);
        assert_eq!(layout.at(2), Old { hunk: 0, index: 1 });
        // Sin bloques (o con el diff oculto), cada línea es su fila.
        let plain = Layout::default();
        assert_eq!((plain.at(4), plain.row_of(4)), (Line(4), 4));
        // Bloques de antes de una edición no se salen del texto.
        let stale = Layout::new(
            &[Hunk {
                kind: Kind::Deleted,
                lines: 9..9,
                old: 3..5,
            }],
            4,
        );
        assert_eq!(stale.at(4), Old { hunk: 0, index: 0 });
    }

    #[test]
    fn emphasis_marks_only_what_differs() {
        let e = emphasis("let x = foo(1);", "let x = foo(2, 3);").unwrap();
        assert_eq!(e, (12..13, 12..16));
        let e = emphasis("pub struct Inventario {", "pub struct Inventario<'a> {").unwrap();
        assert_eq!(e, (21..21, 21..25));
        // Solo la sangría en común: toda la línea cambió.
        assert_eq!(emphasis("    uno", "    dos"), None);
        assert_eq!(emphasis("abc", "xyz"), None);
        let e = emphasis("año = 1", "año = 22").unwrap();
        assert_eq!(e, (7..8, 7..9));
    }

    #[test]
    fn restoring_brings_back_the_committed_text() {
        let cases = [
            ("a\nb\nc\nd\n", "a\nB\nc\nd\n"),
            ("a\nb\nc\nd\n", "a\nnueva\nb\nc\nd\n"),
            ("a\nb\nc\nd\n", "a\nd\n"),
            ("a\nb\nc\nd\n", "x\ny\n"),
            ("a\nb", "a\nb\nc"),
            ("a\nb", "a\nB"),
            ("a\nb\n", "a\nb"),
            ("a\nb\nc", "a\nb"),
            ("a\nb\n", "Z\na\nb\n"),
            ("a", ""),
            ("", "a\nb\n"),
            ("", "a\nb"),
        ];
        for (before, after) in cases {
            let base = if before.is_empty() {
                Vec::new()
            } else {
                lines(before)
            };
            let mut b = Buffer::new(after, language::by_name("Rust"));
            // De abajo arriba, para que las líneas de los demás bloques sigan valiendo.
            for h in hunks(&base, b.lines()).into_iter().rev() {
                restore(&mut b, h.lines, &base[h.old]);
            }
            assert_eq!(b.text(), before, "{after:?}");
            assert!(hunks(&base, b.lines()).is_empty());
            assert!(b.undo());
        }
    }

    #[test]
    fn reads_the_committed_version() {
        let r = Repo::new();
        r.write("src/a b.rs", "uno\ndos\n");
        r.write(".gitignore", "*.log\n");
        r.write("vacío", "");
        r.commit("base");
        r.write("src/a b.rs", "uno\nDOS\n");
        r.write("nuevo.txt", "x\n");
        r.write("ruido.log", "x\n");
        let at = |p: &str| Tracked::within(r.git.clone(), &r.git.root().join(p)).unwrap();
        let t = at("src/a b.rs");
        assert_eq!(t.rel, "src/a b.rs");
        assert_eq!(t.base().unwrap(), lines("uno\ndos\n"));
        assert_eq!(at("nuevo.txt").base(), Some(Vec::new()));
        assert_eq!(at("vacío").base(), Some(Vec::new()));
        assert_eq!(at("ruido.log").base(), None);
        // Preparado pero sin commit: sigue siendo nuevo.
        r.git.run(&["add", "nuevo.txt"]).unwrap();
        assert_eq!(at("nuevo.txt").base(), Some(Vec::new()));
        // Un commit cambia lo vigilado y la versión de referencia.
        let before = t.watch();
        r.commit("dos");
        assert_ne!(t.watch(), before);
        assert_eq!(t.base().unwrap(), lines("uno\nDOS\n"));
    }
}
