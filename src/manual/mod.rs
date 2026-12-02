//! Modo Manual: un agente que propone cada cambio y pregunta lo que necesita,
//! y el usuario aprueba o rechaza desde la app antes de que se escriba nada.
//!
//! De momento lo hace Claude Code: es el que permite que cada permiso lo
//! conceda otro programa (su protocolo de SDK).

pub mod attachment;
pub mod change;
pub mod claude;
pub mod diff;

pub use attachment::Attachment;

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use serde_json::Value;

use crate::git::env;

/// Modelo que ofrece el agente.
#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    /// Lo que se le pasa (`opus`, `claude-sonnet-4-6`…).
    pub value: String,
    pub name: String,
    pub description: String,
    /// Versiones anteriores: van al final de la lista.
    pub more: bool,
}

/// Modelos conocidos antes de que el agente diga los suyos.
pub fn default_models() -> Vec<Model> {
    let m = |value: &str, name: &str, description: &str| Model {
        value: value.into(),
        name: name.into(),
        description: description.into(),
        more: false,
    };
    vec![
        m("default", "Predeterminado", "El que recomienda Claude Code"),
        m("opus", "Opus", "Para trabajo complejo"),
        m("sonnet", "Sonnet", "Equilibrado"),
        m("haiku", "Haiku", "El más rápido"),
    ]
}

/// Lo que cuenta el agente.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Arrancó y está listo; trae los modelos que ofrece.
    Ready {
        models: Vec<Model>,
    },
    /// Empezó la conversación.
    Started {
        session: String,
        model: String,
    },
    Text(String),
    /// Usa una herramienta.
    Tool {
        id: String,
        name: String,
        input: Value,
    },
    ToolDone {
        id: String,
        error: bool,
        text: String,
    },
    /// Pide permiso para usar una herramienta (o hace una pregunta).
    Permission {
        request: String,
        tool: String,
        tool_use: String,
        input: Value,
    },
    /// Retiró una petición de permiso (por ejemplo, al detenerlo).
    Withdrawn {
        request: String,
    },
    /// Terminó su turno.
    TurnEnd {
        error: Option<String>,
    },
    /// Rechazó algo que se le pidió (cambiar de modelo…).
    Failed(String),
    /// El proceso terminó; con el motivo si fue un fallo.
    Exited {
        problem: Option<String>,
    },
}

/// Dónde está `claude`.
pub fn program() -> Option<PathBuf> {
    #[cfg(feature = "automation")]
    if let Some(fake) = std::env::var_os("LARVITERM_MANUAL_AGENT") {
        return Some(fake.into());
    }
    env::find(crate::agents::AgentKind::Claude.id_command())
}

/// Un agente en marcha. Al soltarlo se termina su proceso.
pub struct Agent {
    to_agent: Option<mpsc::Sender<String>>,
    child: Arc<Mutex<Child>>,
    pub events: async_channel::Receiver<Event>,
    requests: AtomicU64,
}

impl Agent {
    pub fn start(
        program: &Path,
        cwd: &Path,
        model: Option<&str>,
        resume: Option<&str>,
    ) -> std::io::Result<Self> {
        let mut command = crate::platform::command(program);
        command
            .args(claude::args(model, resume))
            .current_dir(cwd)
            .env("PWD", cwd)
            .env("PATH", env::user_path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // En su grupo, para poder terminar también lo que lance.
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command.spawn()?;
        let stdin = child.stdin.take().expect("stdin con tubería");
        let stdout = child.stdout.take().expect("stdout con tubería");
        let stderr = child.stderr.take().expect("stderr con tubería");
        let child = Arc::new(Mutex::new(child));
        let (events_tx, events) = async_channel::unbounded();

        // Se escribe desde un hilo: un mensaje largo no debe frenar la interfaz.
        let (to_agent, lines) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            let mut stdin = stdin;
            for line in lines {
                if writeln!(stdin, "{line}")
                    .and_then(|_| stdin.flush())
                    .is_err()
                {
                    break;
                }
            }
        });

        let tail = Arc::new(Mutex::new(VecDeque::new()));
        let errors = tail.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let mut tail = errors.lock().unwrap();
                if tail.len() == 12 {
                    tail.pop_front();
                }
                tail.push_back(line);
            }
        });

        let (replies, waiter) = (to_agent.clone(), child.clone());
        std::thread::spawn(move || {
            read(stdout, &events_tx, &replies);
            drop(replies);
            let problem = exit_problem(&waiter, &tail);
            let _ = events_tx.send_blocking(Event::Exited { problem });
        });

        let _ = to_agent.send(claude::initialize());
        Ok(Self {
            to_agent: Some(to_agent),
            child,
            events,
            requests: AtomicU64::new(0),
        })
    }

    fn write(&self, line: String) {
        if let Some(tx) = &self.to_agent {
            let _ = tx.send(line);
        }
    }

    fn request_id(&self) -> String {
        format!(
            "larviterm-{}",
            self.requests.fetch_add(1, Ordering::Relaxed)
        )
    }

    pub fn send(&self, text: &str, images: &[Attachment]) {
        self.write(claude::user_message(text, images));
    }

    pub fn allow(&self, request: &str, input: &Value) {
        self.write(claude::allow(request, input));
    }

    pub fn deny(&self, request: &str, reason: &str) {
        self.write(claude::deny(request, reason));
    }

    pub fn set_model(&self, model: &str) {
        self.write(claude::set_model(&self.request_id(), model));
    }

    pub fn interrupt(&self) {
        self.write(claude::interrupt(&self.request_id()));
    }

    /// Lo termina ya, sin esperar: la app está saliendo.
    pub fn stop_now(&mut self) {
        self.to_agent = None;
        let mut child = self.child.lock().unwrap();
        if !matches!(child.try_wait(), Ok(Some(_))) {
            crate::platform::terminate(&mut child);
        }
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        // Sin entrada termina solo; si está a mitad de algo, se le obliga.
        self.to_agent = None;
        let child = self.child.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            let mut child = child.lock().unwrap();
            if !matches!(child.try_wait(), Ok(Some(_))) {
                crate::platform::terminate(&mut child);
            }
        });
    }
}

