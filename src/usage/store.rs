//! Índice local de uso. Solo guarda metadatos (tokens, modelo, proyecto, hora):
//! nunca el contenido de las conversaciones.

use std::path::Path;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};

use super::pricing::{Modifiers, PriceTable, Tokens};

pub struct Store {
    pub conn: Connection,
}

/// Una respuesta de un modelo, ya normalizada entre agentes.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageEvent {
    pub id: String,
    pub agent: &'static str,
    pub session: String,
    pub model: String,
    pub project: String,
    pub ts_ms: i64,
    pub tokens: Tokens,
    pub modifiers: Modifiers,
    /// Respuesta de un subagente: no cuenta para el contexto de la sesión principal.
    pub sidechain: bool,
    /// Costo que el propio agente registró; tiene prioridad sobre el estimado.
    pub recorded_cost: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub agent: &'static str,
    pub name: String,
    pub ts_ms: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileState {
    pub size: u64,
    pub mtime_ns: i64,
    pub offset: u64,
    pub extra: String,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS files(
  path TEXT PRIMARY KEY, size INTEGER NOT NULL, mtime_ns INTEGER NOT NULL,
  offset INTEGER NOT NULL, extra TEXT NOT NULL DEFAULT '');
CREATE TABLE IF NOT EXISTS events(
  id TEXT PRIMARY KEY, agent TEXT NOT NULL, session TEXT NOT NULL, model TEXT NOT NULL,
  project TEXT NOT NULL, ts INTEGER NOT NULL,
  input INTEGER NOT NULL, output INTEGER NOT NULL, cache_read INTEGER NOT NULL,
  cache_5m INTEGER NOT NULL, cache_1h INTEGER NOT NULL,
  fast INTEGER NOT NULL, us_only INTEGER NOT NULL, searches INTEGER NOT NULL,
  side INTEGER NOT NULL, recorded_cost REAL, cost REAL) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS events_ts ON events(ts);
CREATE INDEX IF NOT EXISTS events_session ON events(session, ts);
CREATE TABLE IF NOT EXISTS tools(
  id TEXT PRIMARY KEY, agent TEXT NOT NULL, name TEXT NOT NULL, ts INTEGER NOT NULL) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS tools_ts ON tools(ts);
CREATE TABLE IF NOT EXISTS runs(
  key TEXT PRIMARY KEY, agent TEXT NOT NULL, cwd TEXT NOT NULL,
  started INTEGER NOT NULL, ended INTEGER NOT NULL, busy_ms INTEGER NOT NULL) WITHOUT ROWID;
";

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        Self::init(Connection::open(path)?)
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self::init(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        enable_wal(&conn)?;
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
                "SELECT size, mtime_ns, offset, extra FROM files WHERE path=?1",
                [path],
                |r| {
                    Ok(FileState {
                        size: r.get(0)?,
                        mtime_ns: r.get(1)?,
                        offset: r.get(2)?,
                        extra: r.get(3)?,
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
    }

    pub fn set_file_state(&self, path: &str, s: &FileState) -> Result<()> {
        self.conn.execute(
            "INSERT INTO files VALUES(?1,?2,?3,?4,?5) ON CONFLICT(path) DO UPDATE SET
             size=excluded.size, mtime_ns=excluded.mtime_ns, offset=excluded.offset, extra=excluded.extra",
            params![path, s.size, s.mtime_ns, s.offset, s.extra],
        )?;
        Ok(())
    }

    /// Inserta o completa un evento. Los agentes escriben la misma respuesta en
    /// varias líneas (y la copian al reanudar una sesión en otro archivo), así
    /// que se conserva una sola fila con el mayor recuento visto.
    pub fn upsert_event(&self, e: &UsageEvent, prices: &PriceTable) -> Result<()> {
        let cost = e
            .recorded_cost
            .or_else(|| prices.cost(&e.model, &e.tokens, &e.modifiers));
        let t = &e.tokens;
        self.conn
            .prepare_cached(
                "INSERT INTO events VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)
                 ON CONFLICT(id) DO UPDATE SET
                   input=excluded.input, output=excluded.output, cache_read=excluded.cache_read,
                   cache_5m=excluded.cache_5m, cache_1h=excluded.cache_1h, fast=excluded.fast,
                   us_only=excluded.us_only, searches=excluded.searches,
                   recorded_cost=excluded.recorded_cost, cost=excluded.cost
                 WHERE excluded.output > events.output
                    OR excluded.recorded_cost IS NOT events.recorded_cost",
            )?
            .execute(params![
                e.id,
                e.agent,
                e.session,
                e.model,
                e.project,
                e.ts_ms,
                t.input,
                t.output,
                t.cache_read,
                t.cache_write_5m,
                t.cache_write_1h,
                e.modifiers.fast,
                e.modifiers.us_only,
                e.modifiers.web_searches,
                e.sidechain,
                e.recorded_cost,
                cost
            ])?;
        Ok(())
    }

    pub fn insert_tool(&self, t: &ToolCall) -> Result<()> {
        self.conn
            .prepare_cached("INSERT OR IGNORE INTO tools VALUES(?1,?2,?3,?4)")?
            .execute(params![t.id, t.agent, t.name, t.ts_ms])?;
        Ok(())
    }

    /// Registra (o prolonga) una ejecución de un agente observada en un panel.
    pub fn record_run(
        &self,
        key: &str,
        agent: &str,
        cwd: &str,
        started_ms: i64,
        now_ms: i64,
        busy_delta_ms: i64,
    ) -> Result<()> {
        self.conn
            .prepare_cached(
                "INSERT INTO runs VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(key) DO UPDATE SET
                 ended=excluded.ended, busy_ms=runs.busy_ms+excluded.busy_ms",
            )?
            .execute(params![key, agent, cwd, started_ms, now_ms, busy_delta_ms])?;
        Ok(())
    }

    /// Recalcula todos los costos estimados si cambió la tabla de precios.
    pub fn reprice_if_needed(&mut self, prices: &PriceTable) -> Result<bool> {
        let fingerprint = prices.fingerprint();
        if self.meta("pricing").as_deref() == Some(&fingerprint) {
            return Ok(false);
        }
        let tx = self.conn.transaction()?;
        {
            let mut read = tx.prepare(
                "SELECT id, model, input, output, cache_read, cache_5m, cache_1h, fast, us_only, searches
                 FROM events WHERE recorded_cost IS NULL",
            )?;
            let mut write = tx.prepare("UPDATE events SET cost=?2 WHERE id=?1")?;
            let mut rows = read.query([])?;
            let mut updates = Vec::new();
            while let Some(r) = rows.next()? {
                let tokens = Tokens {
                    input: r.get(2)?,
                    output: r.get(3)?,
                    cache_read: r.get(4)?,
                    cache_write_5m: r.get(5)?,
                    cache_write_1h: r.get(6)?,
                };
                let modifiers = Modifiers {
                    fast: r.get(7)?,
                    us_only: r.get(8)?,
                    web_searches: r.get(9)?,
                };
                let id: String = r.get(0)?;
                let model: String = r.get(1)?;
                updates.push((id, prices.cost(&model, &tokens, &modifiers)));
            }
            drop(rows);
            for (id, cost) in updates {
                write.execute(params![id, cost])?;
            }
        }
        tx.commit()?;
        self.set_meta("pricing", &fingerprint)?;
        Ok(true)
    }
}

/// Pasa la base a WAL. Hace falta tenerla en exclusiva y SQLite no espera por
/// ella: si otra ventana la está abriendo a la vez, se reintenta.
pub fn enable_wal(conn: &Connection) -> rusqlite::Result<()> {
    let mut tries = 0;
    loop {
        match conn.pragma_update(None, "journal_mode", "WAL") {
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::DatabaseBusy && tries < 50 =>
            {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            other => return other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::pricing::Price;
    use std::collections::BTreeMap;

    pub fn event(id: &str, output: u64) -> UsageEvent {
        UsageEvent {
            id: id.into(),
            agent: "claude",
            session: "s".into(),
            model: "claude-opus-5-5".into(),
            project: "/p".into(),
            ts_ms: 1_000,
            tokens: Tokens {
                output,
                ..Default::default()
            },
            modifiers: Modifiers::default(),
            sidechain: false,
            recorded_cost: None,
        }
    }

    fn row(s: &Store, id: &str) -> (u64, Option<f64>) {
        s.conn
            .query_row("SELECT output, cost FROM events WHERE id=?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap()
    }

    #[test]
    fn duplicates_keep_the_largest_count() {
        let s = Store::in_memory();
        let p = PriceTable::default();
        for out in [10, 50, 20] {
            s.upsert_event(&event("a", out), &p).unwrap();
        }
        assert_eq!(row(&s, "a").0, 50);
        assert!((row(&s, "a").1.unwrap() - 50.0 * 20.0 / 1e6).abs() < 1e-12);
    }

    #[test]
    fn repricing_fills_unknown_models_once() {
        let mut s = Store::in_memory();
        let mut e = event("a", 1_000_000);
        e.model = "nuevo".into();
        s.upsert_event(&e, &PriceTable::default()).unwrap();
        assert_eq!(row(&s, "a").1, None);
        let price = Price {
            input: 0.0,
            output: 3.0,
            cache_read: 0.0,
            cache_write_5m: 0.0,
            cache_write_1h: 0.0,
        };
        let table = PriceTable::new(BTreeMap::from([("nuevo".to_string(), price)]));
        assert!(s.reprice_if_needed(&table).unwrap());
        assert_eq!(row(&s, "a").1, Some(3.0));
        assert!(!s.reprice_if_needed(&table).unwrap());
    }

    #[test]
    fn recorded_cost_wins() {
        let s = Store::in_memory();
        let mut e = event("a", 1_000_000);
        e.recorded_cost = Some(0.25);
        s.upsert_event(&e, &PriceTable::default()).unwrap();
        assert_eq!(row(&s, "a").1, Some(0.25));
    }

    #[test]
    fn runs_accumulate() {
        let s = Store::in_memory();
        s.record_run("1", "claude", "/p", 0, 1000, 500).unwrap();
        s.record_run("1", "claude", "/p", 0, 3000, 700).unwrap();
        let (ended, busy): (i64, i64) = s
            .conn
            .query_row("SELECT ended, busy_ms FROM runs", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((ended, busy), (3000, 1200));
    }
}
