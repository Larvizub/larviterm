//! Archivos que editó cada sesión de agente, según sus registros locales.
//!
//! Sirve para separar los cambios de un repositorio por la sesión que los hizo.
//! Solo cuentan las herramientas de edición del agente: lo que cambie un
//! comando de terminal (`sed`, un formateador…) no queda a nombre de nadie.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::Deserialize;
use serde_json::Value;
use walkdir::WalkDir;

use super::store::Session;
use super::{claude, codex, kimi, text};
use crate::agents::AgentKind;
use crate::usage::Sources;
use crate::usage::claude::{contains, parse_timestamp};

/// Una edición más antigua no se tiene en cuenta.
pub const WINDOW_MS: i64 = 30 * 86_400_000;

/// OpenCode reescribe mensajes ya guardados mientras el agente trabaja: se
/// vuelve a leer un margen hacia atrás.
const OPENCODE_OVERLAP_MS: i64 = 30 * 60_000;

/// Herramientas con las que los agentes ejecutan órdenes de terminal.
const SHELLS: [&str; 7] = [
    "Bash",
    "Shell",
    "PowerShell",
    "shell",
    "exec_command",
    "shell_command",
    "container.exec",
];

/// Una sesión y lo que editó dentro del repositorio.
#[derive(Clone, Debug, PartialEq)]
pub struct Touched {
    pub kind: AgentKind,
    pub id: String,
    pub label: String,
    /// Ruta absoluta → última vez que la editó (ms).
    pub files: HashMap<PathBuf, i64>,
    /// Cuándo ejecutó órdenes de terminal (inicio y fin, ms). Lo que cambia una
    /// orden no queda apuntado: se deduce por la hora de modificación.
    pub runs: Vec<(i64, i64)>,
}

impl Touched {
    pub fn key(&self) -> String {
        format!("{}:{}", self.kind.id(), self.id)
    }
}

/// Recuerda lo leído de cada registro para leer solo lo nuevo la vez siguiente.
pub struct Tracker {
    sources: Sources,
    logs: HashMap<PathBuf, Log>,
    opencode: OpenCode,
}

/// Un registro `.jsonl`: el de una sesión o el de uno de sus subagentes.
struct Log {
    size: u64,
    modified: SystemTime,
    offset: u64,
    kind: AgentKind,
    /// Registro de la sesión principal (y no de un subagente): da el título.
    main: bool,
    session: Session,
    /// Carpeta de trabajo, para las rutas relativas.
    cwd: PathBuf,
    /// Carpeta de proyecto de Claude, como la nombra Claude.
    folder: String,
    files: HashMap<PathBuf, i64>,
    /// Órdenes que empezaron y aún no terminan: id → inicio.
    pending: HashMap<String, i64>,
    runs: Vec<(i64, i64)>,
}

impl Tracker {
    pub fn new(sources: Sources) -> Self {
        Self {
            sources,
            logs: HashMap::new(),
            opencode: OpenCode::default(),
        }
    }

    /// Sesiones que editaron algo dentro de `root` en la ventana de tiempo.
    pub fn scan(&mut self, root: &Path, now_ms: i64) -> Vec<Touched> {
        let since_ms = now_ms - WINDOW_MS;
        let since = SystemTime::UNIX_EPOCH + Duration::from_millis(since_ms.max(0) as u64);
        let mut wanted = Vec::new();
        for candidate in self.candidates(root) {
            if let Some(path) = self.update(candidate, root, since) {
                wanted.push(path);
            }
        }
        let mut out: HashMap<String, (Touched, bool)> = HashMap::new();
        for path in &wanted {
            let Some(log) = self.logs.get(path) else {
                continue;
            };
            if log.session.id.is_empty() {
                continue;
            }
            let (entry, here) = out
                .entry(format!("{}:{}", log.kind.id(), log.session.id))
                .or_insert_with(|| {
                    let touched = Touched {
                        kind: log.kind,
                        id: log.session.id.clone(),
                        label: String::new(),
                        files: HashMap::new(),
                        runs: Vec::new(),
                    };
                    (touched, false)
                });
            if log.main {
                entry.label = log.session.label();
            }
            *here |= within(root, &log.session.cwd) || within(root, &log.cwd);
            for (file, at) in &log.files {
                if *at >= since_ms && inside(root, file) {
                    note(&mut entry.files, file.clone(), *at);
                }
            }
            entry
                .runs
                .extend(log.runs.iter().filter(|(_, end)| *end >= since_ms));
        }
        // Una base de OpenCode ocupada o de otra versión no impide ver lo demás.
        let _ = self.opencode.update(&self.sources.opencode, since_ms);
        for (id, s) in &self.opencode.sessions {
            let files: HashMap<PathBuf, i64> = s
                .files
                .iter()
                .filter(|(f, at)| **at >= since_ms && inside(root, f))
                .map(|(f, at)| (f.clone(), *at))
                .collect();
            let runs = s
                .runs
                .iter()
                .copied()
                .filter(|(_, end)| *end >= since_ms)
                .collect();
            let touched = Touched {
                kind: AgentKind::OpenCode,
                id: id.clone(),
                label: s.label.clone(),
                files,
                runs,
            };
            out.insert(format!("opencode:{id}"), (touched, within(root, &s.cwd)));
        }
        out.into_values()
            // Las órdenes de una sesión que trabaja en otra carpeta no cuentan:
            // no cambian este repositorio.
            .map(|(mut t, here)| {
                if !here && t.files.is_empty() {
                    t.runs.clear();
                }
                t
            })
            .filter(|t| !t.files.is_empty() || !t.runs.is_empty())
            .map(|mut t| {
                if t.label.is_empty() {
                    t.label = "Sesión sin título".into();
                }
                t
            })
            .collect()
    }

