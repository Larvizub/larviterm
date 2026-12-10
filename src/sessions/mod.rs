//! Historial de sesiones de agentes: un hilo indexa los registros locales y
//! responde búsquedas. Solo trabaja mientras el panel está abierto.

pub mod claude;
pub mod codex;
pub mod edits;
pub mod kimi;
pub mod opencode;
pub mod store;
pub mod text;

use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, UNIX_EPOCH};

use anyhow::Result;
use walkdir::WalkDir;

use crate::agents::AgentKind;
use crate::usage::Sources;
use store::{FileState, MARK_CLOSE, MARK_OPEN, Message, Session, Store};

const REFRESH: Duration = Duration::from_secs(5);

/// Fragmento de texto, resaltado si coincide con la búsqueda.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub text: String,
    pub hit: bool,
}

/// Una sesión lista para mostrar.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub session: Arc<Session>,
    pub kind: AgentKind,
    pub label: String,
    pub snippet: Vec<Span>,
    pub tokens: u64,
    /// Tokens del último mensaje: lo que ocupa la conversación.
    pub context: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    pub text: String,
    pub agent: Option<AgentKind>,
    /// Solo sesiones de esta carpeta o sus subcarpetas.
    pub scope: Option<PathBuf>,
}

pub enum Request {
    /// El panel se abrió o se cerró.
    Active(bool),
    Search(Query),
    /// Borra el índice del disco y deja de trabajar.
    Wipe,
}

pub enum Update {
    Results {
        query: Query,
        items: Vec<Item>,
        total: usize,
        /// Agentes con alguna sesión.
        kinds: Vec<AgentKind>,
    },
    Progress(f32),
    Failed(String),
}

pub struct Service {
    tx: mpsc::Sender<Request>,
}

impl Service {
    pub fn start(
        db: PathBuf,
        usage_db: PathBuf,
        sources: Sources,
    ) -> (Self, async_channel::Receiver<Update>) {
        let (tx, rx) = mpsc::channel();
        let (out, updates) = async_channel::unbounded();
        std::thread::Builder::new()
            .name("sesiones".into())
            .spawn(move || run(&db, &usage_db, &sources, &rx, &out))
            .expect("no se pudo crear el hilo de sesiones");
        (Self { tx }, updates)
    }

    pub fn send(&self, request: Request) {
        let _ = self.tx.send(request);
    }
}

/// Por qué terminó una ronda de trabajo.
enum End {
    Wipe,
    Closed,
}

fn run(
    db: &Path,
    usage_db: &Path,
    sources: &Sources,
    rx: &mpsc::Receiver<Request>,
    out: &async_channel::Sender<Update>,
) {
    let mut query = Query::default();
    loop {
        // Hasta que se abre el panel no se crea ni se lee nada.
        loop {
            match rx.recv() {
                Ok(Request::Active(true)) => break,
                Ok(Request::Search(q)) => query = q,
                Ok(Request::Wipe) => delete_index(db),
                Ok(Request::Active(false)) => {}
                Err(_) => return,
            }
        }
        match work(db, usage_db, sources, rx, out, &mut query) {
            Ok(End::Closed) => return,
            Ok(End::Wipe) => delete_index(db),
            Err(e) => {
                // El índice se reconstruye en segundos: ante un error se empieza
                // de cero la próxima vez que se pida.
                delete_index(db);
                if out.send_blocking(Update::Failed(format!("{e:#}"))).is_err() {
                    return;
                }
            }
        }
    }
}

