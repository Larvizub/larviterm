//! Estado del repositorio (`git status --porcelain=v2`).

use std::collections::HashMap;
use std::path::Path;

use super::{Git, Result};

/// Con más archivos la lista deja de ser útil y encarece el dibujo.
pub const MAX_ENTRIES: usize = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Area {
    Conflict,
    Staged,
    Unstaged,
    Untracked,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub area: Area,
    pub path: String,
    /// Nombre anterior, si se renombró.
    pub original: Option<String>,
    /// Letra de git: M, A, D, R, C, T, U, ?
    pub code: char,
    pub added: Option<u32>,
    pub removed: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Head {
    /// `None` con HEAD separado.
    pub branch: Option<String>,
    /// `None` antes del primer commit.
    pub oid: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// El upstream está configurado pero ya no existe en el remoto.
    pub upstream_gone: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

impl Operation {
    pub fn label(self) -> &'static str {
        match self {
            Operation::Merge => "Fusión",
            Operation::Rebase => "Rebase",
            Operation::CherryPick => "Cherry-pick",
            Operation::Revert => "Reversión",
        }
    }

    pub fn command(self) -> &'static str {
        match self {
            Operation::Merge => "merge",
            Operation::Rebase => "rebase",
            Operation::CherryPick => "cherry-pick",
            Operation::Revert => "revert",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub head: Head,
    pub entries: Vec<Entry>,
    pub operation: Option<Operation>,
    pub remotes: Vec<String>,
    pub truncated: bool,
}

impl Status {
    pub fn count(&self, area: Area) -> usize {
        self.entries.iter().filter(|e| e.area == area).count()
    }

    pub fn in_area(&self, area: Area) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(move |e| e.area == area)
    }

    pub fn is_clean(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn totals(&self) -> (u32, u32) {
        self.entries.iter().fold((0, 0), |(a, r), e| {
            (a + e.added.unwrap_or(0), r + e.removed.unwrap_or(0))
        })
    }

    /// Remoto al que publicar: `origin` o el primero que haya.
    pub fn publish_remote(&self) -> Option<&str> {
        self.remotes
            .iter()
            .find(|r| *r == "origin")
            .or(self.remotes.first())
            .map(String::as_str)
    }
}

/// Qué hace el botón principal, según el estado.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Primary {
    ResolveConflicts,
    StageAll,
    Commit,
    PublishRepo,
    PublishBranch,
    Push,
    Pull,
    Sync,
    UpToDate,
}

pub fn primary(s: &Status) -> Primary {
    if s.count(Area::Conflict) > 0 {
        return Primary::ResolveConflicts;
    }
    if s.count(Area::Staged) > 0 {
        return Primary::Commit;
    }
    if !s.is_clean() {
        return Primary::StageAll;
    }
    if s.head.oid.is_none() || s.head.branch.is_none() {
        return Primary::UpToDate;
    }
    if s.remotes.is_empty() {
        return Primary::PublishRepo;
    }
    if s.head.upstream.is_none() || s.head.upstream_gone {
        return Primary::PublishBranch;
    }
    match (s.head.ahead > 0, s.head.behind > 0) {
        (true, true) => Primary::Sync,
        (true, false) => Primary::Push,
        (false, true) => Primary::Pull,
        (false, false) => Primary::UpToDate,
    }
}

pub fn read(git: &Git) -> Result<Status> {
    let raw = git.run_bytes(&[
        "status",
        "--porcelain=v2",
        "--branch",
        "-z",
        "--untracked-files=all",
    ])?;
    let mut status = parse(&raw);
    status.truncated = status.entries.len() > MAX_ENTRIES;
    status.entries.truncate(MAX_ENTRIES);

    let staged = numstat(git, &["diff", "--cached", "--numstat", "-z"]);
    let unstaged = numstat(git, &["diff", "--numstat", "-z"]);
    let mut counted = 0;
    for e in &mut status.entries {
        let stat = match e.area {
            Area::Staged => staged.get(&e.path),
            Area::Unstaged | Area::Conflict => unstaged.get(&e.path),
            Area::Untracked => None,
        };
        if let Some((a, r)) = stat {
            (e.added, e.removed) = (*a, *r);
        }
        if e.area == Area::Untracked && counted < 200 {
            counted += 1;
            e.added = count_lines(&git.root().join(&e.path));
        }
    }
    status.operation = git.git_dir().and_then(|d| operation(&d));
    status.remotes = git
        .query(&["remote"])
        .map(|r| r.lines().map(str::to_string).collect())
        .unwrap_or_default();
    Ok(status)
}

fn operation(dir: &Path) -> Option<Operation> {
    let has = |name: &str| dir.join(name).exists();
    // El rebase deja también CHERRY_PICK_HEAD: se mira primero.
    if has("rebase-merge") || has("rebase-apply") {
        Some(Operation::Rebase)
    } else if has("MERGE_HEAD") {
        Some(Operation::Merge)
    } else if has("CHERRY_PICK_HEAD") {
        Some(Operation::CherryPick)
    } else if has("REVERT_HEAD") {
        Some(Operation::Revert)
    } else {
        None
    }
}

fn count_lines(path: &Path) -> Option<u32> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 512 * 1024 {
        return None;
    }
    let data = std::fs::read(path).ok()?;
    if data.iter().take(8_000).any(|b| *b == 0) {
        return None;
    }
    let breaks = memchr::memchr_iter(b'\n', &data).count() as u32;
    let unfinished = !data.is_empty() && data.last() != Some(&b'\n');
    Some(breaks + unfinished as u32)
}

