//! Estadísticas de uso de agentes: un hilo indexa los registros locales de cada
//! agente y responde con informes ya agregados. Nada sale de esta máquina.

pub mod claude;
pub mod codex;
pub mod kimi;
pub mod opencode;
pub mod pricing;
pub mod report;
pub mod store;

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, UNIX_EPOCH};

use anyhow::Result;
use walkdir::WalkDir;

use crate::layout::PaneId;
use pricing::PriceTable;
pub use report::{Filter, Range, Report, SessionKey, SessionUsage};
use store::{FileState, Store};

#[derive(Clone, Debug)]
pub struct LiveQuery {
    pub pane: PaneId,
    pub agent: &'static str,
    pub key: SessionKey,
}

#[derive(Clone, Debug)]
pub struct RunSample {
    pub key: String,
    pub agent: &'static str,
    pub cwd: String,
    pub started_ms: i64,
    pub busy_delta_ms: i64,
}

pub enum Request {
    SetFilter(Filter),
    SetLive(Vec<LiveQuery>),
    Runs(Vec<RunSample>),
    SetPrices(PriceTable),
    Refresh,
}

pub enum Update {
    Report(Box<Report>),
    Live(HashMap<PaneId, SessionUsage>),
    /// Fracción indexada durante el primer recorrido.
    Progress(f32),
    Failed(String),
}

/// Carpetas donde cada agente deja sus registros.
#[derive(Clone, Debug)]
pub struct Sources {
    pub claude: PathBuf,
    pub codex: PathBuf,
    pub opencode: PathBuf,
    pub kimi: PathBuf,
}

impl Sources {
    pub fn detect() -> Self {
        let home = dirs::home_dir().unwrap_or_default();
        let env = |key: &str| {
            std::env::var_os(key)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        Self {
            claude: env("CLAUDE_CONFIG_DIR")
                .unwrap_or_else(|| home.join(".claude"))
                .join("projects"),
            codex: env("CODEX_HOME")
                .unwrap_or_else(|| home.join(".codex"))
                .join("sessions"),
            opencode: env("XDG_DATA_HOME")
                .unwrap_or_else(|| home.join(".local/share"))
                .join("opencode/opencode.db"),
            kimi: kimi::home().join("sessions"),
        }
    }
}

pub struct Service {
    tx: mpsc::Sender<Request>,
}

impl Service {
    pub fn start(
        db: PathBuf,
        sources: Sources,
        prices: PriceTable,
    ) -> (Self, async_channel::Receiver<Update>) {
        let (tx, rx) = mpsc::channel();
        let (out, updates) = async_channel::unbounded();
        std::thread::Builder::new()
            .name("uso-agentes".into())
            .spawn(move || {
                if let Err(e) = run(&db, sources, prices, rx, &out) {
                    let _ = out.send_blocking(Update::Failed(format!("{e:#}")));
                }
            })
            .expect("no se pudo crear el hilo de estadísticas");
        (Self { tx }, updates)
    }