fn work(
    db: &Path,
    usage_db: &Path,
    sources: &Sources,
    rx: &mpsc::Receiver<Request>,
    out: &async_channel::Sender<Update>,
    query: &mut Query,
) -> Result<End> {
    let mut store = Store::open(db).or_else(|_| {
        delete_index(db);
        Store::open(db)
    })?;
    let mut active = true;
    let mut all = catalog(&store, usage_db)?;
    // Con el índice vacío conviene esperar a tener algo que mostrar.
    if !all.is_empty() {
        respond(&store, &all, query, out)?;
    }
    let mut index_now = true;
    let mut answered = !all.is_empty();
    loop {
        if active && index_now {
            let changed = index_all(&mut store, sources, |f| {
                let _ = out.try_send(Update::Progress(f));
            })?;
            if changed || !answered {
                all = catalog(&store, usage_db)?;
                respond(&store, &all, query, out)?;
                answered = true;
            }
            let _ = out.try_send(Update::Progress(1.0));
        }
        index_now = false;
        let first = if active {
            match rx.recv_timeout(REFRESH) {
                Ok(r) => Some(r),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    index_now = true;
                    None
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(End::Closed),
            }
        } else {
            match rx.recv() {
                Ok(r) => Some(r),
                Err(_) => return Ok(End::Closed),
            }
        };
        let mut search = false;
        for request in first
            .into_iter()
            .chain(std::iter::from_fn(|| rx.try_recv().ok()))
        {
            match request {
                Request::Active(on) => {
                    index_now |= on && !active;
                    active = on;
                }
                // Al teclear deprisa solo importa la última búsqueda.
                Request::Search(q) => {
                    *query = q;
                    search = true;
                }
                Request::Wipe => return Ok(End::Wipe),
            }
        }
        if search {
            respond(&store, &all, query, out)?;
        }
    }
}

fn catalog(store: &Store, usage_db: &Path) -> Result<Vec<Item>> {
    let usage = store.usage(usage_db);
    Ok(store
        .all()?
        .into_iter()
        .filter_map(|session| {
            let (tokens, context) = usage.get(&session.key()).copied().unwrap_or_default();
            Some(Item {
                kind: AgentKind::from_id(&session.agent)?,
                label: session.label(),
                snippet: Vec::new(),
                tokens,
                context,
                session: Arc::new(session),
            })
        })
        .collect())
}

fn respond(
    store: &Store,
    all: &[Item],
    query: &Query,
    out: &async_channel::Sender<Update>,
) -> Result<()> {
    let items = search(store, all, query)?;
    out.send_blocking(Update::Results {
        query: query.clone(),
        items,
        total: all.len(),
        kinds: AgentKind::ALL
            .into_iter()
            .filter(|k| all.iter().any(|i| i.kind == *k))
            .collect(),
    })?;
    Ok(())
}

pub fn search(store: &Store, all: &[Item], query: &Query) -> Result<Vec<Item>> {
    let text = query.text.trim();
    let hits = (!text.is_empty()).then(|| store.search(text)).transpose()?;
    Ok(all
        .iter()
        .filter(|i| query.agent.is_none_or(|a| a == i.kind))
        .filter(|i| {
            query
                .scope
                .as_ref()
                .is_none_or(|s| i.session.cwd.starts_with(s))
        })
        .filter_map(|i| match &hits {
            None => Some(i.clone()),
            Some(h) => h.get(&i.session.key()).map(|snippet| Item {
                snippet: spans(snippet),
                ..i.clone()
            }),
        })
        .collect())
}

/// Separa un fragmento por sus marcas de coincidencia.
fn spans(snippet: &str) -> Vec<Span> {
    let mut out = Vec::new();
    let mut text = String::new();
    let mut hit = false;
    let mut flush = |text: &mut String, hit: bool| {
        if !text.is_empty() {
            out.push(Span {
                text: std::mem::take(text),
                hit,
            });
        }
    };
    for c in snippet.chars() {
        match c {
            MARK_OPEN => {
                flush(&mut text, hit);
                hit = true;
            }
            MARK_CLOSE => {
                flush(&mut text, hit);
                hit = false;
            }
            // Todo en una línea.
            '\n' | '\r' | '\t' => text.push(' '),
            c => text.push(c),
        }
    }
    flush(&mut text, hit);
    shorten(&mut out);
    out
}

/// Recorta lo que no cabe en un par de líneas (una ruta o un bloque codificado
/// cuentan como una sola palabra), conservando lo que rodea a la coincidencia.
fn shorten(spans: &mut [Span]) {
    const AROUND: usize = 70;
    let first = spans.iter().position(|s| s.hit).unwrap_or(0);
    let mut room = 2 * AROUND;
    for (i, span) in spans.iter_mut().enumerate() {
        let chars: Vec<char> = span.text.chars().collect();
        let max = room.min(AROUND);
        if chars.len() > max {
            // Antes de la coincidencia interesa el final; después, el principio.
            span.text = if i < first {
                let tail: String = chars[chars.len() - max..].iter().collect();
                format!("…{tail}")
            } else if max == 0 {
                String::new()
            } else {
                let head: String = chars[..max].iter().collect();
                format!("{head}…")
            };
        }
        room -= chars.len().min(max);
    }
}