    /// Registros que pueden tener ediciones dentro de `root`.
    fn candidates(&self, root: &Path) -> Vec<Candidate> {
        let mut out = Vec::new();
        // Claude agrupa las sesiones por la carpeta donde se abrieron: sirven
        // las abiertas en el repositorio, en una subcarpeta o en una carpeta
        // que lo contiene.
        let target = encode(&root.to_string_lossy());
        if let Ok(dirs) = std::fs::read_dir(&self.sources.claude) {
            for dir in dirs.flatten() {
                let folder = dir.file_name().to_string_lossy().into_owned();
                if !encoded_related(&target, &folder) {
                    continue;
                }
                let base = dir.path();
                for entry in WalkDir::new(&base).max_depth(4).into_iter().flatten() {
                    let path = entry.path();
                    if path.extension().is_none_or(|e| e != "jsonl") {
                        continue;
                    }
                    let Some((id, main)) = claude_owner(&base, path) else {
                        continue;
                    };
                    out.push(Candidate {
                        path: path.to_path_buf(),
                        kind: AgentKind::Claude,
                        id,
                        main,
                        folder: folder.clone(),
                    });
                }
            }
        }
        for entry in WalkDir::new(&self.sources.codex).into_iter().flatten() {
            if entry.path().extension().is_some_and(|e| e == "jsonl") {
                out.push(Candidate {
                    path: entry.path().to_path_buf(),
                    kind: AgentKind::Codex,
                    // Está dentro del registro.
                    id: String::new(),
                    main: true,
                    folder: String::new(),
                });
            }
        }
        for entry in WalkDir::new(&self.sources.kimi)
            .max_depth(6)
            .into_iter()
            .flatten()
        {
            let path = entry.path();
            if entry.file_name() != "wire.jsonl" {
                continue;
            }
            let Some(dir) = crate::usage::kimi::session_dir(path) else {
                continue;
            };
            out.push(Candidate {
                path: path.to_path_buf(),
                kind: AgentKind::Kimi,
                id: dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                main: crate::usage::kimi::is_main(path),
                folder: String::new(),
            });
        }
        out
    }

    /// Lee lo nuevo de un registro. Devuelve su ruta si interesa para `root`.
    fn update(&mut self, c: Candidate, root: &Path, since: SystemTime) -> Option<PathBuf> {
        let meta = std::fs::metadata(&c.path).ok().filter(|m| m.is_file())?;
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if modified < since {
            self.logs.remove(&c.path);
            return None;
        }
        let log = self.logs.entry(c.path.clone()).or_insert_with(|| {
            let mut session = Session {
                agent: c.kind.id().into(),
                id: c.id.clone(),
                ..Default::default()
            };
            let mut cwd = PathBuf::new();
            if c.kind == AgentKind::Kimi {
                kimi::read_state(&mut session, &c.path);
                cwd = session.cwd.clone();
            }
            Log {
                size: 0,
                modified: SystemTime::UNIX_EPOCH,
                offset: 0,
                kind: c.kind,
                main: c.main,
                session,
                cwd,
                folder: c.folder,
                files: HashMap::new(),
                pending: HashMap::new(),
                runs: Vec::new(),
            }
        });
        // Una sesión de Kimi de otra carpeta no se lee.
        if log.kind == AgentKind::Kimi && !paths_related(&log.cwd, root) {
            return None;
        }
        if log.size != meta.len() || log.modified != modified {
            // Reescrito desde cero: se vuelve a leer entero.
            if meta.len() < log.offset {
                log.offset = 0;
                log.files.clear();
                log.pending.clear();
                log.runs.clear();
            }
            let _ = log.read(&c.path);
            log.size = meta.len();
            log.modified = modified;
            if log.kind == AgentKind::Kimi && log.main {
                kimi::read_state(&mut log.session, &c.path);
            }
        }
        Some(c.path)
    }
}

struct Candidate {
    path: PathBuf,
    kind: AgentKind,
    id: String,
    main: bool,
    folder: String,
}

impl Log {
    fn read(&mut self, path: &Path) -> std::io::Result<()> {
        let mut file = File::open(path)?;
        file.seek(SeekFrom::Start(self.offset))?;
        let mut reader = BufReader::with_capacity(1 << 20, file);
        let mut line = Vec::new();
        loop {
            line.clear();
            let n = reader.read_until(b'\n', &mut line)?;
            // Una línea a medio escribir se deja para la próxima vez.
            if n == 0 || line.last() != Some(&b'\n') {
                return Ok(());
            }
            self.offset += n as u64;
            self.line(&line);
        }
    }

    fn line(&mut self, line: &[u8]) {
        let edits = match self.kind {
            AgentKind::Claude => {
                if self.main {
                    claude::apply(&mut self.session, line, &self.folder);
                }
                self.finish_runs(line, b"\"tool_result\"", |v| {
                    v["timestamp"].as_str().and_then(parse_timestamp)
                });
                self.pending.extend(claude_runs(line));
                claude_edit(line).into_iter().collect()
            }
            AgentKind::Codex => {
                codex::apply(&mut self.session, line);
                if let Some(cwd) = codex_cwd(line) {
                    self.cwd = cwd;
                } else if self.cwd.as_os_str().is_empty() {
                    self.cwd = self.session.cwd.clone();
                }
                self.finish_runs(line, b"_output\"", |v| {
                    v["timestamp"].as_str().and_then(parse_timestamp)
                });
                self.pending.extend(codex_runs(line));
                codex_edits(line)
            }
            AgentKind::Kimi => {
                if self.main {
                    kimi::apply(&mut self.session, line);
                }
                self.finish_runs(line, b"\"tool.result\"", |v| v["time"].as_i64());
                self.pending.extend(kimi_runs(line));
                kimi_edits(line)
            }
            _ => Vec::new(),
        };
        for (path, at) in edits {
            if let Some(full) = absolute(&self.cwd, &path) {
                note(&mut self.files, full, at);
            }
        }
    }

