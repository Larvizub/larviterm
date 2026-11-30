//! Historial de commits y su grafo.

use std::collections::HashSet;

use super::{Git, Result};

#[derive(Clone, Debug, PartialEq)]
pub struct Commit {
    pub hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub time: i64,
    pub refs: Vec<Ref>,
    pub subject: String,
    /// Aún no está en ningún remoto.
    pub unpushed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ref {
    Head(String),
    Branch(String),
    Remote(String),
    Tag(String),
}

impl Ref {
    pub fn name(&self) -> &str {
        match self {
            Ref::Head(n) | Ref::Branch(n) | Ref::Remote(n) | Ref::Tag(n) => n,
        }
    }
}

/// Fila del grafo: carril del commit y tramos que cruzan la fila.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub lane: usize,
    /// Tramos de la mitad superior: (carril arriba → carril en el centro).
    pub top: Vec<(usize, usize)>,
    /// Tramos de la mitad inferior: (carril en el centro → carril abajo).
    pub bottom: Vec<(usize, usize)>,
    pub width: usize,
}

const FORMAT: &str = "--pretty=format:%H%x1f%P%x1f%an%x1f%at%x1f%D%x1f%s%x1e";

pub fn read(git: &Git, all: bool, limit: usize) -> Result<Vec<Commit>> {
    if git
        .query(&["rev-parse", "--verify", "-q", "HEAD"])
        .is_none()
    {
        return Ok(Vec::new());
    }
    let limit = format!("-n{limit}");
    let mut args = vec!["log", "--topo-order", "--decorate=full", FORMAT, &limit];
    let upstream = git.query(&["rev-parse", "--verify", "-q", "@{upstream}"]);
    if all {
        args.extend(["--branches", "--remotes", "--tags", "HEAD"]);
    } else {
        args.push("HEAD");
        if upstream.is_some() {
            args.push("@{upstream}");
        }
    }
    let mut commits = parse(&git.run(&args)?);
    let has_remotes = git.query(&["remote"]).is_some();
    if has_remotes {
        let pending: HashSet<String> = git
            .query(&[
                "rev-list",
                "--max-count=2000",
                "--branches",
                "HEAD",
                "--not",
                "--remotes",
            ])
            .map(|s| s.lines().map(str::to_string).collect())
            .unwrap_or_default();
        for c in &mut commits {
            c.unpushed = pending.contains(&c.hash);
        }
    }
    Ok(commits)
}

fn parse(text: &str) -> Vec<Commit> {
    text.split('\x1e')
        .filter_map(|record| {
            let mut f = record.trim_start_matches('\n').split('\x1f');
            let hash = f.next().filter(|h| !h.is_empty())?.to_string();
            let parents = f.next()?.split_whitespace().map(str::to_string).collect();
            let author = f.next()?.to_string();
            let time = f.next()?.parse().ok()?;
            let refs = parse_refs(f.next()?);
            Some(Commit {
                hash,
                parents,
                author,
                time,
                refs,
                subject: f.next()?.to_string(),
                unpushed: false,
            })
        })
        .collect()
}

fn parse_refs(text: &str) -> Vec<Ref> {
    text.split(", ")
        .filter(|s| !s.is_empty())
        .filter_map(|s| {
            let (head, name) = match s.strip_prefix("HEAD -> ") {
                Some(rest) => (true, rest),
                None => (false, s),
            };
            if let Some(b) = name.strip_prefix("refs/heads/") {
                Some(if head {
                    Ref::Head(b.into())
                } else {
                    Ref::Branch(b.into())
                })
            } else if let Some(r) = name.strip_prefix("refs/remotes/") {
                // `origin/HEAD` solo es un alias de la rama por defecto.
                (!r.ends_with("/HEAD")).then(|| Ref::Remote(r.into()))
            } else if let Some(t) = name.strip_prefix("tag: refs/tags/") {
                Some(Ref::Tag(t.into()))
            } else if name == "HEAD" {
                Some(Ref::Head("HEAD".into()))
            } else {
                None
            }
        })
        .collect()
}