/// Orden con la que cada agente reanuda una sesión. `None` si el identificador
/// tiene caracteres inesperados: se va a escribir en un shell.
pub fn resume_command(kind: AgentKind, id: &str, fork: bool) -> Option<String> {
    let safe = !id.is_empty()
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !safe {
        return None;
    }
    Some(match kind {
        AgentKind::Claude if fork => format!("claude --resume {id} --fork-session"),
        AgentKind::Claude => format!("claude --resume {id}"),
        AgentKind::Codex => format!("codex resume {id}"),
        AgentKind::OpenCode => format!("opencode --session {id}"),
        AgentKind::Kimi => format!("kimi --session {id}"),
        _ => return None,
    })
}

/// Orden para volver a abrir, al restaurar la sesión, el agente que tenía un
/// panel: con su conversación si se sabe cuál era y sigue en disco; si no, uno
/// nuevo. `None` para los agentes que no se saben reanudar.
pub fn reopen_command(kind: AgentKind, session: Option<&str>, sources: &Sources) -> Option<String> {
    if !matches!(
        kind,
        AgentKind::Claude | AgentKind::Codex | AgentKind::OpenCode | AgentKind::Kimi
    ) {
        return None;
    }
    let saved = session.filter(|id| match kind {
        // Claude estrena el id al arrancar, antes de escribir nada: sin un
        // mensaje no hay conversación que reanudar.
        AgentKind::Claude => claude::is_uuid(id) && claude_transcript(&sources.claude, id),
        _ => true,
    });
    saved
        .and_then(|id| resume_command(kind, id, false))
        .or_else(|| Some(kind.id_command().to_string()))
}

/// Si alguna carpeta de proyecto de Claude guarda esa conversación.
fn claude_transcript(projects: &Path, id: &str) -> bool {
    let Ok(dirs) = std::fs::read_dir(projects) else {
        return false;
    };
    dirs.flatten()
        .any(|d| d.path().join(format!("{id}.jsonl")).is_file())
}

/// Borra el índice del disco.
pub fn delete_index(db: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", db.display()));
    }
}

// --- Indexación -------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Claude,
    Codex,
    Kimi,
}

/// Clave de la sesión que se deduce de la ruta del archivo, sin leerlo.
fn key_from_path(source: Source, path: &Path) -> Option<String> {
    match source {
        Source::Claude => claude::session_id(path).map(|id| format!("claude:{id}")),
        Source::Kimi => kimi_id(path).map(|id| format!("kimi:{id}")),
        Source::Codex => None,
    }
}

fn kimi_id(wire: &Path) -> Option<String> {
    let dir = crate::usage::kimi::session_dir(wire)?;
    Some(dir.file_name()?.to_str()?.to_string())
}

pub fn index_all(store: &mut Store, sources: &Sources, progress: impl Fn(f32)) -> Result<bool> {
    let mut pending = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (root, source) in [
        (&sources.claude, Source::Claude),
        (&sources.codex, Source::Codex),
        (&sources.kimi, Source::Kimi),
    ] {
        for entry in WalkDir::new(root).into_iter().filter_map(|e| e.ok()) {
            let path = entry.path();
            // De Kimi solo el registro del agente principal: los subagentes no
            // son sesiones que se puedan reanudar.
            let wanted = match source {
                Source::Claude => claude::session_id(path).is_some(),
                Source::Kimi => {
                    entry.file_name() == "wire.jsonl"
                        && crate::usage::kimi::is_main(path)
                        && kimi_id(path).is_some()
                }
                Source::Codex => true,
            };
            if path.extension().is_none_or(|e| e != "jsonl") || !wanted {
                continue;
            }
            // Del archivo y no de la carpeta: en Windows la entrada de la carpeta
            // no se actualiza mientras el agente lo tiene abierto escribiendo.
            let Ok(meta) = std::fs::metadata(path) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let name = path.to_string_lossy().into_owned();
            seen.insert(name.clone());
            let mtime_ns = meta
                .modified()
                .ok()
                .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos() as i64)
                .unwrap_or(0);
            let state = store.file_state(&name).unwrap_or_default();
            if state.size != meta.len() || state.mtime_ns != mtime_ns {
                pending.push((name, source, meta.len(), mtime_ns, state));
            }
        }
    }
    let mut changed = forget_missing(store, sources, &seen)?;
    let total: u64 = pending.iter().map(|p| p.2.saturating_sub(p.4.offset)).sum();
    let mut done = 0;
    for (path, source, size, mtime_ns, state) in pending {
        done += size.saturating_sub(state.offset);
        // Un archivo ilegible no debe impedir indexar los demás.
        if let Ok(c) = index_file(store, &path, source, size, mtime_ns) {
            changed |= c;
        }
        if total > 32 << 20 {
            progress(done as f32 / total as f32);
        }
    }
    changed |= index_opencode(store, &sources.opencode).unwrap_or(false);
    Ok(changed)
}

