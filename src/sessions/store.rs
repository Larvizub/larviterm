//! Índice de sesiones con búsqueda de texto completo (SQLite FTS5).
//!
//! A diferencia del índice de uso, este sí guarda texto de las conversaciones:
//! vive en su propio archivo, legible solo por el usuario, y se puede borrar.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};

use super::text::headline;

/// Marcas que rodean las palabras encontradas en un fragmento.
pub const MARK_OPEN: char = '\u{1}';
pub const MARK_CLOSE: char = '\u{2}';

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS files(
  path TEXT PRIMARY KEY, size INTEGER NOT NULL, mtime_ns INTEGER NOT NULL,
  offset INTEGER NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS sessions(
  key TEXT PRIMARY KEY, agent TEXT NOT NULL, id TEXT NOT NULL, cwd TEXT NOT NULL,
  branch TEXT NOT NULL, title TEXT NOT NULL, custom_title TEXT NOT NULL,
  first_prompt TEXT NOT NULL, last_prompt TEXT NOT NULL, model TEXT NOT NULL,
  started INTEGER NOT NULL, updated INTEGER NOT NULL,
  prompts INTEGER NOT NULL, replies INTEGER NOT NULL, meta_row INTEGER) WITHOUT ROWID;
CREATE VIRTUAL TABLE IF NOT EXISTS messages USING fts5(
  text, session UNINDEXED, role UNINDEXED,
  tokenize = 'unicode61 remove_diacritics 2', prefix = '2 3');
";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Session {
    pub agent: String,
    pub id: String,
    pub cwd: PathBuf,
    pub branch: String,
    /// Título que puso el agente.
    pub title: String,
    /// Título que puso la persona.
    pub custom_title: String,
    pub first_prompt: String,
    pub last_prompt: String,
    pub model: String,
    pub started_ms: i64,
    pub updated_ms: i64,
    pub prompts: u32,
    pub replies: u32,
}

impl Session {
    pub fn key(&self) -> String {
        format!("{}:{}", self.agent, self.id)
    }

    /// El mejor nombre disponible.
    pub fn label(&self) -> String {
        for t in [&self.custom_title, &self.title] {
            if !t.trim().is_empty() {
                return headline(t);
            }
        }
        let from_prompt = headline(&self.first_prompt);
        if from_prompt.is_empty() {
            "Sesión sin título".into()
        } else {
            from_prompt
        }
    }

