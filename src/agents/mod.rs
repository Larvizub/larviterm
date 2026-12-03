//! Detección de agentes de IA que corren dentro de los paneles.

pub mod process;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use process::ProcessInfo;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AgentKind {
    Claude,
    Codex,
    OpenCode,
    Gemini,
    Cursor,
    Copilot,
    Aider,
    Amp,
    Crush,
    Droid,
    Qwen,
    Kiro,
    Kimi,
}

impl AgentKind {
    pub const ALL: [AgentKind; 13] = [
        AgentKind::Claude,
        AgentKind::Codex,
        AgentKind::OpenCode,
        AgentKind::Gemini,
        AgentKind::Cursor,
        AgentKind::Copilot,
        AgentKind::Aider,
        AgentKind::Amp,
        AgentKind::Crush,
        AgentKind::Droid,
        AgentKind::Qwen,
        AgentKind::Kiro,
        AgentKind::Kimi,
    ];

    pub fn id(self) -> &'static str {
        match self {
            AgentKind::Claude => "claude",
            AgentKind::Codex => "codex",
            AgentKind::OpenCode => "opencode",
            AgentKind::Gemini => "gemini",
            AgentKind::Cursor => "cursor",
            AgentKind::Copilot => "copilot",
            AgentKind::Aider => "aider",
            AgentKind::Amp => "amp",
            AgentKind::Crush => "crush",
            AgentKind::Droid => "droid",
            AgentKind::Qwen => "qwen",
            AgentKind::Kiro => "kiro",
            AgentKind::Kimi => "kimi",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            AgentKind::Claude => "Claude Code",
            AgentKind::Codex => "Codex",
            AgentKind::OpenCode => "OpenCode",
            AgentKind::Gemini => "Gemini CLI",
            AgentKind::Cursor => "Cursor Agent",
            AgentKind::Copilot => "Copilot CLI",
            AgentKind::Aider => "Aider",
            AgentKind::Amp => "Amp",
            AgentKind::Crush => "Crush",
            AgentKind::Droid => "Droid",
            AgentKind::Qwen => "Qwen Code",
            AgentKind::Kiro => "Kiro",
            AgentKind::Kimi => "Kimi Code",
        }
    }

    /// Nombre de los ejecutables (o scripts) que identifican al agente.
    fn commands(self) -> &'static [&'static str] {
        match self {
            AgentKind::Claude => &["claude"],
            AgentKind::Codex => &["codex"],
            AgentKind::OpenCode => &["opencode"],
            AgentKind::Gemini => &["gemini", "gemini-cli"],
            AgentKind::Cursor => &["cursor-agent"],
            AgentKind::Copilot => &["copilot"],
            AgentKind::Aider => &["aider"],
            AgentKind::Amp => &["amp"],
            AgentKind::Crush => &["crush"],
            AgentKind::Droid => &["droid"],
            AgentKind::Qwen => &["qwen", "qwen-code"],
            AgentKind::Kiro => &["kiro-cli"],
            // Kimi Code (binario nativo) y el antiguo kimi-cli de Python.
            AgentKind::Kimi => &["kimi", "kimi-cli"],
        }
    }

    /// Comando con el que se lanza.
    pub fn id_command(self) -> &'static str {
        self.commands()[0]
    }

    /// La orden que lo abre en modo interactivo con una primera petición, ya
    /// citada para el shell. `None` si no se sabe cómo pasársela.
    pub fn command_with_prompt(self, quoted: &str) -> Option<String> {
        let cmd = self.id_command();
        match self {
            AgentKind::Claude | AgentKind::Codex | AgentKind::Cursor => {
                Some(format!("{cmd} {quoted}"))
            }
            AgentKind::Gemini | AgentKind::Qwen => Some(format!("{cmd} -i {quoted}")),
            _ => None,
        }
    }

    /// Posición fija en la paleta categórica. Los agentes sin color propio
    /// comparten el último tono y se distinguen por su etiqueta.
    pub fn series_slot(self) -> usize {
        match self {
            AgentKind::Claude => 0,
            AgentKind::Codex => 1,
            AgentKind::OpenCode => 2,
            AgentKind::Gemini => 3,
            AgentKind::Cursor => 4,
            _ => 5,
        }
    }

    /// `true` si sabemos leer su consumo desde registros locales.
    pub fn has_usage(self) -> bool {
        matches!(
            self,
            AgentKind::Claude | AgentKind::Codex | AgentKind::OpenCode | AgentKind::Kimi
        )
    }

    /// Identifica un agente por los argumentos de un proceso.
    pub fn detect(args: &[String]) -> Option<Self> {
        let first = command_name(args.first()?);
        if let Some(kind) = Self::by_command(first) {
            return Some(kind);
        }
        if !is_interpreter(first) {
            return None;
        }
        // Scripts de node, python, etc.: el agente es el primer argumento que
        // no es una opción (`node --flag /ruta/gemini`, `python -m aider`).
        let script = args[1..].iter().find(|a| !a.starts_with('-'))?;
        // Las rutas de Windows llevan barras invertidas.
        let script = script.replace('\\', "/");
        Self::by_command(command_name(&script)).or_else(|| {
            const PACKAGES: [(&str, AgentKind); 5] = [
                ("/@anthropic-ai/claude-code/", AgentKind::Claude),
                ("/@openai/codex/", AgentKind::Codex),
                ("/@google/gemini-cli/", AgentKind::Gemini),
                ("/@github/copilot/", AgentKind::Copilot),
                ("/@sourcegraph/amp/", AgentKind::Amp),
            ];
            PACKAGES
                .iter()
                .find(|(path, _)| script.contains(path))
                .map(|(_, kind)| *kind)
        })
    }

    fn by_command(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.commands().contains(&name))
    }
}

