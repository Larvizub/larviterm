//! Marcas de git sobre el árbol: cambiados, nuevos e ignorados.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::git::Git;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mark {
    New,
    Changed,
    Conflict,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marks {
    files: HashMap<PathBuf, Mark>,
    /// Carpetas con algún cambio dentro.
    dirs: HashMap<PathBuf, Mark>,
    /// Archivos y carpetas ignorados (una carpeta cubre todo su contenido).
    ignored: HashSet<PathBuf>,
}

impl Marks {
    pub fn of(&self, path: &Path, dir: bool) -> Option<Mark> {
        if let Some(m) = self.files.get(path) {
            return Some(*m);
        }
        if dir && let Some(m) = self.dirs.get(path) {
            return Some(*m);
        }
        // Dentro de una carpeta nueva, todo es nuevo.
        path.ancestors()
            .skip(1)
            .find_map(|a| self.files.get(a))
            .copied()
    }

    pub fn is_ignored(&self, path: &Path) -> bool {
        path.ancestors().any(|a| self.ignored.contains(a))
    }
}

pub fn read(root: &Path) -> Marks {
    let Ok(Some(git)) = Git::discover(root) else {
        return Marks::default();
    };
    let out = git.run_bytes(&[
        "status",
        "--porcelain=v1",
        "-z",
        "--ignored=matching",
        "--untracked-files=normal",
    ]);
    out.map(|o| parse(&o, git.root())).unwrap_or_default()
}

fn parse(out: &[u8], root: &Path) -> Marks {
    use std::os::unix::ffi::OsStrExt;
    let mut marks = Marks::default();
    let mut fields = out.split(|b| *b == 0);
    while let Some(field) = fields.next() {
        let (Some(code), Some(raw)) = (field.get(..2), field.get(3..)) else {
            continue;
        };
        // Los renombrados traen después su nombre anterior.
        if code.contains(&b'R') || code.contains(&b'C') {
            fields.next();
        }
        let raw = raw.strip_suffix(b"/").unwrap_or(raw);
        let path = root.join(std::ffi::OsStr::from_bytes(raw));
        if code == b"!!" {
            marks.ignored.insert(path);
            continue;
        }
        let mark = match code {
            b"??" | b"A " | b"AM" => Mark::New,
            b"DD" | b"AU" | b"UD" | b"UA" | b"DU" | b"AA" | b"UU" => Mark::Conflict,
            _ => Mark::Changed,
        };
        for a in path.ancestors().skip(1).take_while(|a| a.starts_with(root)) {
            let m = marks.dirs.entry(a.to_path_buf()).or_insert(mark);
            // Para una carpeta, «cambiada» pesa más que «con algo nuevo».
            *m = (*m).max(mark);
        }
        marks.files.insert(path, mark);
    }
    marks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_files_folders_and_ignored() {
        let r = Path::new("/r");
        let out = b" M src/a.rs\0?? nueva/\0R  b.rs\0viejo.rs\0!! target/\0UU c\0A  \xc3\xb1.txt\0";
        let m = parse(out, r);
        let of = |p: &str, d| m.of(&r.join(p), d);
        assert_eq!(of("src/a.rs", false), Some(Mark::Changed));
        assert_eq!(of("src", true), Some(Mark::Changed));
        assert_eq!(of("nueva", true), Some(Mark::New));
        assert_eq!(of("nueva/x/y.rs", false), Some(Mark::New));
        assert_eq!(of("b.rs", false), Some(Mark::Changed));
        assert_eq!(of("viejo.rs", false), None);
        assert_eq!(of("c", false), Some(Mark::Conflict));
        assert_eq!(of("ñ.txt", false), Some(Mark::New));
        assert_eq!(of("src/otro.rs", false), None);
        assert!(m.is_ignored(&r.join("target/debug/x")) && !m.is_ignored(&r.join("src")));
        assert_eq!(parse(b"", r), Marks::default());
        assert_eq!(parse(b"x\0", r), Marks::default());
    }

    #[test]
    fn without_a_repository_there_are_no_marks() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(read(d.path()), Marks::default());
    }
}
