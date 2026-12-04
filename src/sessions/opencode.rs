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
    if crate::usage::opencode::is_v2(&conn)? {
        return read_v2(&conn, since);
    }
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
        let mut s = new_session(r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?);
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
                    add_prompt(&mut s, &mut messages, prompt);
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

/// OpenCode 2: cada mensaje lleva su texto dentro, sin tabla de partes. La
/// sesión cuenta como cambiada si cambió ella o alguno de sus mensajes.
fn read_v2(conn: &Connection, since: i64) -> Result<(Vec<Conversation>, i64)> {
    let mut sessions = conn.prepare(
        "SELECT id, directory, COALESCE(title,''), time_created, updated FROM (
           SELECT s.*, MAX(s.time_updated, COALESCE(
             (SELECT MAX(m.time_updated) FROM session_message m WHERE m.session_id = s.id), 0
           )) AS updated FROM session_v2 s WHERE s.parent_id IS NULL
         ) WHERE updated > ?1 ORDER BY updated",
    )?;
    let mut entries = conn.prepare(
        "SELECT type, data FROM session_message
         WHERE session_id = ?1 AND type IN ('user','assistant') ORDER BY seq",
    )?;
    let mut latest = since;
    let mut out = Vec::new();
    let mut rows = sessions.query([since])?;
    while let Some(r) = rows.next()? {
        let mut s = new_session(r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?);
        latest = latest.max(s.updated_ms);
        let mut messages = Vec::new();
        let mut found = entries.query([&s.id])?;
        while let Some(e) = found.next()? {
            let Ok(data) = serde_json::from_str::<Value>(&e.get::<_, String>(1)?) else {
                continue;
            };
            if e.get::<_, String>(0)? == "user" {
                let prompt = data["text"].as_str().and_then(text::clean_prompt);
                if let Some(prompt) = prompt {
                    add_prompt(&mut s, &mut messages, prompt);
                }
                continue;
            }
            for part in data["content"].as_array().into_iter().flatten() {
                if part["type"] != "text" {
                    continue;
                }
                if let Some(reply) = part["text"].as_str().and_then(text::clean_reply) {
                    s.replies += 1;
                    if let Some(model) = data["model"]["id"].as_str() {
                        s.model = model.to_string();
                    }
                    messages.push(Message {
                        role: Role::Reply,
                        text: reply,
                    });
                }
            }
        }
        out.push((s, messages));
    }
    Ok((out, latest))
}

fn new_session(id: String, cwd: String, title: String, started: i64, updated: i64) -> Session {
    Session {
        agent: "opencode".into(),
        id,
        cwd: PathBuf::from(cwd),
        // OpenCode pone un título provisional hasta que genera uno.
        title: if title.starts_with("New session") {
            String::new()
        } else {
            title
        },
        started_ms: started,
        updated_ms: updated,
        ..Default::default()
    }
}

fn add_prompt(s: &mut Session, messages: &mut Vec<Message>, prompt: String) {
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

    #[test]
    fn reads_opencode_2_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("o.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                r#"CREATE TABLE session_v2(id TEXT, parent_id TEXT, directory TEXT, title TEXT, time_created INT, time_updated INT);
                CREATE TABLE session_message(id TEXT, session_id TEXT, type TEXT, seq INT, time_created INT, time_updated INT, data TEXT);
                INSERT INTO session_v2 VALUES('s1',NULL,'/p','Arreglar el login',5,10),('s2','s1','/p','hija',5,11);
                INSERT INTO session_message VALUES
                  ('m1','s1','user',1,6,6,'{"text":"hola"}'),
                  ('m2','s1','system',2,7,7,'{"text":"herramientas cambiadas"}'),
                  ('m3','s1','assistant',3,8,9,'{"model":{"id":"k2"},"content":[{"type":"reasoning","text":"pienso"},{"type":"text","text":"respuesta"},{"type":"tool","name":"read"}]}');"#,
            )
            .unwrap();
        let (found, latest) = read_since(&path, 0).unwrap();
        assert_eq!((found.len(), latest), (1, 10));
        let (s, m) = &found[0];
        assert_eq!((s.prompts, s.replies, s.model.as_str()), (1, 1, "k2"));
        assert_eq!((s.label().as_ref(), m.len()), ("Arreglar el login", 2));
        assert!(read_since(&path, 10).unwrap().0.is_empty());

        // Un mensaje nuevo vuelve a traer la sesión aunque ella no cambie.
        Connection::open(&path)
            .unwrap()
            .execute(
                "INSERT INTO session_message VALUES('m4','s1','user',4,20,20,'{\"text\":\"otra\"}')",
                [],
            )
            .unwrap();
        let (found, latest) = read_since(&path, 10).unwrap();
        assert_eq!((found.len(), latest, found[0].0.prompts), (1, 20, 2));
    }
}
