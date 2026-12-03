//! Pull requests del repositorio, con `gh`: lista, detalle y acciones.
//!
//! `gh` decide a qué repositorio de GitHub corresponde la carpeta, igual que en la
//! terminal (en un fork, el de origen si se eligió con `gh repo set-default`).

use std::collections::HashSet;

use serde_json::Value;

use super::github::{self, Checks, Outcome};
use super::{Git, GitError, Result};

/// Cuántos se piden de cada lista. Con sus comprobaciones, pedir más tardaría
/// varios segundos en los repositorios grandes.
pub const LIMIT: usize = 50;

const FIELDS: &str = "number,title,url,state,isDraft,author,headRefName,headRefOid,\
baseRefName,isCrossRepository,createdAt,updatedAt,reviewDecision,labels,additions,\
deletions,changedFiles,reviewRequests";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Open,
    Closed,
    Merged,
}

/// Decisión de revisión que exige GitHub para fusionar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Approved,
    ChangesRequested,
    Required,
    /// El repositorio no exige revisiones.
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    pub name: String,
    pub color: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: State,
    pub draft: bool,
    pub author: String,
    pub head: String,
    pub head_oid: String,
    pub base: String,
    /// La rama viene de otro repositorio (un fork).
    pub from_fork: bool,
    /// Segundos Unix.
    pub created: i64,
    pub updated: i64,
    pub decision: Decision,
    /// Solo en los abiertos.
    pub checks: Checks,
    pub labels: Vec<Label>,
    pub additions: u64,
    pub deletions: u64,
    pub files: u64,
    /// Revisiones pendientes: personas o equipos.
    pub requested: Vec<String>,
}

impl Summary {
    /// `query` ya en minúsculas. «#12» o «12» buscan por número.
    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim();
        if query.is_empty() {
            return true;
        }
        if let Some(n) = query.strip_prefix('#') {
            return self.number.to_string().starts_with(n.trim());
        }
        let hay = |s: &str| s.to_lowercase().contains(query);
        self.number.to_string().starts_with(query)
            || hay(&self.title)
            || hay(&self.author)
            || hay(&self.head)
            || hay(&self.base)
            || self.labels.iter().any(|l| hay(&l.name))
    }
}

/// Abiertos o cerrados (estos incluyen los fusionados), los más nuevos primero.
pub fn list(git: &Git, closed: bool) -> Result<Vec<Summary>> {
    let fields = if closed {
        FIELDS.to_string()
    } else {
        format!("{FIELDS},statusCheckRollup")
    };
    let limit = LIMIT.to_string();
    let state = if closed { "closed" } else { "open" };
    let json = github::run(
        Some(git.root()),
        &[
            "pr", "list", "--state", state, "--limit", &limit, "--json", &fields,
        ],
    )?;
    parse_list(&json)
}

fn parse_list(json: &str) -> Result<Vec<Summary>> {
    let v: Value = serde_json::from_str(json)
        .map_err(|e| GitError::new(format!("GitHub respondió algo inesperado: {e}")))?;
    Ok(v.as_array()
        .into_iter()
        .flatten()
        .filter_map(parse_summary)
        .collect())
}

fn parse_summary(v: &Value) -> Option<Summary> {
    let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    Some(Summary {
        number: v["number"].as_u64()?,
        title: v["title"].as_str()?.to_string(),
        url: text("url"),
        state: match v["state"].as_str() {
            Some("MERGED") => State::Merged,
            Some("CLOSED") => State::Closed,
            _ => State::Open,
        },
        draft: v["isDraft"].as_bool().unwrap_or(false),
        author: v["author"]["login"].as_str().unwrap_or("ghost").to_string(),
        head: text("headRefName"),
        head_oid: text("headRefOid"),
        base: text("baseRefName"),
        from_fork: v["isCrossRepository"].as_bool().unwrap_or(false),
        created: timestamp(&v["createdAt"]),
        updated: timestamp(&v["updatedAt"]),
        decision: match v["reviewDecision"].as_str() {
            Some("APPROVED") => Decision::Approved,
            Some("CHANGES_REQUESTED") => Decision::ChangesRequested,
            Some("REVIEW_REQUIRED") => Decision::Required,
            _ => Decision::None,
        },
        checks: Checks::of(&v["statusCheckRollup"]),
        labels: v["labels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|l| {
                Some(Label {
                    name: l["name"].as_str()?.to_string(),
                    color: l["color"]
                        .as_str()
                        .and_then(|c| u32::from_str_radix(c, 16).ok())
                        .unwrap_or(0x8b949e),
                })
            })
            .collect(),
        additions: v["additions"].as_u64().unwrap_or(0),
        deletions: v["deletions"].as_u64().unwrap_or(0),
        files: v["changedFiles"].as_u64().unwrap_or(0),
        requested: v["reviewRequests"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(reviewer)
            .collect(),
    })
}

