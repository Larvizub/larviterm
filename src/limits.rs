//! Límites del plan: cuánto se ha usado de la sesión y de la semana, y cuándo
//! se reinician.
//!
//! Claude Code los entrega en su «status line» tras cada respuesta. Larviterm
//! añade esa línea solo a los `claude` que se abren en sus paneles (opción
//! `--settings`), sin tocar la configuración del usuario. Codex los deja en sus
//! registros. No se usan credenciales ni se hace ninguna petición.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::Result;
use serde::Deserialize;
use walkdir::WalkDir;

use crate::agents::AgentKind;
use crate::usage::claude::{contains, parse_timestamp};

/// Los paneles cambian de número en cada arranque: lo viejo se borra.
const KEEP: Duration = Duration::from_secs(8 * 86_400);
const TAIL: u64 = 512 * 1024;

/// Un límite que se reinicia por completo a una hora dada.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    /// Porcentaje usado, de 0 a 100.
    pub used: f32,
    pub resets_ms: i64,
}

impl Window {
    /// Tiempo que falta para el reinicio; `None` si ya pasó.
    pub fn left_ms(&self, now_ms: i64) -> Option<i64> {
        (self.resets_ms > now_ms).then_some(self.resets_ms - now_ms)
    }

    /// Lo usado ahora: tras el reinicio, nada.
    pub fn used_now(&self, now_ms: i64) -> f32 {
        if self.left_ms(now_ms).is_some() {
            self.used
        } else {
            0.0
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Limits {
    /// Sesión de unas 5 horas.
    pub session: Option<Window>,
    pub week: Option<Window>,
    /// Cuándo lo publicó el agente.
    pub seen_ms: i64,
}

/// Contexto ocupado por una conversación.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ContextUse {
    pub used: f32,
    pub tokens: u64,
    pub size: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub claude: Option<Limits>,
    pub codex: Option<Limits>,
    /// Por identificador de sesión.
    pub contexts: HashMap<String, ContextUse>,
}

impl Snapshot {
    pub fn of(&self, kind: AgentKind) -> Option<Limits> {
        match kind {
            AgentKind::Claude => self.claude,
            AgentKind::Codex => self.codex,
            _ => None,
        }
    }
}

// --- Claude Code --------------------------------------------------------------------

#[derive(Deserialize)]
struct StatusLine {
    session_id: Option<String>,
    rate_limits: Option<RateLimits>,
    context_window: Option<ContextWindow>,
}

#[derive(Deserialize)]
struct RateLimits {
    five_hour: Option<RawWindow>,
    seven_day: Option<RawWindow>,
}

#[derive(Deserialize)]
struct RawWindow {
    used_percentage: Option<f64>,
    resets_at: Option<f64>,
}

#[derive(Deserialize)]
struct ContextWindow {
    context_window_size: Option<u64>,
    used_percentage: Option<f64>,
    current_usage: Option<CurrentUsage>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CurrentUsage {
    input_tokens: u64,
    cache_creation_input_tokens: u64,
    cache_read_input_tokens: u64,
}

impl RawWindow {
    fn parse(&self) -> Option<Window> {
        let resets = self.resets_at.filter(|r| *r > 0.0)?;
        Some(Window {
            used: self.used_percentage?.clamp(0.0, 100.0) as f32,
            resets_ms: (resets * 1000.0) as i64,
        })
    }
}

/// Límites y contexto (con su sesión) de una línea de estado.
type Published = (Option<Limits>, Option<(String, ContextUse)>);

fn parse_status_line(text: &str, seen_ms: i64) -> Option<Published> {
    let line: StatusLine = serde_json::from_str(text).ok()?;
    let limits = line.rate_limits.and_then(|r| {
        let limits = Limits {
            session: r.five_hour.as_ref().and_then(RawWindow::parse),
            week: r.seven_day.as_ref().and_then(RawWindow::parse),
            seen_ms,
        };
        (limits.session.is_some() || limits.week.is_some()).then_some(limits)
    });
    let context = line.session_id.zip(line.context_window.and_then(|c| {
        let usage = c.current_usage?;
        Some(ContextUse {
            used: c.used_percentage?.clamp(0.0, 100.0) as f32,
            tokens: usage.input_tokens
                + usage.cache_creation_input_tokens
                + usage.cache_read_input_tokens,
            size: c.context_window_size?,
        })
    }));
    Some((limits, context))
}

/// Une lo publicado por varias sesiones: cada ventana, la que se vio más tarde.
fn merge(current: Option<Limits>, new: Limits) -> Limits {
    let Some(old) = current else { return new };
    let (older, newer) = if old.seen_ms <= new.seen_ms {
        (old, new)
    } else {
        (new, old)
    };
    Limits {
        session: newer.session.or(older.session),
        week: newer.week.or(older.week),
        seen_ms: newer.seen_ms,
    }
}

pub fn dir() -> PathBuf {
    crate::config::data_dir().join("limits")
}

/// Lee lo publicado por Claude Code en los paneles.
pub fn read(dir: &Path) -> Snapshot {
    let mut out = Snapshot::default();
    let mut files: Vec<(i64, PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(modified) = std::fs::metadata(&path).and_then(|m| m.modified()) else {
            continue;
        };
        if !name.starts_with("claude-") {
            continue;
        }
        let age = SystemTime::now()
            .duration_since(modified)
            .unwrap_or_default();
        // Restos de escrituras canceladas a medias y sesiones antiguas.
        let partial = !name.ends_with(".json");
        if age > KEEP || (partial && age > Duration::from_secs(60)) {
            let _ = std::fs::remove_file(&path);
        } else if !partial {
            let ms = modified
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            files.push((ms, path));
        }
    }
    files.sort();
    for (seen_ms, path) in files {
        let Some((limits, context)) = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| parse_status_line(&t, seen_ms))
        else {
            continue;
        };
        if let Some(l) = limits {
            out.claude = Some(merge(out.claude, l));
        }
        if let Some((id, c)) = context {
            out.contexts.insert(id, c);
        }
    }
    out
}

/// Prepara los archivos del enganche. Devuelve el que se pasa a `--settings`.
///
/// `own` es la status line que el usuario ya tenga: se sigue ejecutando.
pub fn install(dir: &Path, own: Option<&serde_json::Value>) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    let (original, command) = {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        let script = dir.join("status.sh");
        std::fs::write(&script, include_str!("../shell/claude-status.sh"))?;
        (
            dir.join("original.sh"),
            format!("/bin/sh {}", quote(&script.to_string_lossy())),
        )
    };
    // Claude Code usa Git Bash o, sin él, PowerShell: la orden vale para los dos.
    #[cfg(windows)]
    let (original, command) = (
        dir.join("original.txt"),
        format!(
            "{} --claude-status {}",
            windows::shell_path(&std::env::current_exe()?),
            windows::shell_path(dir)
        ),
    );
    let mut line = match own {
        Some(v) if v["command"].is_string() => {
            std::fs::write(&original, v["command"].as_str().unwrap_or_default())?;
            v.clone()
        }
        _ => {
            let _ = std::fs::remove_file(&original);
            serde_json::json!({})
        }
    };
    line["type"] = "command".into();
    line["command"] = command.into();
    let settings = dir.join("settings.json");
    std::fs::write(
        &settings,
        serde_json::to_vec_pretty(&serde_json::json!({ "statusLine": line }))?,
    )?;
    Ok(settings)
}

/// La status line de la configuración personal de Claude Code, si hay una.
pub fn own_status_line() -> Option<serde_json::Value> {
    let home = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".claude"));
    let text = std::fs::read_to_string(home.join("settings.json")).ok()?;
    let all: serde_json::Value = serde_json::from_str(&text).ok()?;
    all.get("statusLine").filter(|v| v.is_object()).cloned()
}