fn command_name(arg: &str) -> &str {
    let base = arg.rsplit(['/', '\\']).next().unwrap_or(arg);
    let base = base.strip_prefix('-').unwrap_or(base);
    [".js", ".mjs", ".cjs", ".py", ".exe"]
        .iter()
        .find_map(|ext| base.strip_suffix(ext))
        .unwrap_or(base)
}

fn is_interpreter(name: &str) -> bool {
    matches!(
        name,
        "node" | "bun" | "deno" | "uv" | "tsx" | "npx" | "bunx" | "Python"
    ) || name.starts_with("python")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentState {
    Working,
    /// Pide una decisión del usuario (permiso, pregunta).
    NeedsInput,
    Idle,
}

impl AgentState {
    pub fn label(self) -> &'static str {
        match self {
            AgentState::Working => "Trabajando",
            AgentState::NeedsInput => "Te necesita",
            AgentState::Idle => "En espera",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LiveAgent {
    pub kind: AgentKind,
    pub pid: i32,
    pub started_ms: i64,
    pub cwd: Option<PathBuf>,
    pub session_id: Option<String>,
    pub state: AgentState,
    pub cpu_percent: f32,
    pub memory: u64,
}

/// Lo que ocurre en el primer plano de un panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaneProcess {
    /// Nombre del comando en primer plano.
    pub command: String,
    pub cwd: Option<PathBuf>,
    pub agent: Option<LiveAgent>,
}

/// Datos de actividad del panel, para estimar el estado de un agente.
#[derive(Clone, Copy, Debug, Default)]
pub struct Activity {
    pub last_output_ms: i64,
    pub streak_start_ms: i64,
    pub last_input_ms: i64,
}

#[derive(Deserialize)]
struct ClaudeSession {
    #[serde(rename = "sessionId")]
    session_id: Option<String>,
    status: Option<String>,
}

/// Claude Code publica su sesión y estado en `~/.claude/sessions/<pid>.json`.
fn claude_session(dir: &Path, pid: i32) -> Option<ClaudeSession> {
    let text = std::fs::read(dir.join(format!("{pid}.json"))).ok()?;
    serde_json::from_slice(&text).ok()
}

fn claude_state(status: &str) -> Option<AgentState> {
    match status {
        "busy" | "working" | "running" => Some(AgentState::Working),
        "idle" => Some(AgentState::Idle),
        "waiting" | "needs_input" | "permission" => Some(AgentState::NeedsInput),
        // Un estado desconocido no se interpreta: decide la actividad del panel.
        _ => None,
    }
}

/// Sin estado publicado, se considera activo si lleva un rato escribiendo en
/// pantalla por su cuenta. Se descartan los redibujos aislados (al cambiar el
/// foco o el tamaño) y el eco inmediato de lo que teclea el usuario.
fn state_from_activity(a: Activity, now_ms: i64) -> AgentState {
    let recent = now_ms - a.last_output_ms < 2_000;
    let echo = a.last_output_ms - a.last_input_ms < 400 && a.last_output_ms >= a.last_input_ms;
    let sustained = a.last_output_ms - a.streak_start_ms >= 1_500;
    if recent && sustained && !echo {
        AgentState::Working
    } else {
        AgentState::Idle
    }
}

/// Consulta los paneles y recuerda el consumo previo para calcular el % de CPU.
#[derive(Default)]
pub struct Monitor {
    cpu: HashMap<i32, (u64, i64)>,
}

impl Monitor {
    pub fn inspect(
        &mut self,
        pgid: i32,
        activity: Activity,
        claude_dir: &Path,
        now_ms: i64,
    ) -> PaneProcess {
        let members: Vec<ProcessInfo> = process::group_members(pgid)
            .into_iter()
            .filter_map(process::info)
            .collect();
        let leader = members.first();
        let mut out = PaneProcess {
            command: leader
                .and_then(|p| p.args.first())
                .map(|a| command_name(a).to_string())
                .unwrap_or_default(),
            cwd: leader.and_then(|p| process::cwd(p.pid)),
            agent: None,
        };
        let Some((kind, proc)) = members
            .iter()
            .find_map(|p| Some((AgentKind::detect(&p.args)?, p)))
        else {
            return out;
        };

        let cpu_ms: u64 = members.iter().map(|p| p.cpu_ms).sum();
        let cpu_percent = match self.cpu.insert(proc.pid, (cpu_ms, now_ms)) {
            Some((prev, at)) if now_ms > at => {
                cpu_ms.saturating_sub(prev) as f32 * 100.0 / (now_ms - at) as f32
            }
            _ => 0.0,
        };
        let session = (kind == AgentKind::Claude)
            .then(|| claude_session(claude_dir, proc.pid))
            .flatten();
        let state = session
            .as_ref()
            .and_then(|s| s.status.as_deref())
            .and_then(claude_state)
            .unwrap_or_else(|| state_from_activity(activity, now_ms));
        out.agent = Some(LiveAgent {
            kind,
            pid: proc.pid,
            started_ms: proc.started_ms,
            cwd: process::cwd(proc.pid),
            session_id: session.and_then(|s| s.session_id),
            state,
            cpu_percent,
            memory: members.iter().map(|p| p.memory).sum(),
        });
        out
    }

    /// Olvida procesos que ya no existen.
    pub fn retain(&mut self, alive: impl Fn(i32) -> bool) {
        self.cpu.retain(|pid, _| alive(*pid));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detect(args: &[&str]) -> Option<AgentKind> {
        AgentKind::detect(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn native_binaries() {
        assert_eq!(detect(&["claude", "--resume"]), Some(AgentKind::Claude));
        assert_eq!(detect(&["/opt/homebrew/bin/codex"]), Some(AgentKind::Codex));
        assert_eq!(detect(&["-claude"]), Some(AgentKind::Claude));
    }

    #[test]
    fn interpreted_scripts() {
        assert_eq!(
            detect(&["node", "/opt/homebrew/bin/gemini"]),
            Some(AgentKind::Gemini)
        );
        assert_eq!(
            detect(&["node", "--no-warnings", "/x/@openai/codex/bin/codex.js"]),
            Some(AgentKind::Codex)
        );
        assert_eq!(
            detect(&["/usr/bin/node", "/x/@anthropic-ai/claude-code/cli.js"]),
            Some(AgentKind::Claude)
        );
        assert_eq!(
            detect(&["python3.12", "-m", "aider"]),
            Some(AgentKind::Aider)
        );
    }

    #[test]
    fn no_false_positives() {
        for args in [
            &["vim", "claude"][..],
            &["cat", "/Users/x/codex"],
            &["zsh", "-c", "claude"],
            &["node", "server.js", "claude"],
            &["git", "commit", "-m", "gemini"],
            &["claude-code-router"],
            &[],
        ] {
            assert_eq!(detect(args), None, "{args:?}");
        }
    }

    #[test]
    fn ids_roundtrip_and_are_unique() {
        for a in AgentKind::ALL {
            assert_eq!(AgentKind::from_id(a.id()), Some(a));
        }
    }

    #[test]
    fn activity_heuristic_ignores_echo() {
        let s = |start, out, input| {
            state_from_activity(
                Activity {
                    last_output_ms: out,
                    streak_start_ms: start,
                    last_input_ms: input,
                },
                10_000,
            )
        };
        assert_eq!(s(6_000, 9_500, 5_000), AgentState::Working);
        assert_eq!(s(6_000, 9_500, 9_400), AgentState::Idle, "eco");
        assert_eq!(s(9_450, 9_500, 1_000), AgentState::Idle, "redibujo aislado");
        assert_eq!(s(1_000, 7_000, 500), AgentState::Idle, "lleva rato callado");
    }

    #[test]
    fn reads_claude_session_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("42.json"),
            r#"{"pid":42,"sessionId":"abc","status":"busy","extra":[1]}"#,
        )
        .unwrap();
        let s = claude_session(dir.path(), 42).unwrap();
        assert_eq!(s.session_id.as_deref(), Some("abc"));
        assert_eq!(
            claude_state(s.status.as_deref().unwrap()),
            Some(AgentState::Working)
        );
        assert_eq!(claude_state("waiting"), Some(AgentState::NeedsInput));
        assert_eq!(claude_state("algo-nuevo"), None);
        assert!(claude_session(dir.path(), 43).is_none());
    }

    #[test]
    fn kimi() {
        assert_eq!(detect(&["kimi"]), Some(AgentKind::Kimi));
        assert_eq!(
            detect(&["/Users/x/.kimi-code/bin/kimi", "--continue"]),
            Some(AgentKind::Kimi)
        );
        assert_eq!(
            detect(&[r"C:\Users\x\.kimi-code\bin\kimi.exe"]),
            Some(AgentKind::Kimi)
        );
        // Instalado con uv o pip: un script de Python.
        assert_eq!(
            detect(&[
                "/Users/x/.local/share/uv/tools/kimi-cli/bin/python3",
                "/Users/x/.local/bin/kimi"
            ]),
            Some(AgentKind::Kimi)
        );
        assert_eq!(detect(&["vim", "kimi"]), None);
    }

    #[test]
    fn windows_paths() {
        assert_eq!(
            detect(&[r"C:\Users\x\.local\bin\claude.exe"]),
            Some(AgentKind::Claude)
        );
        assert_eq!(
            detect(&[
                r"C:\Program Files\nodejs\node.exe",
                r"C:\Users\x\AppData\Roaming\npm\node_modules\@anthropic-ai\claude-code\cli.js",
            ]),
            Some(AgentKind::Claude)
        );
        assert_eq!(
            detect(&[
                "node.exe",
                r"C:\npm\node_modules\@openai\codex\bin\codex.js"
            ]),
            Some(AgentKind::Codex)
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn inspects_a_real_process_group() {
        use std::os::unix::process::CommandExt;
        // Un `sleep` que se presenta como «claude» en su propio grupo.
        let mut child = std::process::Command::new("/bin/sleep")
            .arg0("claude")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let pid = child.id() as i32;
        std::fs::write(
            dir.path().join(format!("{pid}.json")),
            r#"{"sessionId":"s1","status":"idle"}"#,
        )
        .unwrap();
        let p = Monitor::default().inspect(pid, Activity::default(), dir.path(), 1);
        child.kill().unwrap();
        child.wait().unwrap();
        let a = p.agent.expect("debe detectarse");
        assert_eq!(
            (a.kind, a.pid, a.state),
            (AgentKind::Claude, pid, AgentState::Idle)
        );
        assert_eq!(a.session_id.as_deref(), Some("s1"));
        assert_eq!(p.command, "claude");
    }
}
