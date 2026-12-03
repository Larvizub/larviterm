//! Diferencias: lectura de parches y operaciones por bloque.

use super::{Git, GitError, Result};

/// Un parche enorme no se puede leer y congelaría la lista.
const MAX_PATCH: usize = 6 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Added,
    Removed,
    /// «\ No newline at end of file»
    Note,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub kind: LineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hunk {
    pub header: String,
    pub lines: Vec<Line>,
    /// Bytes exactos, para poder aplicarlo tal cual.
    raw: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileDiff {
    pub path: String,
    pub original: Option<String>,
    pub binary: bool,
    pub hunks: Vec<Hunk>,
    header: Vec<u8>,
}

impl FileDiff {
    pub fn totals(&self) -> (usize, usize) {
        let count = |kind| {
            self.hunks
                .iter()
                .flat_map(|h| &h.lines)
                .filter(|l| l.kind == kind)
                .count()
        };
        (count(LineKind::Added), count(LineKind::Removed))
    }

    fn patch(&self, hunk: usize) -> Option<Vec<u8>> {
        let h = self.hunks.get(hunk)?;
        let mut out = self.header.clone();
        out.extend_from_slice(&h.raw);
        Some(out)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Unstaged(Option<String>),
    Staged(Option<String>),
    Untracked(String),
    Commit(String),
    /// Todo lo que cambia un pull request, según GitHub.
    PullRequest(u64),
}

impl Source {
    /// Cambia con el disco: hay que volver a leerlo cuando cambia el repositorio.
    pub fn is_live(&self) -> bool {
        matches!(
            self,
            Source::Unstaged(_) | Source::Staged(_) | Source::Untracked(_)
        )
    }
}

pub fn read(git: &Git, source: &Source) -> Result<Vec<FileDiff>> {
    let base = ["--no-color", "--no-ext-diff", "--no-textconv", "-U3"];
    let mut args: Vec<&str> = Vec::new();
    match source {
        Source::Unstaged(path) => {
            args.push("diff");
            args.extend(base);
            if let Some(p) = path {
                args.extend(["--", p]);
            }
        }
        Source::Staged(path) => {
            args.extend(["diff", "--cached", "-M"]);
            args.extend(base);
            if let Some(p) = path {
                args.extend(["--", p]);
            }
        }
        Source::Commit(hash) => {
            // `-m --first-parent` muestra los merges frente a su primer padre.
            args.extend(["show", "--format=", "-m", "--first-parent", "-M"]);
            args.extend(base);
            args.push(hash);
        }
        Source::Untracked(path) => return Ok(vec![untracked(git, path)?]),
        Source::PullRequest(n) => {
            let raw = super::pulls::diff(git, *n)?;
            return checked(raw.as_bytes());
        }
    }
    checked(&git.run_bytes(&args)?)
}

fn checked(raw: &[u8]) -> Result<Vec<FileDiff>> {
    if raw.len() > MAX_PATCH {
        return Err(GitError::new(format!(
            "El diff ocupa {} MB: demasiado para mostrarlo aquí.",
            raw.len() >> 20
        )));
    }
    Ok(parse(raw))
}

/// Presenta un archivo sin seguimiento como si todo fuera nuevo.
fn untracked(git: &Git, path: &str) -> Result<FileDiff> {
    let full = git.root().join(path);
    let mut file = FileDiff {
        path: path.to_string(),
        ..Default::default()
    };
    let meta = std::fs::symlink_metadata(&full).map_err(|e| GitError::new(e.to_string()))?;
    if !meta.is_file() {
        return Ok(file);
    }
    if meta.len() as usize > MAX_PATCH {
        return Err(GitError::new(
            "El archivo es demasiado grande para mostrarlo aquí.",
        ));
    }
    let data = std::fs::read(&full).map_err(|e| GitError::new(e.to_string()))?;
    if data.iter().take(8_000).any(|b| *b == 0) {
        file.binary = true;
        return Ok(file);
    }
    let text = String::from_utf8_lossy(&data);
    let lines: Vec<Line> = text
        .lines()
        .enumerate()
        .map(|(i, l)| Line {
            kind: LineKind::Added,
            old: None,
            new: Some(i as u32 + 1),
            text: l.to_string(),
        })
        .collect();
    if !lines.is_empty() {
        file.hunks.push(Hunk {
            header: format!("@@ -0,0 +1,{} @@", lines.len()),
            lines,
            raw: Vec::new(),
        });
    }
    Ok(file)
}

pub fn parse(raw: &[u8]) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let mut counters = (0u32, 0u32);
    // Líneas que faltan del bloque actual: una línea «--- x» dentro de un
    // bloque es contenido borrado, no una cabecera.
    let mut remaining = (0u32, 0u32);
    for line in raw.split_inclusive(|b| *b == b'\n') {
        let text = String::from_utf8_lossy(line);
        let text = text.strip_suffix('\n').unwrap_or(&text);
        let inside = remaining.0 > 0 || remaining.1 > 0;
        if !inside && text.starts_with("diff --git ") {
            files.push(FileDiff {
                path: path_from_header(text),
                header: line.to_vec(),
                ..Default::default()
            });
            continue;
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        if !inside && text.starts_with("@@ ") {
            let Some((old, new)) = ranges(text) else {
                continue;
            };
            counters = (old.0, new.0);
            remaining = (old.1, new.1);
            file.hunks.push(Hunk {
                header: text.to_string(),
                lines: Vec::new(),
                raw: line.to_vec(),
            });
            continue;
        }
        if let Some(hunk) = file.hunks.last_mut() {
            let mark = text.chars().next().unwrap_or(' ');
            let body = text
                .get(1..)
                .unwrap_or("")
                .trim_end_matches('\r')
                .to_string();
            let (kind, old, new) = match mark {
                '+' => (LineKind::Added, None, Some(counters.1)),
                '-' => (LineKind::Removed, Some(counters.0), None),
                '\\' => (LineKind::Note, None, None),
                _ => (LineKind::Context, Some(counters.0), Some(counters.1)),
            };
            if old.is_some() {
                counters.0 += 1;
                remaining.0 = remaining.0.saturating_sub(1);
            }
            if new.is_some() {
                counters.1 += 1;
                remaining.1 = remaining.1.saturating_sub(1);
            }
            hunk.raw.extend_from_slice(line);
            hunk.lines.push(Line {
                kind,
                old,
                new,
                text: body,
            });
            continue;
        }
        file.header.extend_from_slice(line);
        if let Some(p) = text.strip_prefix("+++ b/") {
            file.path = p.trim_end_matches('\t').to_string();
        } else if let Some(p) = text.strip_prefix("--- a/") {
            // Al borrar, el nombre nuevo es /dev/null: vale el viejo.
            file.path = p.trim_end_matches('\t').to_string();
        } else if let Some(p) = text.strip_prefix("rename from ") {
            file.original = Some(p.to_string());
        } else if let Some(p) = text.strip_prefix("rename to ") {
            file.path = p.to_string();
        } else if text.starts_with("Binary files ") || text.starts_with("GIT binary patch") {
            file.binary = true;
        }
    }
    files
}

/// `diff --git a/x b/x`: si ambos lados coinciden, la ruta es inequívoca aunque
/// contenga espacios.
fn path_from_header(text: &str) -> String {
    let rest = text.trim_start_matches("diff --git ");
    let half = rest.len() / 2;
    if let (Some(a), Some(b)) = (rest.get(..half), rest.get(half + 1..))
        && a.strip_prefix("a/").is_some()
        && a.strip_prefix("a/") == b.strip_prefix("b/")
    {
        return a[2..].to_string();
    }
    rest.rsplit_once(" b/")
        .map(|(_, p)| p.to_string())
        .unwrap_or_default()
}

fn ranges(header: &str) -> Option<((u32, u32), (u32, u32))> {
    let body = header.strip_prefix("@@ ")?;
    let body = &body[..body.find(" @@")?];
    let (old, new) = body.split_once(' ')?;
    let range = |s: &str| -> Option<(u32, u32)> {
        let s = &s[1..];
        Some(match s.split_once(',') {
            Some((a, b)) => (a.parse().ok()?, b.parse().ok()?),
            None => (s.parse().ok()?, 1),
        })
    };
    Some((range(old)?, range(new)?))
}

fn apply(git: &Git, file: &FileDiff, hunk: usize, args: &[&str]) -> Result<()> {
    let patch = file
        .patch(hunk)
        .ok_or_else(|| GitError::new("El bloque ya no existe."))?;
    let mut full = vec!["apply", "--whitespace=nowarn"];
    full.extend(args);
    full.push("-");
    git.run_input(&full, &patch).map(|_| ())
}

pub fn stage_hunk(git: &Git, file: &FileDiff, hunk: usize) -> Result<()> {
    apply(git, file, hunk, &["--cached"])
}

pub fn unstage_hunk(git: &Git, file: &FileDiff, hunk: usize) -> Result<()> {
    apply(git, file, hunk, &["--cached", "-R"])
}

pub fn discard_hunk(git: &Git, file: &FileDiff, hunk: usize) -> Result<()> {
    apply(git, file, hunk, &["-R"])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testing::Repo;

    fn numbered(skip: &[(usize, &str)]) -> String {
        (1..=30)
            .map(|i| match skip.iter().find(|s| s.0 == i) {
                Some((_, t)) => format!("{t}\n"),
                None => format!("línea {i}\n"),
            })
            .collect()
    }

    #[test]
    fn parses_numbers_and_kinds() {
        let r = Repo::new();
        r.write("a b.txt", &numbered(&[]));
        r.commit("base");
        r.write("a b.txt", &numbered(&[(3, "CAMBIO"), (25, "OTRO")]));
        let d = read(&r.git, &Source::Unstaged(None)).unwrap();
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].path, "a b.txt");
        assert_eq!(d[0].hunks.len(), 2);
        assert_eq!(d[0].totals(), (2, 2));
        let removed = &d[0].hunks[1].lines[3];
        assert_eq!(
            (removed.kind, removed.old, removed.new),
            (LineKind::Removed, Some(25), None)
        );
        assert_eq!(removed.text, "línea 25");
        let added = &d[0].hunks[1].lines[4];
        assert_eq!(
            (added.old, added.new, added.text.as_str()),
            (None, Some(25), "OTRO")
        );
    }

    #[test]
    fn stage_unstage_and_discard_one_hunk() {
        let r = Repo::new();
        r.write("f", &numbered(&[]));
        r.commit("base");
        r.write("f", &numbered(&[(3, "UNO"), (25, "DOS")]));
        let d = read(&r.git, &Source::Unstaged(Some("f".into()))).unwrap();
        stage_hunk(&r.git, &d[0], 1).unwrap();
        let staged = read(&r.git, &Source::Staged(None)).unwrap();
        assert_eq!(staged[0].hunks.len(), 1);
        assert!(staged[0].hunks[0].lines.iter().any(|l| l.text == "DOS"));
        unstage_hunk(&r.git, &staged[0], 0).unwrap();
        assert!(read(&r.git, &Source::Staged(None)).unwrap().is_empty());
        let d = read(&r.git, &Source::Unstaged(None)).unwrap();
        discard_hunk(&r.git, &d[0], 0).unwrap();
        assert_eq!(r.read("f"), numbered(&[(25, "DOS")]));
        assert!(stage_hunk(&r.git, &d[0], 9).is_err());
    }

    #[test]
    fn preserves_crlf_missing_newline_and_odd_bytes() {
        let r = Repo::new();
        let path = r.git.root().join("raro");
        std::fs::write(&path, b"a\r\nb\xff\r\nfin").unwrap();
        r.commit("base");
        std::fs::write(&path, b"a\r\nb\xfe\r\nfinal").unwrap();
        let d = read(&r.git, &Source::Unstaged(None)).unwrap();
        stage_hunk(&r.git, &d[0], 0).unwrap();
        let staged = r.git.run_bytes(&["show", ":raro"]).unwrap();
        assert_eq!(staged, b"a\r\nb\xfe\r\nfinal");
    }

    #[test]
    fn content_that_looks_like_headers() {
        let r = Repo::new();
        r.write("f", "uno\n-- dos\n++ tres\n");
        r.commit("base");
        // Borrar «-- dos» produce una línea «--- dos» dentro del bloque.
        r.write("f", "uno\n++ cuatro\ndiff --git a/x b/x\n");
        let d = read(&r.git, &Source::Unstaged(None)).unwrap();
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].path, "f");
        assert_eq!(d[0].totals(), (2, 2));
    }

    #[test]
    fn renames_deletes_binaries_and_untracked() {
        let r = Repo::new();
        r.write("viejo", &numbered(&[]));
        r.write("borrado", "x\n");
        r.write("bin", "a\0b");
        r.commit("base");
        r.git.run(&["mv", "viejo", "nuevo"]).unwrap();
        r.git.run(&["rm", "-q", "borrado"]).unwrap();
        r.write("bin", "a\0c");
        r.git.run(&["add", "-A"]).unwrap();
        let d = read(&r.git, &Source::Staged(None)).unwrap();
        let by = |p: &str| d.iter().find(|f| f.path == p).unwrap();
        assert!(by("bin").binary);
        assert_eq!(by("nuevo").original.as_deref(), Some("viejo"));
        assert_eq!(by("borrado").totals(), (0, 1));
        r.write("sin seguir", "1\n2\n");
        let u = read(&r.git, &Source::Untracked("sin seguir".into())).unwrap();
        assert_eq!(u[0].totals(), (2, 0));
    }

    #[test]
    fn commits_including_merges() {
        let r = Repo::new();
        r.write("a", "1\n");
        r.commit("uno");
        r.git.run(&["checkout", "-q", "-b", "x"]).unwrap();
        r.write("b", "2\n");
        r.commit("dos");
        r.git.run(&["checkout", "-q", "main"]).unwrap();
        r.write("c", "3\n");
        r.commit("tres");
        r.git
            .run(&["merge", "-q", "--no-ff", "-m", "fusión", "x"])
            .unwrap();
        let d = read(&r.git, &Source::Commit("HEAD".into())).unwrap();
        assert_eq!(
            d.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
            vec!["b"]
        );
        let first = read(&r.git, &Source::Commit("HEAD~1".into())).unwrap();
        assert_eq!(first[0].path, "c");
    }
}