    /// Cierra las órdenes cuyo resultado trae la línea.
    fn finish_runs(&mut self, line: &[u8], mark: &[u8], at: impl Fn(&Value) -> Option<i64>) {
        if self.pending.is_empty() || !contains(line, mark) {
            return;
        }
        let done: Vec<String> = self
            .pending
            .keys()
            .filter(|id| contains(line, id.as_bytes()))
            .cloned()
            .collect();
        if done.is_empty() {
            return;
        }
        let Some(end) = serde_json::from_slice::<Value>(line)
            .ok()
            .and_then(|v| at(&v))
        else {
            return;
        };
        for id in done {
            if let Some(start) = self.pending.remove(&id) {
                self.runs.push((start, end));
            }
        }
        // Las que nunca terminaron (el agente se cerró a medias) no se acumulan.
        if self.pending.len() > 64 {
            self.pending.clear();
        }
    }
}

fn note(files: &mut HashMap<PathBuf, i64>, path: PathBuf, at: i64) {
    let last = files.entry(path).or_insert(at);
    *last = (*last).max(at);
}

/// Ruta absoluta y sin `.` ni `..`. `None` si es relativa y no se sabe de qué.
fn absolute(cwd: &Path, path: &str) -> Option<PathBuf> {
    let raw = Path::new(path.trim());
    // En Windows, `\\carpeta` tiene raíz pero no unidad: también vale.
    let joined = if raw.is_absolute() || raw.has_root() {
        raw.to_path_buf()
    } else if cwd.as_os_str().is_empty() {
        return None;
    } else {
        cwd.join(raw)
    };
    let mut out = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    Some(out)
}

/// El archivo está dentro de la carpeta.
fn inside(root: &Path, file: &Path) -> bool {
    crate::git::sessions::relative(root, file).is_some()
}

/// La carpeta es `root` o está dentro.
fn within(root: &Path, dir: &Path) -> bool {
    !dir.as_os_str().is_empty() && (dir == root || inside(root, dir))
}

/// Uno contiene al otro (o son la misma carpeta).
fn paths_related(a: &Path, b: &Path) -> bool {
    !a.as_os_str().is_empty() && (a.starts_with(b) || b.starts_with(a))
}