fn read(stdout: impl Read, events: &async_channel::Sender<Event>, replies: &mpsc::Sender<String>) {
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        for incoming in claude::parse(&line) {
            match incoming {
                claude::Incoming::Event(e) => {
                    if events.send_blocking(e).is_err() {
                        return;
                    }
                }
                claude::Incoming::Reply(reply) => {
                    let _ = replies.send(reply);
                }
            }
        }
    }
}

/// Por qué terminó, si no fue normal.
fn exit_problem(child: &Mutex<Child>, tail: &Mutex<VecDeque<String>>) -> Option<String> {
    let mut status = None;
    for _ in 0..100 {
        match child.lock().unwrap().try_wait() {
            Ok(Some(s)) => {
                status = Some(s);
                break;
            }
            Ok(None) => {}
            Err(_) => break,
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    // Deja que el hilo de errores lea lo último.
    std::thread::sleep(Duration::from_millis(50));
    if status.is_some_and(|s| s.success()) {
        return None;
    }
    let text = tail.lock().unwrap().iter().cloned().collect::<Vec<_>>();
    let last = text
        .iter()
        .rev()
        .map(|l| l.trim())
        .find(|l| !l.is_empty())
        .map(|l| {
            l.trim_start_matches("error: ")
                .trim_start_matches("Error: ")
        });
    Some(match (last, status.and_then(|s| s.code())) {
        (Some(line), _) if line.contains("unknown option") => format!(
            "Tu versión de Claude Code no admite el Modo Manual ({line}). Actualízala con `claude update`."
        ),
        (Some(line), _) => line.to_string(),
        (None, Some(code)) => format!("Claude Code terminó con el código {code}."),
        (None, None) => "Claude Code se cerró.".into(),
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Un `claude` de mentira: contesta al arranque, pide permiso para editar y
    /// cuenta lo que recibe.
    fn fake(dir: &Path) -> PathBuf {
        let path = dir.join("claude");
        std::fs::write(
            &path,
            r#"#!/bin/sh
read init
printf '%s\n' '{"type":"control_response","response":{"subtype":"success","request_id":"larviterm-init","response":{"models":[{"value":"haiku","displayName":"Haiku"}]}}}'
read user
printf '%s\n' '{"type":"system","subtype":"init","session_id":"s1","model":"m"}'
printf '%s\n' '{"type":"control_request","request_id":"h1","request":{"subtype":"hook_callback"}}'
printf '%s\n' '{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Edit","tool_use_id":"t1","input":{"file_path":"a"}}}'
read hook
read answer
case "$answer" in *'"allow"'*) printf '%s\n' '{"type":"result","subtype":"success","is_error":false}';; esac
echo "adiós" >&2
exit 3
"#,
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn talks_to_the_agent() {
        let dir = tempfile::tempdir().unwrap();
        let agent = Agent::start(&fake(dir.path()), dir.path(), None, None).unwrap();
        let next = || agent.events.recv_blocking().unwrap();
        assert!(matches!(next(), Event::Ready { models } if models[0].value == "haiku"));
        agent.send("hola", &[]);
        assert!(matches!(next(), Event::Started { session, .. } if session == "s1"));
        let Event::Permission { request, tool, .. } = next() else {
            panic!("se esperaba un permiso");
        };
        assert_eq!((request.as_str(), tool.as_str()), ("r1", "Edit"));
        agent.allow(&request, &serde_json::json!({"file_path": "a"}));
        assert_eq!(next(), Event::TurnEnd { error: None });
        assert_eq!(
            next(),
            Event::Exited {
                problem: Some("adiós".into())
            }
        );
    }

    #[test]
    fn closing_stops_the_agent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claude");
        std::fs::write(&path, "#!/bin/sh\ntrap '' TERM\nsleep 30\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let agent = Agent::start(&path, dir.path(), Some("haiku"), None).unwrap();
        let pid = agent.child.lock().unwrap().id() as i32;
        let events = agent.events.clone();
        let started = std::time::Instant::now();
        drop(agent);
        assert!(matches!(events.recv_blocking(), Ok(Event::Exited { .. })));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_ne!(unsafe { libc::kill(pid, 0) }, 0, "sigue vivo");
    }
}
