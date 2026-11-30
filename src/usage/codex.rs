//! Lector de sesiones locales de Codex CLI
//! (`~/.codex/sessions/**/rollout-*.jsonl`).
//!
//! Codex emite `token_count` con totales acumulados y puede repetirlos, así que
//! se calcula la diferencia con el último total visto en ese archivo.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::claude::{contains, parse_timestamp};
use super::pricing::{Modifiers, Tokens};
use super::store::UsageEvent;

/// Estado que debe sobrevivir entre lecturas incrementales del mismo archivo.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CodexState {
    session: String,
    cwd: String,
    model: String,
    input: u64,
    cached: u64,
    output: u64,
    count: u64,
}

impl CodexState {
    pub fn parse_line(&mut self, line: &[u8]) -> Option<UsageEvent> {
        let interesting = contains(line, b"\"session_meta\"")
            || contains(line, b"\"turn_context\"")
            || contains(line, b"\"token_count\"");
        if !interesting {
            return None;
        }
        let v: Value = serde_json::from_slice(line).ok()?;
        let payload = v.get("payload")?;
        let text = |key: &str| payload.get(key).and_then(Value::as_str).map(str::to_string);
        match v.get("type").and_then(Value::as_str)? {
            "session_meta" => {
                if let Some(id) = text("id").or_else(|| text("session_id")) {
                    self.session = id;
                }
                if let Some(cwd) = text("cwd") {
                    self.cwd = cwd;
                }
                None
            }
            "turn_context" => {
                if let Some(model) = text("model") {
                    self.model = model;
                }
                if let Some(cwd) = text("cwd") {
                    self.cwd = cwd;
                }
                None
            }
            "event_msg" if text("type").as_deref() == Some("token_count") => {
                let total = payload.get("info")?.get("total_token_usage")?;
                let n = |key: &str| total.get(key).and_then(Value::as_u64).unwrap_or(0);
                let (input, cached, output) = (
                    n("input_tokens"),
                    n("cached_input_tokens"),
                    n("output_tokens"),
                );
                // Si el contador retrocede es que se reinició (p. ej. al compactar).
                let reset = input < self.input || output < self.output;
                let (pi, pc, po) = if reset {
                    (0, 0, 0)
                } else {
                    (self.input, self.cached, self.output)
                };
                let (di, dc, d_out) = (input - pi, cached.saturating_sub(pc), output - po);
                (self.input, self.cached, self.output) = (input, cached, output);
                if di == 0 && d_out == 0 {
                    return None;
                }
                self.count += 1;
                let dc = dc.min(di);
                Some(UsageEvent {
                    id: format!("codex:{}:{}", self.session, self.count),
                    agent: "codex",
                    session: self.session.clone(),
                    model: if self.model.is_empty() {
                        "desconocido".into()
                    } else {
                        self.model.clone()
                    },
                    project: self.cwd.clone(),
                    ts_ms: parse_timestamp(v.get("timestamp")?.as_str()?)?,
                    tokens: Tokens {
                        input: di - dc,
                        output: d_out,
                        cache_read: dc,
                        ..Default::default()
                    },
                    modifiers: Modifiers::default(),
                    sidechain: false,
                    recorded_cost: None,
                })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(input: u64, cached: u64, output: u64) -> String {
        format!(
            r#"{{"timestamp":"2026-11-30T10:00:00Z","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{input},"cached_input_tokens":{cached},"output_tokens":{output}}}}}}}}}"#
        )
    }

    #[test]
    fn uses_deltas_and_skips_repeats() {
        let mut s = CodexState::default();
        s.parse_line(br#"{"type":"session_meta","payload":{"id":"abc","cwd":"/p"}}"#);
        s.parse_line(br#"{"type":"turn_context","payload":{"model":"gpt-x","cwd":"/q"}}"#);
        let a = s.parse_line(count(100, 40, 10).as_bytes()).unwrap();
        assert_eq!(
            (a.tokens.input, a.tokens.cache_read, a.tokens.output),
            (60, 40, 10)
        );
        assert_eq!((a.model.as_str(), a.project.as_str()), ("gpt-x", "/q"));
        assert!(s.parse_line(count(100, 40, 10).as_bytes()).is_none());
        let b = s.parse_line(count(150, 80, 15).as_bytes()).unwrap();
        assert_eq!(
            (b.tokens.input, b.tokens.cache_read, b.tokens.output),
            (10, 40, 5)
        );
        assert_ne!(a.id, b.id);
    }

    #[test]
    fn handles_counter_reset_and_null_info() {
        let mut s = CodexState::default();
        s.parse_line(count(100, 0, 10).as_bytes());
        let e = s.parse_line(count(20, 5, 3).as_bytes()).unwrap();
        assert_eq!(
            (e.tokens.input, e.tokens.cache_read, e.tokens.output),
            (15, 5, 3)
        );
        let null = br#"{"timestamp":"2026-11-30T10:00:00Z","type":"event_msg","payload":{"type":"token_count","info":null}}"#;
        assert!(s.parse_line(null).is_none());
    }

    #[test]
    fn state_roundtrips() {
        let mut s = CodexState::default();
        s.parse_line(count(100, 40, 10).as_bytes());
        let back: CodexState = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(s, back);
    }
}