/// Una persona por su usuario; un equipo por su nombre.
fn reviewer(r: &Value) -> Option<String> {
    ["login", "slug", "name"]
        .iter()
        .find_map(|k| r[*k].as_str().filter(|s| !s.is_empty()))
        .map(str::to_string)
}

fn timestamp(v: &Value) -> i64 {
    v.as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.timestamp())
        .unwrap_or(0)
}

/// Números de los abiertos en los que te piden revisión, también a través de un
/// equipo (eso no se sabe con la lista: solo GitHub conoce los equipos).
pub fn review_requested(git: &Git) -> Result<HashSet<u64>> {
    let json = github::run(
        Some(git.root()),
        &[
            "pr",
            "list",
            "--search",
            "review-requested:@me",
            "--limit",
            "100",
            "--json",
            "number",
        ],
    )?;
    let v: Value = serde_json::from_str(&json).unwrap_or_default();
    Ok(v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["number"].as_u64())
        .collect())
}

// --- Repositorio ------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Merge,
    Squash,
    Rebase,
}

impl Method {
    pub const ALL: [Method; 3] = [Method::Merge, Method::Squash, Method::Rebase];

    fn flag(self) -> &'static str {
        match self {
            Method::Merge => "--merge",
            Method::Squash => "--squash",
            Method::Rebase => "--rebase",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Method::Merge => "Merge",
            Method::Squash => "Squash",
            Method::Rebase => "Rebase",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Method::Merge => "Añade sus commits y un commit de fusión",
            Method::Squash => "Junta todos sus commits en uno",
            Method::Rebase => "Pone sus commits encima, sin commit de fusión",
        }
    }
}

/// Lo que el repositorio permite y lo que puede hacer tu cuenta.
#[derive(Clone, Debug, PartialEq)]
pub struct RepoInfo {
    /// `propietario/nombre` del repositorio que usa `gh`.
    pub slug: String,
    pub methods: Vec<Method>,
    /// El último que usaste en este repositorio, según GitHub.
    pub preferred: Method,
    /// El repositorio borra la rama al fusionar.
    pub delete_branch: bool,
    /// Puede fusionar, cerrar o reabrir los de otros.
    pub can_write: bool,
    pub default_branch: String,
}

pub fn repo_info(git: &Git) -> Result<RepoInfo> {
    let json = github::run(
        Some(git.root()),
        &[
            "repo",
            "view",
            "--json",
            "nameWithOwner,mergeCommitAllowed,squashMergeAllowed,rebaseMergeAllowed,\
             viewerDefaultMergeMethod,deleteBranchOnMerge,viewerPermission,defaultBranchRef",
        ],
    )?;
    parse_repo(&json).ok_or_else(|| GitError::new("No se pudo leer el repositorio de GitHub."))
}

