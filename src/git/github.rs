//! GitHub a través de su CLI oficial (`gh`).
//!
//! La sesión la gestiona `gh`: el token vive en el llavero de macOS y Larviterm
//! nunca lo lee ni lo guarda.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Deserialize;
use serde_json::Value;

use super::{Git, GitError, Result, env};

pub const HOST: &str = "github.com";
/// Permisos que pide el inicio de sesión: los de `gh` más `workflow`, que
/// GitHub exige para subir cambios en `.github/workflows`.
pub const SCOPES: &str = "repo, read:org, gist, workflow";

static SIGNED_IN: AtomicBool = AtomicBool::new(false);

/// Hay sesión iniciada según la última consulta.
pub fn is_available() -> bool {
    SIGNED_IN.load(Ordering::Relaxed)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub login: String,
    pub active: bool,
    pub valid: bool,
    pub scopes: Vec<String>,
    /// De dónde sale el token: `keyring`, una variable de entorno…
    pub source: String,
}

impl Account {
    pub fn is_from_environment(&self) -> bool {
        self.source.ends_with("_TOKEN")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Auth {
    /// `gh` no está instalado.
    MissingCli,
    SignedOut,
    SignedIn(Vec<Account>),
}

impl Auth {
    pub fn active(&self) -> Option<&Account> {
        match self {
            Auth::SignedIn(list) => list.iter().find(|a| a.active && a.valid),
            _ => None,
        }
    }
}

pub(super) fn gh() -> Result<Command> {
    let path = env::find("gh").ok_or_else(|| GitError::new("GitHub CLI no está instalado."))?;
    let mut c = crate::platform::command(path);
    c.env("PATH", env::user_path())
        .env("NO_COLOR", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .stdin(Stdio::null());
    Ok(c)
}

pub(super) fn run(dir: Option<&Path>, args: &[&str]) -> Result<String> {
    let mut c = gh()?;
    if let Some(d) = dir {
        c.current_dir(d);
    }
    let output = c
        .env("GH_PROMPT_DISABLED", "1")
        .args(args)
        .output()
        .map_err(|e| GitError::new(e.to_string()))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(GitError::from_output(&output.stderr, &output.stdout))
    }
}

/// Como `run`, pasando `input` por la entrada estándar (los textos largos, como
/// la descripción de un pull request, van con `--body-file -`).
pub(super) fn run_input(dir: &Path, args: &[&str], input: &str) -> Result<String> {
    let mut child = gh()?
        .current_dir(dir)
        .env("GH_PROMPT_DISABLED", "1")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| GitError::new(e.to_string()))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    let out = child
        .wait_with_output()
        .map_err(|e| GitError::new(e.to_string()))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(GitError::from_output(&out.stderr, &out.stdout))
    }
}

pub fn auth() -> Auth {
    let Ok(mut c) = gh() else {
        SIGNED_IN.store(false, Ordering::Relaxed);
        return Auth::MissingCli;
    };
    // Sin sesión `gh` termina con error pero igualmente escribe el JSON.
    let out = c
        .args(["auth", "status", "--json", "hosts"])
        .output()
        .map(|o| o.stdout)
        .unwrap_or_default();
    let auth = parse_auth(&out);
    SIGNED_IN.store(auth.active().is_some(), Ordering::Relaxed);
    auth
}

fn parse_auth(json: &[u8]) -> Auth {
    let Ok(v) = serde_json::from_slice::<Value>(json) else {
        return Auth::SignedOut;
    };
    let accounts: Vec<Account> = v["hosts"][HOST]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            Some(Account {
                login: a["login"].as_str().filter(|l| !l.is_empty())?.to_string(),
                active: a["active"].as_bool().unwrap_or(false),
                valid: a["state"].as_str() == Some("success"),
                scopes: a["scopes"]
                    .as_str()
                    .unwrap_or_default()
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect(),
                source: a["tokenSource"].as_str().unwrap_or_default().to_string(),
            })
        })
        .collect();
    if accounts.is_empty() {
        Auth::SignedOut
    } else {
        Auth::SignedIn(accounts)
    }
}