    pub fn send(&self, request: Request) {
        let _ = self.tx.send(request);
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn run(
    db: &Path,
    sources: Sources,
    mut prices: PriceTable,
    rx: mpsc::Receiver<Request>,
    out: &async_channel::Sender<Update>,
) -> Result<()> {
    let mut store = Store::open(db)?;
    let mut filter = Filter::default();
    let mut live: Vec<LiveQuery> = Vec::new();
    let mut dirty = true;
    let mut day = chrono::Local::now().date_naive();

    // Muestra al instante lo que ya estaba indexado de otras sesiones.
    store.reprice_if_needed(&prices)?;
    if let Ok(r) = report::build(&store, &filter, now_ms()) {
        out.send_blocking(Update::Report(Box::new(r)))?;
    }

    loop {
        let changed = index_all(&mut store, &sources, &prices, |fraction| {
            let _ = out.try_send(Update::Progress(fraction));
        })?;
        let today = chrono::Local::now().date_naive();
        if changed || dirty || today != day {
            day = today;
            dirty = false;
            let r = report::build(&store, &filter, now_ms())?;
            out.send_blocking(Update::Report(Box::new(r)))?;
        }
        if !live.is_empty() {
            let mut usages = HashMap::new();
            for q in &live {
                if let Some(u) = report::session_usage(&store, q.agent, &q.key)? {
                    usages.insert(q.pane, u);
                }
            }
            out.send_blocking(Update::Live(usages))?;
        }

        let wait = Duration::from_secs(if live.is_empty() { 20 } else { 3 });
        let first = match rx.recv_timeout(wait) {
            Ok(r) => Some(r),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
        };
        for request in first
            .into_iter()
            .chain(std::iter::from_fn(|| rx.try_recv().ok()))
        {
            match request {
                Request::SetFilter(f) => {
                    dirty |= f != filter;
                    filter = f;
                }
                Request::SetLive(q) => live = q,
                Request::Runs(samples) => {
                    let now = now_ms();
                    for s in samples {
                        store.record_run(
                            &s.key,
                            s.agent,
                            &s.cwd,
                            s.started_ms,
                            now,
                            s.busy_delta_ms,
                        )?;
                    }
                }
                Request::SetPrices(p) => {
                    prices = p;
                    dirty |= store.reprice_if_needed(&prices)?;
                }
                Request::Refresh => dirty = true,
            }
        }
    }
}

/// Indexa lo nuevo. Devuelve `true` si hubo cambios.
pub fn index_all(
    store: &mut Store,
    sources: &Sources,
    prices: &PriceTable,
    progress: impl Fn(f32),
) -> Result<bool> {
    let mut pending = Vec::new();
    for (root, kind) in [
        (&sources.claude, Kind::Claude),
        (&sources.codex, Kind::Codex),
        (&sources.kimi, Kind::Kimi),
    ] {
        for entry in WalkDir::new(root).into_iter().filter_map(|e| e.ok()) {
            if entry.path().extension().is_none_or(|e| e != "jsonl") {
                continue;
            }
            if matches!(kind, Kind::Kimi) && entry.file_name() != "wire.jsonl" {
                continue;
            }
            // Del archivo y no de la carpeta: en Windows la entrada de la carpeta
            // no se actualiza mientras el agente lo tiene abierto escribiendo.
            let Ok(meta) = std::fs::metadata(entry.path()) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let mtime_ns = meta
                .modified()
                .ok()
                .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos() as i64)
                .unwrap_or(0);
            let path = entry.path().to_string_lossy().into_owned();
            let state = store.file_state(&path).unwrap_or_default();
            if state.size == meta.len() && state.mtime_ns == mtime_ns {
                continue;
            }
            pending.push((path, kind, meta.len(), mtime_ns, state));
        }
    }

    let total: u64 = pending.iter().map(|p| p.2.saturating_sub(p.4.offset)).sum();
    let report_progress = total > 32 * 1024 * 1024;
    let mut done = 0u64;
    let mut changed = false;
    for (path, kind, size, mtime_ns, state) in pending {
        let remaining = size.saturating_sub(state.offset);
        // Un archivo ilegible no debe impedir indexar los demás.
        if let Ok(c) = index_file(store, &path, kind, size, mtime_ns, state, prices) {
            changed |= c;
        }
        done += remaining;
        if report_progress {
            progress(done as f32 / total.max(1) as f32);
        }
    }

    changed |= index_opencode(store, &sources.opencode, prices).unwrap_or(false);
    Ok(changed)
}

#[derive(Clone, Copy)]
enum Kind {
    Claude,
    Codex,
    Kimi,
}

fn index_file(
    store: &mut Store,
    path: &str,
    kind: Kind,
    size: u64,
    mtime_ns: i64,
    mut state: FileState,
    prices: &PriceTable,
) -> Result<bool> {
    // Si el archivo se truncó o reescribió, se lee desde el principio: las
    // claves únicas evitan contar dos veces.
    if size < state.offset {
        state = FileState::default();
    }
    let mut codex: codex::CodexState = serde_json::from_str(&state.extra).unwrap_or_default();
    let kimi = match kind {
        Kind::Kimi => kimi::Origin::of(Path::new(path)).unwrap_or_default(),
        _ => kimi::Origin::default(),
    };
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(state.offset))?;
    let mut reader = BufReader::with_capacity(1 << 20, file);
    let mut line = Vec::new();
    let mut changed = false;

