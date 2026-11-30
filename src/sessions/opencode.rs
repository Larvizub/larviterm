//! Sesiones de OpenCode (base de datos, solo lectura).

use std::path::{Path, PathBuf};

use anyhow::Result;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use super::store::{Message, Role, Session};
use super::text;

type Conversation = (Session, Vec<Message>);

/// Sesiones principales cambiadas desde `since`, con todos sus mensajes, y la
/// marca de tiempo más reciente vista.
pub fn read_since(db: &Path, since: i64) -> Result<(Vec<Conversation>, i64)> {
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(std::time::Duration::from_millis(500))?;
    let mut sessions = conn.prepare(
        "SELECT id, directory, title, time_created, time_updated FROM session
         WHERE parent_id IS NULL AND time_updated > ?1 ORDER BY time_updated",
    )?;
    let mut parts = conn.prepare(
        "SELECT m.data, p.data FROM part p JOIN message m ON m.id = p.message_id
         WHERE p.session_id = ?1 AND p.data LIKE '%\"text\"%' ORDER BY p.time_created, p.id",
    )?;
    let mut latest = since;
    let mut out = Vec::new();
    let mut rows = sessions.query([since])?;
    while let Some(r) = rows.next()? {
        let title: String = r.get(2)?;
        let mut s = Session {
            agent: "opencode".into(),
            id: r.get(0)?,
            cwd: PathBuf::from(r.get::<_, String>(1)?),
            // OpenCode pone un título provisional hasta que genera uno.
            title: if title.starts_with("New session") {
                String::new()
            } else {
                title
            },
            started_ms: r.get(3)?,
            updated_ms: r.get(4)?,
            ..Default::default()
        };
        latest = latest.max(s.updated_ms);
        let mut messages = Vec::new();
        let mut texts = parts.query([&s.id])?;
        while let Some(p) = texts.next()? {
            let (Ok(m), Ok(part)) = (
                serde_json::from_str::<Value>(&p.get::<_, String>(0)?),
                serde_json::from_str::<Value>(&p.get::<_, String>(1)?),
            ) else {
                continue;
            };
            if part["type"] != "text" || part["synthetic"] == true {
                continue;
            }
            let body = part["text"].as_str().unwrap_or_default();
            if m["role"] == "user" {
                if let Some(prompt) = text::clean_prompt(body) {
                    s.prompts += 1;
                    if s.first_prompt.is_empty() {
                        s.first_prompt = prompt.clone();
                    }
                    s.last_prompt = prompt.clone();
                    messages.push(Message {
                        role: Role::Prompt,
                        text: prompt,
                    });
                }
            } else if let Some(reply) = text::clean_reply(body) {
                s.replies += 1;
                if let Some(model) = m["modelID"].as_str() {
                    s.model = model.to_string();
                }
                messages.push(Message {
                    role: Role::Reply,
                    text: reply,
                });
            }
        }
        out.push((s, messages));
    }
    Ok((out, latest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_main_sessions_incrementally() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("o.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                r#"CREATE TABLE session(id TEXT, parent_id TEXT, directory TEXT, title TEXT, time_created INT, time_updated INT);
                CREATE TABLE message(id TEXT, session_id TEXT, data TEXT);
                CREATE TABLE part(id TEXT, message_id TEXT, session_id TEXT, time_created INT, data TEXT);
                INSERT INTO session VALUES('s1',NULL,'/p','New session - 2026',5,10),('s2','s1','/p','hija',5,11);
                INSERT INTO message VALUES('m1','s1','{"role":"user"}'),('m2','s1','{"role":"assistant","modelID":"k2"}');
                INSERT INTO part VALUES('p1','m1','s1',1,'{"type":"text","text":"hola"}'),
                  ('p2','m1','s1',2,'{"type":"text","text":"contexto","synthetic":true}'),
                  ('p3','m2','s1',3,'{"type":"reasoning","text":"pienso"}'),
                  ('p4','m2','s1',4,'{"type":"text","text":"respuesta"}');"#,
            )
            .unwrap();
        let (found, latest) = read_since(&path, 0).unwrap();
        assert_eq!((found.len(), latest), (1, 10));
        let (s, m) = &found[0];
        assert_eq!((s.prompts, s.replies, s.model.as_str()), (1, 1, "k2"));
        assert_eq!(s.label(), "hola", "el título provisional no cuenta");
        assert_eq!(m.len(), 2);
        assert!(read_since(&path, 10).unwrap().0.is_empty());
        assert!(read_since(Path::new("/no/existe"), 0).is_err());
    }
}