// --- Inicio de sesión -----------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum LoginEvent {
    /// Código de un solo uso y página donde introducirlo.
    Code {
        code: String,
        url: String,
    },
    Done,
    Failed(String),
}

/// Inicio de sesión en curso; al soltarlo se cancela.
pub struct Login {
    child: Arc<Mutex<Child>>,
}

impl Drop for Login {
    fn drop(&mut self) {
        let mut child = self.child.lock().unwrap();
        let _ = child.kill();
    }
}

pub fn login() -> Result<(Login, async_channel::Receiver<LoginEvent>)> {
    let mut child = gh()?
        .args(["auth", "login", "--hostname", HOST])
        .args(["--git-protocol", "https", "--web", "--skip-ssh-key"])
        .args(["--scopes", "workflow"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| GitError::new(e.to_string()))?;
    let stderr = child.stderr.take().expect("stderr con tubería");
    let child = Arc::new(Mutex::new(child));
    let (tx, rx) = async_channel::unbounded();
    let handle = child.clone();
    std::thread::Builder::new()
        .name("github-login".into())
        .spawn(move || {
            let mut parser = LoginParser::default();
            let mut last = String::new();
            for line in BufReader::new(stderr).lines().map_while(|l| l.ok()) {
                if let Some(event) = parser.line(&line) {
                    let _ = tx.send_blocking(event);
                } else if !line.trim().is_empty() {
                    last = line.trim().to_string();
                }
            }
            // La tubería se cerró: el proceso terminó o está a punto.
            let ok = handle
                .lock()
                .unwrap()
                .wait()
                .map(|s| s.success())
                .unwrap_or(false);
            let _ = tx.send_blocking(if ok {
                LoginEvent::Done
            } else if last.is_empty() {
                LoginEvent::Failed("El inicio de sesión no se completó.".into())
            } else {
                LoginEvent::Failed(last)
            });
        })
        .map_err(|e| GitError::new(e.to_string()))?;
    Ok((Login { child }, rx))
}

#[derive(Default)]
struct LoginParser {
    code: Option<String>,
    sent: bool,
}

impl LoginParser {
    fn line(&mut self, line: &str) -> Option<LoginEvent> {
        if let Some((_, rest)) = line.split_once("one-time code: ") {
            let code = rest.trim().trim_matches(|c: char| !c.is_alphanumeric());
            self.code = Some(code.to_string());
        }
        let url = line
            .split_whitespace()
            .find(|w| w.starts_with(&format!("https://{HOST}/")))
            .map(str::to_string);
        if self.sent {
            return None;
        }
        match (&self.code, url) {
            (Some(code), Some(url)) => {
                self.sent = true;
                Some(LoginEvent::Code {
                    code: code.clone(),
                    url,
                })
            }
            _ => None,
        }
    }
}

pub fn logout(login: &str) -> Result<()> {
    run(
        None,
        &["auth", "logout", "--hostname", HOST, "--user", login],
    )
    .map(|_| ())
}

pub fn switch_account(login: &str) -> Result<()> {
    run(
        None,
        &["auth", "switch", "--hostname", HOST, "--user", login],
    )
    .map(|_| ())
}

/// Hace que `git` use esta cuenta también fuera de Larviterm. Cambia `~/.gitconfig`.
pub fn setup_git() -> Result<()> {
    run(None, &["auth", "setup-git", "--hostname", HOST]).map(|_| ())
}

// --- Repositorios y pull requests -------------------------------------------------

/// `propietario/nombre` si la URL apunta a GitHub.
pub fn slug(url: &str) -> Option<String> {
    let rest = url
        .trim()
        .strip_prefix("git@github.com:")
        .or_else(|| url.trim().strip_prefix("ssh://git@github.com/"))
        .or_else(|| {
            let u = url.trim().strip_prefix("https://")?;
            // Puede llevar usuario: https://usuario@github.com/…
            let u = u.split_once('@').map_or(u, |p| p.1);
            u.strip_prefix("github.com/")
        })?;
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let (owner, name) = rest.split_once('/')?;
    (!owner.is_empty() && !name.is_empty() && !name.contains('/'))
        .then(|| format!("{owner}/{name}"))
}

pub fn repo_slug(git: &Git, remote: &str) -> Option<String> {
    slug(&git.query(&["remote", "get-url", remote])?)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Checks {
    pub passed: usize,
    pub failed: usize,
    pub pending: usize,
}

impl Checks {
    /// Recuento del `statusCheckRollup` de un pull request.
    pub fn of(rollup: &Value) -> Self {
        let mut checks = Checks::default();
        for c in rollup.as_array().into_iter().flatten() {
            match outcome(c) {
                Outcome::Passed | Outcome::Skipped => checks.passed += 1,
                Outcome::Failed => checks.failed += 1,
                Outcome::Pending => checks.pending += 1,
            }
        }
        checks
    }

    pub fn total(&self) -> usize {
        self.passed + self.failed + self.pending
    }
}

/// Resultado de una comprobación.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    /// Omitida o neutra: no impide nada.
    Skipped,
    Failed,
    Pending,
}

pub fn outcome(c: &Value) -> Outcome {
    // Las comprobaciones modernas traen status+conclusion; las clásicas, state.
    let text = |k: &str| c[k].as_str().unwrap_or_default().to_uppercase();
    let (status, conclusion, state) = (text("status"), text("conclusion"), text("state"));
    let result = if !state.is_empty() { state } else { conclusion };
    match result.as_str() {
        "SUCCESS" => Outcome::Passed,
        "NEUTRAL" | "SKIPPED" => Outcome::Skipped,
        "FAILURE" | "ERROR" | "TIMED_OUT" | "CANCELLED" | "ACTION_REQUIRED" | "STARTUP_FAILURE" => {
            Outcome::Failed
        }
        _ if status == "COMPLETED" => Outcome::Passed,
        _ => Outcome::Pending,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: String,
    pub draft: bool,
    pub base: String,
    pub checks: Checks,
}

pub fn pull_request(git: &Git) -> Result<Option<PullRequest>> {
    let fields = "number,title,url,state,isDraft,baseRefName,statusCheckRollup";
    match run(Some(git.root()), &["pr", "view", "--json", fields]) {
        Ok(json) => Ok(parse_pr(&json)),
        Err(e) if e.output.contains("no pull requests found") => Ok(None),
        Err(e) => Err(e),
    }
}

fn parse_pr(json: &str) -> Option<PullRequest> {
    let v: Value = serde_json::from_str(json).ok()?;
    let checks = Checks::of(&v["statusCheckRollup"]);
    Some(PullRequest {
        number: v["number"].as_u64()?,
        title: v["title"].as_str()?.to_string(),
        url: v["url"].as_str()?.to_string(),
        state: v["state"].as_str().unwrap_or("OPEN").to_string(),
        draft: v["isDraft"].as_bool().unwrap_or(false),
        base: v["baseRefName"].as_str().unwrap_or_default().to_string(),
        checks,
    })
}

#[derive(Deserialize)]
struct DefaultBranch {
    name: String,
}

#[derive(Deserialize)]
struct RepoView {
    #[serde(rename = "defaultBranchRef")]
    default_branch: Option<DefaultBranch>,
}

pub fn default_branch(git: &Git) -> Result<String> {
    let json = run(
        Some(git.root()),
        &["repo", "view", "--json", "defaultBranchRef"],
    )?;
    serde_json::from_str::<RepoView>(&json)
        .ok()
        .and_then(|r| r.default_branch)
        .map(|b| b.name)
        .ok_or_else(|| GitError::new("No se pudo saber la rama principal del repositorio."))
}

pub struct NewPullRequest {
    pub title: String,
    pub body: String,
    pub base: String,
    pub draft: bool,
}

/// Crea el pull request y devuelve su URL.
pub fn create_pull_request(git: &Git, pr: &NewPullRequest) -> Result<String> {
    let mut args = vec![
        "pr",
        "create",
        "--title",
        &pr.title,
        "--body-file",
        "-",
        "--base",
        &pr.base,
    ];
    if pr.draft {
        args.push("--draft");
    }
    run_input(git.root(), &args, &pr.body)?
        .lines()
        .rev()
        .find(|l| l.starts_with("https://"))
        .map(|l| l.trim().to_string())
        .ok_or_else(|| GitError::new("GitHub no devolvió la dirección del pull request."))
}

/// Crea el repositorio en GitHub, lo añade como `origin` y sube la rama.
pub fn publish(git: &Git, name: &str, private: bool) -> Result<()> {
    let visibility = if private { "--private" } else { "--public" };
    run(
        Some(git.root()),
        &[
            "repo", "create", name, visibility, "--source", ".", "--remote", "origin", "--push",
        ],
    )
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_accounts() {
        let json = br#"{"hosts":{"github.com":[
            {"active":true,"login":"ana","scopes":"gist, repo","state":"success","tokenSource":"keyring"},
            {"active":false,"login":"bot","scopes":"","state":"error","tokenSource":"GH_TOKEN"}]}}"#;
        let auth = parse_auth(json);
        let Auth::SignedIn(list) = &auth else {
            panic!()
        };
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].scopes, vec!["gist", "repo"]);
        assert!(list[1].is_from_environment() && !list[0].is_from_environment());
        assert_eq!(auth.active().unwrap().login, "ana");
        assert_eq!(parse_auth(br#"{"hosts":{}}"#), Auth::SignedOut);
        assert_eq!(parse_auth(b""), Auth::SignedOut);
        let expired =
            br#"{"hosts":{"github.com":[{"active":true,"login":"ana","state":"error"}]}}"#;
        assert!(parse_auth(expired).active().is_none());
    }

    #[test]
    fn reads_the_device_code() {
        let mut p = LoginParser::default();
        assert_eq!(p.line(""), None);
        assert_eq!(p.line("! First copy your one-time code: AB12-CD34"), None);
        assert_eq!(
            p.line(
                "Open this URL to continue in your web browser: https://github.com/login/device"
            ),
            Some(LoginEvent::Code {
                code: "AB12-CD34".into(),
                url: "https://github.com/login/device".into()
            })
        );
        assert_eq!(p.line("https://github.com/login/device"), None);
        // Nunca se abre una página ajena a GitHub.
        let mut evil = LoginParser::default();
        evil.line("one-time code: AB12-CD34");
        assert_eq!(
            evil.line("Open https://github.com.malo.example/login"),
            None
        );
    }

    #[test]
    fn slugs() {
        for url in [
            "https://github.com/ana/proyecto.git",
            "https://github.com/ana/proyecto/",
            "https://token@github.com/ana/proyecto",
            "git@github.com:ana/proyecto.git",
            "ssh://git@github.com/ana/proyecto",
        ] {
            assert_eq!(slug(url).as_deref(), Some("ana/proyecto"), "{url}");
        }
        for url in [
            "https://gitlab.com/a/b",
            "https://github.com/solo",
            "/ruta/local",
            "",
        ] {
            assert_eq!(slug(url), None, "{url}");
        }
    }

    #[test]
    fn pull_request_and_checks() {
        let pr = parse_pr(
            r#"{"number":12,"title":"T","url":"https://github.com/a/b/pull/12","state":"OPEN",
            "isDraft":true,"baseRefName":"main","statusCheckRollup":[
            {"status":"COMPLETED","conclusion":"SUCCESS"},{"status":"COMPLETED","conclusion":"FAILURE"},
            {"status":"IN_PROGRESS","conclusion":""},{"state":"PENDING"},{"state":"SUCCESS"}]}"#,
        )
        .unwrap();
        assert_eq!(
            (pr.checks.passed, pr.checks.failed, pr.checks.pending),
            (2, 1, 2)
        );
        assert!(pr.draft);
        assert!(parse_pr("{}").is_none());
    }
}
