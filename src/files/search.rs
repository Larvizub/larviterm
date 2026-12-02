//! Buscar archivos por nombre en todo el proyecto.

use std::path::{Path, PathBuf};

use walkdir::WalkDir;

use crate::git::Git;

const MAX_FILES: usize = 60_000;
pub const MAX_RESULTS: usize = 200;

/// Archivos del proyecto, con rutas relativas a la raíz.
pub fn index(root: &Path) -> Vec<String> {
    let listed = Git::discover(root).ok().flatten().and_then(|git| {
        let out = git
            .run_bytes(&["ls-files", "-co", "--exclude-standard", "-z"])
            .ok()?;
        let base = git.root().to_path_buf();
        Some(
            out.split(|b| *b == 0)
                .filter(|f| !f.is_empty())
                .filter_map(|f| {
                    let path = base.join(String::from_utf8_lossy(f).as_ref());
                    let rel = path.strip_prefix(root).ok()?;
                    Some(rel.to_string_lossy().into_owned())
                })
                .take(MAX_FILES)
                .collect::<Vec<_>>(),
        )
    });
    let mut files = listed.unwrap_or_else(|| walk(root));
    files.sort();
    files.dedup();
    files
}

/// Sin git: se saltan las carpetas que casi nunca interesan.
fn walk(root: &Path) -> Vec<String> {
    const SKIP: [&str; 9] = [
        ".git",
        "node_modules",
        "target",
        "dist",
        "build",
        ".venv",
        "venv",
        "__pycache__",
        "Library",
    ];
    WalkDir::new(root)
        .max_depth(12)
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0 || !SKIP.contains(&e.file_name().to_string_lossy().as_ref())
        })
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file() && e.file_name() != ".DS_Store")
        .filter_map(|e| {
            let rel = e.path().strip_prefix(root).ok()?;
            Some(rel.to_string_lossy().into_owned())
        })
        .take(MAX_FILES)
        .collect()
}

pub fn search(files: &[String], query: &str) -> Vec<PathBuf> {
    let words: Vec<String> = query
        .to_lowercase()
        .split_whitespace()
        .map(String::from)
        .collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(i32, &String)> = files
        .iter()
        .filter_map(|f| {
            let lower = f.to_lowercase();
            let mut total = 0;
            for w in &words {
                total += score(&lower, w)?;
            }
            // A igualdad, lo más corto: suele ser lo más cercano a la raíz.
            Some((total - f.len() as i32 / 8, f))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    found
        .into_iter()
        .take(MAX_RESULTS)
        .map(|(_, f)| PathBuf::from(f))
        .collect()
}

fn score(path: &str, word: &str) -> Option<i32> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = name.split('.').next().unwrap_or(name);
    if name == word || stem == word {
        return Some(1_000);
    }
    if name.starts_with(word) {
        return Some(800);
    }
    if let Some(at) = name.find(word) {
        let boundary = name[..at].ends_with(|c: char| !c.is_alphanumeric());
        return Some(if boundary { 700 } else { 600 } - at as i32);
    }
    if path.contains(word) {
        return Some(400);
    }
    subsequence(name, word)
        .map(|gaps| 250 - gaps)
        .or_else(|| subsequence(path, word).map(|gaps| 120 - gaps))
        .filter(|s| *s > 0)
}

/// Huecos entre las letras de `word` dentro de `text`, si aparecen en orden.
fn subsequence(text: &str, word: &str) -> Option<i32> {
    let mut gaps = 0;
    let mut chars = text.chars();
    for (i, w) in word.chars().enumerate() {
        let mut skipped = 0;
        loop {
            match chars.next() {
                None => return None,
                Some(c) if c == w => break,
                Some(_) => skipped += 1,
            }
        }
        gaps += if i == 0 { skipped / 4 } else { skipped };
    }
    Some(gaps)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> Vec<String> {
        [
            "src/ui/workspace.rs",
            "src/ui/workspace_test.rs",
            "src/main.rs",
            "docs/main-page.md",
            "src/usage/mod.rs",
            "Cargo.toml",
        ]
        .map(String::from)
        .to_vec()
    }

    fn top(q: &str) -> Option<String> {
        search(&files(), q).first().map(|p| p.display().to_string())
    }

    #[test]
    fn ranking() {
        assert_eq!(top("main").as_deref(), Some("src/main.rs"));
        assert_eq!(top("WORKSPACE").as_deref(), Some("src/ui/workspace.rs"));
        assert_eq!(top("mod usage").as_deref(), Some("src/usage/mod.rs"));
        assert_eq!(top("wksp").as_deref(), Some("src/ui/workspace.rs"));
        assert_eq!(top("cargo").as_deref(), Some("Cargo.toml"));
        assert_eq!(top("zzz"), None);
        assert_eq!(subsequence("aw", "ww"), None);
        assert_eq!(subsequence("xaxb", "ab"), Some(1));
        assert!(search(&files(), "  ").is_empty());
    }

    #[test]
    fn index_respects_gitignore_or_skips_heavy_folders() {
        let d = tempfile::tempdir().unwrap();
        let root = crate::platform::canonicalize(d.path()).unwrap();
        for f in ["a.rs", "node_modules/x.js", "src/ñ.rs"] {
            std::fs::create_dir_all(root.join(f).parent().unwrap()).unwrap();
            std::fs::write(root.join(f), "").unwrap();
        }
        let slash =
            |v: Vec<String>| -> Vec<String> { v.iter().map(|p| p.replace('\\', "/")).collect() };
        assert_eq!(slash(index(&root)), ["a.rs", "src/ñ.rs"]);
        Git::init(&root).unwrap();
        std::fs::write(root.join(".gitignore"), "a.rs\n").unwrap();
        let found = index(&root);
        assert!(
            found.contains(&"src/ñ.rs".to_string()) && !found.contains(&"a.rs".to_string()),
            "{found:?}"
        );
        // Desde una subcarpeta solo se ve lo suyo.
        assert_eq!(index(&root.join("src")), ["ñ.rs"]);
    }
}
