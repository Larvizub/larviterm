//! Sesiones de Kimi Code
//! (`~/.kimi-code/sessions/<carpeta>/<sesión>/agents/main/wire.jsonl`).
//!
//! El título y la carpeta están en el `state.json` de la sesión; lo escrito y
//! las respuestas, en el `wire.jsonl` del agente principal.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::store::{Message, Role, Session};
use super::text;
use crate::usage::claude::contains;
use crate::usage::kimi::{Origin, read_json};

/// Toma de `state.json` lo que no está en el registro: título y carpeta.
pub fn read_state(s: &mut Session, wire: &Path) {
    if let Some(origin) = Origin::of(wire)
        && !origin.cwd.is_empty()
    {
        s.cwd = PathBuf::from(origin.cwd);
    }
    let Some(state) =
        crate::usage::kimi::session_dir(wire).and_then(|dir| read_json(&dir.join("state.json")))
    else {
        return;
    };
    if let Some(title) = state["title"].as_str() {
        if state["isCustomTitle"].as_bool() == Some(true) {
            s.custom_title = title.to_string();
        } else {
            s.title = title.to_string();
        }
    }
    for key in ["createdAt", "updatedAt"] {
        if let Some(ts) = state[key].as_i64() {
            s.touch(ts);
        }
    }
}

/// Aplica una línea a la sesión. Devuelve los mensajes que aporta.
pub fn apply(s: &mut Session, line: &[u8]) -> Vec<Message> {
    // Casi todo son resultados de herramientas y razonamiento: se descartan
    // antes de interpretar JSON.
    let prompt = contains(line, b"\"turn.prompt\"") || contains(line, b"\"turn.steer\"");
    let reply = contains(line, b"\"content.part\"") && contains(line, b"\"type\":\"text\"");
    let request = contains(line, b"\"llm.request\"");
    if !prompt && !reply && !request {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_slice::<Value>(line) else {
        return Vec::new();
    };
    if let Some(ts) = v["time"].as_i64() {
        s.touch(ts);
    }
    match v["type"].as_str() {
        Some("llm.request") => {
            if let Some(model) = v["model"].as_str() {
                s.model = model.to_string();
            }
            Vec::new()
        }
        // Lo que escribió la persona; los avisos de tareas en segundo plano
        // llegan igual, pero con otro origen.
        Some("turn.prompt" | "turn.steer") if v["origin"]["kind"] == "user" => {
            let joined = texts(&v["input"]).join("\n");
            let Some(prompt) = text::clean_prompt(&joined) else {
                return Vec::new();
            };
            s.prompts += 1;
            if s.first_prompt.is_empty() {
                s.first_prompt = prompt.clone();
            }
            s.last_prompt = prompt.clone();
            vec![Message {
                role: Role::Prompt,
                text: prompt,
            }]
        }
        Some("context.append_loop_event") if v["event"]["type"] == "content.part" => {
            let part = &v["event"]["part"];
            if part["type"] != "text" {
                return Vec::new();
            }
            let Some(reply) = part["text"].as_str().and_then(text::clean_reply) else {
                return Vec::new();
            };
            s.replies += 1;
            vec![Message {
                role: Role::Reply,
                text: reply,
            }]
        }
        _ => Vec::new(),
    }
}

fn texts(parts: &Value) -> Vec<&str> {
    parts
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["type"] == "text")
        .filter_map(|p| p["text"].as_str())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_wire_log() {
        let mut s = Session {
            agent: "kimi".into(),
            id: "session_a".into(),
            ..Default::default()
        };
        let mut m = Vec::new();
        for l in [
            r#"{"type":"metadata","protocol_version":"1.0","created_at":1}"#,
            r#"{"type":"turn.prompt","agentId":"main","input":[{"type":"text","text":"arregla el build"}],"origin":{"kind":"user"},"time":1000}"#,
            r#"{"type":"context.append_message","agentId":"main","message":{"role":"user","content":[{"type":"text","text":"contexto inyectado"}],"origin":{"kind":"injection"}},"time":1001}"#,
            r#"{"type":"llm.request","agentId":"main","provider":"kimi","model":"kimi-for-coding","modelAlias":"kimi-code/kimi-for-coding","kind":"loop","time":1002}"#,
            r#"{"type":"context.append_loop_event","agentId":"main","event":{"type":"content.part","part":{"type":"think","think":"pensando"}},"time":1003}"#,
            r#"{"type":"context.append_loop_event","agentId":"main","event":{"type":"content.part","part":{"type":"text","text":"hecho"}},"time":1004}"#,
            r#"{"type":"turn.steer","input":[{"type":"text","text":"tarea terminada"}],"origin":{"kind":"background_task"},"time":1005}"#,
            r#"{"type":"turn.steer","input":[{"type":"text","text":"y las pruebas"}],"origin":{"kind":"user"},"time":1006}"#,
        ] {
            m.extend(apply(&mut s, l.as_bytes()));
        }
        assert_eq!((s.prompts, s.replies, m.len()), (2, 1, 3));
        assert_eq!(s.model, "kimi-for-coding");
        assert_eq!(
            (s.first_prompt.as_str(), s.last_prompt.as_str()),
            ("arregla el build", "y las pruebas")
        );
        assert_eq!((s.started_ms, s.updated_ms), (1000, 1006));
        assert_eq!(m[1].role, Role::Reply);
        assert_eq!(s.label(), "arregla el build");
    }

    #[test]
    fn takes_title_and_folder_from_the_state() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("sessions/wd_tienda_1/session_a");
        let wire = session.join("agents/main/wire.jsonl");
        std::fs::create_dir_all(wire.parent().unwrap()).unwrap();
        std::fs::write(
            session.join("state.json"),
            r#"{"cwd":"/p/tienda","title":"Arreglar el build","isCustomTitle":false,"createdAt":5,"updatedAt":9}"#,
        )
        .unwrap();
        let mut s = Session::default();
        read_state(&mut s, &wire);
        assert_eq!(s.cwd, PathBuf::from("/p/tienda"));
        assert_eq!(
            (s.title.as_str(), s.custom_title.as_str()),
            ("Arreglar el build", "")
        );
        assert_eq!((s.started_ms, s.updated_ms), (5, 9));

        std::fs::write(
            session.join("state.json"),
            r#"{"workDir":"/p/tienda","title":"Mío","isCustomTitle":true}"#,
        )
        .unwrap();
        read_state(&mut s, &wire);
        assert_eq!(s.label(), "Mío");
    }
}