/// Olvida las sesiones cuyo archivo se borró. Si la carpeta entera falta (disco
/// sin montar, agente desinstalado) no se toca nada.
fn forget_missing(
    store: &Store,
    sources: &Sources,
    seen: &std::collections::HashSet<String>,
) -> Result<bool> {
    let mut changed = false;
    for path in store.known_files()? {
        let p = Path::new(&path);
        let root = [
            (&sources.claude, Source::Claude),
            (&sources.codex, Source::Codex),
            (&sources.kimi, Source::Kimi),
        ]
        .into_iter()
        .find(|(r, _)| p.starts_with(r));
        let gone = !seen.contains(&path) && root.is_some_and(|(r, _)| r.is_dir()) && !p.exists();
        if !gone {
            continue;
        }
        if let Some(key) = root.and_then(|(_, source)| key_from_path(source, p)) {
            store.delete(&key)?;
        } else if let Some(key) = store.meta(&format!("file:{path}")) {
            store.delete(&key)?;
        }
        store.forget_file(&path)?;
        changed = true;
    }
    Ok(changed)
}

/// Ejecuta `work` en una transacción de escritura: dos ventanas de Larviterm a
/// la vez no deben indexar lo mismo por duplicado.
fn exclusively<T>(store: &Store, work: impl FnOnce() -> Result<T>) -> Result<T> {
    store.conn.execute_batch("BEGIN IMMEDIATE")?;
    match work() {
        Ok(v) => {
            store.conn.execute_batch("COMMIT")?;
            Ok(v)
        }
        Err(e) => {
            store.conn.execute_batch("ROLLBACK")?;
            Err(e)
        }
    }
}

