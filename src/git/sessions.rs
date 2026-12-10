//! Cambios del repositorio separados por la sesión de agente que los hizo.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use super::Git;
use super::status::{Area, Status};
use crate::agents::AgentKind;
use crate::sessions::edits::Touched;

/// Sesión a la que pertenece un grupo de cambios.
#[derive(Clone, Debug, PartialEq)]
pub struct Owner {
    pub kind: AgentKind,
    pub key: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// `None`: cambios que no hizo ninguna sesión conocida.
    pub owner: Option<Owner>,
    /// Rutas relativas al repositorio, como las da `git status`.
    pub paths: Vec<String>,
    /// Las que también cambió otra sesión.
    pub shared: Vec<String>,
    /// Las que no editó con sus herramientas: cambiaron mientras la sesión
    /// ejecutaba una orden de terminal.
    pub by_command: Vec<String>,
    /// Última edición de la sesión entre estos archivos (ms).
    pub updated_ms: i64,
}

impl Group {
    pub fn key(&self) -> Option<&str> {
        self.owner.as_ref().map(|o| o.key.as_str())
    }
}

/// Ruta relativa a `root` con `/`, o `None` si queda fuera.
pub fn relative(root: &Path, path: &Path) -> Option<String> {
    let mut parts = path.components();
    for r in root.components() {
        let p = parts.next()?;
        // En Windows la unidad y las carpetas no distinguen mayúsculas.
        let same = if cfg!(windows) {
            p.as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(&r.as_os_str().to_string_lossy())
        } else {
            p == r
        };
        if !same {
            return None;
        }
    }
    let rest: Vec<String> = parts
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    (!rest.is_empty()).then(|| rest.join("/"))
}

/// Cuándo entró en un commit de la rama, por última vez, cada ruta cambiada
/// desde `since_ms`.
pub fn last_commits(git: &Git, since_ms: i64) -> HashMap<String, i64> {
    let mut args = vec!["log", "--no-renames", "--name-only", "--format=%x01%ct"];
    // Con zona horaria, git lo toma como un instante exacto. Sin ella, `@0` lo
    // interpreta como «ahora».
    let since = format!("--since=@{} +0000", since_ms / 1000);
    if since_ms > 0 {
        args.push(&since);
    }
    args.push("HEAD");
    git.run(&args)
        .map(|text| parse_log(&text))
        .unwrap_or_default()
}

fn parse_log(text: &str) -> HashMap<String, i64> {
    let mut out: HashMap<String, i64> = HashMap::new();
    let mut current = None;
    for line in text.lines() {
        if let Some(ts) = line.strip_prefix('\u{1}') {
            current = ts.trim().parse::<i64>().ok().map(|s| s * 1000);
        } else if let (Some(at), false) = (current, line.is_empty()) {
            let last = out.entry(line.to_string()).or_insert(at);
            *last = (*last).max(at);
        }
    }
    out
}

/// Margen alrededor de una orden de terminal para la hora de modificación.
const BEFORE_RUN_MS: i64 = 1_000;
const AFTER_RUN_MS: i64 = 2_000;