fn parse(raw: &[u8]) -> Status {
    let text = String::from_utf8_lossy(raw);
    let mut fields = text.split('\0');
    let mut s = Status::default();
    let mut has_ab = false;
    while let Some(line) = fields.next() {
        if let Some(rest) = line.strip_prefix("# ") {
            let (key, value) = rest.split_once(' ').unwrap_or((rest, ""));
            match key {
                "branch.oid" if value != "(initial)" => s.head.oid = Some(value.into()),
                "branch.head" if value != "(detached)" => s.head.branch = Some(value.into()),
                "branch.upstream" => s.head.upstream = Some(value.into()),
                "branch.ab" => {
                    has_ab = true;
                    for part in value.split(' ') {
                        let n = part[1..].parse().unwrap_or(0);
                        match part.chars().next() {
                            Some('+') => s.head.ahead = n,
                            Some('-') => s.head.behind = n,
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        let Some((kind, rest)) = line.split_once(' ') else {
            continue;
        };
        let mut push = |area, code, path: &str, original: Option<String>| {
            s.entries.push(Entry {
                area,
                path: path.to_string(),
                original,
                code,
                added: None,
                removed: None,
            })
        };
        match kind {
            "?" => push(Area::Untracked, '?', rest, None),
            "u" => {
                if let Some(path) = rest.splitn(10, ' ').nth(9) {
                    push(Area::Conflict, 'U', path, None);
                }
            }
            "1" | "2" => {
                let columns = if kind == "1" { 8 } else { 9 };
                let Some(path) = rest.splitn(columns, ' ').nth(columns - 1) else {
                    continue;
                };
                let original = (kind == "2")
                    .then(|| fields.next().map(str::to_string))
                    .flatten();
                let mut xy = rest.chars();
                let (x, y) = (xy.next().unwrap_or('.'), xy.next().unwrap_or('.'));
                if x != '.' {
                    let orig = matches!(x, 'R' | 'C').then(|| original.clone()).flatten();
                    push(Area::Staged, x, path, orig);
                }
                if y != '.' {
                    let orig = matches!(y, 'R' | 'C').then(|| original.clone()).flatten();
                    push(Area::Unstaged, y, path, orig);
                }
            }
            _ => {}
        }
    }
    s.head.upstream_gone = s.head.upstream.is_some() && !has_ab && s.head.oid.is_some();
    s.entries
        .sort_by(|a, b| a.area.cmp(&b.area).then(a.path.cmp(&b.path)));
    s
}

type Numstat = HashMap<String, (Option<u32>, Option<u32>)>;

fn numstat(git: &Git, args: &[&str]) -> Numstat {
    let mut full = args.to_vec();
    full.extend(["--no-ext-diff", "--no-textconv"]);
    git.run_bytes(&full)
        .map(|raw| parse_numstat(&raw))
        .unwrap_or_default()
}

pub fn parse_numstat(raw: &[u8]) -> Numstat {
    let text = String::from_utf8_lossy(raw);
    let mut fields = text.split('\0');
    let mut out = HashMap::new();
    while let Some(field) = fields.next() {
        let mut parts = field.splitn(3, '\t');
        let (Some(a), Some(r), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        // En los renombrados la ruta va vacía y siguen el nombre viejo y el nuevo.
        let path = if path.is_empty() {
            fields.next();
            match fields.next() {
                Some(new) => new.to_string(),
                None => continue,
            }
        } else {
            path.to_string()
        };
        out.insert(path, (a.trim().parse().ok(), r.parse().ok()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testing::Repo;

    fn areas(s: &Status) -> Vec<(Area, char, &str)> {
        s.entries
            .iter()
            .map(|e| (e.area, e.code, e.path.as_str()))
            .collect()
    }

    #[test]
    fn fresh_repo() {
        let r = Repo::new();
        let s = read(&r.git).unwrap();
        assert_eq!(s.head.branch.as_deref(), Some("main"));
        assert_eq!(s.head.oid, None);
        assert_eq!(primary(&s), Primary::UpToDate);
        r.write("con espacios/ñandú.txt", "uno\ndos");
        let s = read(&r.git).unwrap();
        assert_eq!(
            areas(&s),
            vec![(Area::Untracked, '?', "con espacios/ñandú.txt")]
        );
        assert_eq!(s.entries[0].added, Some(2));
        assert_eq!(primary(&s), Primary::StageAll);
    }

    #[test]
    fn staged_unstaged_renamed_and_deleted() {
        let r = Repo::new();
        r.write("a.txt", "1\n2\n3\n4\n5\n6\n");
        r.write("b.txt", "x\n");
        r.write("c.txt", "y\n");
        r.commit("base");
        r.write("a.txt", "1\n2\n3\n4\n5\n6\n7\n");
        r.git.run(&["add", "a.txt"]).unwrap();
        r.write("a.txt", "1\n2\n3\n4\n5\n7\n");
        r.git.run(&["mv", "b.txt", "nuevo nombre.txt"]).unwrap();
        std::fs::remove_file(r.git.root().join("c.txt")).unwrap();
        let s = read(&r.git).unwrap();
        assert_eq!(
            areas(&s),
            vec![
                (Area::Staged, 'M', "a.txt"),
                (Area::Staged, 'R', "nuevo nombre.txt"),
                (Area::Unstaged, 'M', "a.txt"),
                (Area::Unstaged, 'D', "c.txt"),
            ]
        );
        assert_eq!(s.entries[1].original.as_deref(), Some("b.txt"));
        assert_eq!(
            (s.entries[0].added, s.entries[0].removed),
            (Some(1), Some(0))
        );
        assert_eq!(
            (s.entries[2].added, s.entries[2].removed),
            (Some(0), Some(1))
        );
        assert_eq!(primary(&s), Primary::Commit);
    }

    #[test]
    fn primary_follows_the_remote() {
        let origin = Repo::bare();
        let r = Repo::clone_of(origin.path());
        r.write("a.txt", "1\n");
        r.commit("uno");
        let s = read(&r.git).unwrap();
        assert_eq!(s.remotes, vec!["origin"]);
        // Al clonar un remoto vacío git ya configura el upstream, que aún no existe.
        assert_eq!(primary(&s), Primary::PublishBranch);
        r.git.run(&["push", "-q", "-u", "origin", "main"]).unwrap();
        assert_eq!(primary(&read(&r.git).unwrap()), Primary::UpToDate);

        r.write("a.txt", "2\n");
        r.commit("dos");
        let s = read(&r.git).unwrap();
        assert_eq!((s.head.ahead, s.head.behind), (1, 0));
        assert_eq!(primary(&s), Primary::Push);

        let other = Repo::clone_of(origin.path());
        other.write("b.txt", "otro\n");
        other.commit("de otra persona");
        other.git.run(&["push", "-q"]).unwrap();
        r.git.run(&["fetch", "-q"]).unwrap();
        let s = read(&r.git).unwrap();
        assert_eq!((s.head.ahead, s.head.behind), (1, 1));
        assert_eq!(primary(&s), Primary::Sync);
        r.git.run(&["reset", "-q", "--hard", "HEAD~1"]).unwrap();
        assert_eq!(primary(&read(&r.git).unwrap()), Primary::Pull);
    }

    #[test]
    fn no_remote_offers_publishing() {
        let r = Repo::new();
        r.write("a", "1");
        r.commit("x");
        assert_eq!(primary(&read(&r.git).unwrap()), Primary::PublishRepo);
    }

    #[test]
    fn conflicts_and_operation() {
        let r = Repo::new();
        r.write("a.txt", "base\n");
        r.commit("base");
        r.git.run(&["checkout", "-q", "-b", "otra"]).unwrap();
        r.write("a.txt", "otra\n");
        r.commit("otra");
        r.git.run(&["checkout", "-q", "main"]).unwrap();
        r.write("a.txt", "principal\n");
        r.commit("principal");
        assert!(r.git.run(&["merge", "otra"]).is_err());
        let s = read(&r.git).unwrap();
        assert_eq!(areas(&s), vec![(Area::Conflict, 'U', "a.txt")]);
        assert_eq!(s.operation, Some(Operation::Merge));
        assert_eq!(primary(&s), Primary::ResolveConflicts);
    }

    #[test]
    fn detached_head() {
        let r = Repo::new();
        r.write("a", "1");
        r.commit("x");
        r.git.run(&["checkout", "-q", "--detach"]).unwrap();
        let s = read(&r.git).unwrap();
        assert_eq!(s.head.branch, None);
        assert_eq!(primary(&s), Primary::UpToDate);
    }

    #[test]
    fn numstat_with_renames_and_binaries() {
        let raw = b"3\t1\ta.txt\0-\t-\timg.png\x000\t0\t\0viejo\0nuevo\0";
        let n = parse_numstat(raw);
        assert_eq!(n["a.txt"], (Some(3), Some(1)));
        assert_eq!(n["img.png"], (None, None));
        assert_eq!(n["nuevo"], (Some(0), Some(0)));
    }
}