fn index_file(store: &Store, path: &str, source: Source, size: u64, mtime_ns: i64) -> Result<bool> {
    exclusively(store, || {
        let mut state = store.file_state(path).unwrap_or_default();
        let p = Path::new(path);
        let folder = p
            .parent()
            .and_then(|d| d.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let known_key = match source {
            Source::Codex => store.meta(&format!("file:{path}")),
            _ => key_from_path(source, p),
        };
        // Reescrito desde cero: se vuelve a leer entero.
        if size < state.offset {
            if let Some(key) = &known_key {
                store.delete(key)?;
            }
            state = FileState::default();
        }
        let mut session = known_key
            .as_deref()
            .and_then(|k| store.session(k))
            .unwrap_or_else(|| match source {
                Source::Claude => Session {
                    agent: "claude".into(),
                    id: claude::session_id(p).unwrap_or_default(),
                    ..Default::default()
                },
                Source::Codex => Session {
                    agent: "codex".into(),
                    ..Default::default()
                },
                Source::Kimi => Session {
                    agent: "kimi".into(),
                    id: kimi_id(p).unwrap_or_default(),
                    ..Default::default()
                },
            });

        let mut file = File::open(path)?;
        file.seek(SeekFrom::Start(state.offset))?;
        let mut reader = BufReader::with_capacity(1 << 20, file);
        let mut line = Vec::new();
        let mut messages: Vec<Message> = Vec::new();
        let before = session.clone();
        loop {
            line.clear();
            let n = reader.read_until(b'\n', &mut line)?;
            // Una línea a medio escribir se deja para la próxima vez.
            if n == 0 || line.last() != Some(&b'\n') {
                break;
            }
            state.offset += n as u64;
            messages.extend(match source {
                Source::Claude => claude::apply(&mut session, &line, &folder),
                Source::Codex => codex::apply(&mut session, &line),
                Source::Kimi => kimi::apply(&mut session, &line),
            });
        }
        if source == Source::Kimi {
            kimi::read_state(&mut session, p);
        }
        state.size = size;
        state.mtime_ns = mtime_ns;

        let changed = !session.id.is_empty() && (session != before || !messages.is_empty());
        if changed {
            store.save(&session, &messages)?;
            if source == Source::Codex {
                store.set_meta(&format!("file:{path}"), &session.key())?;
            }
        }
        store.set_file_state(path, &state)?;
        Ok(changed)
    })
}

fn index_opencode(store: &Store, db: &Path) -> Result<bool> {
    if !db.exists() {
        return Ok(false);
    }
    let since = |store: &Store| {
        store
            .meta("opencode_since")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    };
    let (sessions, latest) = opencode::read_since(db, since(store))?;
    if sessions.is_empty() {
        return Ok(false);
    }
    exclusively(store, || {
        for (session, messages) in &sessions {
            // OpenCode edita mensajes ya escritos: se sustituye la sesión entera.
            store.delete(&session.key())?;
            store.save(session, messages)?;
        }
        store.set_meta("opencode_since", &latest.max(since(store)).to_string())?;
        Ok(true)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const A: &str = "aaaaaaaa-b97c-4741-a29f-921b06d64d55";
    const B: &str = "bbbbbbbb-b97c-4741-a29f-921b06d64d55";

    fn prompt(text: &str, minute: u32) -> String {
        format!(
            r#"{{"type":"user","timestamp":"2026-11-30T10:{minute:02}:00Z","cwd":"/p/tienda","message":{{"content":"{text}"}}}}"#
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
        std::fs::create_dir_all(sources.claude.join("-p-tienda")).unwrap();
        std::fs::create_dir_all(&sources.codex).unwrap();
        (dir, sources, Store::in_memory())
    }

    fn index(store: &mut Store, sources: &Sources) -> bool {
        index_all(store, sources, |_| {}).unwrap()
    }

    fn labels(store: &Store, query: &Query) -> Vec<String> {
        let all = catalog(store, Path::new("/nada")).unwrap();
        search(store, &all, query)
            .unwrap()
            .into_iter()
            .map(|i| i.label)
            .collect()
    }

    fn text(t: &str) -> Query {
        Query {
            text: t.into(),
            ..Default::default()
        }
    }

    #[test]
    fn incremental_index_and_partial_lines() {
        let (_d, src, mut s) = setup();
        let path = src.claude.join(format!("-p-tienda/{A}.jsonl"));
        let mut f = File::create(&path).unwrap();
        f.write_all(prompt("primera pregunta", 0).as_bytes())
            .unwrap();
        let second = prompt("segunda cuestión", 5);
        let (head, tail) = second.split_at(60);
        f.write_all(head.as_bytes()).unwrap();
        assert!(index(&mut s, &src));
        assert!(!index(&mut s, &src), "sin cambios no se reindexa");
        assert!(labels(&s, &text("segunda")).is_empty());
        f.write_all(tail.as_bytes()).unwrap();
        assert!(index(&mut s, &src));
        assert_eq!(labels(&s, &text("segunda")), vec!["primera pregunta"]);
        let one = s.session(&format!("claude:{A}")).unwrap();
        assert_eq!((one.prompts, one.updated_ms - one.started_ms), (2, 300_000));
    }

    #[test]
    fn rewritten_and_deleted_files() {
        let (_d, src, mut s) = setup();
        let path = src.claude.join(format!("-p-tienda/{A}.jsonl"));
        std::fs::write(&path, prompt("texto antiguo largo", 0) + &prompt("más", 1)).unwrap();
        index(&mut s, &src);
        std::fs::write(&path, prompt("nuevo", 2)).unwrap();
        index(&mut s, &src);
        assert!(labels(&s, &text("antiguo")).is_empty());
        assert_eq!(labels(&s, &text("nuevo")), vec!["nuevo"]);
        std::fs::remove_file(&path).unwrap();
        assert!(index(&mut s, &src));
        assert!(labels(&s, &text("")).is_empty());
    }

    #[test]
    fn an_unmounted_folder_does_not_erase_the_index() {
        let (_d, src, mut s) = setup();
        std::fs::write(
            src.claude.join(format!("-p-tienda/{A}.jsonl")),
            prompt("hola", 0),
        )
        .unwrap();
        index(&mut s, &src);
        std::fs::remove_dir_all(&src.claude).unwrap();
        index(&mut s, &src);
        assert_eq!(labels(&s, &text("")), vec!["hola"]);
    }

    #[test]
    fn filters_by_agent_and_folder() {
        let (_d, src, mut s) = setup();
        std::fs::write(
            src.claude.join(format!("-p-tienda/{A}.jsonl")),
            prompt("de claude", 0),
        )
        .unwrap();
        std::fs::create_dir_all(src.claude.join("-p-tienda/sub/subagents")).unwrap();
        std::fs::write(
            src.claude
                .join(format!("-p-tienda/sub/subagents/{B}.jsonl")),
            prompt("de un subagente", 0),
        )
        .unwrap();
        std::fs::write(
            src.codex.join("rollout-1.jsonl"),
            r#"{"timestamp":"2026-11-30T11:00:00Z","type":"session_meta","payload":{"id":"cx1","cwd":"/otra"}}
{"type":"event_msg","payload":{"type":"user_message","message":"de codex"}}
"#,
        )
        .unwrap();
        index(&mut s, &src);
        assert_eq!(labels(&s, &text("")), vec!["de codex", "de claude"]);
        let by_agent = Query {
            agent: Some(AgentKind::Codex),
            ..Default::default()
        };
        assert_eq!(labels(&s, &by_agent), vec!["de codex"]);
        let scope = |p: &str| Query {
            scope: Some(p.into()),
            ..Default::default()
        };
        assert_eq!(labels(&s, &scope("/p")), vec!["de claude"]);
        assert!(labels(&s, &scope("/p/tien")).is_empty());
    }

    #[test]
    fn codex_files_are_followed_and_forgotten() {
        let (_d, src, mut s) = setup();
        let path = src.codex.join("rollout-1.jsonl");
        let line = |m: &str| {
            format!(r#"{{"type":"event_msg","payload":{{"type":"user_message","message":"{m}"}}}}"#)
                + "\n"
        };
        std::fs::write(
            &path,
            r#"{"type":"session_meta","payload":{"id":"cx1","cwd":"/o"}}"#.to_string()
                + "\n"
                + &line("uno"),
        )
        .unwrap();
        index(&mut s, &src);
        let mut f = File::options().append(true).open(&path).unwrap();
        f.write_all(line("dos").as_bytes()).unwrap();
        index(&mut s, &src);
        assert_eq!(s.session("codex:cx1").unwrap().prompts, 2);
        std::fs::remove_file(&path).unwrap();
        index(&mut s, &src);
        assert!(s.session("codex:cx1").is_none());
    }

    #[test]
    fn kimi_sessions_are_followed_and_forgotten() {
        let (_d, src, mut s) = setup();
        let session = src.kimi.join("wd_tienda_1/session_a");
        let line = |kind: &str, text: &str, time: i64| {
            format!(
                r#"{{"type":"turn.prompt","agentId":"{kind}","input":[{{"type":"text","text":"{text}"}}],"origin":{{"kind":"user"}},"time":{time}}}"#
            ) + "\n"
        };
        for agent in ["main", "agent-1"] {
            std::fs::create_dir_all(session.join("agents").join(agent)).unwrap();
        }
        let main = session.join("agents/main/wire.jsonl");
        std::fs::write(&main, line("main", "arregla el pago", 1000)).unwrap();
        std::fs::write(
            session.join("agents/agent-1/wire.jsonl"),
            line("agent-1", "tarea del subagente", 1001),
        )
        .unwrap();
        std::fs::write(
            session.join("state.json"),
            r#"{"cwd":"/p/tienda","title":"Pago roto","isCustomTitle":false}"#,
        )
        .unwrap();
        index(&mut s, &src);
        assert_eq!(labels(&s, &text("")), vec!["Pago roto"]);
        assert!(labels(&s, &text("subagente")).is_empty());
        let mut f = File::options().append(true).open(&main).unwrap();
        f.write_all(line("main", "y el envío", 2000).as_bytes())
            .unwrap();
        index(&mut s, &src);
        let one = s.session("kimi:session_a").unwrap();
        assert_eq!((one.prompts, one.cwd.to_str()), (2, Some("/p/tienda")));
        let by_agent = Query {
            agent: Some(AgentKind::Kimi),
            ..Default::default()
        };
        assert_eq!(labels(&s, &by_agent), vec!["Pago roto"]);
        std::fs::remove_dir_all(&session).unwrap();
        index(&mut s, &src);
        assert!(s.session("kimi:session_a").is_none());
    }

    fn next_results(rx: &async_channel::Receiver<Update>) -> Vec<String> {
        loop {
            match rx.recv_blocking().unwrap() {
                Update::Results { items, .. } => {
                    return items.into_iter().map(|i| i.label).collect();
                }
                Update::Failed(e) => panic!("{e}"),
                Update::Progress(_) => {}
            }
        }
    }

    #[test]
    fn the_service_waits_indexes_searches_and_wipes() {
        let (dir, src, _) = setup();
        std::fs::write(
            src.claude.join(format!("-p-tienda/{A}.jsonl")),
            prompt("hola mundo", 0),
        )
        .unwrap();
        let db = dir.path().join("sessions.db");
        let (service, rx) = Service::start(db.clone(), dir.path().join("usage.db"), src);
        service.send(Request::Search(text("hola")));
        std::thread::sleep(Duration::from_millis(60));
        assert!(!db.exists(), "sin abrir el panel no se escribe nada");
        service.send(Request::Active(true));
        assert_eq!(next_results(&rx), vec!["hola mundo"]);
        service.send(Request::Search(text("nada")));
        assert!(next_results(&rx).is_empty());
        service.send(Request::Wipe);
        service.send(Request::Search(text("")));
        service.send(Request::Active(true));
        assert_eq!(next_results(&rx), vec!["hola mundo"], "se puede reactivar");
        service.send(Request::Wipe);
        let gone = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            !db.exists()
        });
        assert!(gone);
    }

    #[test]
    fn a_damaged_index_is_rebuilt() {
        let (dir, src, _) = setup();
        std::fs::write(
            src.claude.join(format!("-p-tienda/{A}.jsonl")),
            prompt("hola", 0),
        )
        .unwrap();
        let db = dir.path().join("sessions.db");
        std::fs::write(&db, "esto no es una base de datos".repeat(100)).unwrap();
        let (service, rx) = Service::start(db, dir.path().join("usage.db"), src);
        service.send(Request::Active(true));
        assert_eq!(next_results(&rx), vec!["hola"]);
    }

    #[test]
    fn two_windows_do_not_duplicate_messages() {
        let (dir, src, _) = setup();
        let path = src.claude.join(format!("-p-tienda/{A}.jsonl"));
        std::fs::write(&path, prompt("hola", 0)).unwrap();
        let db = dir.path().join("sessions.db");
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let (db, src) = (db.clone(), src.clone());
                std::thread::spawn(move || {
                    let mut s = Store::open(&db).unwrap();
                    index(&mut s, &src);
                })
            })
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        let s = Store::open(&db).unwrap();
        assert_eq!(s.session(&format!("claude:{A}")).unwrap().prompts, 1);
        let rows: i64 = s
            .conn
            .query_row("SELECT COUNT(*) FROM messages WHERE role='p'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(rows, 1);
    }

    #[test]
    fn highlighted_spans() {
        assert_eq!(
            spans("…el \u{1}pago\u{2}\nde ayer"),
            vec![
                Span {
                    text: "…el ".into(),
                    hit: false
                },
                Span {
                    text: "pago".into(),
                    hit: true
                },
                Span {
                    text: " de ayer".into(),
                    hit: false
                },
            ]
        );
        assert!(spans("").is_empty());
        let long = spans(&format!(
            "{} \u{1}pago\u{2} {}",
            "a".repeat(5_000),
            "ñ".repeat(5_000)
        ));
        let shown: String = long.iter().map(|s| s.text.as_str()).collect();
        assert!(shown.chars().count() < 160 && shown.contains(" pago "));
        assert!(long[1].hit && long[1].text == "pago");
    }

    #[test]
    fn reopen_resumes_only_what_can_be_resumed() {
        let (_d, src, _) = setup();
        std::fs::write(src.claude.join(format!("-p-tienda/{A}.jsonl")), "").unwrap();
        let r = |k, id| reopen_command(k, id, &src);
        assert_eq!(
            r(AgentKind::Claude, Some(A)).unwrap(),
            format!("claude --resume {A}")
        );
        // Sin mensajes todavía: Claude no la escribió y se abre uno nuevo.
        let unsaved = "bbbbbbbb-b97c-4741-a29f-921b06d64d55";
        assert_eq!(r(AgentKind::Claude, Some(unsaved)).unwrap(), "claude");
        assert_eq!(r(AgentKind::Claude, Some("../x")).unwrap(), "claude");
        assert_eq!(
            r(AgentKind::Codex, Some("a-1")).unwrap(),
            "codex resume a-1"
        );
        assert_eq!(r(AgentKind::Kimi, None).unwrap(), "kimi");
        assert_eq!(r(AgentKind::OpenCode, Some("$(x)")).unwrap(), "opencode");
        assert_eq!(r(AgentKind::Aider, None), None);
    }

    #[test]
    fn resume_commands_never_carry_shell_syntax() {
        let c = |k, id| resume_command(k, id, false);
        assert_eq!(
            c(AgentKind::Claude, A).unwrap(),
            format!("claude --resume {A}")
        );
        assert_eq!(c(AgentKind::Codex, "a-1").unwrap(), "codex resume a-1");
        assert_eq!(
            c(AgentKind::OpenCode, "ses_1").unwrap(),
            "opencode --session ses_1"
        );
        assert_eq!(
            c(AgentKind::Kimi, "session_6e94c5ad-af32").unwrap(),
            "kimi --session session_6e94c5ad-af32"
        );
        assert!(
            resume_command(AgentKind::Claude, A, true)
                .unwrap()
                .ends_with("--fork-session")
        );
        for bad in [
            "",
            "a; rm -rf ~",
            "$(x)",
            "a b",
            "--help",
            "a\nb",
            "`x`",
            "a'b",
        ] {
            assert_eq!(c(AgentKind::Claude, bad), None, "{bad}");
        }
        assert_eq!(c(AgentKind::Gemini, "a"), None);
    }

    /// Prueba manual con los registros reales; imprime solo recuentos.
    /// `cargo test real_sessions -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("s.db");
        let mut store = Store::open(&db).unwrap();
        let t = std::time::Instant::now();
        index(&mut store, &Sources::detect());
        println!("índice: {:?}", t.elapsed());
        let t = std::time::Instant::now();
        println!(
            "segundo pase: {} {:?}",
            index(&mut store, &Sources::detect()),
            t.elapsed()
        );
        let all = catalog(&store, &crate::config::data_dir().join("usage.db")).unwrap();
        for kind in [
            AgentKind::Claude,
            AgentKind::Codex,
            AgentKind::OpenCode,
            AgentKind::Kimi,
        ] {
            let of: Vec<&Item> = all.iter().filter(|i| i.kind == kind).collect();
            println!(
                "{:<12} {:>4} sesiones · {:>4} con título · {:>4} con carpeta existente · {:>4} con consumo",
                kind.label(),
                of.len(),
                of.iter()
                    .filter(|i| !i.session.title.is_empty() || !i.session.custom_title.is_empty())
                    .count(),
                of.iter().filter(|i| i.session.cwd.is_dir()).count(),
                of.iter().filter(|i| i.tokens > 0).count(),
            );
        }
        for q in ["error", "git commit", "configuracion", "a"] {
            let t = std::time::Instant::now();
            let n = search(&store, &all, &text(q)).unwrap().len();
            println!("«{q}»: {n} sesiones en {:?}", t.elapsed());
        }
        println!(
            "tamaño del índice: {} KB",
            std::fs::metadata(&db).unwrap().len() / 1024
        );
    }
}
