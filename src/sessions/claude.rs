//! Sesiones de Claude Code: un archivo `.jsonl` por sesión.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::store::{Message, Role, Session};
use super::text;
use crate::usage::claude::{contains, parse_timestamp};

#[derive(Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<String>,
    cwd: Option<String>,
    #[serde(rename = "gitBranch")]
    branch: Option<String>,
    #[serde(rename = "isMeta", default)]
    meta: bool,
    #[serde(rename = "isSidechain", default)]
    sidechain: bool,
    #[serde(rename = "isCompactSummary", default)]
    compact: bool,
    #[serde(rename = "aiTitle")]
    ai_title: Option<String>,
    #[serde(rename = "customTitle")]
    custom_title: Option<String>,
    message: Option<Body>,
}

#[derive(Deserialize)]
struct Body {
    model: Option<String>,
    #[serde(default)]
    content: Content,
}

#[derive(Default)]
struct Content(Vec<String>);

impl<'de> Deserialize<'de> for Content {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Block {
            #[serde(rename = "type")]
            kind: Option<String>,
            text: Option<String>,
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Any {
            Text(String),
            Blocks(Vec<Block>),
            Other(serde::de::IgnoredAny),
        }
        Ok(Content(match Any::deserialize(d)? {
            Any::Text(t) => vec![t],
            Any::Blocks(b) => b
                .into_iter()
                .filter(|b| b.kind.as_deref() == Some("text"))
                .filter_map(|b| b.text)
                .collect(),
            Any::Other(_) => Vec::new(),
        }))
    }
}

/// Id de la sesión si el archivo es una sesión principal (no un subagente).
pub fn session_id(path: &Path) -> Option<String> {
    let in_subagents = path
        .components()
        .any(|c| c.as_os_str() == "subagents" || c.as_os_str() == "workflows");
    let stem = path.file_stem()?.to_str()?;
    (!in_subagents && is_uuid(stem)).then(|| stem.to_string())
}

