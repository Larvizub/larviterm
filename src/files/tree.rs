//! Árbol de carpetas. Solo se leen las que están desplegadas.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub dir: bool,
}

pub type Listing = HashMap<PathBuf, Vec<Entry>>;

/// Lo que nunca interesa ver.
const HIDDEN: [&str; 4] = [".git", ".DS_Store", ".Trashes", "Icon\r"];

pub fn list(dir: &Path) -> Vec<Entry> {
    let mut out: Vec<Entry> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if HIDDEN.contains(&name.as_str()) {
                return None;
            }
            let path = e.path();
            // Un enlace a una carpeta se puede desplegar como una carpeta.
            let dir = match e.file_type() {
                Ok(t) if t.is_symlink() => path.is_dir(),
                Ok(t) => t.is_dir(),
                Err(_) => false,
            };
            Some(Entry { name, path, dir })
        })
        .collect();
    out.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| natural(&a.name, &b.name)));
    out
}

/// Orden que espera una persona: sin mayúsculas y con los números por valor.
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(p), Some(q)) if p.is_ascii_digit() && q.is_ascii_digit() => {
                let number = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.next_if(char::is_ascii_digit) {
                        s.push(c);
                    }
                    s.trim_start_matches('0').to_string()
                };
                let (m, n) = (number(&mut x), number(&mut y));
                let order = m.len().cmp(&n.len()).then_with(|| m.cmp(&n));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(p), Some(q)) => {
                let order = p.to_lowercase().cmp(q.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                x.next();
                y.next();
            }
        }
    }
}

/// Lee la raíz y las carpetas desplegadas que se ven.
pub fn scan(root: &Path, expanded: &HashSet<PathBuf>) -> Listing {
    let mut out = Listing::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        // Un enlace a una carpeta superior daría vueltas sin fin.
        if out.contains_key(&dir) || dir.components().count() > 60 {
            continue;
        }
        let entries = list(&dir);
        pending.extend(
            entries
                .iter()
                .filter(|e| e.dir && expanded.contains(&e.path))
                .map(|e| e.path.clone()),
        );
        out.insert(dir, entries);
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub depth: usize,
    pub entry: Entry,
    pub expanded: bool,
}

/// Filas visibles, en orden.
pub fn rows(root: &Path, listing: &Listing, expanded: &HashSet<PathBuf>) -> Vec<Row> {
    fn walk(
        dir: &Path,
        depth: usize,
        listing: &Listing,
        expanded: &HashSet<PathBuf>,
        out: &mut Vec<Row>,
    ) {
        for entry in listing.get(dir).into_iter().flatten() {
            let open = entry.dir && expanded.contains(&entry.path);
            out.push(Row {
                depth,
                entry: entry.clone(),
                expanded: open,
            });
            if open {
                walk(&entry.path, depth + 1, listing, expanded, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, 0, listing, expanded, &mut out);
    out
}

/// Carpetas que hay que desplegar para ver un archivo.
pub fn ancestors(root: &Path, path: &Path) -> Vec<PathBuf> {
    path.ancestors()
        .skip(1)
        .take_while(|a| a.starts_with(root) && *a != root)
        .map(Path::to_path_buf)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let root = crate::platform::canonicalize(d.path()).unwrap();
        for dir in ["src/ui", "Docs", ".git", "a vacío"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        for f in [
            "src/main.rs",
            "src/ui/b10.rs",
            "src/ui/b2.rs",
            "README.md",
            ".DS_Store",
            ".env",
        ] {
            std::fs::write(root.join(f), "").unwrap();
        }
        (d, root)
    }

    fn shown(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| format!("{}{}", "·".repeat(r.depth), r.entry.name))
            .collect()
    }

    #[test]
    fn folders_first_and_lazily() {
        let (_d, root) = setup();
        let mut expanded = HashSet::new();
        let listing = scan(&root, &expanded);
        assert_eq!(listing.len(), 1, "solo se lee la raíz");
        assert_eq!(
            shown(&rows(&root, &listing, &expanded)),
            ["a vacío", "Docs", "src", ".env", "README.md"]
        );
        expanded.insert(root.join("src"));
        expanded.insert(root.join("src/ui"));
        expanded.insert(root.join("ya no existe"));
        let listing = scan(&root, &expanded);
        assert_eq!(
            shown(&rows(&root, &listing, &expanded)),
            [
                "a vacío",
                "Docs",
                "src",
                "·ui",
                "··b2.rs",
                "··b10.rs",
                "·main.rs",
                ".env",
                "README.md"
            ]
        );
        // Una hija desplegada de una carpeta plegada no se lee.
        expanded.remove(&root.join("src"));
        assert_eq!(scan(&root, &expanded).len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_loops_end() {
        let (_d, root) = setup();
        std::os::unix::fs::symlink(&root, root.join("src/bucle")).unwrap();
        let mut expanded = HashSet::from([root.join("src")]);
        let mut p = root.join("src/bucle");
        for _ in 0..80 {
            expanded.insert(p.clone());
            expanded.insert(p.join("src"));
            p = p.join("src/bucle");
        }
        assert!(scan(&root, &expanded).len() < 70);
    }

    #[test]
    fn natural_order() {
        let mut v = vec!["b10", "B2", "a", "b02", "Á", "b1x", "b"];
        v.sort_by(|a, b| natural(a, b));
        assert_eq!(v, ["a", "b", "b1x", "B2", "b02", "b10", "Á"]);
    }

    #[test]
    fn parents_of_a_file() {
        let r = Path::new("/p");
        assert_eq!(
            ancestors(r, Path::new("/p/a/b/c.rs")),
            [PathBuf::from("/p/a/b"), PathBuf::from("/p/a")]
        );
        assert!(ancestors(r, Path::new("/p/c.rs")).is_empty());
        assert!(ancestors(r, Path::new("/otro/c.rs")).is_empty());
    }
}