/// Cómo nombra Claude la carpeta de proyecto de una ruta.
fn encode(path: &str) -> String {
    path.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Las carpetas codificadas son la misma, o una está dentro de la otra.
fn encoded_related(a: &str, b: &str) -> bool {
    let inside = |long: &str, short: &str| {
        long.starts_with(short)
            && (long.len() == short.len() || long.as_bytes()[short.len()] == b'-')
    };
    !b.is_empty() && (inside(a, b) || inside(b, a))
}

/// Sesión a la que pertenece un registro de Claude, y si es el principal. Los
/// subagentes guardan el suyo en `<sesión>/subagents/…`.
fn claude_owner(base: &Path, path: &Path) -> Option<(String, bool)> {
    let rel = path.strip_prefix(base).ok()?;
    let mut parts = rel.components();
    let first = parts.next()?.as_os_str().to_str()?;
    if parts.next().is_none() {
        return claude::session_id(path).map(|id| (id, true));
    }
    claude::is_uuid(first).then(|| (first.to_string(), false))
}

/// Edición de Claude: el resultado de Edit, MultiEdit o Write trae la ruta y el
/// parche aplicado. Si la herramienta falló, el resultado es un texto de error.
pub fn claude_edit(line: &[u8]) -> Option<(String, i64)> {
    if !contains(line, b"\"structuredPatch\"") || !contains(line, b"\"toolUseResult\"") {
        return None;
    }
    #[derive(Deserialize)]
    struct Line {
        timestamp: Option<String>,
        #[serde(rename = "toolUseResult")]
        result: Option<EditResult>,
    }
    #[derive(Deserialize)]
    struct EditResult {
        #[serde(rename = "filePath")]
        path: Option<String>,
        #[serde(rename = "structuredPatch")]
        patch: Option<serde::de::IgnoredAny>,
    }
    let l: Line = serde_json::from_slice(line).ok()?;
    let result = l.result?;
    result.patch?;
    Some((result.path?, parse_timestamp(&l.timestamp?)?))
}

/// Órdenes de terminal que lanza Claude en esta línea: id → inicio.
fn claude_runs(line: &[u8]) -> Vec<(String, i64)> {
    if !contains(line, b"\"tool_use\"") || !contains(line, b"\"name\":\"Bash\"") {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_slice::<Value>(line) else {
        return Vec::new();
    };
    let Some(at) = v["timestamp"].as_str().and_then(parse_timestamp) else {
        return Vec::new();
    };
    v["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["type"] == "tool_use" && b["name"] == "Bash")
        .filter_map(|b| Some((b["id"].as_str()?.to_string(), at)))
        .collect()
}

/// Órdenes de terminal que lanza Codex en esta línea: id → inicio.
fn codex_runs(line: &[u8]) -> Vec<(String, i64)> {
    if !contains(line, b"\"function_call\"") && !contains(line, b"\"local_shell_call\"") {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_slice::<Value>(line) else {
        return Vec::new();
    };
    let p = &v["payload"];
    let shell = match p["type"].as_str() {
        Some("local_shell_call") => true,
        Some("function_call") => p["name"].as_str().is_some_and(|n| SHELLS.contains(&n)),
        _ => false,
    };
    let id = p["call_id"].as_str().or(p["id"].as_str());
    match (shell, id, v["timestamp"].as_str().and_then(parse_timestamp)) {
        (true, Some(id), Some(at)) => vec![(id.to_string(), at)],
        _ => Vec::new(),
    }
}

/// Órdenes de terminal que lanza Kimi en esta línea: id → inicio.
fn kimi_runs(line: &[u8]) -> Vec<(String, i64)> {
    if !contains(line, b"\"tool.call\"") || !SHELLS.iter().any(|s| contains(line, s.as_bytes())) {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_slice::<Value>(line) else {
        return Vec::new();
    };
    let e = &v["event"];
    let shell = e["type"] == "tool.call" && e["name"].as_str().is_some_and(|n| SHELLS.contains(&n));
    match (shell, e["toolCallId"].as_str(), v["time"].as_i64()) {
        (true, Some(id), Some(at)) => vec![(id.to_string(), at)],
        _ => Vec::new(),
    }
}

/// Carpeta en la que trabaja Codex desde esta línea.
fn codex_cwd(line: &[u8]) -> Option<PathBuf> {
    if !contains(line, b"\"turn_context\"") {
        return None;
    }
    let v: Value = serde_json::from_slice(line).ok()?;
    (v["type"] == "turn_context")
        .then(|| v["payload"]["cwd"].as_str().map(PathBuf::from))
        .flatten()
}

/// Archivos que toca Codex: los de sus parches (`apply_patch`), con rutas
/// relativas a su carpeta, y los que confirma al aplicarlos.
pub fn codex_edits(line: &[u8]) -> Vec<(String, i64)> {
    let patch = contains(line, b"Begin Patch");
    let applied = contains(line, b"\"patch_apply_end\"");
    if !patch && !applied {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_slice::<Value>(line) else {
        return Vec::new();
    };
    let Some(at) = v["timestamp"].as_str().and_then(parse_timestamp) else {
        return Vec::new();
    };
    let p = &v["payload"];
    let mut paths = Vec::new();
    if p["type"] == "patch_apply_end" && p["success"] != false {
        paths.extend(
            p["changes"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, _)| k.clone()),
        );
    }
    let call = matches!(
        p["type"].as_str(),
        Some("function_call" | "custom_tool_call" | "local_shell_call")
    );
    if v["type"] == "response_item" && call {
        let mut texts = Vec::new();
        strings(p, 0, &mut texts);
        for t in texts {
            paths.extend(patch_paths(&t));
        }
    }
    paths.into_iter().map(|p| (p, at)).collect()
}

/// Todos los textos de un valor, abriendo también los que son JSON (Codex
/// guarda los argumentos de las herramientas como texto).
fn strings(v: &Value, depth: usize, out: &mut Vec<String>) {
    if depth > 4 {
        return;
    }
    match v {
        Value::String(s) => {
            let t = s.trim_start();
            match (t.starts_with(['{', '[']))
                .then(|| serde_json::from_str::<Value>(t).ok())
                .flatten()
            {
                Some(inner) => strings(&inner, depth + 1, out),
                None => out.push(s.clone()),
            }
        }
        Value::Array(a) => a.iter().for_each(|x| strings(x, depth + 1, out)),
        Value::Object(o) => o.values().for_each(|x| strings(x, depth + 1, out)),
        _ => {}
    }
}

/// Rutas de un parche de `apply_patch`.
pub fn patch_paths(patch: &str) -> Vec<String> {
    const MARKS: [&str; 4] = [
        "*** Add File: ",
        "*** Update File: ",
        "*** Delete File: ",
        "*** Move to: ",
    ];
    patch
        .lines()
        .filter_map(|l| {
            let l = l.trim_start();
            MARKS.iter().find_map(|m| l.strip_prefix(m))
        })
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

/// Kimi apunta cada archivo antes de cambiarlo y, al acabar el turno, la
/// versión final de todos. Las rutas son relativas a su carpeta.
pub fn kimi_edits(line: &[u8]) -> Vec<(String, i64)> {
    let tracked = contains(line, b"\"file_history.tracked\"");
    let checkpoint = contains(line, b"\"file_history.checkpoint\"");
    if !tracked && !checkpoint {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_slice::<Value>(line) else {
        return Vec::new();
    };
    let Some(at) = v["time"].as_i64() else {
        return Vec::new();
    };
    match v["type"].as_str() {
        Some("file_history.tracked") => v["path"]
            .as_str()
            .map(|p| vec![(p.to_string(), at)])
            .unwrap_or_default(),
        Some("file_history.checkpoint") if v["phase"] != "start" => v["entries"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, _)| (k.clone(), at))
            .collect(),
        _ => Vec::new(),
    }
}

// --- OpenCode -----------------------------------------------------------------------

#[derive(Default)]
struct OpenCode {
    /// Último mensaje leído.
    seen_ms: i64,
    /// Sesión principal → lo que editó (con sus subagentes).
    sessions: HashMap<String, OcSession>,
    /// Sesión → su sesión principal.
    roots: HashMap<String, String>,
}

#[derive(Default)]
struct OcSession {
    label: String,
    /// Carpeta de la sesión principal.
    cwd: PathBuf,
    files: HashMap<PathBuf, i64>,
    runs: Vec<(i64, i64)>,
}

/// Esquema de la base: OpenCode 2 o el anterior.
struct Tables {
    sessions: &'static str,
    edits: &'static str,
}

const V2: Tables = Tables {
    sessions: "session_v2",
    edits: "SELECT session_id, time_created, data FROM session_message
            WHERE type = 'assistant' AND time_created > ?1
              AND (data LIKE '%filePath%' OR data LIKE '%patchText%' OR data LIKE '%\"bash\"%')",
};

const V1: Tables = Tables {
    sessions: "session",
    edits: "SELECT session_id, time_created, data FROM part
            WHERE session_id IN (SELECT id FROM session WHERE time_updated > ?1)
              AND time_created > ?1
              AND (data LIKE '%filePath%' OR data LIKE '%patchText%' OR data LIKE '%\"bash\"%')",
};

impl OpenCode {
    fn update(&mut self, db: &Path, since_ms: i64) -> rusqlite::Result<()> {
        if !db.exists() {
            return Ok(());
        }
        let conn = Connection::open_with_flags(
            db,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(Duration::from_millis(500))?;
        let v2 = crate::usage::opencode::is_v2(&conn).unwrap_or(false);
        let tables = if v2 { &V2 } else { &V1 };
        let from = (self.seen_ms - OPENCODE_OVERLAP_MS).max(since_ms);
        let mut found: Vec<(String, i64, String)> = Vec::new();
        {
            let mut rows = conn.prepare(tables.edits)?;
            let mut it = rows.query([from])?;
            while let Some(r) = it.next()? {
                found.push((r.get(0)?, r.get(1)?, r.get(2)?));
            }
        }
        let mut touched = Vec::new();
        for (session, created, data) in found {
            self.seen_ms = self.seen_ms.max(created);
            let Ok(v) = serde_json::from_str::<Value>(&data) else {
                continue;
            };
            // En OpenCode 2 un mensaje lleva sus partes; antes, cada parte iba
            // en su propia fila.
            let parts: Vec<&Value> = match v["content"].as_array() {
                Some(list) => list.iter().collect(),
                None => vec![&v],
            };
            let found: Vec<OcPart> = parts.into_iter().filter_map(opencode_part).collect();
            if found.is_empty() {
                continue;
            }
            let Some((root, cwd)) = self.root_of(&conn, tables, &session)? else {
                continue;
            };
            let entry = self.sessions.entry(root.clone()).or_default();
            if entry.cwd.as_os_str().is_empty() || root == session {
                entry.cwd = cwd.clone();
            }
            for part in found {
                match part {
                    OcPart::Edit(paths, at) => {
                        for p in paths {
                            if let Some(full) = absolute(&cwd, &p) {
                                note(&mut entry.files, full, at.unwrap_or(created));
                            }
                        }
                    }
                    OcPart::Run(run) => {
                        // Al releer el margen hacia atrás se ven otra vez.
                        if !entry.runs.contains(&run) {
                            entry.runs.push(run);
                        }
                    }
                }
            }
            if !touched.contains(&root) {
                touched.push(root);
            }
        }
        for id in touched {
            let label = opencode_label(&conn, tables, v2, &id)?;
            if let Some(s) = self.sessions.get_mut(&id) {
                s.label = label;
            }
        }
        Ok(())
    }

    /// Sesión principal de una sesión (los subagentes de OpenCode son sesiones
    /// hijas) y la carpeta de la sesión que hizo el cambio.
    fn root_of(
        &mut self,
        conn: &Connection,
        tables: &Tables,
        id: &str,
    ) -> rusqlite::Result<Option<(String, PathBuf)>> {
        let query = format!(
            "SELECT parent_id, directory FROM {} WHERE id = ?1",
            tables.sessions
        );
        let mut stmt = conn.prepare_cached(&query)?;
        let mut lookup = |id: &str| -> rusqlite::Result<Option<(Option<String>, String)>> {
            stmt.query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()
        };
        let Some((mut parent, dir)) = lookup(id)? else {
            return Ok(None);
        };
        let cwd = PathBuf::from(dir);
        if let Some(root) = self.roots.get(id) {
            return Ok(Some((root.clone(), cwd)));
        }
        let mut root = id.to_string();
        for _ in 0..8 {
            let Some(p) = parent.filter(|p| !p.is_empty()) else {
                break;
            };
            root = p.clone();
            parent = lookup(&p)?.and_then(|(next, _)| next);
        }
        self.roots.insert(id.to_string(), root.clone());
        Ok(Some((root, cwd)))
    }
}

enum OcPart {
    /// Rutas que cambió una herramienta y cuándo terminó.
    Edit(Vec<String>, Option<i64>),
    /// Una orden de terminal: inicio y fin.
    Run((i64, i64)),
}

fn opencode_part(part: &Value) -> Option<OcPart> {
    if part["type"] != "tool" {
        return None;
    }
    let name = part["name"].as_str().or(part["tool"].as_str())?;
    let state = &part["state"];
    // Una orden cancelada pudo cambiar algo antes de que la cortaran.
    if name == "bash" && matches!(state["status"].as_str(), Some("completed" | "error")) {
        let start = part["time"]["created"]
            .as_i64()
            .or(state["time"]["start"].as_i64())?;
        let end = part["time"]["completed"]
            .as_i64()
            .or(state["time"]["end"].as_i64())?;
        return Some(OcPart::Run((start, end)));
    }
    if !matches!(
        name,
        "edit" | "write" | "multiedit" | "patch" | "apply_patch"
    ) {
        return None;
    }
    if state["status"] != "completed" {
        return None;
    }
    let input = &state["input"];
    let paths = match (input["filePath"].as_str(), input["patchText"].as_str()) {
        (Some(p), _) => vec![p.to_string()],
        (None, Some(patch)) => patch_paths(patch),
        _ => return None,
    };
    let at = part["time"]["completed"]
        .as_i64()
        .or(state["time"]["end"].as_i64());
    Some(OcPart::Edit(paths, at))
}

fn opencode_label(
    conn: &Connection,
    tables: &Tables,
    v2: bool,
    id: &str,
) -> rusqlite::Result<String> {
    let query = format!(
        "SELECT COALESCE(title, '') FROM {} WHERE id = ?1",
        tables.sessions
    );
    let title: String = conn
        .query_row(&query, [id], |r| r.get(0))
        .optional()?
        .unwrap_or_default();
    let mut s = Session {
        // OpenCode pone un título provisional hasta que genera uno.
        title: if title.starts_with("New session") {
            String::new()
        } else {
            title
        },
        ..Default::default()
    };
    if s.title.is_empty() && v2 {
        let first: Option<String> = conn
            .query_row(
                "SELECT data FROM session_message WHERE session_id = ?1 AND type = 'user'
                 ORDER BY seq LIMIT 1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        let prompt = first
            .and_then(|d| serde_json::from_str::<Value>(&d).ok())
            .and_then(|v| v["text"].as_str().and_then(text::clean_prompt));
        s.first_prompt = prompt.unwrap_or_default();
    }
    Ok(s.label())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const A: &str = "aaaaaaaa-b97c-4741-a29f-921b06d64d55";
    const B: &str = "bbbbbbbb-b97c-4741-a29f-921b06d64d55";

    fn sources(dir: &Path) -> Sources {
        Sources {
            claude: dir.join("claude"),
            codex: dir.join("codex"),
            opencode: dir.join("opencode.db"),
            kimi: dir.join("kimi"),
        }
    }

    fn write(path: &Path, lines: &[String]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        for l in lines {
            writeln!(f, "{l}").unwrap();
        }
    }

    fn edit(path: &str, ts: &str) -> String {
        format!(
            r#"{{"type":"user","timestamp":"{ts}","message":{{"content":[{{"type":"tool_result","tool_use_id":"t"}}]}},"toolUseResult":{{"filePath":"{path}","oldString":"a","newString":"b","structuredPatch":[],"originalFile":"…"}}}}"#
        )
    }

    fn prompt(text: &str, ts: &str) -> String {
        format!(
            r#"{{"type":"user","timestamp":"{ts}","cwd":"/p/tienda","message":{{"content":"{text}"}}}}"#
        )
    }

    #[test]
    fn claude_edits_only_when_the_tool_worked() {
        let ok = edit("/p/x.rs", "2026-12-01T10:00:00Z");
        assert_eq!(
            claude_edit(ok.as_bytes()),
            Some(("/p/x.rs".into(), 1_796_119_200_000))
        );
        let failed = r#"{"type":"user","timestamp":"2026-12-01T10:00:00Z","toolUseResult":"Error: structuredPatch no encontrado"}"#;
        assert_eq!(claude_edit(failed.as_bytes()), None);
        let read = r#"{"type":"user","timestamp":"2026-12-01T10:00:00Z","toolUseResult":{"type":"text","file":{"filePath":"/p/x.rs"}}}"#;
        assert_eq!(claude_edit(read.as_bytes()), None);
    }

    #[test]
    fn groups_claude_sessions_and_their_subagents() {
        let dir = tempfile::tempdir().unwrap();
        let s = sources(dir.path());
        let project = s.claude.join("-p-tienda");
        write(
            &project.join(format!("{A}.jsonl")),
            &[
                prompt("arregla el carrito", "2026-12-01T09:59:00Z"),
                edit("/p/tienda/src/carrito.rs", "2026-12-01T10:00:00Z"),
                edit("/p/otra/fuera.rs", "2026-12-01T10:00:00Z"),
            ],
        );
        write(
            &project.join(A).join("subagents").join("agent-1.jsonl"),
            &[edit("/p/tienda/README.md", "2026-12-01T10:05:00Z")],
        );
        // Abierta en una carpeta ajena al repositorio: no se lee.
        write(
            &s.claude.join("-p-otra").join(format!("{B}.jsonl")),
            &[edit("/p/tienda/src/main.rs", "2026-12-01T10:00:00Z")],
        );
        let mut t = Tracker::new(s.clone());
        let now = 1_796_119_200_000 + 3_600_000;
        let found = t.scan(Path::new("/p/tienda"), now);
        assert_eq!(found.len(), 1);
        let a = &found[0];
        assert_eq!((a.kind, a.id.as_str()), (AgentKind::Claude, A));
        assert_eq!(a.label, "arregla el carrito");
        let mut files: Vec<_> = a.files.keys().cloned().collect();
        files.sort();
        assert_eq!(
            files,
            vec![
                PathBuf::from("/p/tienda/README.md"),
                PathBuf::from("/p/tienda/src/carrito.rs")
            ]
        );

        // Lo que se añade después se lee sin empezar de cero.
        write(
            &project.join(format!("{A}.jsonl")),
            &[edit("/p/tienda/src/pago.rs", "2026-12-01T10:30:00Z")],
        );
        let found = t.scan(Path::new("/p/tienda"), now);
        assert_eq!(found[0].files.len(), 3);

        // Pasada la ventana, nada cuenta.
        let later = now + WINDOW_MS + 86_400_000;
        assert!(t.scan(Path::new("/p/tienda"), later).is_empty());
    }

    #[test]
    fn codex_patches_relative_to_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let s = sources(dir.path());
        let call = serde_json::json!({
            "timestamp": "2026-12-01T10:00:00Z",
            "type": "response_item",
            "payload": {
                "type": "function_call",
                "name": "shell",
                "arguments": serde_json::json!({
                    "command": ["apply_patch", "*** Begin Patch\n*** Update File: src/a.rs\n@@\n-x\n+y\n*** Add File: ./docs/b.md\n+hola\n*** End Patch\n"]
                }).to_string()
            }
        });
        let custom = serde_json::json!({
            "timestamp": "2026-12-01T10:01:00Z",
            "type": "response_item",
            "payload": {"type": "custom_tool_call", "name": "apply_patch",
                        "input": "*** Begin Patch\n*** Delete File: viejo.txt\n*** End Patch"}
        });
        let message = serde_json::json!({
            "timestamp": "2026-12-01T10:02:00Z",
            "type": "response_item",
            "payload": {"type": "message", "content": [{"text": "*** Begin Patch\n*** Update File: no.rs"}]}
        });
        write(
            &s.codex.join("2026/12/01/rollout-x.jsonl"),
            &[
                r#"{"timestamp":"2026-12-01T09:59:00Z","type":"session_meta","payload":{"id":"cx1","cwd":"/p/tienda"}}"#.into(),
                r#"{"timestamp":"2026-12-01T09:59:30Z","type":"event_msg","payload":{"type":"user_message","message":"ordena los documentos"}}"#.into(),
                call.to_string(),
                custom.to_string(),
                message.to_string(),
            ],
        );
        let found = Tracker::new(s).scan(Path::new("/p/tienda"), 1_796_119_200_000);
        assert_eq!(found.len(), 1);
        let mut files: Vec<_> = found[0].files.keys().cloned().collect();
        files.sort();
        assert_eq!(
            files,
            vec![
                PathBuf::from("/p/tienda/docs/b.md"),
                PathBuf::from("/p/tienda/src/a.rs"),
                PathBuf::from("/p/tienda/viejo.txt"),
            ]
        );
        assert_eq!(found[0].label, "ordena los documentos");
        assert_eq!(found[0].key(), "codex:cx1");
    }

    #[test]
    fn kimi_file_history() {
        let dir = tempfile::tempdir().unwrap();
        let s = sources(dir.path());
        let session = s.kimi.join("wd_tienda_1").join("session_k1");
        std::fs::create_dir_all(&session).unwrap();
        std::fs::write(
            session.join("state.json"),
            r#"{"cwd":"/p/tienda","title":"Precios nuevos"}"#,
        )
        .unwrap();
        write(
            &session.join("agents/main/wire.jsonl"),
            &[
                r#"{"type":"file_history.tracked","path":"src/precio.rs","time":1796119200000}"#.into(),
                r#"{"type":"file_history.checkpoint","phase":"end","entries":{"src/precio.rs":{},"Cargo.toml":{}},"time":1796119260000}"#.into(),
            ],
        );
        write(
            &session.join("agents/coder/wire.jsonl"),
            &[r#"{"type":"file_history.tracked","path":"/p/tienda/tests/t.rs","time":1796119300000}"#.into()],
        );
        let found = Tracker::new(s).scan(Path::new("/p/tienda"), 1_796_119_400_000);
        assert_eq!(found.len(), 1);
        let k = &found[0];
        assert_eq!(
            (k.id.as_str(), k.label.as_str()),
            ("session_k1", "Precios nuevos")
        );
        assert_eq!(k.files.len(), 3);
        assert_eq!(
            k.files[Path::new("/p/tienda/src/precio.rs")],
            1_796_119_260_000
        );
    }

    #[test]
    fn opencode_tool_parts() {
        let dir = tempfile::tempdir().unwrap();
        let s = sources(dir.path());
        let conn = Connection::open(&s.opencode).unwrap();
        conn.execute_batch(
            "CREATE TABLE session_v2 (id TEXT PRIMARY KEY, parent_id TEXT, directory TEXT NOT NULL,
               title TEXT, time_updated INTEGER NOT NULL);
             CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT NOT NULL,
               type TEXT NOT NULL, seq INTEGER NOT NULL, time_created INTEGER NOT NULL,
               data TEXT NOT NULL);
             INSERT INTO session_v2 VALUES ('ses_1', NULL, '/p/tienda', 'New session - 2026', 1);
             INSERT INTO session_v2 VALUES ('ses_2', 'ses_1', '/p/tienda/web', 'subtarea', 1);",
        )
        .unwrap();
        let msg = |id: &str, session: &str, ty: &str, seq: i64, data: Value| {
            conn.execute(
                "INSERT INTO session_message VALUES (?1, ?2, ?3, ?4, 1796119200000, ?5)",
                rusqlite::params![id, session, ty, seq, data.to_string()],
            )
            .unwrap();
        };
        msg(
            "m0",
            "ses_1",
            "user",
            0,
            serde_json::json!({"text": "cambia el logo"}),
        );
        msg(
            "m1",
            "ses_1",
            "assistant",
            1,
            serde_json::json!({"content": [
                {"type": "tool", "name": "read", "state": {"status": "completed", "input": {"filePath": "/p/tienda/leido.rs"}}},
                {"type": "tool", "name": "edit", "state": {"status": "completed", "input": {"filePath": "/p/tienda/logo.svg"}}, "time": {"completed": 1796119300000i64}},
                {"type": "tool", "name": "write", "state": {"status": "error", "input": {"filePath": "/p/tienda/fallo.rs"}}}
            ]}),
        );
        msg(
            "m2",
            "ses_2",
            "assistant",
            0,
            serde_json::json!({"content": [
                {"type": "tool", "name": "apply_patch", "state": {"status": "completed", "input": {"patchText": "*** Begin Patch\n*** Update File: estilo.css\n*** End Patch"}}}
            ]}),
        );
        drop(conn);
        let found = Tracker::new(s).scan(Path::new("/p/tienda"), 1_796_119_400_000);
        assert_eq!(found.len(), 1);
        let o = &found[0];
        assert_eq!(
            (o.id.as_str(), o.label.as_str()),
            ("ses_1", "cambia el logo")
        );
        let mut files: Vec<_> = o.files.keys().cloned().collect();
        files.sort();
        assert_eq!(
            files,
            vec![
                PathBuf::from("/p/tienda/logo.svg"),
                PathBuf::from("/p/tienda/web/estilo.css")
            ]
        );
    }

    #[test]
    fn command_runs_of_each_agent() {
        let dir = tempfile::tempdir().unwrap();
        let s = sources(dir.path());
        write(
            &s.claude.join("-p-tienda").join(format!("{A}.jsonl")),
            &[
                prompt("formatea", "2026-12-01T09:59:00Z"),
                r#"{"type":"assistant","timestamp":"2026-12-01T10:00:00Z","message":{"content":[{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"cargo fmt"}},{"type":"tool_use","id":"toolu_2","name":"Read","input":{}}]}}"#.into(),
                r#"{"type":"user","timestamp":"2026-12-01T10:00:01Z","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_2","content":"…"}]}}"#.into(),
                r#"{"type":"user","timestamp":"2026-12-01T10:00:09Z","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"ok"}]}}"#.into(),
            ],
        );
        let kimi = s.kimi.join("wd_t").join("session_k");
        std::fs::create_dir_all(&kimi).unwrap();
        std::fs::write(kimi.join("state.json"), r#"{"cwd":"/p/tienda"}"#).unwrap();
        write(
            &kimi.join("agents/main/wire.jsonl"),
            &[
                r#"{"type":"context.append_loop_event","event":{"type":"tool.call","toolCallId":"tool_a","name":"Bash","args":{"command":"npm i"}},"time":1796119200000}"#.into(),
                r#"{"type":"context.append_loop_event","event":{"type":"tool.result","toolCallId":"tool_a","result":{}},"time":1796119230000}"#.into(),
            ],
        );
        write(
            &s.codex.join("2026/12/01/rollout-y.jsonl"),
            &[
                r#"{"timestamp":"2026-12-01T09:59:00Z","type":"session_meta","payload":{"id":"cx","cwd":"/p/tienda"}}"#.into(),
                r#"{"timestamp":"2026-12-01T10:00:00Z","type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{\"command\":[\"make\"]}","call_id":"call_1"}}"#.into(),
                r#"{"timestamp":"2026-12-01T10:00:05Z","type":"response_item","payload":{"type":"function_call_output","call_id":"call_1","output":"ok"}}"#.into(),
            ],
        );
        // Otra carpeta: sus órdenes no cambian este repositorio.
        write(
            &s.claude.join("-p").join(format!("{B}.jsonl")),
            &[
                r#"{"type":"user","timestamp":"2026-12-01T09:59:00Z","cwd":"/p","message":{"content":"hola"}}"#.into(),
                r#"{"type":"assistant","timestamp":"2026-12-01T10:00:00Z","message":{"content":[{"type":"tool_use","id":"toolu_9","name":"Bash","input":{}}]}}"#.into(),
                r#"{"type":"user","timestamp":"2026-12-01T10:00:09Z","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_9"}]}}"#.into(),
            ],
        );
        let mut found = Tracker::new(s).scan(Path::new("/p/tienda"), 1_796_119_400_000);
        found.sort_by_key(|t| t.key());
        let runs: Vec<(String, Vec<(i64, i64)>)> =
            found.iter().map(|t| (t.key(), t.runs.clone())).collect();
        assert_eq!(
            runs,
            vec![
                (
                    format!("claude:{A}"),
                    vec![(1_796_119_200_000, 1_796_119_209_000)]
                ),
                (
                    "codex:cx".into(),
                    vec![(1_796_119_200_000, 1_796_119_205_000)]
                ),
                (
                    "kimi:session_k".into(),
                    vec![(1_796_119_200_000, 1_796_119_230_000)]
                ),
            ]
        );
        assert!(found.iter().all(|t| t.files.is_empty()));
    }

    #[test]
    fn opencode_command_parts() {
        let bash = serde_json::json!({"type": "tool", "name": "bash",
            "state": {"status": "completed", "input": {"command": "ls"}},
            "time": {"created": 10, "completed": 20}});
        assert!(matches!(opencode_part(&bash), Some(OcPart::Run((10, 20)))));
        let old = serde_json::json!({"type": "tool", "tool": "bash",
            "state": {"status": "error", "time": {"start": 1, "end": 2}}});
        assert!(matches!(opencode_part(&old), Some(OcPart::Run((1, 2)))));
        let running = serde_json::json!({"type": "tool", "name": "bash",
            "state": {"status": "running"}, "time": {"created": 10}});
        assert!(opencode_part(&running).is_none());
    }

    #[test]
    fn related_folders() {
        assert!(encoded_related("-p-tienda", "-p-tienda"));
        assert!(encoded_related("-p-tienda", "-p"));
        assert!(encoded_related("-p-tienda", "-p-tienda-src"));
        assert!(!encoded_related("-p-tienda", "-p-tiendas"));
        assert!(!encoded_related("-p-tienda", "-p-otra"));
        assert_eq!(
            absolute(Path::new("/p/t"), "./a/../b.rs"),
            Some(PathBuf::from("/p/t/b.rs"))
        );
        assert_eq!(absolute(Path::new(""), "b.rs"), None);
    }
}