pub fn is_uuid(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// Claude agrupa las sesiones por la carpeta donde se abrieron, con su ruta
/// codificada. Solo se pueden reanudar desde ahí, aunque el agente cambiara
/// luego de carpeta.
fn encodes_to(cwd: &str, folder: &str) -> bool {
    let encoded: String = cwd
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    encoded == folder
}

/// Aplica una línea a la sesión. Devuelve los mensajes que aporta.
pub fn apply(s: &mut Session, line: &[u8], folder: &str) -> Vec<Message> {
    // La mayor parte del volumen son resultados de herramientas y razonamiento:
    // se descartan antes de interpretar JSON.
    let titled = contains(line, b"\"aiTitle\"") || contains(line, b"\"customTitle\"");
    let user = contains(line, b"\"type\":\"user\"") && !contains(line, b"\"tool_result\"");
    let reply = contains(line, b"\"type\":\"assistant\"") && contains(line, b"\"type\":\"text\"");
    if !titled && !user && !reply {
        return Vec::new();
    }
    let Ok(l) = serde_json::from_slice::<Line>(line) else {
        return Vec::new();
    };
    match l.kind.as_deref() {
        Some("ai-title") => {
            s.title = l.ai_title.unwrap_or_default();
            return Vec::new();
        }
        Some("custom-title") => {
            s.custom_title = l.custom_title.unwrap_or_default();
            return Vec::new();
        }
        Some("user" | "assistant") => {}
        _ => return Vec::new(),
    }
    if l.sidechain {
        return Vec::new();
    }
    if let Some(ts) = l.timestamp.as_deref().and_then(parse_timestamp) {
        s.touch(ts);
    }
    if let Some(cwd) = l.cwd
        && (s.cwd.as_os_str().is_empty() || encodes_to(&cwd, folder))
    {
        s.cwd = PathBuf::from(cwd);
    }
    if let Some(b) = l.branch.filter(|b| !b.is_empty() && b != "HEAD") {
        s.branch = b;
    }
    let Some(body) = l.message else {
        return Vec::new();
    };
    let joined = body.content.0.join("\n");
    if l.kind.as_deref() == Some("user") {
        if l.meta || l.compact {
            return Vec::new();
        }
        let Some(prompt) = text::clean_prompt(&joined) else {
            return Vec::new();
        };
        s.prompts += 1;
        if s.first_prompt.is_empty() {
            s.first_prompt = prompt.clone();
        }
        s.last_prompt = prompt.clone();
        return vec![Message {
            role: Role::Prompt,
            text: prompt,
        }];
    }
    if let Some(model) = body.model.filter(|m| !m.starts_with('<')) {
        s.model = model;
    }
    let Some(reply) = text::clean_reply(&joined) else {
        return Vec::new();
    };
    s.replies += 1;
    vec![Message {
        role: Role::Reply,
        text: reply,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "cac359bd-b97c-4741-a29f-921b06d64d55";

    fn run(lines: &[&str]) -> (Session, Vec<Message>) {
        let mut s = Session {
            agent: "claude".into(),
            id: ID.into(),
            ..Default::default()
        };
        let mut out = Vec::new();
        for l in lines {
            out.extend(apply(&mut s, l.as_bytes(), "-p-tienda"));
        }
        (s, out)
    }

    #[test]
    fn reads_a_conversation() {
        let (s, m) = run(&[
            r#"{"type":"user","timestamp":"2026-11-30T10:00:00Z","cwd":"/p/tienda","gitBranch":"main","message":{"content":"hola"}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-30T10:00:05Z","cwd":"/p/tienda/src","message":{"model":"claude-opus-5-5","content":[{"type":"text","text":"qué tal"}]}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-30T10:00:06Z","message":{"model":"claude-opus-5-5","content":[{"type":"tool_use","name":"Bash"}]}}"#,
            r#"{"type":"user","timestamp":"2026-11-30T10:00:07Z","message":{"content":[{"type":"tool_result","content":"secreto"}]}}"#,
            r#"{"type":"user","timestamp":"2026-11-30T10:01:00Z","message":{"content":[{"type":"text","text":"gracias"},{"type":"image"}]}}"#,
            r#"{"type":"ai-title","aiTitle":"Saludo","sessionId":"x"}"#,
            r#"{"type":"custom-title","customTitle":"Mío","sessionId":"x"}"#,
        ]);
        assert_eq!((s.prompts, s.replies), (2, 1));
        assert_eq!(
            (s.first_prompt.as_str(), s.last_prompt.as_str()),
            ("hola", "gracias")
        );
        assert_eq!(
            (s.title.as_str(), s.custom_title.as_str()),
            ("Saludo", "Mío")
        );
        assert_eq!(
            s.cwd,
            PathBuf::from("/p/tienda"),
            "no sigue al agente a subcarpetas"
        );
        assert_eq!(s.updated_ms - s.started_ms, 60_000);
        assert_eq!(s.model, "claude-opus-5-5");
        assert!(m.iter().all(|m| !m.text.contains("secreto")));
    }

    #[test]
    fn skips_meta_sidechain_and_summaries() {
        let (s, m) = run(&[
            r#"{"type":"user","isMeta":true,"message":{"content":"x"}}"#,
            r#"{"type":"user","isSidechain":true,"message":{"content":"x"}}"#,
            r#"{"type":"user","isCompactSummary":true,"message":{"content":"x"}}"#,
            r#"{"type":"user","message":{"content":"<task-notification>x</task-notification>"}}"#,
            r#"no es json "type":"user""#,
        ]);
        assert_eq!((s.prompts, m.len()), (0, 0));
    }

    #[test]
    fn only_main_sessions() {
        let id = |p: &str| session_id(Path::new(p));
        assert_eq!(id(&format!("/c/-p/{ID}.jsonl")).as_deref(), Some(ID));
        assert_eq!(id(&format!("/c/-p/{ID}/subagents/agent-1.jsonl")), None);
        assert_eq!(id(&format!("/c/-p/x/subagents/{ID}.jsonl")), None);
        assert_eq!(id("/c/-p/agent-abc.jsonl"), None);
        assert!(!is_uuid("cac359bd-b97c-4741-a29f-921b06d64d5;"));
    }

    #[test]
    fn folder_encoding() {
        assert!(encodes_to(
            "/Users/ana/Mis cosas/ñ.x",
            "-Users-ana-Mis-cosas---x"
        ));
        assert!(!encodes_to("/a/b/src", "-a-b"));
    }
}