/// Reparte los archivos cambiados entre las sesiones que los editaron. Una
/// edición anterior al último commit de ese archivo ya no cuenta: lo pendiente
/// es de otro. Si ninguna lo editó con sus herramientas, es de la sesión que
/// ejecutaba una orden cuando se modificó por última vez (`modified`, en ms).
/// Lo que queda va en un grupo sin sesión, al final.
pub fn group(
    status: &Status,
    root: &Path,
    sessions: &[Touched],
    committed: &HashMap<String, i64>,
    modified: impl Fn(&str) -> Option<i64>,
) -> Vec<Group> {
    // Ruta, o nombre anterior de un renombrado → ruta del cambio.
    let mut changed: HashMap<&str, &str> = HashMap::new();
    let mut order: Vec<&str> = Vec::new();
    for e in &status.entries {
        if changed.insert(&e.path, &e.path).is_none() {
            order.push(&e.path);
        }
        if let Some(o) = &e.original {
            changed.insert(o, &e.path);
        }
    }
    // Por sesión: lo editado, lo cambiado por órdenes y la última vez.
    let mut found: Vec<(BTreeSet<String>, BTreeSet<String>, i64)> =
        vec![Default::default(); sessions.len()];
    for (t, (paths, _, updated)) in sessions.iter().zip(&mut found) {
        for (file, at) in &t.files {
            let Some(rel) = relative(root, file) else {
                continue;
            };
            let Some(path) = changed.get(rel.as_str()) else {
                continue;
            };
            if committed.get(&rel).is_some_and(|c| c >= at) {
                continue;
            }
            paths.insert(path.to_string());
            *updated = (*updated).max(*at);
        }
    }
    let edited: HashSet<String> = found.iter().flat_map(|f| f.0.iter().cloned()).collect();
    for path in order.iter().filter(|p| !edited.contains(**p)) {
        let Some(at) = modified(path) else {
            continue;
        };
        if committed.get(*path).is_some_and(|c| *c >= at) {
            continue;
        }
        for (t, (_, by_command, updated)) in sessions.iter().zip(&mut found) {
            let during = t
                .runs
                .iter()
                .any(|(start, end)| start - BEFORE_RUN_MS <= at && at <= end + AFTER_RUN_MS);
            if during {
                by_command.insert(path.to_string());
                *updated = (*updated).max(at);
            }
        }
    }
    let mut groups: Vec<Group> = sessions
        .iter()
        .zip(found)
        .filter(|(_, (paths, by_command, _))| !paths.is_empty() || !by_command.is_empty())
        .map(|(t, (mut paths, by_command, updated))| {
            paths.extend(by_command.iter().cloned());
            Group {
                owner: Some(Owner {
                    kind: t.kind,
                    key: t.key(),
                    label: t.label.clone(),
                }),
                paths: paths.into_iter().collect(),
                shared: Vec::new(),
                by_command: by_command.into_iter().collect(),
                updated_ms: updated,
            }
        })
        .collect();
    groups.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms).then(a.key().cmp(&b.key())));
    let mut count: HashMap<String, usize> = HashMap::new();
    for p in groups.iter().flat_map(|g| &g.paths) {
        *count.entry(p.clone()).or_default() += 1;
    }
    for g in &mut groups {
        g.shared = g
            .paths
            .iter()
            .filter(|p| count.get(*p).is_some_and(|n| *n > 1))
            .cloned()
            .collect();
    }
    let mut rest: Vec<String> = order
        .into_iter()
        .filter(|p| !count.contains_key(*p))
        .map(str::to_string)
        .collect();
    rest.sort();
    if !rest.is_empty() {
        groups.push(Group {
            owner: None,
            paths: rest,
            shared: Vec::new(),
            by_command: Vec::new(),
            updated_ms: 0,
        });
    }
    groups
}

/// Hora de modificación de un archivo del repositorio (ms).
pub fn modified(root: &Path, path: &str) -> Option<i64> {
    let meta = std::fs::symlink_metadata(root.join(path)).ok()?;
    let at = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some(at.as_millis() as i64)
}

/// Lo que hay que pasarle a git para llevarse esos archivos enteros: con el
/// nombre anterior de los renombrados. Aparte, los que git aún no sigue.
pub fn commit_paths(status: &Status, paths: &[String]) -> (Vec<String>, Vec<String>) {
    let wanted: HashSet<&str> = paths.iter().map(String::as_str).collect();
    let mut all = BTreeSet::new();
    let mut untracked = BTreeSet::new();
    for e in status
        .entries
        .iter()
        .filter(|e| wanted.contains(e.path.as_str()))
    {
        all.insert(e.path.clone());
        if let Some(o) = &e.original {
            all.insert(o.clone());
        }
        if e.area == Area::Untracked {
            untracked.insert(e.path.clone());
        }
    }
    (all.into_iter().collect(), untracked.into_iter().collect())
}

