//! Lector de las transcripciones locales de Claude Code
//! (`~/.claude/projects/**/*.jsonl`).

use std::collections::HashMap;

use serde::Deserialize;

use super::pricing::{Modifiers, Tokens};
use super::store::{ToolCall, UsageEvent};

#[derive(Deserialize)]
struct Line<'a> {
    #[serde(rename = "type")]
    kind: Option<&'a str>,
    #[serde(borrow)]
    timestamp: Option<&'a str>,
    #[serde(rename = "sessionId")]
    session_id: Option<String>,
    cwd: Option<String>,
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    uuid: Option<String>,
    #[serde(rename = "isSidechain", default)]
    sidechain: bool,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Message {
    id: Option<String>,
    model: Option<String>,
    usage: Option<Usage>,
    #[serde(default)]
    content: Content,
}

/// `content` puede ser texto o una lista de bloques; solo interesan los bloques.
#[derive(Default)]
struct Content(Vec<Block>);

impl<'de> Deserialize<'de> for Content {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Any {
            Blocks(Vec<Block>),
            Other(serde::de::IgnoredAny),
        }
        Ok(match Any::deserialize(d)? {
            Any::Blocks(b) => Content(b),
            Any::Other(_) => Content(Vec::new()),
        })
    }
}

#[derive(Deserialize)]
struct Block {
    #[serde(rename = "type")]
    kind: Option<String>,
    id: Option<String>,
    name: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Usage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_creation: Option<HashMap<String, Option<u64>>>,
    server_tool_use: Option<HashMap<String, Option<u64>>>,
    speed: Option<String>,
    inference_geo: Option<String>,
}

pub fn parse_timestamp(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|t| t.timestamp_millis())
}

/// Interpreta una línea. Devuelve el evento de uso y las herramientas invocadas.
pub fn parse_line(line: &[u8]) -> Option<(UsageEvent, Vec<ToolCall>)> {
    // Filtro barato antes de interpretar JSON: la mayoría de líneas no aplican.
    if !contains(line, b"\"assistant\"") || !contains(line, b"\"usage\"") {
        return None;
    }
    let line: Line = serde_json::from_slice(line).ok()?;
    if line.kind != Some("assistant") {
        return None;
    }
    let message = line.message?;
    let usage = message.usage?;
    let model = message.model?;
    if model.starts_with('<') {
        return None; // mensajes sintéticos, sin consumo
    }
    let ts_ms = parse_timestamp(line.timestamp?)?;
    let id = message.id.or(line.request_id).or(line.uuid)?;

    let total_write = usage.cache_creation_input_tokens.unwrap_or(0);
    let write_1h = usage
        .cache_creation
        .as_ref()
        .and_then(|c| c.get("ephemeral_1h_input_tokens").copied().flatten())
        .unwrap_or(0)
        .min(total_write);
    let searches = usage
        .server_tool_use
        .as_ref()
        .and_then(|s| s.get("web_search_requests").copied().flatten())
        .unwrap_or(0);

    let tools = message
        .content
        .0
        .into_iter()
        .filter(|b| b.kind.as_deref() == Some("tool_use"))
        .filter_map(|b| {
            Some(ToolCall {
                id: b.id?,
                agent: "claude",
                name: b.name?,
                ts_ms,
            })
        })
        .collect();

    Some((
        UsageEvent {
            id: format!("claude:{id}"),
            agent: "claude",
            session: line.session_id.unwrap_or_default(),
            model: super::pricing::normalize_model(&model).to_string(),
            project: line.cwd.unwrap_or_default(),
            ts_ms,
            tokens: Tokens {
                input: usage.input_tokens.unwrap_or(0),
                output: usage.output_tokens.unwrap_or(0),
                cache_read: usage.cache_read_input_tokens.unwrap_or(0),
                cache_write_5m: total_write - write_1h,
                cache_write_1h: write_1h,
            },
            modifiers: Modifiers {
                fast: usage.speed.as_deref() == Some("fast"),
                us_only: usage.inference_geo.as_deref() == Some("us"),
                web_searches: searches,
            },
            sidechain: line.sidechain,
            recorded_cost: None,
        },
        tools,
    ))
}

pub fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    memchr::memmem::find(haystack, needle).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = r#"{"type":"assistant","timestamp":"2026-11-30T20:11:36.261Z","sessionId":"s1","cwd":"/Users/x/p","requestId":"r1","uuid":"u1","message":{"id":"msg_1","model":"claude-opus-5-5","content":[{"type":"text","text":"hola"},{"type":"tool_use","id":"t1","name":"Bash","input":{"a":[1]}}],"usage":{"input_tokens":2,"cache_creation_input_tokens":1026,"cache_read_input_tokens":96633,"output_tokens":2226,"server_tool_use":{"web_search_requests":1,"web_fetch_requests":0},"cache_creation":{"ephemeral_1h_input_tokens":26,"ephemeral_5m_input_tokens":1000},"speed":"standard","inference_geo":"global","iterations":[{"input_tokens":2}]}}}"#;

    #[test]
    fn parses_usage_and_tools() {
        let (e, tools) = parse_line(LINE.as_bytes()).unwrap();
        assert_eq!(e.id, "claude:msg_1");
        assert_eq!(e.project, "/Users/x/p");
        assert_eq!(e.tokens.cache_write_5m, 1000);
        assert_eq!(e.tokens.cache_write_1h, 26);
        assert_eq!(e.tokens.total(), 2 + 1026 + 96633 + 2226);
        assert_eq!(e.modifiers.web_searches, 1);
        assert!(!e.modifiers.fast);
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "Bash");
    }

    #[test]
    fn ignores_everything_else() {
        assert!(
            parse_line(br#"{"type":"user","message":{"content":"assistant usage"}}"#).is_none()
        );
        assert!(
            parse_line(br#"{"type":"user","message":{"content":"\"assistant\" \"usage\""}}"#)
                .is_none()
        );
        assert!(parse_line(b"no es json \"assistant\" \"usage\"").is_none());
        let synthetic = LINE.replace("claude-opus-5-5", "<synthetic>");
        assert!(parse_line(synthetic.as_bytes()).is_none());
    }

    #[test]
    fn tolerates_text_content_and_null_fields() {
        let line = LINE
            .replace(
                r#"[{"type":"text","text":"hola"},{"type":"tool_use","id":"t1","name":"Bash","input":{"a":[1]}}]"#,
                r#""solo texto""#,
            )
            .replace(r#""speed":"standard""#, r#""speed":null"#)
            .replace(r#""web_search_requests":1"#, r#""web_search_requests":null"#);
        let (e, tools) = parse_line(line.as_bytes()).unwrap();
        assert_eq!(e.tokens.output, 2226);
        assert!(tools.is_empty());
    }
}