    store.conn.execute_batch("BEGIN")?;
    let outcome = (|| -> Result<()> {
        loop {
            line.clear();
            let n = reader.read_until(b'\n', &mut line)?;
            // Una línea sin salto final aún se está escribiendo: se deja para luego.
            if n == 0 || line.last() != Some(&b'\n') {
                return Ok(());
            }
            state.offset += n as u64;
            match kind {
                Kind::Claude => {
                    if let Some((event, tools)) = claude::parse_line(&line) {
                        store.upsert_event(&event, prices)?;
                        for t in &tools {
                            store.insert_tool(t)?;
                        }
                        changed = true;
                    }
                }
                Kind::Codex => {
                    if let Some(event) = codex.parse_line(&line) {
                        store.upsert_event(&event, prices)?;
                        changed = true;
                    }
                }
                Kind::Kimi => {
                    let (event, tool) = kimi::parse_line(&line, &kimi);
                    if let Some(event) = event {
                        store.upsert_event(&event, prices)?;
                        changed = true;
                    }
                    if let Some(tool) = tool {
                        store.insert_tool(&tool)?;
                    }
                }
            }
        }
    })();
    if let Err(e) = outcome {
        store.conn.execute_batch("ROLLBACK")?;
        return Err(e);
    }
    state.size = size;
    state.mtime_ns = mtime_ns;
    state.extra = match kind {
        Kind::Codex => serde_json::to_string(&codex)?,
        Kind::Claude | Kind::Kimi => String::new(),
    };
    store.set_file_state(path, &state)?;
    store.conn.execute_batch("COMMIT")?;
    Ok(changed)
}

fn index_opencode(store: &mut Store, db: &Path, prices: &PriceTable) -> Result<bool> {
    if !db.exists() {
        return Ok(false);
    }
    let since: i64 = store
        .meta("opencode_since")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    // Evita consultar una base que no ha cambiado desde la última vez.
    let stamp = |p: &Path| {
        std::fs::metadata(p)
            .map(|m| format!("{}:{:?}", m.len(), m.modified().ok()))
            .unwrap_or_default()
    };
    let wal = PathBuf::from(format!("{}-wal", db.display()));
    let stamp = format!("{}|{}", stamp(db), stamp(&wal));
    if store.meta("opencode_stamp").as_deref() == Some(&stamp) {
        return Ok(false);
    }
    let (events, latest) = opencode::read_since(db, since)?;
    store.conn.execute_batch("BEGIN")?;
    for e in &events {
        if let Err(err) = store.upsert_event(e, prices) {
            store.conn.execute_batch("ROLLBACK")?;
            return Err(err);
        }
    }
    store.set_meta("opencode_since", &latest.to_string())?;
    store.set_meta("opencode_stamp", &stamp)?;
    store.conn.execute_batch("COMMIT")?;
    // `since` es inclusivo: releer el último mensaje no es un cambio real.
    Ok(latest > since)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn line(id: &str, out: u64) -> String {
        format!(
            r#"{{"type":"assistant","timestamp":"2026-11-30T10:00:00Z","sessionId":"s","cwd":"/p","message":{{"id":"{id}","model":"claude-opus-5-5","content":[],"usage":{{"input_tokens":1,"output_tokens":{out}}}}}}}"#
        ) + "\n"
    }

    fn setup() -> (tempfile::TempDir, Sources, Store) {
        let dir = tempfile::tempdir().unwrap();
        let sources = Sources {
            claude: dir.path().join("claude"),
            codex: dir.path().join("codex"),
            opencode: dir.path().join("none.db"),
            kimi: dir.path().join("kimi"),
        };
        std::fs::create_dir_all(sources.claude.join("proj")).unwrap();
        (dir, sources, Store::in_memory())
    }

    fn sum(s: &Store) -> (u64, u64) {
        s.conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(output),0) FROM events",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
    }

    #[test]
    fn incremental_and_partial_lines() {
        let (_d, src, mut s) = setup();
        let p = PriceTable::default();
        let path = src.claude.join("proj/a.jsonl");
        let mut f = File::create(&path).unwrap();
        f.write_all(line("a", 5).as_bytes()).unwrap();
        let second = line("b", 7);
        let (head, tail) = second.split_at(40);
        f.write_all(head.as_bytes()).unwrap();
        f.flush().unwrap();
        assert!(index_all(&mut s, &src, &p, |_| {}).unwrap());
        assert_eq!(sum(&s), (1, 5));
        assert!(!index_all(&mut s, &src, &p, |_| {}).unwrap());
        f.write_all(tail.as_bytes()).unwrap();
        f.flush().unwrap();
        assert!(index_all(&mut s, &src, &p, |_| {}).unwrap());
        assert_eq!(sum(&s), (2, 12));
    }