/// Alguno de esos archivos tiene un conflicto sin resolver.
pub fn has_conflict(status: &Status, paths: &[String]) -> bool {
    status
        .in_area(Area::Conflict)
        .any(|e| paths.contains(&e.path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::ops;
    use crate::git::status;
    use crate::git::testing::Repo;
    use std::path::PathBuf;

    fn touched(kind: AgentKind, id: &str, files: &[(&str, i64)]) -> Touched {
        Touched {
            kind,
            id: id.into(),
            label: format!("sesión {id}"),
            files: files
                .iter()
                .map(|(p, at)| (PathBuf::from(p), *at))
                .collect(),
            runs: Vec::new(),
        }
    }

    fn status(entries: &[(Area, &str, Option<&str>)]) -> Status {
        Status {
            entries: entries
                .iter()
                .map(|(area, path, original)| status::Entry {
                    area: *area,
                    path: path.to_string(),
                    original: original.map(str::to_string),
                    code: 'M',
                    added: None,
                    removed: None,
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn splits_changes_by_session() {
        let s = status(&[
            (Area::Staged, "nuevo.rs", Some("viejo.rs")),
            (Area::Unstaged, "a.rs", None),
            (Area::Staged, "b.rs", None),
            (Area::Unstaged, "b.rs", None),
            (Area::Unstaged, "c.rs", None),
            (Area::Untracked, "d.rs", None),
            (Area::Unstaged, "manual.txt", None),
        ]);
        let sessions = [
            touched(
                AgentKind::Claude,
                "uno",
                &[
                    ("/r/a.rs", 100),
                    ("/r/b.rs", 300),
                    ("/r/viejo.rs", 90),
                    // Sin cambios pendientes, o fuera del repositorio.
                    ("/r/limpio.rs", 400),
                    ("/otro/a.rs", 500),
                ],
            ),
            touched(
                AgentKind::Kimi,
                "dos",
                &[("/r/b.rs", 200), ("/r/d.rs", 600)],
            ),
            // Lo editó antes del último commit de ese archivo.
            touched(AgentKind::Codex, "tres", &[("/r/c.rs", 50)]),
        ];
        let committed: HashMap<String, i64> = [("c.rs".to_string(), 60)].into();
        let groups = group(&s, Path::new("/r"), &sessions, &committed, |_| None);
        let summary: Vec<(Option<&str>, Vec<&str>, Vec<&str>)> = groups
            .iter()
            .map(|g| {
                (
                    g.key(),
                    g.paths.iter().map(String::as_str).collect(),
                    g.shared.iter().map(String::as_str).collect(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                (Some("kimi:dos"), vec!["b.rs", "d.rs"], vec!["b.rs"]),
                (
                    Some("claude:uno"),
                    vec!["a.rs", "b.rs", "nuevo.rs"],
                    vec!["b.rs"]
                ),
                (None, vec!["c.rs", "manual.txt"], vec![]),
            ]
        );
        assert_eq!(groups[0].updated_ms, 600);

        let (all, untracked) = commit_paths(&s, &groups[1].paths);
        assert_eq!(all, vec!["a.rs", "b.rs", "nuevo.rs", "viejo.rs"]);
        assert!(untracked.is_empty());
        let (_, untracked) = commit_paths(&s, &groups[0].paths);
        assert_eq!(untracked, vec!["d.rs"]);
    }

    #[test]
    fn files_changed_while_a_command_ran() {
        let s = status(&[
            (Area::Unstaged, "editado.rs", None),
            (Area::Unstaged, "formateado.rs", None),
            (Area::Unstaged, "a_la_vez.rs", None),
            (Area::Unstaged, "ya_subido.rs", None),
            (Area::Unstaged, "a_mano.rs", None),
            (Area::Unstaged, "borrado.rs", None),
        ]);
        let mut uno = touched(AgentKind::Claude, "uno", &[("/r/editado.rs", 1_000_000)]);
        uno.runs = vec![(2_000_000, 2_010_000), (3_000_000, 3_000_500)];
        let mut dos = touched(AgentKind::Kimi, "dos", &[]);
        dos.runs = vec![(2_999_000, 3_100_000)];
        let mtimes: HashMap<&str, i64> = [
            // Lo editó «uno» y luego lo tocó una orden de «dos»: cuenta la edición.
            ("editado.rs", 3_050_000),
            ("formateado.rs", 2_011_000),
            ("a_la_vez.rs", 3_000_200),
            ("ya_subido.rs", 2_005_000),
            ("a_mano.rs", 5_000_000),
        ]
        .into();
        let committed: HashMap<String, i64> = [("ya_subido.rs".to_string(), 2_006_000)].into();
        let groups = group(&s, Path::new("/r"), &[uno, dos], &committed, |p| {
            mtimes.get(p).copied()
        });
        type Summary<'a> = (Option<&'a str>, Vec<&'a str>, Vec<&'a str>, Vec<&'a str>);
        let summary: Vec<Summary> = groups
            .iter()
            .map(|g| {
                (
                    g.key(),
                    g.paths.iter().map(String::as_str).collect(),
                    g.by_command.iter().map(String::as_str).collect(),
                    g.shared.iter().map(String::as_str).collect(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                (
                    Some("claude:uno"),
                    vec!["a_la_vez.rs", "editado.rs", "formateado.rs"],
                    vec!["a_la_vez.rs", "formateado.rs"],
                    vec!["a_la_vez.rs"]
                ),
                (
                    Some("kimi:dos"),
                    vec!["a_la_vez.rs"],
                    vec!["a_la_vez.rs"],
                    vec!["a_la_vez.rs"]
                ),
                (
                    None,
                    vec!["a_mano.rs", "borrado.rs", "ya_subido.rs"],
                    vec![],
                    vec![]
                ),
            ]
        );
    }

    #[test]
    fn relative_paths() {
        assert_eq!(
            relative(Path::new("/r"), Path::new("/r/src/a b.rs")),
            Some("src/a b.rs".into())
        );
        assert_eq!(relative(Path::new("/r"), Path::new("/rr/a.rs")), None);
        assert_eq!(relative(Path::new("/r"), Path::new("/r")), None);
    }

    #[test]
    fn reads_when_each_file_was_committed() {
        let r = Repo::new();
        r.write("a.txt", "1\n");
        r.write("b.txt", "1\n");
        r.commit("primero");
        r.write("a.txt", "2\n");
        r.commit("segundo");
        let times = last_commits(&r.git, 0);
        assert_eq!(times.len(), 2);
        assert!(times["a.txt"] >= times["b.txt"]);
        let now = chrono::Utc::now().timestamp_millis();
        assert_eq!(last_commits(&r.git, now - 86_400_000), times);
        assert!(last_commits(&r.git, now + 86_400_000).is_empty());
        // Sin commits todavía no falla.
        assert!(last_commits(&Repo::new().git, 0).is_empty());
        let parsed = parse_log("\u{1}20\n\nx.rs\ny z.rs\n\u{1}10\n\nx.rs\n");
        assert_eq!(parsed["x.rs"], 20_000);
        assert_eq!(parsed["y z.rs"], 20_000);
    }

    #[test]
    fn commits_one_session_and_leaves_the_rest_alone() {
        let r = Repo::new();
        for f in ["a.txt", "b.txt", "c.txt", "d.txt", "[id].txt", "i.txt"] {
            r.write(f, &format!("{f}\n"));
        }
        r.commit("inicio");
        // Sesión 1: modifica, borra, renombra y crea.
        r.write("a.txt", "2\n");
        std::fs::remove_file(r.git.root().join("c.txt")).unwrap();
        r.git.run(&["mv", "d.txt", "e.txt"]).unwrap();
        r.write("nuevo.txt", "hola\n");
        r.write("[id].txt", "2\n");
        // Sesión 2: algo preparado y algo sin preparar, que no deben moverse.
        r.write("b.txt", "2\n");
        ops::stage(&r.git, &["b.txt".into()]).unwrap();
        r.write("i.txt", "2\n");

        let s = status::read(&r.git).unwrap();
        let mine: Vec<String> = ["a.txt", "c.txt", "e.txt", "nuevo.txt", "[id].txt"]
            .map(String::from)
            .to_vec();
        let (paths, untracked) = commit_paths(&s, &mine);
        assert_eq!(untracked, vec!["nuevo.txt"]);
        ops::commit_only(&r.git, "-sesión uno", &paths, &untracked).unwrap();

        let shown = r
            .git
            .run(&["show", "--name-status", "--format=%s", "HEAD"])
            .unwrap();
        let mut lines: Vec<&str> = shown.lines().filter(|l| !l.is_empty()).collect();
        assert_eq!(lines.remove(0), "-sesión uno");
        lines.sort();
        assert_eq!(
            lines,
            vec![
                "A\tnuevo.txt",
                "D\tc.txt",
                "M\t[id].txt",
                "M\ta.txt",
                "R100\td.txt\te.txt"
            ]
        );
        let after = status::read(&r.git).unwrap();
        let rest: Vec<(Area, &str)> = after
            .entries
            .iter()
            .map(|e| (e.area, e.path.as_str()))
            .collect();
        assert_eq!(
            rest,
            vec![(Area::Staged, "b.txt"), (Area::Unstaged, "i.txt")]
        );
    }

    #[test]
    fn a_failed_commit_leaves_new_files_untracked() {
        let r = Repo::new();
        r.write("a.txt", "1\n");
        r.commit("inicio");
        r.write("nuevo.txt", "x\n");
        let hook = r.git.root().join(".git/hooks/pre-commit");
        std::fs::write(&hook, "#!/bin/sh\necho no >&2\nexit 1\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let new = vec!["nuevo.txt".to_string()];
        assert!(ops::commit_only(&r.git, "x", &new, &new).is_err());
        let s = status::read(&r.git).unwrap();
        assert_eq!(s.count(Area::Untracked), 1);
        assert_eq!(s.count(Area::Staged), 0);
    }

    /// Con los registros reales de esta máquina y el repositorio actual:
    /// `cargo test real_sessions -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_sessions() {
        let dir = std::env::current_dir().unwrap();
        let git = crate::git::Git::discover(&dir).unwrap().unwrap();
        let mut tracker = crate::sessions::edits::Tracker::new(crate::usage::Sources::detect());
        let now = chrono::Utc::now().timestamp_millis();
        for round in 0..2 {
            let start = std::time::Instant::now();
            let touched = tracker.scan(git.root(), now);
            let committed = last_commits(&git, now - crate::sessions::edits::WINDOW_MS);
            let s = status::read(&git).unwrap();
            let groups = group(&s, git.root(), &touched, &committed, |p| {
                modified(git.root(), p)
            });
            println!(
                "vuelta {round}: {:?}, {} sesiones con ediciones",
                start.elapsed(),
                touched.len()
            );
            for g in &groups {
                let who = g
                    .owner
                    .as_ref()
                    .map(|o| format!("{} «{}»", o.kind.label(), o.label));
                println!(
                    "  {} · {:?} · por órdenes {:?} · compartidos {:?}",
                    who.unwrap_or("sin sesión".into()),
                    g.paths,
                    g.by_command,
                    g.shared
                );
            }
        }
    }
}