#[cfg(unix)]
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// La línea de estado en Windows la atiende el propio ejecutable
/// (`larviterm --claude-status <carpeta>`), sin depender de un shell.
#[cfg(windows)]
pub mod windows {
    use std::io::{Read, Write};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::Path;
    use std::process::Stdio;

    /// Ruta sin espacios ni barras invertidas, que Git Bash y PowerShell
    /// ejecutan igual sin comillas (con espacios, su nombre corto 8.3).
    pub fn shell_path(path: &Path) -> String {
        let mut text = path.to_string_lossy().into_owned();
        if text.contains(' ') {
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            let mut buf = vec![0u16; 1024];
            // SAFETY: cadena terminada en cero y búfer con su tamaño.
            let n = unsafe {
                windows_sys::Win32::Storage::FileSystem::GetShortPathNameW(
                    wide.as_ptr(),
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                )
            } as usize;
            if n > 0 && n < buf.len() {
                text = std::ffi::OsString::from_wide(&buf[..n])
                    .to_string_lossy()
                    .into_owned();
            }
        }
        text.replace('\\', "/")
    }

    /// Guarda lo que Claude Code entrega y muestra la línea que ya tuvieras.
    pub fn status_line(dir: &Path) -> i32 {
        let mut input = Vec::new();
        if std::io::stdin().read_to_end(&mut input).is_err() {
            return 0;
        }
        let pane = std::env::var("LARVITERM_PANE").unwrap_or_else(|_| "0".into());
        let file = dir.join(format!("claude-{pane}.json"));
        let temp = dir.join(format!("claude-{pane}.json.{}", std::process::id()));
        if std::fs::write(&temp, &input).is_ok() && std::fs::rename(&temp, &file).is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        let Ok(own) = std::fs::read_to_string(dir.join("original.txt")) else {
            return 0;
        };
        // Desde Git Bash, la orden del usuario está escrita para bash.
        let mut c = if std::env::var_os("MSYSTEM").is_some() {
            let mut c = crate::platform::command("bash");
            c.args(["-c", &own]);
            c
        } else {
            let mut c = crate::platform::command("powershell");
            c.args(["-NoProfile", "-Command", &own]);
            c
        };
        let Ok(mut child) = c.stdin(Stdio::piped()).stdout(Stdio::inherit()).spawn() else {
            return 0;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(&input);
        }
        let _ = child.wait();
        0
    }
}

