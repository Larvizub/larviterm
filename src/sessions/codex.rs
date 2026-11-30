//! Sesiones de Codex CLI (`~/.codex/sessions/**/rollout-*.jsonl`).

use std::path::PathBuf;

use serde_json::Value;

use super::store::{Message, Role, Session};
use super::text;
use crate::usage::claude::{contains, parse_timestamp};

pub fn apply(s: &mut Session, line: &[u8]) -> Vec<Message> {
    let relevant = [
        &b"\"session_meta\""[..],
        b"\"turn_context\"",
        b"\"user_message\"",
        b"\"agent_message\"",
    ]
    .iter()
    .any(|m| contains(line, m));
    if !relevant {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_slice::<Value>(line) else {
        return Vec::new();
    };
    let p = &v["payload"];
    if let Some(ts) = v["timestamp"].as_str().and_then(parse_timestamp) {
        s.touch(ts);
    }
    match v["type"].as_str() {
        Some("session_meta") => {
            if let Some(id) = p["id"].as_str().or(p["session_id"].as_str()) {
                s.id = id.to_string();
            }
            if let Some(cwd) = p["cwd"].as_str() {
                s.cwd = PathBuf::from(cwd);
            }
            if let Some(b) = p["git"]["branch"].as_str() {
                s.branch = b.to_string();
            }
            Vec::new()
        }
        Some("turn_context") => {
            if let Some(m) = p["model"].as_str() {
                s.model = m.to_string();
            }
            Vec::new()
        }
        Some("event_msg") => {
            let Some(body) = p["message"].as_str() else {
                return Vec::new();
            };
            match p["type"].as_str() {
                Some("user_message") => {
                    let Some(prompt) = text::clean_prompt(body) else {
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
                Some("agent_message") => match text::clean_reply(body) {
                    Some(reply) => {
                        s.replies += 1;
                        vec![Message {
                            role: Role::Reply,
                            text: reply,
                        }]
                    }
                    None => Vec::new(),
                },
                _ => Vec::new(),
            }
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_rollout() {
        let mut s = Session {
            agent: "codex".into(),
            ..Default::default()
        };
        let mut m = Vec::new();
        for l in [
            r#"{"timestamp":"2026-11-30T10:00:00Z","type":"session_meta","payload":{"id":"abc","cwd":"/p","git":{"branch":"main"}}}"#,
            r#"{"type":"turn_context","payload":{"model":"gpt-x"}}"#,
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"text":"contexto interno"}]}}"#,
            r#"{"timestamp":"2026-11-30T10:00:09Z","type":"event_msg","payload":{"type":"user_message","message":"arregla el build"}}"#,
            r#"{"type":"event_msg","payload":{"type":"agent_message","message":"hecho"}}"#,
            r#"{"type":"event_msg","payload":{"type":"token_count"}}"#,
        ] {
            m.extend(apply(&mut s, l.as_bytes()));
        }
        assert_eq!(
            (s.id.as_str(), s.branch.as_str(), s.model.as_str()),
            ("abc", "main", "gpt-x")
        );
        assert_eq!((s.prompts, s.replies, m.len()), (1, 1, 2));
        assert_eq!(s.label(), "arregla el build");
    }
}
