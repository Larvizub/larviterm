//! Lector de las sesiones locales de Kimi Code
//! (`~/.kimi-code/sessions/<carpeta>/<sesión>/agents/<agente>/wire.jsonl`).
//!
//! Cada respuesta deja una línea `usage.record` con sus tokens; los subagentes
//! escriben en su propio `wire.jsonl` dentro de la misma sesión.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::claude::contains;
use super::pricing::{Modifiers, Tokens};
use super::store::{ToolCall, UsageEvent};

/// La sesión a la que pertenece un `wire.jsonl` y dónde se abrió.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Origin {
    /// `session_<uuid>`, el identificador con el que Kimi la reanuda.
    pub session: String,
    pub cwd: String,
}

/// Carpeta de la sesión: `…/<sesión>/agents/<agente>/wire.jsonl`.
pub fn session_dir(wire: &Path) -> Option<&Path> {
    let agents = wire.parent()?.parent()?;
    if agents.file_name()? != "agents" {
        return None;
    }
    agents.parent()
}

/// `true` si es el registro del agente principal y no el de un subagente.
pub fn is_main(wire: &Path) -> bool {
    wire.parent()
        .and_then(Path::file_name)
        .is_some_and(|n| n == "main")
}

impl Origin {
    pub fn of(wire: &Path) -> Option<Self> {
        let dir = session_dir(wire)?;
        let session = dir.file_name()?.to_str()?.to_string();
        let state = read_json(&dir.join("state.json"));
        let text = |key: &str| {
            state
                .as_ref()
                .and_then(|s| s.get(key))
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        };
        let cwd = text("cwd")
            .or_else(|| text("workDir"))
            .or_else(|| project_root(dir))
            .unwrap_or_default();
        Some(Self { session, cwd })
    }
}

/// Las sesiones van agrupadas por proyecto (`wd_<nombre>_<hash>`), cuya ruta
/// está en `projects.json`, junto a la carpeta `sessions`.
fn project_root(session_dir: &Path) -> Option<String> {
    let project = session_dir.parent()?;
    let id = project.file_name()?.to_str()?;
    let home = project.parent()?.parent()?;
    let projects = read_json(&home.join("projects.json"))?;
    projects["projects"][id]["root"]
        .as_str()
        .map(str::to_string)
}