    /// Amplía el intervalo con un instante visto.
    pub fn touch(&mut self, ts_ms: i64) {
        if ts_ms <= 0 {
            return;
        }
        if self.started_ms == 0 || ts_ms < self.started_ms {
            self.started_ms = ts_ms;
        }
        self.updated_ms = self.updated_ms.max(ts_ms);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Prompt,
    Reply,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub role: Role,
    pub text: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FileState {
    pub size: u64,
    pub mtime_ns: i64,
    pub offset: u64,
}

pub struct Store {
    pub conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Contiene texto de conversaciones: se crea ya con permisos cerrados.
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(path)?;
        }
        Self::init(Connection::open(path)?)
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self::init(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn })
    }

    pub fn meta(&self, key: &str) -> Option<String> {
        self.conn
            .query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    pub fn file_state(&self, path: &str) -> Option<FileState> {
        self.conn
            .query_row(
                "SELECT size, mtime_ns, offset FROM files WHERE path=?1",
                [path],
                |r| {
                    Ok(FileState {
                        size: r.get(0)?,
                        mtime_ns: r.get(1)?,
                        offset: r.get(2)?,
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
    }

    pub fn set_file_state(&self, path: &str, s: &FileState) -> Result<()> {
        self.conn.execute(
            "INSERT INTO files VALUES(?1,?2,?3,?4) ON CONFLICT(path) DO UPDATE SET
             size=excluded.size, mtime_ns=excluded.mtime_ns, offset=excluded.offset",
            params![path, s.size, s.mtime_ns, s.offset],
        )?;
        Ok(())
    }

    /// Archivos indexados que ya no existen: su sesión se borró.
    pub fn known_files(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached("SELECT path FROM files")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn forget_file(&self, path: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM files WHERE path=?1", [path])?;
        Ok(())
    }

    fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Session> {
        Ok(Session {
            agent: r.get(0)?,
            id: r.get(1)?,
            cwd: PathBuf::from(r.get::<_, String>(2)?),
            branch: r.get(3)?,
            title: r.get(4)?,
            custom_title: r.get(5)?,
            first_prompt: r.get(6)?,
            last_prompt: r.get(7)?,
            model: r.get(8)?,
            started_ms: r.get(9)?,
            updated_ms: r.get(10)?,
            prompts: r.get(11)?,
            replies: r.get(12)?,
        })
    }

    pub fn session(&self, key: &str) -> Option<Session> {
        self.conn
            .query_row(
                "SELECT agent,id,cwd,branch,title,custom_title,first_prompt,last_prompt,model,
                        started,updated,prompts,replies FROM sessions WHERE key=?1",
                [key],
                Self::row,
            )
            .optional()
            .ok()
            .flatten()
    }

    /// Sesiones con al menos un mensaje de la persona, de la más reciente a la
    /// más antigua.
    pub fn all(&self) -> Result<Vec<Session>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT agent,id,cwd,branch,title,custom_title,first_prompt,last_prompt,model,
                    started,updated,prompts,replies FROM sessions
             WHERE prompts>0 ORDER BY updated DESC, key",
        )?;
        let rows = stmt.query_map([], Self::row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Guarda la sesión y añade los mensajes nuevos al índice.
    pub fn save(&self, s: &Session, messages: &[Message]) -> Result<()> {
        let key = s.key();
        {
            let mut insert = self
                .conn
                .prepare_cached("INSERT INTO messages(text, session, role) VALUES(?1,?2,?3)")?;
            for m in messages {
                let role = match m.role {
                    Role::Prompt => "p",
                    Role::Reply => "r",
                };
                insert.execute(params![m.text, key, role])?;
            }
        }
        // El título, la carpeta y la rama también se buscan.
        let project = s.cwd.file_name().map(|n| n.to_string_lossy().into_owned());
        let summary = format!(
            "{} {} {} {}",
            s.custom_title,
            s.title,
            project.unwrap_or_default(),
            s.branch
        );
        let meta_row: Option<i64> = self
            .conn
            .query_row("SELECT meta_row FROM sessions WHERE key=?1", [&key], |r| {
                r.get(0)
            })
            .optional()?
            .flatten();
        let meta_row = match meta_row {
            Some(row) => {
                self.conn
                    .prepare_cached("UPDATE messages SET text=?1 WHERE rowid=?2")?
                    .execute(params![summary, row])?;
                row
            }
            None => {
                self.conn
                    .prepare_cached("INSERT INTO messages(text, session, role) VALUES(?1,?2,'t')")?
                    .execute(params![summary, key])?;
                self.conn.last_insert_rowid()
            }
        };
        self.conn
            .prepare_cached(
                "INSERT INTO sessions VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)
                 ON CONFLICT(key) DO UPDATE SET cwd=excluded.cwd, branch=excluded.branch,
                   title=excluded.title, custom_title=excluded.custom_title,
                   first_prompt=excluded.first_prompt, last_prompt=excluded.last_prompt,
                   model=excluded.model, started=excluded.started, updated=excluded.updated,
                   prompts=excluded.prompts, replies=excluded.replies, meta_row=excluded.meta_row",
            )?
            .execute(params![
                key,
                s.agent,
                s.id,
                s.cwd.to_string_lossy(),
                s.branch,
                s.title,
                s.custom_title,
                s.first_prompt,
                s.last_prompt,
                s.model,
                s.started_ms,
                s.updated_ms,
                s.prompts,
                s.replies,
                meta_row
            ])?;
        Ok(())
    }

    pub fn delete(&self, key: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM messages WHERE session=?1", [key])?;
        self.conn
            .execute("DELETE FROM sessions WHERE key=?1", [key])?;
        Ok(())
    }

    /// Claves de las sesiones que contienen todas las palabras (en cualquier
    /// mensaje), cada una con el mejor fragmento.
    pub fn search(&self, query: &str) -> Result<HashMap<String, String>> {
        let words = words(query);
        if words.is_empty() {
            return Ok(HashMap::new());
        }
        let mut matching: Option<HashSet<String>> = None;
        for w in &words {
            let mut stmt = self
                .conn
                .prepare_cached("SELECT DISTINCT session FROM messages WHERE messages MATCH ?1")?;
            let found: HashSet<String> = stmt
                .query_map([w], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            matching = Some(match matching {
                Some(m) => m.intersection(&found).cloned().collect(),
                None => found,
            });
        }
        let matching = matching.unwrap_or_default();
        let mut out: HashMap<String, String> = HashMap::new();
        // Mejor fragmento por sesión; los mensajes de la persona van primero.
        let mut stmt = self.conn.prepare_cached(
            "SELECT session, role, snippet(messages, 0, char(1), char(2), '…', 14)
             FROM messages WHERE messages MATCH ?1 AND role IN ('p','r')
             ORDER BY role='r', rank LIMIT 4000",
        )?;
        let any = words.join(" OR ");
        let mut rows = stmt.query([&any])?;
        while let Some(r) = rows.next()? {
            let key: String = r.get(0)?;
            if matching.contains(&key) && !out.contains_key(&key) {
                out.insert(key, r.get(2)?);
            }
        }
        // Coincidió solo el título o la carpeta: sin fragmento.
        for key in matching {
            out.entry(key).or_default();
        }
        Ok(out)
    }

    /// Tokens consumidos y contexto del último mensaje de cada sesión, tomados
    /// del índice de uso si existe.
    pub fn usage(&self, usage_db: &Path) -> HashMap<String, (u64, u64)> {
        let read = || -> Result<HashMap<String, (u64, u64)>> {
            if !usage_db.exists() {
                return Ok(HashMap::new());
            }
            let conn = Connection::open_with_flags(
                usage_db,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                    | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?;
            conn.busy_timeout(std::time::Duration::from_millis(500))?;
            let mut stmt = conn.prepare(
                "SELECT agent || ':' || session,
                        SUM(input+output+cache_read+cache_5m+cache_1h),
                        -- Con MAX, SQLite toma el resto de esa misma fila.
                        input+cache_read+cache_5m+cache_1h,
                        MAX(CASE WHEN side=0 THEN ts ELSE 0 END)
                 FROM events WHERE session<>'' GROUP BY agent, session",
            )?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?))))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        };
        read().unwrap_or_default()
    }
}

/// Convierte lo escrito en términos de FTS5: cada palabra entre comillas (así
/// ningún carácter se interpreta como operador) y por prefijo.
fn words(query: &str) -> Vec<String> {
    query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{w}\"*"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, updated: i64) -> Session {
        Session {
            agent: "claude".into(),
            id: id.into(),
            cwd: "/proyectos/tienda-online".into(),
            branch: "feat/pagos".into(),
            title: "Arreglar el inicio de sesión".into(),
            first_prompt: "el login falla".into(),
            started_ms: 1,
            updated_ms: updated,
            prompts: 1,
            ..Default::default()
        }
    }

    fn msg(role: Role, text: &str) -> Message {
        Message {
            role,
            text: text.into(),
        }
    }

    fn found(s: &Store, q: &str) -> Vec<String> {
        let mut k: Vec<String> = s.search(q).unwrap().into_keys().collect();
        k.sort();
        k
    }

    #[test]
    fn search_ignores_accents_case_and_allows_prefixes() {
        let s = Store::in_memory();
        s.save(
            &session("a", 10),
            &[
                msg(Role::Prompt, "La Sesión caducó en Producción"),
                msg(Role::Reply, "Corregí el token"),
            ],
        )
        .unwrap();
        s.save(&session("b", 20), &[msg(Role::Prompt, "otra cosa")])
            .unwrap();
        for q in ["produccion", "CADUCO", "prod", "caducó producc"] {
            assert_eq!(found(&s, q), vec!["claude:a"], "{q}");
        }
        // Las palabras pueden estar en mensajes distintos de la sesión.
        assert_eq!(found(&s, "token caduco"), vec!["claude:a"]);
        assert!(found(&s, "token cosa").is_empty());
    }

    #[test]
    fn title_folder_and_branch_are_searchable() {
        let s = Store::in_memory();
        s.save(&session("a", 10), &[msg(Role::Prompt, "x")])
            .unwrap();
        for q in ["inicio", "tienda", "pagos", "feat/pagos"] {
            assert_eq!(found(&s, q), vec!["claude:a"], "{q}");
        }
        let mut renamed = session("a", 11);
        renamed.title = "Otro tema".into();
        s.save(&renamed, &[]).unwrap();
        assert!(found(&s, "inicio").is_empty(), "el título viejo se olvida");
        assert_eq!(found(&s, "tema"), vec!["claude:a"]);
    }

    #[test]
    fn snippets_mark_the_match_and_prefer_prompts() {
        let s = Store::in_memory();
        s.save(
            &session("a", 10),
            &[
                msg(Role::Reply, "pago pago pago pago"),
                msg(Role::Prompt, "revisa el pago de ayer"),
            ],
        )
        .unwrap();
        let snippet = &s.search("pago").unwrap()["claude:a"];
        assert_eq!(snippet, "revisa el \u{1}pago\u{2} de ayer");
    }

    #[test]
    fn hostile_queries_are_harmless() {
        let s = Store::in_memory();
        s.save(&session("a", 10), &[msg(Role::Prompt, "x")])
            .unwrap();
        for q in [
            "\"",
            "AND",
            "a OR",
            "NEAR(",
            "*",
            "text:x",
            "'; DROP TABLE sessions; --",
            "^",
        ] {
            assert!(s.search(q).is_ok(), "{q}");
        }
        assert_eq!(s.all().unwrap().len(), 1);
        assert!(s.search("   ").unwrap().is_empty());
    }

    #[test]
    fn listing_order_labels_and_delete() {
        let s = Store::in_memory();
        s.save(&session("a", 10), &[msg(Role::Prompt, "uno")])
            .unwrap();
        s.save(&session("b", 30), &[msg(Role::Prompt, "dos")])
            .unwrap();
        let mut empty = session("c", 99);
        empty.prompts = 0;
        s.save(&empty, &[]).unwrap();
        let ids: Vec<String> = s.all().unwrap().into_iter().map(|x| x.id).collect();
        assert_eq!(ids, vec!["b", "a"], "sin mensajes propios no se lista");
        s.delete("claude:b").unwrap();
        assert!(found(&s, "dos").is_empty());

        let mut x = session("a", 10);
        assert_eq!(x.label(), "Arreglar el inicio de sesión");
        x.custom_title = "Mi nombre".into();
        assert_eq!(x.label(), "Mi nombre");
        (x.custom_title, x.title) = Default::default();
        assert_eq!(x.label(), "el login falla");
        x.first_prompt.clear();
        assert_eq!(x.label(), "Sesión sin título");
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.db");
        Store::open(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn missing_usage_database_is_fine() {
        assert!(Store::in_memory().usage(Path::new("/no/existe")).is_empty());
    }
}