    #[test]
    fn resumed_sessions_are_not_double_counted() {
        let (_d, src, mut s) = setup();
        let p = PriceTable::default();
        std::fs::write(
            src.claude.join("proj/a.jsonl"),
            line("a", 5) + &line("a", 5),
        )
        .unwrap();
        std::fs::write(
            src.claude.join("proj/b.jsonl"),
            line("a", 5) + &line("c", 1),
        )
        .unwrap();
        index_all(&mut s, &src, &p, |_| {}).unwrap();
        assert_eq!(sum(&s), (2, 6));
    }

    #[test]
    fn truncated_files_are_reread() {
        let (_d, src, mut s) = setup();
        let p = PriceTable::default();
        let path = src.claude.join("proj/a.jsonl");
        std::fs::write(&path, line("a", 5) + &line("b", 5)).unwrap();
        index_all(&mut s, &src, &p, |_| {}).unwrap();
        std::fs::write(&path, line("z", 9)).unwrap();
        index_all(&mut s, &src, &p, |_| {}).unwrap();
        assert_eq!(sum(&s), (3, 19));
    }

    #[test]
    fn kimi_sessions_and_subagents() {
        let (_d, src, mut s) = setup();
        let p = PriceTable::default();
        let session = src.kimi.join("wd_tienda_1/session_a");
        let record = |agent: &str, time: i64, out: u64| {
            format!(
                r#"{{"type":"usage.record","agentId":"{agent}","model":"kimi-code/k3","usage":{{"inputOther":1,"output":{out},"inputCacheRead":0,"inputCacheCreation":0}},"usageScope":"turn","time":{time}}}"#
            ) + "\n"
        };
        for (agent, out) in [("main", 5), ("agent-1", 7)] {
            let dir = session.join("agents").join(agent);
            std::fs::create_dir_all(dir.join("blobs")).unwrap();
            std::fs::write(dir.join("wire.jsonl"), record(agent, 10, out)).unwrap();
            // Otros archivos de la sesión no son registros de consumo.
            std::fs::write(dir.join("blobs/x.jsonl"), record(agent, 99, 1000)).unwrap();
        }
        std::fs::write(session.join("state.json"), r#"{"cwd":"/p/tienda"}"#).unwrap();
        assert!(index_all(&mut s, &src, &p, |_| {}).unwrap());
        assert_eq!(sum(&s), (2, 12));
        let (session_id, project, side): (String, String, i64) = s
            .conn
            .query_row(
                "SELECT session, project, SUM(side) FROM events WHERE agent='kimi'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            (session_id.as_str(), project.as_str(), side),
            ("session_a", "/p/tienda", 1)
        );
    }

    #[test]
    fn missing_sources_are_fine() {
        let dir = tempfile::tempdir().unwrap();
        let src = Sources {
            claude: dir.path().join("x"),
            codex: dir.path().join("y"),
            opencode: dir.path().join("z"),
            kimi: dir.path().join("w"),
        };
        assert!(
            !index_all(
                &mut Store::in_memory(),
                &src,
                &PriceTable::default(),
                |_| {}
            )
            .unwrap()
        );
    }

    /// Prueba manual contra los registros reales de esta máquina:
    /// `cargo test --release real_logs -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_logs() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("u.db")).unwrap();
        let t = std::time::Instant::now();
        index_all(
            &mut store,
            &Sources::detect(),
            &PriceTable::default(),
            |_| {},
        )
        .unwrap();
        println!("índice completo: {:?}", t.elapsed());
        let t = std::time::Instant::now();
        index_all(
            &mut store,
            &Sources::detect(),
            &PriceTable::default(),
            |_| {},
        )
        .unwrap();
        println!("segundo pase: {:?}", t.elapsed());
        let f = Filter {
            range: Range::All,
            agent: None,
        };
        let t = std::time::Instant::now();
        let r = report::build(&store, &f, now_ms()).unwrap();
        println!("informe: {:?}\n{:#?}", t.elapsed(), r.totals);
        for s in r.agents.iter().chain(&r.models) {
            println!(
                "{:<28} {:>10} resp  {:>14} tokens  ${:.2}",
                s.key, s.responses, s.tokens, s.cost
            );
        }
    }
}