/// Asigna carriles. Los commits deben venir en orden topológico.
pub fn graph(commits: &[Commit]) -> Vec<Row> {
    let mut lanes: Vec<Option<String>> = Vec::new();
    let mut rows = Vec::with_capacity(commits.len());
    let free = |lanes: &mut Vec<Option<String>>| -> usize {
        match lanes.iter().position(Option::is_none) {
            Some(i) => i,
            None => {
                lanes.push(None);
                lanes.len() - 1
            }
        }
    };
    for c in commits {
        let before = lanes.clone();
        let lane = lanes
            .iter()
            .position(|l| l.as_deref() == Some(&c.hash))
            .unwrap_or_else(|| free(&mut lanes));
        let mut row = Row {
            lane,
            ..Default::default()
        };
        for (i, l) in before.iter().enumerate() {
            match l.as_deref() {
                Some(h) if h == c.hash => {
                    row.top.push((i, lane));
                    lanes[i] = None;
                }
                Some(_) => {
                    row.top.push((i, i));
                    row.bottom.push((i, i));
                }
                None => {}
            }
        }
        lanes[lane] = None;
        for (n, parent) in c.parents.iter().enumerate() {
            let waiting = lanes.iter().position(|l| l.as_deref() == Some(parent));
            let target = match waiting {
                // La línea principal se queda a la izquierda: el carril que ya
                // esperaba a este padre se une a ella, no al revés.
                Some(i) if n == 0 && i > lane => {
                    lanes[i] = None;
                    for edge in row.bottom.iter_mut().filter(|e| **e == (i, i)) {
                        edge.1 = lane;
                    }
                    lane
                }
                Some(i) => i,
                None if n == 0 => lane,
                None => free(&mut lanes),
            };
            lanes[target] = Some(parent.clone());
            row.bottom.push((lane, target));
        }
        while lanes.last().is_some_and(Option::is_none) {
            lanes.pop();
        }
        row.width = before.len().max(lanes.len()).max(lane + 1);
        rows.push(row);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testing::Repo;

    fn c(hash: &str, parents: &[&str]) -> Commit {
        Commit {
            hash: hash.into(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            author: String::new(),
            time: 0,
            refs: vec![],
            subject: String::new(),
            unpushed: false,
        }
    }

    #[test]
    fn linear_history_uses_one_lane() {
        let rows = graph(&[c("3", &["2"]), c("2", &["1"]), c("1", &[])]);
        assert!(rows.iter().all(|r| r.lane == 0 && r.width == 1));
        assert!(rows[0].top.is_empty());
        assert_eq!(rows[1].top, vec![(0, 0)]);
        assert!(rows[2].bottom.is_empty());
    }

    #[test]
    fn merge_opens_and_closes_a_lane() {
        // m ─┬─ a ─ base
        //    └─ b ─ base
        let rows = graph(&[
            c("m", &["a", "b"]),
            c("a", &["base"]),
            c("b", &["base"]),
            c("base", &[]),
        ]);
        assert_eq!(rows[0].bottom, vec![(0, 0), (0, 1)]);
        assert_eq!(rows[1].lane, 0);
        assert_eq!(rows[2].lane, 1);
        // `b` comparte padre con `a`: vuelve al carril 0.
        assert_eq!(rows[2].bottom, vec![(0, 0), (1, 0)]);
        assert_eq!((rows[3].lane, rows[3].width), (0, 1));
    }

    #[test]
    fn main_line_stays_on_the_left() {
        // La rama lateral se lista antes que el último commit de la principal.
        let rows = graph(&[
            c("m", &["a", "b"]),
            c("b", &["base"]),
            c("a", &["base"]),
            c("base", &[]),
        ]);
        assert_eq!(rows[1].lane, 1);
        assert_eq!(rows[2].lane, 0);
        assert!(rows[2].bottom.contains(&(1, 0)) && rows[2].bottom.contains(&(0, 0)));
        assert_eq!(rows[3].lane, 0);
    }

    #[test]
    fn independent_tips_get_their_own_lane() {
        let rows = graph(&[c("x", &["base"]), c("y", &["base"]), c("base", &[])]);
        assert_eq!((rows[0].lane, rows[1].lane), (0, 1));
        assert_eq!(rows[2].lane, 0);
    }

    #[test]
    fn truncated_history_is_safe() {
        let rows = graph(&[c("m", &["a", "b", "c"])]);
        assert_eq!(rows[0].width, 3);
        assert!(graph(&[]).is_empty());
    }

    #[test]
    fn reads_refs_and_unpushed() {
        let origin = Repo::bare();
        let r = Repo::clone_of(origin.path());
        r.write("a", "1");
        r.commit("primero, con coma");
        r.git.run(&["push", "-q", "-u", "origin", "main"]).unwrap();
        r.git.run(&["tag", "v1"]).unwrap();
        r.write("a", "2");
        r.commit("segundo");
        let log = read(&r.git, false, 50).unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].subject, "segundo");
        assert!(log[0].unpushed && !log[1].unpushed);
        assert_eq!(log[0].refs, vec![Ref::Head("main".into())]);
        assert!(log[1].refs.contains(&Ref::Tag("v1".into())));
        assert!(log[1].refs.contains(&Ref::Remote("origin/main".into())));
        assert_eq!(log[0].parents, vec![log[1].hash.clone()]);
        assert_eq!(read(&r.git, false, 1).unwrap().len(), 1);
    }

    #[test]
    fn empty_repo_has_no_history() {
        let r = Repo::new();
        assert!(read(&r.git, true, 10).unwrap().is_empty());
    }
}