fn parse_repo(json: &str) -> Option<RepoInfo> {
    let v: Value = serde_json::from_str(json).ok()?;
    let allowed = |k: &str| v[k].as_bool().unwrap_or(true);
    let methods: Vec<Method> = [
        (Method::Merge, "mergeCommitAllowed"),
        (Method::Squash, "squashMergeAllowed"),
        (Method::Rebase, "rebaseMergeAllowed"),
    ]
    .into_iter()
    .filter(|(_, k)| allowed(k))
    .map(|(m, _)| m)
    .collect();
    let preferred = match v["viewerDefaultMergeMethod"].as_str() {
        Some("SQUASH") => Method::Squash,
        Some("REBASE") => Method::Rebase,
        _ => Method::Merge,
    };
    Some(RepoInfo {
        slug: v["nameWithOwner"].as_str()?.to_string(),
        preferred: if methods.contains(&preferred) {
            preferred
        } else {
            methods.first().copied().unwrap_or(Method::Merge)
        },
        methods,
        delete_branch: v["deleteBranchOnMerge"].as_bool().unwrap_or(false),
        can_write: matches!(
            v["viewerPermission"].as_str(),
            Some("ADMIN" | "MAINTAIN" | "WRITE")
        ),
        default_branch: v["defaultBranchRef"]["name"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
    })
}

// --- Detalle ----------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub name: String,
    pub outcome: Outcome,
    pub url: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Approved,
    ChangesRequested,
    Commented,
    Dismissed,
    Pending,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Review {
    pub author: String,
    pub verdict: Verdict,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Merge {
    Ready,
    /// Se puede, pero alguna comprobación falla.
    Unstable,
    /// Faltan aprobaciones o comprobaciones obligatorias.
    Blocked,
    /// La rama de destino avanzó y hay que actualizarla.
    Behind,
    Conflicts,
    Draft,
    /// GitHub aún lo está calculando.
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Detail {
    pub body: String,
    pub merge: Merge,
    pub reviews: Vec<Review>,
    /// Las que fallan primero, luego las pendientes.
    pub checks: Vec<Check>,
    pub commits: usize,
    pub comments: usize,
}

pub fn detail(git: &Git, number: u64) -> Result<Detail> {
    let n = number.to_string();
    let json = github::run(
        Some(git.root()),
        &[
            "pr",
            "view",
            &n,
            "--json",
            "body,mergeable,mergeStateStatus,latestReviews,statusCheckRollup,commits,comments",
        ],
    )?;
    parse_detail(&json).ok_or_else(|| GitError::new("GitHub respondió algo inesperado."))
}

fn parse_detail(json: &str) -> Option<Detail> {
    let v: Value = serde_json::from_str(json).ok()?;
    let count = |k: &str| v[k].as_array().map_or(0, Vec::len);
    let merge = match (v["mergeStateStatus"].as_str(), v["mergeable"].as_str()) {
        (_, Some("CONFLICTING")) | (Some("DIRTY"), _) => Merge::Conflicts,
        (Some("CLEAN" | "HAS_HOOKS"), _) => Merge::Ready,
        (Some("UNSTABLE"), _) => Merge::Unstable,
        (Some("BLOCKED"), _) => Merge::Blocked,
        (Some("BEHIND"), _) => Merge::Behind,
        (Some("DRAFT"), _) => Merge::Draft,
        _ => Merge::Unknown,
    };
    let reviews = v["latestReviews"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            Some(Review {
                author: r["author"]["login"].as_str()?.to_string(),
                verdict: match r["state"].as_str()? {
                    "APPROVED" => Verdict::Approved,
                    "CHANGES_REQUESTED" => Verdict::ChangesRequested,
                    "DISMISSED" => Verdict::Dismissed,
                    "PENDING" => Verdict::Pending,
                    _ => Verdict::Commented,
                },
            })
        })
        .collect();
    let mut checks: Vec<Check> = v["statusCheckRollup"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let text = |k: &str| c[k].as_str().filter(|s| !s.is_empty());
            let name = text("name").or(text("context")).unwrap_or("Comprobación");
            Check {
                name: match text("workflowName") {
                    Some(w) if w != name => format!("{w} / {name}"),
                    _ => name.to_string(),
                },
                outcome: github::outcome(c),
                url: text("detailsUrl").or(text("targetUrl")).map(str::to_string),
            }
        })
        .collect();
    checks.sort_by_key(|c| match c.outcome {
        Outcome::Failed => 0,
        Outcome::Pending => 1,
        Outcome::Passed => 2,
        Outcome::Skipped => 3,
    });
    Some(Detail {
        body: v["body"].as_str().unwrap_or_default().to_string(),
        merge,
        reviews,
        checks,
        commits: count("commits"),
        comments: count("comments"),
    })
}

/// El parche completo, tal como lo da GitHub (formato de `git diff`).
pub fn diff(git: &Git, number: u64) -> Result<String> {
    let n = number.to_string();
    github::run(Some(git.root()), &["pr", "diff", &n, "--color=never"])
}

// --- Acciones ---------------------------------------------------------------------

fn act(git: &Git, args: &[&str]) -> Result<()> {
    github::run(Some(git.root()), args).map(|_| ())
}

/// Trae su rama y cambia a ella (también si viene de un fork).
pub fn checkout(git: &Git, number: u64) -> Result<()> {
    act(git, &["pr", "checkout", &number.to_string()])
}

/// Fusiona solo si su último commit sigue siendo `head_oid`: nunca algo que no
/// se ha visto.
pub fn merge(
    git: &Git,
    number: u64,
    method: Method,
    delete_branch: bool,
    head_oid: &str,
) -> Result<()> {
    let n = number.to_string();
    let mut args = vec!["pr", "merge", &n, method.flag()];
    if delete_branch {
        args.push("--delete-branch");
    }
    if !head_oid.is_empty() {
        args.extend(["--match-head-commit", head_oid]);
    }
    act(git, &args)
}

/// Listo para revisión, o de vuelta a borrador.
pub fn set_ready(git: &Git, number: u64, ready: bool) -> Result<()> {
    let n = number.to_string();
    let mut args = vec!["pr", "ready", &n];
    if !ready {
        args.push("--undo");
    }
    act(git, &args)
}

pub fn close(git: &Git, number: u64) -> Result<()> {
    act(git, &["pr", "close", &number.to_string()])
}

pub fn reopen(git: &Git, number: u64) -> Result<()> {
    act(git, &["pr", "reopen", &number.to_string()])
}

pub fn comment(git: &Git, number: u64, body: &str) -> Result<()> {
    let n = number.to_string();
    github::run_input(git.root(), &["pr", "comment", &n, "--body-file", "-"], body).map(|_| ())
}

/// Aprueba (el comentario es opcional) o pide cambios (es obligatorio).
pub fn review(git: &Git, number: u64, approve: bool, body: &str) -> Result<()> {
    let n = number.to_string();
    let flag = if approve {
        "--approve"
    } else {
        "--request-changes"
    };
    if body.trim().is_empty() {
        return act(git, &["pr", "review", &n, flag]);
    }
    github::run_input(
        git.root(),
        &["pr", "review", &n, flag, "--body-file", "-"],
        body,
    )
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Recortado de `gh pr list --json …` real.
    const LIST: &str = r#"[{"additions":95,"author":{"is_bot":false,"login":"ana","name":"Ana"},
        "baseRefName":"trunk","changedFiles":2,"createdAt":"2026-12-02T11:06:02Z","deletions":2,
        "headRefName":"ana/arreglo","headRefOid":"c75307c","isCrossRepository":false,"isDraft":false,
        "labels":[{"id":"x","name":"externo","description":"","color":"2700AF"}],"number":15213,
        "reviewDecision":"APPROVED","reviewRequests":[{"__typename":"User","login":"luis"},
        {"__typename":"Team","name":"Núcleo","slug":"nucleo"}],"state":"OPEN",
        "statusCheckRollup":[{"__typename":"CheckRun","conclusion":"SUCCESS","status":"COMPLETED","name":"lint"},
        {"__typename":"CheckRun","conclusion":"","status":"IN_PROGRESS","name":"test"}],
        "title":"Avisa cuando el token caduca","updatedAt":"2026-12-02T18:27:24Z",
        "url":"https://github.com/a/b/pull/15213"},
        {"author":{"login":"bea"},"number":7,"title":"Borrador","state":"MERGED","isDraft":true,
        "reviewDecision":"","isCrossRepository":true,"labels":[],"reviewRequests":[]},
        {"title":"sin número"}]"#;

    #[test]
    fn reads_the_list() {
        let list = parse_list(LIST).unwrap();
        assert_eq!(list.len(), 2, "el que no tiene número se descarta");
        let a = &list[0];
        assert_eq!(a.number, 15213);
        assert_eq!((a.state, a.decision), (State::Open, Decision::Approved));
        assert_eq!((a.head.as_str(), a.base.as_str()), ("ana/arreglo", "trunk"));
        assert_eq!((a.additions, a.deletions, a.files), (95, 2, 2));
        assert_eq!((a.checks.passed, a.checks.pending), (1, 1));
        assert_eq!(a.labels[0].color, 0x2700af);
        assert_eq!(a.requested, vec!["luis", "nucleo"]);
        assert_eq!(a.created, 1_796_209_562);
        let b = &list[1];
        assert_eq!((b.state, b.decision), (State::Merged, Decision::None));
        assert!(b.draft && b.from_fork);
        assert_eq!(b.checks.total(), 0);
        assert!(parse_list("no es json").is_err());
    }

    #[test]
    fn searches() {
        let a = &parse_list(LIST).unwrap()[0];
        for q in [
            "", "token", "#152", "15213", "ana", "arreglo", "trunk", "extern",
        ] {
            assert!(a.matches(q), "{q}");
        }
        for q in ["#7", "213", "bea", "zzz"] {
            assert!(!a.matches(q), "{q}");
        }
    }

    #[test]
    fn reads_the_repository() {
        let r = parse_repo(
            r#"{"nameWithOwner":"a/b","mergeCommitAllowed":false,"squashMergeAllowed":true,
            "rebaseMergeAllowed":true,"viewerDefaultMergeMethod":"MERGE",
            "deleteBranchOnMerge":true,"viewerPermission":"WRITE","defaultBranchRef":{"name":"trunk"}}"#,
        )
        .unwrap();
        assert_eq!(r.methods, vec![Method::Squash, Method::Rebase]);
        // La preferida ya no está permitida: vale la primera que sí.
        assert_eq!(r.preferred, Method::Squash);
        assert!(r.delete_branch && r.can_write);
        assert_eq!(r.default_branch, "trunk");
        let read = parse_repo(r#"{"nameWithOwner":"a/b","viewerPermission":"READ"}"#).unwrap();
        assert_eq!(read.methods.len(), 3);
        assert!(!read.can_write);
        assert!(parse_repo("{}").is_none());
    }

    #[test]
    fn reads_the_detail() {
        let d = parse_detail(
            r#"{"body":"Hola","mergeable":"MERGEABLE","mergeStateStatus":"BLOCKED",
            "latestReviews":[{"author":{"login":"ana"},"state":"APPROVED"},
            {"author":{"login":"bot"},"state":"COMMENTED"}],
            "statusCheckRollup":[
            {"__typename":"CheckRun","name":"lint","workflowName":"CI","status":"COMPLETED","conclusion":"SUCCESS","detailsUrl":"https://x/1"},
            {"__typename":"StatusContext","context":"ci/externo","state":"FAILURE","targetUrl":"https://x/2"},
            {"__typename":"CheckRun","name":"test","status":"QUEUED","conclusion":""}],
            "commits":[{},{},{}],"comments":[{}]}"#,
        )
        .unwrap();
        assert_eq!(d.merge, Merge::Blocked);
        assert_eq!((d.commits, d.comments), (3, 1));
        assert_eq!(d.reviews[0].verdict, Verdict::Approved);
        assert_eq!(d.reviews[1].verdict, Verdict::Commented);
        let names: Vec<_> = d.checks.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["ci/externo", "test", "CI / lint"]);
        assert_eq!(d.checks[0].url.as_deref(), Some("https://x/2"));
        let conflict = parse_detail(r#"{"mergeable":"CONFLICTING","mergeStateStatus":"BLOCKED"}"#);
        assert_eq!(conflict.unwrap().merge, Merge::Conflicts);
    }
}