// --- Codex --------------------------------------------------------------------------

/// Los límites van en los eventos `token_count` del registro más reciente.
pub fn read_codex(root: &Path) -> Option<Limits> {
    let newest = WalkDir::new(root)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|e| {
            Some((
                std::fs::metadata(e.path()).ok()?.modified().ok()?,
                e.into_path(),
            ))
        })
        .max()?;
    let mut file = std::fs::File::open(newest.1).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(TAIL))).ok()?;
    let mut tail = Vec::new();
    file.take(TAIL).read_to_end(&mut tail).ok()?;
    tail.split(|b| *b == b'\n')
        .rev()
        .filter(|l| contains(l, b"\"rate_limits\""))
        .find_map(parse_codex)
        // De un Codex que ya no se usa no hay nada que contar.
        .filter(|l| {
            let age = chrono::Utc::now().timestamp_millis() - l.seen_ms;
            age < KEEP.as_millis() as i64
        })
}

fn parse_codex(line: &[u8]) -> Option<Limits> {
    let v: serde_json::Value = serde_json::from_slice(line).ok()?;
    let seen_ms = parse_timestamp(v["timestamp"].as_str()?)?;
    let limits = &v["payload"]["rate_limits"];
    let mut out = Limits {
        seen_ms,
        ..Default::default()
    };
    for (name, week_by_default) in [("primary", false), ("secondary", true)] {
        let w = &limits[name];
        let Some(used) = w["used_percent"].as_f64() else {
            continue;
        };
        // Versiones anteriores daban los segundos que faltaban.
        let resets_ms = match (w["resets_at"].as_i64(), w["resets_in_seconds"].as_i64()) {
            (Some(at), _) => at * 1000,
            (None, Some(left)) => seen_ms + left * 1000,
            (None, None) => continue,
        };
        let window = Window {
            used: used.clamp(0.0, 100.0) as f32,
            resets_ms,
        };
        let weekly = w["window_minutes"]
            .as_i64()
            .map_or(week_by_default, |m| m > 24 * 60);
        if weekly {
            out.week = Some(window);
        } else {
            out.session = Some(window);
        }
    }
    (out.session.is_some() || out.week.is_some()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = r#"{"session_id":"s1","cwd":"/p","rate_limits":{"five_hour":{"used_percentage":24,"resets_at":1796086800},
        "seven_day":{"used_percentage":11.5,"resets_at":1796353200}},"context_window":{"context_window_size":1000000,
        "used_percentage":4,"current_usage":{"input_tokens":2,"output_tokens":4,"cache_creation_input_tokens":13895,"cache_read_input_tokens":29804}}}"#;

    #[test]
    fn reads_what_claude_publishes() {
        let (limits, context) = parse_status_line(LINE, 9).unwrap();
        let l = limits.unwrap();
        assert_eq!(l.session.unwrap().used, 24.0);
        assert_eq!(l.week.unwrap().used, 11.5);
        let (id, c) = context.unwrap();
        assert_eq!((id.as_str(), c.tokens, c.size), ("s1", 43_701, 1_000_000));
    }

    #[test]
    fn before_the_first_response_there_is_nothing_yet() {
        let text = r#"{"session_id":"s1","context_window":{"context_window_size":200000,"current_usage":null,"used_percentage":null}}"#;
        assert_eq!(parse_status_line(text, 1), Some((None, None)));
        assert_eq!(parse_status_line("{ roto", 1), None);
        let one = r#"{"rate_limits":{"seven_day":{"used_percentage":250,"resets_at":5}}}"#;
        let l = parse_status_line(one, 1).unwrap().0.unwrap();
        assert_eq!((l.session, l.week.unwrap().used), (None, 100.0));
    }

    #[test]
    fn windows_restart() {
        let w = Window {
            used: 80.0,
            resets_ms: 1_000,
        };
        assert_eq!((w.left_ms(400), w.used_now(400)), (Some(600), 80.0));
        assert_eq!((w.left_ms(1_000), w.used_now(1_000)), (None, 0.0));
    }

    #[test]
    fn the_latest_session_wins_but_gaps_are_filled() {
        let w = |used| Some(Window { used, resets_ms: 1 });
        let a = Limits {
            session: w(10.0),
            week: w(5.0),
            seen_ms: 1,
        };
        let b = Limits {
            session: w(20.0),
            week: None,
            seen_ms: 2,
        };
        for m in [merge(Some(a), b), merge(Some(b), a)] {
            assert_eq!((m.session, m.week, m.seen_ms), (w(20.0), w(5.0), 2));
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_hook_saves_the_data_and_keeps_the_users_line() {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let d = tempfile::tempdir().unwrap();
        // Como «Application Support», y con una comilla.
        let dir = d.path().join("con espacio y 'comilla'");
        let own =
            serde_json::json!({"type":"command","command":"cat >/dev/null; echo mía","padding":2});
        let settings = install(&dir, Some(&own)).unwrap();
        let v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
        assert_eq!(v["statusLine"]["padding"], 2);
        let run = || {
            let mut child = Command::new("/bin/sh")
                .arg("-c")
                .arg(v["statusLine"]["command"].as_str().unwrap())
                .env("LARVITERM_PANE", "7")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(LINE.as_bytes())
                .unwrap();
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success());
            String::from_utf8(out.stdout).unwrap()
        };
        assert_eq!(run().trim(), "mía");
        let s = read(&dir);
        assert_eq!(s.claude.unwrap().session.unwrap().used, 24.0);
        assert_eq!(s.contexts["s1"].size, 1_000_000);
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("claude-7.json"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // Sin una propia no imprime nada.
        install(&dir, None).unwrap();
        assert_eq!(run(), "");
    }

    #[test]
    fn codex_limits_come_from_the_newest_log() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(read_codex(d.path()), None);
        let log = |days: i64| {
            let at = |minutes| {
                (chrono::Utc::now() - chrono::Duration::days(days)
                    + chrono::Duration::minutes(minutes))
                .to_rfc3339()
            };
            let line = |at: String, used: f32| {
                format!(
                    r#"{{"timestamp":"{at}","payload":{{"type":"token_count","rate_limits":{{"primary":{{"used_percent":{used},"window_minutes":300,"resets_at":1796086800}},"secondary":{{"used_percent":40,"window_minutes":10080,"resets_at":1796353200}}}}}}}}"#
                )
            };
            let other = r#"{"payload":{"type":"agent_message","message":"hola"}}"#;
            let text = [line(at(-60), 5.0), line(at(-1), 12.5), other.into()].join("\n");
            std::fs::write(d.path().join("rollout-1.jsonl"), text + "\n").unwrap();
        };
        log(0);
        let l = read_codex(d.path()).unwrap();
        assert_eq!(l.session.unwrap().used, 12.5);
        assert_eq!(l.week.unwrap().resets_ms, 1_796_353_200_000);
        log(30);
        assert_eq!(read_codex(d.path()), None, "muy antiguo");
    }

    #[test]
    fn old_codex_format_and_empty_limits() {
        let l = parse_codex(
            br#"{"timestamp":"2026-11-30T10:00:00Z","payload":{"rate_limits":{"primary":{"used_percent":5,"resets_in_seconds":60}}}}"#,
        )
        .unwrap();
        assert_eq!(l.session.unwrap().resets_ms - l.seen_ms, 60_000);
        assert_eq!(
            parse_codex(br#"{"timestamp":"2026-11-30T10:00:00Z","payload":{"rate_limits":{"primary":null}}}"#),
            None
        );
    }

    #[test]
    fn leftovers_are_cleaned_up() {
        let d = tempfile::tempdir().unwrap();
        let old = SystemTime::now() - Duration::from_secs(120);
        for name in ["claude-1.json.99", "settings.json"] {
            let f = std::fs::File::create(d.path().join(name)).unwrap();
            f.set_modified(old).unwrap();
        }
        read(d.path());
        assert!(!d.path().join("claude-1.json.99").exists());
        assert!(d.path().join("settings.json").exists());
    }
}
