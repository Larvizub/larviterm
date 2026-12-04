//! Lector de la base de datos local de OpenCode (solo lectura).
//!
//! OpenCode 2 guarda los mensajes en `session_message` y las sesiones en
//! `session_v2`, con lo anterior ya migrado y con los mismos identificadores.
//! Las versiones anteriores usaban `message` y `session`.

use std::path::Path;

use anyhow::Result;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use super::pricing::{Modifiers, Tokens};
use super::store::UsageEvent;

/// Lee los mensajes modificados desde `since_ms`. Devuelve los eventos y la
/// marca de tiempo más reciente vista.
pub fn read_since(db: &Path, since_ms: i64) -> Result<(Vec<UsageEvent>, i64)> {
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(std::time::Duration::from_millis(500))?;
    let v2 = is_v2(&conn)?;
    let mut stmt = conn.prepare(if v2 {
        "SELECT m.id, m.session_id, m.time_created, m.time_updated, m.data, COALESCE(s.directory,'')
         FROM session_message m LEFT JOIN session_v2 s ON s.id = m.session_id
         WHERE m.type = 'assistant' AND m.time_updated >= ?1 ORDER BY m.time_updated"
    } else {
        "SELECT m.id, m.session_id, m.time_created, m.time_updated, m.data, COALESCE(s.directory,'')
         FROM message m LEFT JOIN session s ON s.id = m.session_id
         WHERE m.time_updated >= ?1 ORDER BY m.time_updated"
    })?;
    let mut rows = stmt.query([since_ms])?;
    let mut events = Vec::new();
    let mut latest = since_ms;
    while let Some(r) = rows.next()? {
        let updated: i64 = r.get(3)?;
        latest = latest.max(updated);
        let data: String = r.get(4)?;
        let id: String = r.get(0)?;
        let session: String = r.get(1)?;
        if let Some(e) = parse_message(&id, &session, r.get(2)?, &r.get::<_, String>(5)?, &data) {
            events.push(e);
        }
    }
    Ok((events, latest))
}

/// Si la base es de OpenCode 2.
pub fn is_v2(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='session_message')",
        [],
        |r| r.get(0),
    )?)
}

fn parse_message(
    id: &str,
    session: &str,
    created: i64,
    directory: &str,
    data: &str,
) -> Option<UsageEvent> {
    let v: Value = serde_json::from_str(data).ok()?;
    // En OpenCode 2 el tipo va en su columna y ya viene filtrado.
    if v.get("role").is_some_and(|r| r != "assistant") {
        return None;
    }
    let tokens = v.get("tokens")?;
    let n = |value: Option<&Value>| value.and_then(Value::as_f64).unwrap_or(0.0).max(0.0) as u64;
    let cache = tokens.get("cache");
    let tokens = Tokens {
        input: n(tokens.get("input")),
        // OpenCode separa el razonamiento; se factura como salida.
        output: n(tokens.get("output")) + n(tokens.get("reasoning")),
        cache_read: n(cache.and_then(|c| c.get("read"))),
        cache_write_5m: n(cache.and_then(|c| c.get("write"))),
        cache_write_1h: 0,
    };
    if tokens == Tokens::default() {
        return None;
    }
    Some(UsageEvent {
        id: format!("opencode:{id}"),
        agent: "opencode",
        session: session.to_string(),
        model: v
            .get("modelID")
            .or_else(|| v.get("model")?.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("desconocido")
            .to_string(),
        project: directory.to_string(),
        ts_ms: created,
        tokens,
        modifiers: Modifiers::default(),
        sidechain: false,
        // 0 es un valor legítimo: planes de suscripción y modelos locales.
        recorded_cost: Some(v.get("cost").and_then(Value::as_f64).unwrap_or(0.0)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opencode.db");
        let c = Connection::open(&path).unwrap();
        c.execute_batch(
            r#"CREATE TABLE session(id TEXT PRIMARY KEY, directory TEXT NOT NULL);
               CREATE TABLE message(id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, time_updated INTEGER, data TEXT);
               INSERT INTO session VALUES('s','/proj');
               INSERT INTO message VALUES('m1','s',100,110,'{"role":"user"}');
               INSERT INTO message VALUES('m2','s',200,210,'{"role":"assistant","modelID":"k2","cost":0.5,"tokens":{"input":5,"output":7,"reasoning":3,"cache":{"read":11,"write":2}}}');
               INSERT INTO message VALUES('m3','s',300,310,'{"role":"assistant","modelID":"k2","cost":0,"tokens":{"input":0,"output":0,"reasoning":0,"cache":{"read":0,"write":0}}}');"#,
        )
        .unwrap();
        (dir, path)
    }

    #[test]
    fn reads_assistant_messages_incrementally() {
        let (_dir, path) = fixture();
        let (events, latest) = read_since(&path, 0).unwrap();
        assert_eq!(latest, 310);
        assert_eq!(events.len(), 1);
        let e = &events[0];
        assert_eq!((e.project.as_str(), e.model.as_str()), ("/proj", "k2"));
        assert_eq!(e.tokens.output, 10);
        assert_eq!(e.recorded_cost, Some(0.5));
        assert!(read_since(&path, 311).unwrap().0.is_empty());
    }

    #[test]
    fn reads_opencode_2() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opencode.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                r#"CREATE TABLE session_v2(id TEXT PRIMARY KEY, directory TEXT NOT NULL);
                   CREATE TABLE session_message(id TEXT PRIMARY KEY, session_id TEXT, type TEXT, seq INT, time_created INTEGER, time_updated INTEGER, data TEXT);
                   INSERT INTO session_v2 VALUES('ses_1','/proj');
                   INSERT INTO session_message VALUES('msg_1','ses_1','user',1,100,100,'{"text":"hola","time":{"created":100}}');
                   INSERT INTO session_message VALUES('msg_2','ses_1','assistant',2,200,250,'{"agent":"build","model":{"providerID":"kimi","id":"kimi-for-coding"},"content":[],"cost":0,"tokens":{"input":5,"output":7,"reasoning":3,"cache":{"read":11,"write":2}}}');
                   INSERT INTO session_message VALUES('msg_3','ses_1','system',3,300,300,'{"text":"herramientas"}');"#,
            )
            .unwrap();
        let (events, latest) = read_since(&path, 0).unwrap();
        assert_eq!((events.len(), latest), (1, 250));
        let e = &events[0];
        assert_eq!(
            (
                e.id.as_str(),
                e.session.as_str(),
                e.project.as_str(),
                e.model.as_str()
            ),
            ("opencode:msg_2", "ses_1", "/proj", "kimi-for-coding")
        );
        assert_eq!((e.tokens.output, e.tokens.cache_read), (10, 11));
        assert!(read_since(&path, 251).unwrap().0.is_empty());
    }

    #[test]
    fn missing_database_is_an_error_not_a_panic() {
        assert!(read_since(Path::new("/no/existe.db"), 0).is_err());
    }
}