pub fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Carpeta de datos de Kimi Code: `KIMI_CODE_HOME` o `~/.kimi-code`.
pub fn home() -> PathBuf {
    std::env::var_os("KIMI_CODE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".kimi-code"))
}

/// Interpreta una línea. Devuelve el consumo de una respuesta o la herramienta
/// que invocó el agente.
pub fn parse_line(line: &[u8], origin: &Origin) -> (Option<UsageEvent>, Option<ToolCall>) {
    let usage = contains(line, b"\"usage.record\"");
    let tool = contains(line, b"\"tool.call\"");
    if !usage && !tool {
        return (None, None);
    }
    let Ok(v) = serde_json::from_slice::<Value>(line) else {
        return (None, None);
    };
    let Some(ts_ms) = v["time"].as_i64() else {
        return (None, None);
    };
    match v["type"].as_str() {
        Some("usage.record") => (usage_event(&v, ts_ms, origin), None),
        Some("context.append_loop_event") if v["event"]["type"] == "tool.call" => {
            let e = &v["event"];
            let call = e["toolCallId"]
                .as_str()
                .zip(e["name"].as_str())
                .map(|(id, name)| ToolCall {
                    id: format!("kimi:{id}"),
                    agent: "kimi",
                    name: name.to_string(),
                    ts_ms,
                });
            (None, call)
        }
        _ => (None, None),
    }
}

fn usage_event(v: &Value, ts_ms: i64, origin: &Origin) -> Option<UsageEvent> {
    let u = v.get("usage")?;
    let n = |key: &str| u.get(key).and_then(Value::as_u64).unwrap_or(0);
    let tokens = Tokens {
        input: n("inputOther"),
        output: n("output"),
        cache_read: n("inputCacheRead"),
        cache_write_5m: n("inputCacheCreation"),
        cache_write_1h: 0,
    };
    if tokens == Tokens::default() {
        return None;
    }
    let agent = v["agentId"].as_str().unwrap_or("main");
    // Las líneas no traen identificador. Sin la sesión en la clave, una sesión
    // bifurcada (que copia el historial) no cuenta dos veces lo mismo.
    let id = format!(
        "kimi:{agent}:{ts_ms}:{}:{}:{}",
        tokens.input, tokens.output, tokens.cache_read
    );
    let model = v["model"].as_str().unwrap_or("desconocido");
    Some(UsageEvent {
        id,
        agent: "kimi",
        session: origin.session.clone(),
        model: super::pricing::normalize_model(model).to_string(),
        project: origin.cwd.clone(),
        ts_ms,
        tokens,
        modifiers: Modifiers::default(),
        sidechain: agent != "main",
        recorded_cost: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin() -> Origin {
        Origin {
            session: "session_1".into(),
            cwd: "/p".into(),
        }
    }

    #[test]
    fn reads_usage_records() {
        let line = br#"{"type":"usage.record","agentId":"main","model":"kimi-code/kimi-for-coding","usage":{"inputOther":908,"output":533,"inputCacheRead":12288,"inputCacheCreation":0},"usageScope":"turn","time":1793919921085}"#;
        let (e, t) = parse_line(line, &origin());
        let e = e.unwrap();
        assert!(t.is_none());
        assert_eq!(
            (e.tokens.input, e.tokens.output, e.tokens.cache_read),
            (908, 533, 12288)
        );
        assert_eq!(
            (e.model.as_str(), e.session.as_str(), e.project.as_str()),
            ("kimi-for-coding", "session_1", "/p")
        );
        assert_eq!(
            (e.ts_ms, e.sidechain, e.agent),
            (1793919921085, false, "kimi")
        );

        // Un subagente: mismo consumo, pero no ocupa el contexto principal.
        let sub = br#"{"type":"usage.record","agentId":"agent-0","model":"minimax/MiniMax-M3","usage":{"inputOther":1,"output":2,"inputCacheRead":0,"inputCacheCreation":3},"usageScope":"session","time":5}"#;
        let s = parse_line(sub, &origin()).0.unwrap();
        assert_eq!((s.model.as_str(), s.sidechain), ("MiniMax-M3", true));
        assert_eq!(s.tokens.cache_write_5m, 3);
        assert_ne!(s.id, e.id);
    }

    #[test]
    fn reads_tool_calls_and_skips_the_rest() {
        let call = br#"{"type":"context.append_loop_event","agentId":"main","event":{"type":"tool.call","uuid":"u","toolCallId":"tool_abc","name":"Shell","args":{}},"time":7}"#;
        let t = parse_line(call, &origin()).1.unwrap();
        assert_eq!(
            (t.id.as_str(), t.name.as_str(), t.ts_ms),
            ("kimi:tool_abc", "Shell", 7)
        );
        for other in [
            &br#"{"type":"llm.request","model":"k3","time":1}"#[..],
            br#"{"type":"usage.record","agentId":"main","model":"k3","usage":{"inputOther":0,"output":0,"inputCacheRead":0,"inputCacheCreation":0},"time":1}"#,
            br#"{"type":"usage.record","usage":{"output":1}}"#,
            b"no es json \"usage.record\"",
        ] {
            assert_eq!(parse_line(other, &origin()), (None, None));
        }
    }

    #[test]
    fn finds_the_session_and_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let project = home.join("sessions/wd_tienda_123");
        let with_state = project.join("session_a/agents/main/wire.jsonl");
        let without = project.join("session_b/agents/agent-1/wire.jsonl");
        for w in [&with_state, &without] {
            std::fs::create_dir_all(w.parent().unwrap()).unwrap();
        }
        std::fs::write(
            project.join("session_a/state.json"),
            r#"{"id":"session_a","cwd":"/p/tienda"}"#,
        )
        .unwrap();
        std::fs::write(
            home.join("projects.json"),
            r#"{"projects":{"wd_tienda_123":{"root":"/p/tienda-raiz"}}}"#,
        )
        .unwrap();
        assert_eq!(
            Origin::of(&with_state).unwrap(),
            Origin {
                session: "session_a".into(),
                cwd: "/p/tienda".into()
            }
        );
        assert_eq!(Origin::of(&without).unwrap().cwd, "/p/tienda-raiz");
        assert!(is_main(&with_state) && !is_main(&without));
        assert!(Origin::of(&home.join("otro/wire.jsonl")).is_none());
    }
}
