//! Panel del Modo Manual: se le dice al agente lo que se necesita, él enumera
//! los archivos que va a tocar y cada cambio espera a que el usuario entre en
//! el archivo y lo apruebe. Sus preguntas se contestan aquí, con sus opciones.

use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, ClipboardEntry, Context, Entity, EventEmitter, ExternalPaths, FocusHandle,
    Focusable, FontWeight, HighlightStyle, ImageFormat, PathPromptOptions, ScrollHandle,
    SharedString, StyledText, Subscription, Task, Window, div, prelude::*, px,
};
use serde_json::{Map, Value, json};

use super::components::{Ellipsis, icon, icon_button, tip};
use super::controls::{Kind, button, field, menu, menu_row, menu_separator};
use super::input::{InputEvent, TextInput};
use super::label::label;
use super::scrollbar::scrollbar;
use super::text_area::{AreaEvent, TextArea};
use crate::agents::AgentState;
use crate::assets::Icon;
use crate::config::Settings;
use crate::git::diff::LineKind;
use crate::manual::diff::{self, Hunk};
use crate::manual::{self, Agent, Attachment, Event, Model, attachment, change};
use crate::theme::{ActiveTheme, Theme, alpha, hex};

/// Líneas de diff que se dibujan por cambio; el resto se ve en el archivo.
const MAX_LINES: usize = 1_500;

pub enum ManualEvent {
    Focused,
    /// Cambió su estado, su modelo o lo que espera del usuario.
    Changed,
    OpenFile(PathBuf),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Starting,
    Ready,
    Working,
    Exited,
    /// Claude Code no está instalado.
    Missing,
}

#[derive(Clone, Debug, PartialEq)]
enum Decision {
    Allow,
    Deny(String),
}

#[derive(Clone, Debug, PartialEq)]
enum Outcome {
    Applied,
    Failed(String),
    /// Se escribió sin pasar por la app: no debería ocurrir nunca.
    Unreviewed,
    /// El agente lo retiró o terminó antes de pedirlo.
    Withdrawn,
}

type Preview = Result<(Vec<Hunk>, bool), String>;

struct Change {
    tool_use: String,
    tool: String,
    input: Value,
    path: PathBuf,
    /// Mensaje del usuario al que responde.
    turn: usize,
    /// Petición de permiso, cuando el agente ya espera la respuesta.
    request: Option<String>,
    decision: Option<Decision>,
    /// La decisión ya se le envió.
    sent: bool,
    outcome: Option<Outcome>,
    preview: Preview,
}

impl Change {
    /// Aún falta que el usuario decida.
    fn open(&self) -> bool {
        self.decision.is_none() && self.outcome.is_none()
    }

    fn status(&self) -> (&'static str, Tone) {
        match (&self.outcome, &self.decision) {
            (Some(Outcome::Applied), _) => ("Aplicado", Tone::Good),
            (Some(Outcome::Failed(_)), _) => ("No se aplicó", Tone::Bad),
            (Some(Outcome::Unreviewed), _) => ("Aplicado sin revisar", Tone::Bad),
            (Some(Outcome::Withdrawn), _) => ("Retirado", Tone::Faint),
            (None, Some(Decision::Allow)) => ("Aprobado", Tone::Good),
            (None, Some(Decision::Deny(_))) => ("Rechazado", Tone::Faint),
            (None, None) if self.request.is_some() => ("Por revisar", Tone::Warn),
            (None, None) => ("Por revisar", Tone::Warn),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Good,
    Warn,
    Bad,
    Faint,
}

struct Ask {
    header: String,
    question: String,
    multi: bool,
    /// Etiqueta y descripción.
    options: Vec<(String, String)>,
    chosen: Vec<usize>,
    /// «Otra respuesta», escrita por el usuario.
    other: Entity<TextInput>,
    use_other: bool,
}

#[derive(Clone, PartialEq)]
enum Asked {
    Open,
    Answered(Vec<String>),
    Skipped,
    Withdrawn,
}

struct Question {
    request: String,
    input: Value,
    asks: Vec<Ask>,
    state: Asked,
    _subscriptions: Vec<Subscription>,
}

/// Permiso para algo que no es un cambio ni una pregunta.
struct Request {
    request: String,
    tool: String,
    input: Value,
    state: Option<bool>,
}

enum Item {
    /// Lo que escribió y los nombres de las imágenes que adjuntó.
    User(String, Vec<String>),
    /// Lo que dijo el agente en un turno en que no propuso nada.
    Text(String),
    /// Los archivos que tocan los cambios de un turno, cada uno para revisarlo.
    Files(usize),
    Question(usize),
    Request(usize),
    Notice(String, bool),
}

pub struct ManualView {
    focus: FocusHandle,
    cwd: PathBuf,
    /// Modelo elegido; `None` es el predeterminado.
    model: Option<String>,
    models: Vec<Model>,
    /// Modelo que respondió de verdad.
    resolved: Option<String>,
    model_menu: bool,
    agent: Option<Agent>,
    phase: Phase,
    session: Option<String>,
    /// Intenta reanudar `session` y aún no ha empezado.
    resuming: bool,
    items: Vec<Item>,
    /// Mensajes enviados: agrupa los cambios de cada uno.
    turn: usize,
    /// Lo último que escribió en este turno: no se muestra si propuso algo.
    turn_text: Option<String>,
    /// Cambios, preguntas y permisos que trajo este turno.
    turn_output: usize,
    /// Qué está leyendo o buscando ahora.
    activity: Option<String>,
    changes: Vec<Change>,
    questions: Vec<Question>,
    requests: Vec<Request>,
    /// Archivo que se está revisando.
    review: Option<PathBuf>,
    input: Entity<TextArea>,
    /// Imágenes que irán con el próximo mensaje.
    attachments: Vec<Attachment>,
    /// Por qué no se pudo adjuntar lo último.
    attach_error: Option<String>,
    reason: Entity<TextInput>,
    scroll: ScrollHandle,
    review_scroll: ScrollHandle,
    model_scroll: ScrollHandle,
    listener: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ManualEvent> for ManualView {}

impl Focusable for ManualView {
    /// El teclado va directo al campo de instrucciones.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl ManualView {
    pub fn new(
        cwd: PathBuf,
        model: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let input =
            cx.new(|cx| TextArea::new("Indica qué necesitas…", 40., 160., cx).submit_on_enter());
        let reason = cx.new(|cx| TextInput::new("Motivo para rechazar (opcional)", cx));
        let subscriptions = vec![
            cx.on_focus_in(&focus, window, |_, _, cx| cx.emit(ManualEvent::Focused)),
            cx.subscribe(&input, |v, _, event, cx| match event {
                AreaEvent::Submit => v.submit(cx),
                AreaEvent::Cancel => v.back(cx),
                AreaEvent::Changed => cx.notify(),
            }),
            cx.subscribe(&reason, |v, _, event, cx| match event {
                InputEvent::Submit { .. } => v.reject_file(cx),
                InputEvent::Cancel => v.back(cx),
                _ => {}
            }),
        ];
        let mut view = Self {
            focus,
            cwd,
            model: model.filter(|m| m != "default"),
            models: manual::default_models(),
            resolved: None,
            model_menu: false,
            agent: None,
            phase: Phase::Starting,
            session: None,
            resuming: false,
            items: Vec::new(),
            turn: 0,
            turn_text: None,
            turn_output: 0,
            activity: None,
            changes: Vec::new(),
            questions: Vec::new(),
            requests: Vec::new(),
            review: None,
            input,
            attachments: Vec::new(),
            attach_error: None,
            reason,
            scroll: ScrollHandle::new(),
            review_scroll: ScrollHandle::new(),
            model_scroll: ScrollHandle::new(),
            listener: Task::ready(()),
            _subscriptions: subscriptions,
        };
        view.start(None, cx);
        view
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// Nombre del modelo para mostrarlo.
    pub fn model_name(&self) -> String {
        let value = self.model.as_deref().unwrap_or("default");
        self.models
            .iter()
            .find(|m| m.value == value)
            .map(|m| m.name.clone())
            .unwrap_or_else(|| value.to_string())
    }

    /// Estado para la pestaña y la cabecera, como el de un agente.
    pub fn state(&self) -> Option<AgentState> {
        if self.waiting_for_you() > 0 {
            return Some(AgentState::NeedsInput);
        }
        match self.phase {
            Phase::Working | Phase::Starting => Some(AgentState::Working),
            Phase::Ready => Some(AgentState::Idle),
            Phase::Exited | Phase::Missing => None,
        }
    }

    /// Cambios sin decidir, preguntas y permisos abiertos.
    pub fn waiting_for_you(&self) -> usize {
        self.changes.iter().filter(|c| c.open()).count()
            + self
                .questions
                .iter()
                .filter(|q| q.state == Asked::Open)
                .count()
            + self.requests.iter().filter(|r| r.state.is_none()).count()
    }

    /// «2 cambios por revisar · 1 pregunta sin responder»
    fn pending_text(&self) -> Option<String> {
        let changes = self.changes.iter().filter(|c| c.open()).count();
        let questions = self
            .questions
            .iter()
            .filter(|q| q.state == Asked::Open)
            .count();
        let requests = self.requests.iter().filter(|r| r.state.is_none()).count();
        let plural = |n: usize, one: &str, many: &str| match n {
            0 => None,
            1 => Some(format!("1 {one}")),
            n => Some(format!("{n} {many}")),
        };
        let parts: Vec<String> = [
            plural(changes, "cambio por revisar", "cambios por revisar"),
            plural(
                questions,
                "pregunta sin responder",
                "preguntas sin responder",
            ),
            plural(requests, "permiso por decidir", "permisos por decidir"),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!parts.is_empty()).then(|| parts.join(" · "))
    }

    /// Termina el agente sin esperar: la app está saliendo.
    pub fn shutdown(&mut self) {
        if let Some(agent) = &mut self.agent {
            agent.stop_now();
        }
    }

    /// Hay un agente trabajando o algo sin revisar que se perdería al cerrar.
    pub fn busy(&self) -> bool {
        self.phase == Phase::Working || self.waiting_for_you() > 0
    }

    // --- Agente ---------------------------------------------------------------------

    fn start(&mut self, resume: Option<String>, cx: &mut Context<Self>) {
        self.phase = Phase::Starting;
        self.resuming = resume.is_some();
        let (cwd, model) = (self.cwd.clone(), self.model.clone());
        self.listener = cx.spawn(async move |this, cx| {
            // Buscar el programa puede esperar al PATH del shell: fuera de la interfaz.
            let started = cx
                .background_executor()
                .spawn(async move {
                    let program = manual::program()?;
                    Some(Agent::start(
                        &program,
                        &cwd,
                        model.as_deref(),
                        resume.as_deref(),
                    ))
                })
                .await;
            let events = this.update(cx, |v, cx| {
                let events = match started {
                    None => {
                        v.phase = Phase::Missing;
                        None
                    }
                    Some(Err(e)) => {
                        v.phase = Phase::Exited;
                        v.notice(format!("No se pudo abrir Claude Code: {e}"), true);
                        None
                    }
                    Some(Ok(agent)) => {
                        let events = agent.events.clone();
                        v.agent = Some(agent);
                        Some(events)
                    }
                };
                v.changed(cx);
                events
            });
            let Ok(Some(events)) = events else {
                return;
            };
            while let Ok(event) = events.recv().await {
                if this.update(cx, |v, cx| v.on_event(event, cx)).is_err() {
                    break;
                }
            }
        });
    }

    fn on_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Ready { mut models } => {
                // Las versiones anteriores, al final.
                models.sort_by_key(|m| m.more);
                if !models.is_empty() {
                    self.models = models;
                }
                if self.phase == Phase::Starting {
                    self.phase = Phase::Ready;
                }
            }
            Event::Started { session, model } => {
                self.resuming = false;
                self.session = Some(session).filter(|s| !s.is_empty());
                self.resolved = Some(model).filter(|m| !m.is_empty());
            }
            // El usuario juzga por los cambios: el texto solo se guarda por si el
            // turno acaba sin ellos.
            Event::Text(text) => self.turn_text = Some(text),
            Event::Tool { id, name, input } => self.on_tool(id, name, input),
            Event::ToolDone { id, error, text } => self.on_tool_done(&id, error, text),
            Event::Permission {
                request,
                tool,
                tool_use,
                input,
            } => self.on_permission(request, tool, tool_use, input, cx),
            Event::Withdrawn { request } => self.withdraw(&request),
            Event::TurnEnd { error } => {
                if self.phase != Phase::Exited {
                    self.phase = Phase::Ready;
                }
                self.activity = None;
                let said = self.turn_text.take();
                if error.is_none()
                    && let Some(text) = leftover(said.as_deref(), self.turn_output)
                {
                    self.push(Item::Text(text));
                }
                // Con el turno terminado (o detenido) ya no espera nada: lo que
                // quede sin decidir, o aprobado sin escribirse, no se aplicará.
                for c in &mut self.changes {
                    let stale = c.open() || c.decision == Some(Decision::Allow);
                    if stale && c.outcome.is_none() {
                        c.outcome = Some(Outcome::Withdrawn);
                    }
                }
                for q in &mut self.questions {
                    if q.state == Asked::Open {
                        q.state = Asked::Withdrawn;
                    }
                }
                for r in &mut self.requests {
                    r.state.get_or_insert(false);
                }
                if let Some(e) = error.filter(|e| !e.is_empty()) {
                    self.notice(e, true);
                }
            }
            Event::Failed(text) => self.notice(text, true),
            Event::Exited { problem } => {
                // Si no pudo reanudarla (no se guardó), la próxima vez empieza otra.
                if std::mem::take(&mut self.resuming) {
                    self.session = None;
                }
                self.agent = None;
                self.phase = Phase::Exited;
                for c in &mut self.changes {
                    if c.open() || (c.decision.is_some() && c.outcome.is_none()) {
                        c.outcome = Some(Outcome::Withdrawn);
                    }
                }
                for q in &mut self.questions {
                    if q.state == Asked::Open {
                        q.state = Asked::Withdrawn;
                    }
                }
                for r in &mut self.requests {
                    r.state.get_or_insert(false);
                }
                self.notice(
                    problem.unwrap_or_else(|| "La sesión de Claude Code terminó.".into()),
                    true,
                );
            }
        }
        self.changed(cx);
    }

    fn on_tool(&mut self, id: String, name: String, input: Value) {
        if change::is_edit(&name) {
            if self.changes.iter().any(|c| c.tool_use == id) {
                return;
            }
            let path = change::target(&input, &self.cwd).unwrap_or_default();
            let preview = preview(&name, &input, &self.cwd);
            self.changes.push(Change {
                tool_use: id,
                tool: name,
                input,
                path,
                turn: self.turn,
                request: None,
                decision: None,
                sent: false,
                outcome: None,
                preview,
            });
            self.turn_output += 1;
            self.activity = None;
            // Un solo bloque de archivos por turno, donde aparece el primero.
            let turn = self.turn;
            if !self
                .items
                .iter()
                .any(|i| matches!(i, Item::Files(t) if *t == turn))
            {
                self.push(Item::Files(turn));
            }
            return;
        }
        if name == "AskUserQuestion" {
            // Llega con su petición de permiso.
            return;
        }
        self.activity = Some(describe(&name, &input, &self.cwd));
    }

    fn on_tool_done(&mut self, id: &str, error: bool, text: String) {
        let Some(i) = self.changes.iter().position(|c| c.tool_use == id) else {
            return;
        };
        let c = &mut self.changes[i];
        if matches!(c.decision, Some(Decision::Deny(_))) {
            return;
        }
        c.outcome = Some(if error {
            Outcome::Failed(text)
        } else if c.decision == Some(Decision::Allow) {
            Outcome::Applied
        } else {
            Outcome::Unreviewed
        });
        if c.outcome == Some(Outcome::Unreviewed) {
            let name = relative(&c.path, &self.cwd);
            self.notice(
                format!("«{name}» se cambió sin pasar por tu aprobación. Revisa el archivo."),
                true,
            );
        }
        // Lo que queda pendiente en ese archivo se mide sobre lo nuevo.
        let path = self.changes[i].path.clone();
        self.refresh_previews(&path);
    }

    fn refresh_previews(&mut self, path: &Path) {
        let cwd = self.cwd.clone();
        for c in &mut self.changes {
            if c.path == path && c.outcome.is_none() {
                c.preview = preview(&c.tool, &c.input, &cwd);
            }
        }
    }

    fn on_permission(
        &mut self,
        request: String,
        tool: String,
        tool_use: String,
        input: Value,
        cx: &mut Context<Self>,
    ) {
        if change::is_edit(&tool) {
            let i = match self.changes.iter().position(|c| c.tool_use == tool_use) {
                Some(i) => i,
                None => {
                    self.on_tool(tool_use.clone(), tool.clone(), input.clone());
                    self.changes.len() - 1
                }
            };
            let cwd = self.cwd.clone();
            let c = &mut self.changes[i];
            c.request = Some(request);
            c.preview = preview(&tool, &input, &cwd);
            c.path = change::target(&input, &cwd).unwrap_or_else(|| c.path.clone());
            c.input = input;
            // Ya decidido mientras esperaba en la cola.
            self.send_decision(i);
            return;
        }
        if tool == "AskUserQuestion" {
            let asks = parse_asks(&input, cx);
            if asks.is_empty() {
                if let Some(agent) = &self.agent {
                    agent.deny(&request, "La pregunta no traía opciones.");
                }
                return;
            }
            let subscriptions = asks
                .iter()
                .enumerate()
                .map(|(a, ask)| {
                    let q = self.questions.len();
                    cx.subscribe(&ask.other, move |v, input, event, cx| match event {
                        InputEvent::Changed => {
                            let filled = !input.read(cx).text().trim().is_empty();
                            if let Some(ask) =
                                v.questions.get_mut(q).and_then(|q| q.asks.get_mut(a))
                            {
                                ask.use_other = filled;
                                if filled && !ask.multi {
                                    ask.chosen.clear();
                                }
                            }
                            cx.notify();
                        }
                        InputEvent::Submit { .. } => v.answer(q, cx),
                        _ => {}
                    })
                })
                .collect();
            self.turn_output += 1;
            self.activity = None;
            self.questions.push(Question {
                request,
                input,
                asks,
                state: Asked::Open,
                _subscriptions: subscriptions,
            });
            self.push(Item::Question(self.questions.len() - 1));
            return;
        }
        self.turn_output += 1;
        self.requests.push(Request {
            request,
            tool,
            input,
            state: None,
        });
        self.push(Item::Request(self.requests.len() - 1));
    }

    fn withdraw(&mut self, request: &str) {
        for c in &mut self.changes {
            if c.request.as_deref() == Some(request) && c.outcome.is_none() {
                c.outcome = Some(Outcome::Withdrawn);
            }
        }
        for q in &mut self.questions {
            if q.request == request && q.state == Asked::Open {
                q.state = Asked::Withdrawn;
            }
        }
        for r in &mut self.requests {
            if r.request == request {
                r.state.get_or_insert(false);
            }
        }
    }

    /// Envía la decisión de un cambio si el agente ya la espera.
    fn send_decision(&mut self, i: usize) {
        let c = &mut self.changes[i];
        let (Some(request), Some(decision), false) = (&c.request, &c.decision, c.sent) else {
            return;
        };
        let Some(agent) = &self.agent else {
            return;
        };
        match decision {
            Decision::Allow => agent.allow(request, &c.input),
            Decision::Deny(reason) => {
                let text = if reason.is_empty() {
                    "El usuario rechazó este cambio.".to_string()
                } else {
                    format!("El usuario rechazó este cambio. Motivo: {reason}")
                };
                agent.deny(request, &text);
            }
        }
        c.sent = true;
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().trim().to_string();
        if text.is_empty() && self.attachments.is_empty() {
            return;
        }
        if self.phase == Phase::Missing {
            return;
        }
        if self.agent.is_none() && self.phase == Phase::Exited {
            // Sigue la misma conversación si Claude Code la guardó.
            self.start(self.session.clone(), cx);
        }
        self.input.update(cx, |a, cx| a.set_text("", cx));
        let images = std::mem::take(&mut self.attachments);
        self.attach_error = None;
        self.review = None;
        let names = images.iter().map(|a| a.name.clone()).collect();
        self.push(Item::User(text.clone(), names));
        self.scroll.scroll_to_bottom();
        self.phase = Phase::Working;
        self.turn += 1;
        self.turn_text = None;
        self.turn_output = 0;
        match &self.agent {
            Some(agent) => agent.send(&text, &images),
            // Aún arrancando: se envía en cuanto esté.
            None => self.send_when_started(text, images, cx),
        }
        self.changed(cx);
    }

    fn send_when_started(&mut self, text: String, images: Vec<Attachment>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            for _ in 0..200 {
                let sent = this.update(cx, |v, _| match (&v.agent, v.phase) {
                    (Some(agent), _) => {
                        agent.send(&text, &images);
                        true
                    }
                    (None, Phase::Exited | Phase::Missing) => true,
                    _ => false,
                });
                if !matches!(sent, Ok(false)) {
                    return;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(50))
                    .await;
            }
        })
        .detach();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(agent) = &self.agent {
            agent.interrupt();
        }
        cx.notify();
    }

    fn restart(&mut self, cx: &mut Context<Self>) {
        self.agent = None;
        self.start(self.session.clone(), cx);
        self.notice("Sesión reanudada.".into(), false);
        self.changed(cx);
    }

    fn choose_model(&mut self, value: String, cx: &mut Context<Self>) {
        self.model_menu = false;
        let value = Some(value).filter(|v| v != "default");
        if value == self.model {
            return cx.notify();
        }
        self.model = value;
        if let Some(agent) = &self.agent {
            agent.set_model(self.model.as_deref().unwrap_or("default"));
        }
        // Antes de empezar ya se ve arriba; después, queda en la conversación.
        if self.items.iter().any(|i| matches!(i, Item::User(..))) {
            let name = self.model_name();
            self.notice(format!("Modelo: {name}"), false);
        }
        self.changed(cx);
    }

    // --- Imágenes adjuntas -----------------------------------------------------------

    fn attach_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let mut errors = Vec::new();
        for path in paths {
            match attachment::from_path(path) {
                Ok(a) => self.attachments.push(a),
                Err(e) => errors.push(e),
            }
        }
        self.attach_error = (!errors.is_empty()).then(|| errors.join(" "));
        cx.notify();
    }

    /// Adjunta las imágenes del portapapeles; `false` si no había ninguna y
    /// hay que pegar el texto como siempre.
    fn paste_images(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(item) = cx.read_from_clipboard() else {
            return false;
        };
        let images: Vec<_> = item
            .entries()
            .iter()
            .filter_map(|e| match e {
                ClipboardEntry::Image(image) => Some(image),
                _ => None,
            })
            .collect();
        if images.is_empty() {
            return false;
        }
        let mut errors = Vec::new();
        for image in images {
            let name = format!("Imagen pegada {}", self.attachments.len() + 1);
            let attached = match clipboard_media(image.format) {
                Some(media) => attachment::from_bytes(name, media, image.bytes.clone()),
                None => Err(
                    "La imagen pegada no es PNG, JPEG, GIF ni WebP: guárdala en uno de esos formatos y adjúntala."
                        .to_string(),
                ),
            };
            match attached {
                Ok(a) => self.attachments.push(a),
                Err(e) => errors.push(e),
            }
        }
        self.attach_error = (!errors.is_empty()).then(|| errors.join(" "));
        cx.notify();
        true
    }

    fn pick_images(&mut self, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Adjuntar".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = answer.await {
                let _ = this.update(cx, |v, cx| v.attach_paths(&paths, cx));
            }
        })
        .detach();
    }

    fn unattach(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.attachments.len() {
            self.attachments.remove(i);
        }
        self.attach_error = None;
        cx.notify();
    }

    // --- Revisión ---------------------------------------------------------------------

    fn open_review(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.review = Some(path);
        self.model_menu = false;
        self.review_scroll.set_offset(gpui::point(px(0.), px(0.)));
        cx.notify();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if self.review.take().is_some() {
            self.reason.update(cx, |r, cx| r.set_text("", cx));
            cx.notify();
        }
    }

    fn decide(&mut self, i: usize, decision: Decision, cx: &mut Context<Self>) {
        let Some(c) = self.changes.get_mut(i) else {
            return;
        };
        if !c.open() {
            return;
        }
        c.decision = Some(decision);
        self.send_decision(i);
        self.after_decision(cx);
    }

    fn decide_file(&mut self, decision: Decision, cx: &mut Context<Self>) {
        let Some(path) = self.review.clone() else {
            return;
        };
        let open: Vec<usize> = (0..self.changes.len())
            .filter(|i| self.changes[*i].path == path && self.changes[*i].open())
            .collect();
        for i in open {
            self.changes[i].decision = Some(decision.clone());
            self.send_decision(i);
        }
        self.after_decision(cx);
    }

    fn reject_file(&mut self, cx: &mut Context<Self>) {
        if self.review.is_some() {
            let reason = self.reason.read(cx).text().trim().to_string();
            self.decide_file(Decision::Deny(reason), cx);
        }
    }

    fn reject(&mut self, i: usize, cx: &mut Context<Self>) {
        let reason = self.reason.read(cx).text().trim().to_string();
        self.decide(i, Decision::Deny(reason), cx);
    }

    /// Con el archivo revisado, pasa al siguiente que espera o vuelve.
    fn after_decision(&mut self, cx: &mut Context<Self>) {
        self.reason.update(cx, |r, cx| r.set_text("", cx));
        if let Some(path) = &self.review
            && !self.changes.iter().any(|c| &c.path == path && c.open())
        {
            self.review = self
                .files(None)
                .into_iter()
                .find(|f| f.open > 0)
                .map(|f| f.path);
        }
        self.changed(cx);
    }

    // --- Preguntas y permisos ---------------------------------------------------------

    fn pick(&mut self, q: usize, a: usize, option: usize, cx: &mut Context<Self>) {
        let Some(ask) = self.questions.get_mut(q).and_then(|q| q.asks.get_mut(a)) else {
            return;
        };
        if ask.multi {
            match ask.chosen.iter().position(|c| *c == option) {
                Some(at) => {
                    ask.chosen.remove(at);
                }
                None => ask.chosen.push(option),
            }
        } else {
            ask.chosen = vec![option];
            ask.use_other = false;
        }
        // Una sola pregunta de una opción: basta con elegirla.
        let single = self.questions[q].asks.len() == 1 && !self.questions[q].asks[0].multi;
        if single {
            self.answer(q, cx);
        } else {
            cx.notify();
        }
    }

    /// Respuestas de cada pregunta, si todas tienen alguna.
    fn answers(&self, q: usize, cx: &App) -> Option<Vec<String>> {
        let question = self.questions.get(q)?;
        question
            .asks
            .iter()
            .map(|ask| {
                let mut parts: Vec<String> = ask
                    .chosen
                    .iter()
                    .filter_map(|i| ask.options.get(*i).map(|o| o.0.clone()))
                    .collect();
                let other = ask.other.read(cx).text().trim().to_string();
                if ask.use_other && !other.is_empty() {
                    parts.push(other);
                }
                (!parts.is_empty()).then(|| parts.join(", "))
            })
            .collect()
    }

    fn answer(&mut self, q: usize, cx: &mut Context<Self>) {
        let Some(answers) = self.answers(q, cx) else {
            return cx.notify();
        };
        let question = &mut self.questions[q];
        if question.state != Asked::Open {
            return;
        }
        let mut input = question.input.as_object().cloned().unwrap_or_else(Map::new);
        let map: Map<String, Value> = question
            .asks
            .iter()
            .zip(&answers)
            .map(|(ask, answer)| (ask.question.clone(), json!(answer)))
            .collect();
        input.insert("answers".into(), Value::Object(map));
        if let Some(agent) = &self.agent {
            agent.allow(&question.request, &Value::Object(input));
        }
        question.state = Asked::Answered(answers);
        self.changed(cx);
    }

    fn skip(&mut self, q: usize, cx: &mut Context<Self>) {
        let Some(question) = self.questions.get_mut(q) else {
            return;
        };
        if question.state != Asked::Open {
            return;
        }
        if let Some(agent) = &self.agent {
            agent.deny(
                &question.request,
                "El usuario prefirió no responder. Sigue con tu mejor criterio o pregunta de otra forma.",
            );
        }
        question.state = Asked::Skipped;
        self.changed(cx);
    }

    fn permit(&mut self, r: usize, allow: bool, cx: &mut Context<Self>) {
        let Some(req) = self.requests.get_mut(r) else {
            return;
        };
        if req.state.is_some() {
            return;
        }
        if let Some(agent) = &self.agent {
            if allow {
                agent.allow(&req.request, &req.input);
            } else {
                agent.deny(&req.request, "El usuario no lo permitió.");
            }
        }
        req.state = Some(allow);
        self.changed(cx);
    }

    // --- Utilidades ---------------------------------------------------------------------

    fn push(&mut self, item: Item) {
        // Si se estaba leyendo el final, se sigue mostrando lo nuevo.
        let (offset, max) = (self.scroll.offset().y, self.scroll.max_offset().height);
        if max - (-offset) < px(80.) {
            self.scroll.scroll_to_bottom();
        }
        self.items.push(item);
    }

    fn notice(&mut self, text: String, error: bool) {
        self.push(Item::Notice(text, error));
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(ManualEvent::Changed);
        cx.notify();
    }

    /// Archivos que tocan los cambios (de un turno, o de todos), en el orden
    /// en que aparecieron.
    fn files(&self, turn: Option<usize>) -> Vec<FileSummary> {
        let mut out: Vec<FileSummary> = Vec::new();
        for c in self
            .changes
            .iter()
            .filter(|c| turn.is_none_or(|t| c.turn == t))
        {
            let (added, removed) = match &c.preview {
                Ok((hunks, _)) => diff::totals(hunks),
                Err(_) => (0, 0),
            };
            let at = match out.iter().position(|f| f.path == c.path) {
                Some(at) => at,
                None => {
                    out.push(FileSummary {
                        path: c.path.clone(),
                        created: matches!(&c.preview, Ok((_, true))),
                        total: 0,
                        open: 0,
                        added: 0,
                        removed: 0,
                    });
                    out.len() - 1
                }
            };
            let f = &mut out[at];
            f.total += 1;
            f.open += usize::from(c.open());
            f.added += added;
            f.removed += removed;
        }
        out
    }
}

struct FileSummary {
    path: PathBuf,
    created: bool,
    total: usize,
    open: usize,
    added: usize,
    removed: usize,
}

/// Formatos del portapapeles que entiende Claude.
fn clipboard_media(format: ImageFormat) -> Option<&'static str> {
    match format {
        ImageFormat::Png => Some("image/png"),
        ImageFormat::Jpeg => Some("image/jpeg"),
        ImageFormat::Gif => Some("image/gif"),
        ImageFormat::Webp => Some("image/webp"),
        _ => None,
    }
}

/// Nombre de una imagen adjunta.
fn image_chip(name: &str, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(5.))
        .h(px(24.))
        .px(px(8.))
        .rounded(px(6.))
        .bg(theme.wash(0.08))
        .text_size(px(12.))
        .child(icon(Icon::Image, 12., hex(theme.muted)))
        .child(
            div()
                .max_w(px(200.))
                .ellipsis()
                .child(label(name.to_string())),
        )
}

fn preview(tool: &str, input: &Value, cwd: &Path) -> Preview {
    change::propose(tool, input, cwd).map(|p| {
        let created = p.before.is_none();
        (
            diff::diff(p.before.as_deref().unwrap_or_default(), &p.after),
            created,
        )
    })
}

fn parse_asks(input: &Value, cx: &mut Context<ManualView>) -> Vec<Ask> {
    input["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|q| {
            let options: Vec<(String, String)> = q["options"]
                .as_array()?
                .iter()
                .filter_map(|o| {
                    Some((
                        o["label"].as_str()?.to_string(),
                        o["description"].as_str().unwrap_or_default().to_string(),
                    ))
                })
                .collect();
            Some(Ask {
                header: q["header"].as_str().unwrap_or_default().into(),
                question: q["question"].as_str()?.into(),
                multi: q["multiSelect"].as_bool().unwrap_or(false),
                options,
                chosen: Vec::new(),
                other: cx.new(|cx| TextInput::new("Otra respuesta…", cx)),
                use_other: false,
            })
        })
        .collect()
}

/// Ruta para mostrar: relativa a la carpeta de trabajo si está dentro.
fn relative(path: &Path, cwd: &Path) -> String {
    path.strip_prefix(cwd)
        .ok()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(path)
        .display()
        .to_string()
}

/// Lo que hace ahora, para la barra del panel.
fn describe(tool: &str, input: &Value, cwd: &Path) -> String {
    let s = |key: &str| input[key].as_str().unwrap_or_default();
    match tool {
        "Read" => format!("Leyendo {}…", relative(Path::new(s("file_path")), cwd)),
        "Glob" => format!("Buscando archivos {}…", s("pattern")),
        "Grep" => format!("Buscando «{}»…", s("pattern")),
        other => format!("Usando {other}…"),
    }
}

/// Qué mostrar de lo que escribió el agente al acabar un turno: nada si propuso
/// cambios o preguntó, y si no, su explicación (o que no propuso nada).
fn leftover(said: Option<&str>, produced: usize) -> Option<String> {
    if produced > 0 {
        return None;
    }
    let said = said
        .map(str::trim)
        .filter(|t| !t.is_empty() && *t != manual::claude::DONE);
    Some(said.map_or_else(|| "No propuso ningún cambio.".into(), String::from))
}

/// Texto con `código` y **negrita** marcados.
fn rich(text: &str, theme: &Theme) -> StyledText {
    let (plain, spans) = inline_marks(text);
    let marks: Vec<(Range<usize>, HighlightStyle)> = spans
        .into_iter()
        .map(|(range, code)| {
            let style = if code {
                HighlightStyle {
                    background_color: Some(theme.wash(0.12)),
                    color: Some(hex(theme.text)),
                    ..Default::default()
                }
            } else {
                HighlightStyle {
                    font_weight: Some(FontWeight::SEMIBOLD),
                    ..Default::default()
                }
            };
            (range, style)
        })
        .collect();
    StyledText::new(plain).with_highlights(marks)
}

/// El texto sin las marcas y dónde iba cada una (`true` si es código).
fn inline_marks(text: &str) -> (String, Vec<(Range<usize>, bool)>) {
    let mut out = String::with_capacity(text.len());
    let mut marks = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let tick = rest.find('`');
        let bold = rest.find("**");
        let (at, delim) = match (tick, bold) {
            (Some(t), Some(b)) if b < t => (b, "**"),
            (Some(t), _) => (t, "`"),
            (None, Some(b)) => (b, "**"),
            (None, None) => break,
        };
        let inner = &rest[at + delim.len()..];
        let Some(end) = inner.find(delim).filter(|e| *e > 0) else {
            break;
        };
        out.push_str(&rest[..at]);
        let start = out.len();
        out.push_str(&inner[..end]);
        marks.push((start..out.len(), delim == "`"));
        rest = &inner[end + delim.len()..];
    }
    out.push_str(rest);
    (out, marks)
}

/// Sin tabuladores ni caracteres de control, que no se dibujan bien.
fn printable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\t' => out.push_str("    "),
            c if c.is_control() => out.push('�'),
            c => out.push(c),
        }
    }
    out
}

fn tone(t: Tone, theme: &Theme) -> gpui::Hsla {
    hex(match t {
        Tone::Good => theme.good,
        Tone::Warn => theme.warning,
        Tone::Bad => theme.critical,
        Tone::Faint => theme.faint,
    })
}

fn chip(text: &'static str, t: Tone, theme: &Theme) -> gpui::Div {
    let color = tone(t, theme);
    div()
        .flex_none()
        .px(px(7.))
        .py(px(1.))
        .rounded(px(6.))
        .bg(color.opacity(0.14))
        .text_size(px(11.))
        .text_color(color)
        .child(text)
}

fn counts(added: usize, removed: usize, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .gap(px(6.))
        .text_size(px(11.))
        .child(div().text_color(hex(theme.good)).child(format!("+{added}")))
        .child(
            div()
                .text_color(hex(theme.critical))
                .child(format!("−{removed}")),
        )
}

// --- Dibujo ------------------------------------------------------------------------------

impl ManualView {
    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let status: Option<(String, gpui::Hsla)> = match self.phase {
            Phase::Starting => Some(("Abriendo Claude Code…".into(), hex(theme.muted))),
            Phase::Working if self.waiting_for_you() == 0 => Some((
                self.activity
                    .clone()
                    .unwrap_or_else(|| "Trabajando…".into()),
                hex(theme.accent),
            )),
            Phase::Exited => Some(("Sesión terminada".into(), hex(theme.faint))),
            Phase::Missing => Some(("Claude Code no está instalado".into(), hex(theme.critical))),
            _ => self.pending_text().map(|t| (t, hex(theme.warning))),
        };
        let resolved = self.resolved.clone();
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(40.))
            .px(px(12.))
            .border_b_1()
            .border_color(hex(theme.border))
            .child(
                div()
                    .relative()
                    .child(
                        div()
                            .id("manual-model")
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .h(px(26.))
                            .px(px(9.))
                            .rounded(px(7.))
                            .cursor_pointer()
                            .bg(hex(theme.hover))
                            .hover(|s| s.bg(hex(theme.border_strong)))
                            .text_size(px(12.))
                            .child(div().text_color(hex(theme.muted)).child("Modelo"))
                            .child(self.model_name())
                            .child(icon(Icon::ChevronDown, 11., hex(theme.muted)))
                            .when_some(resolved, |d, model| {
                                d.tooltip(move |_, cx| tip(model.clone().into(), cx))
                            })
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.model_menu = !v.model_menu;
                                v.model_scroll.set_offset(Default::default());
                                cx.notify();
                            })),
                    )
                    // Por encima de la conversación, que se dibuja después.
                    .when(self.model_menu, |d| {
                        d.child(gpui::deferred(self.render_model_menu(&theme, cx)).with_priority(1))
                    }),
            )
            .child(div().flex_1())
            .children(status.map(|(text, color)| {
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(color)
                    .child(text)
            }))
            .when(self.phase == Phase::Working, |d| {
                d.child(
                    button("manual-stop", "Detener", Kind::Secondary, true, &theme)
                        .on_click(cx.listener(|v, _, _, cx| v.stop(cx))),
                )
            })
            .when(self.phase == Phase::Exited, |d| {
                d.child(
                    button("manual-restart", "Reanudar", Kind::Secondary, true, &theme)
                        .on_click(cx.listener(|v, _, _, cx| v.restart(cx))),
                )
            })
    }

    fn render_model_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let current = self.model.clone().unwrap_or_else(|| "default".into());
        let mut panel = menu(theme).top(px(30.)).left_0().min_w(px(260.));
        let mut more = false;
        for (i, m) in self.models.iter().enumerate() {
            if m.more && !more {
                more = true;
                panel = panel.child(menu_separator(theme));
            }
            let value = m.value.clone();
            let selected = m.value == current;
            panel = panel.child(
                menu_row(("manual-model-item", i), true, theme)
                    .h(px(40.))
                    .gap(px(8.))
                    .child(div().w(px(14.)).flex_none().when(selected, |d| {
                        d.child(icon(Icon::Check, 13., hex(theme.accent)))
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().ellipsis().child(label(m.name.clone())))
                            .child(
                                div()
                                    .ellipsis()
                                    .text_size(px(11.))
                                    .text_color(hex(theme.faint))
                                    .child(label(m.description.clone())),
                            ),
                    )
                    .on_click(cx.listener(move |v, _, _, cx| v.choose_model(value.clone(), cx))),
            );
        }
        panel
            .max_h(px(360.))
            .id("manual-model-list")
            .overflow_y_scroll()
            .track_scroll(&self.model_scroll)
            .child(scrollbar("manual-model-bar", &self.model_scroll))
            .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                v.model_menu = false;
                cx.notify();
            }))
    }

    /// Archivos de un turno que aún esperan revisión: los revisados desaparecen.
    fn waiting_files(&self, turn: usize) -> Vec<FileSummary> {
        self.files(Some(turn))
            .into_iter()
            .filter(|f| f.open > 0)
            .collect()
    }

    /// Los archivos que el agente quiso cambiar en un turno, en la conversación.
    fn render_files(&self, turn: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let files = self.waiting_files(turn);
        if files.is_empty() {
            return div().into_any_element();
        }
        let waiting = files.len();
        let title = match waiting {
            1 => "1 archivo".to_string(),
            n => format!("{n} archivos"),
        };
        let rows: Vec<AnyElement> = files
            .into_iter()
            .enumerate()
            .map(|(i, f)| {
                let name = relative(&f.path, &self.cwd);
                let path = f.path.clone();
                div()
                    .id(("manual-file", turn * 10_000 + i))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.wash(0.08)))
                    .child(icon(
                        if f.created {
                            Icon::Plus
                        } else {
                            Icon::FileText
                        },
                        13.,
                        hex(theme.warning),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .ellipsis()
                            .text_size(px(12.))
                            .font_family(Settings::get(cx).font_family.clone())
                            .child(label(name)),
                    )
                    .when(f.total > 1, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(px(11.))
                                .text_color(hex(theme.faint))
                                .child(format!("{} cambios", f.total)),
                        )
                    })
                    .child(counts(f.added, f.removed, theme))
                    .child(chip("Por revisar", Tone::Warn, theme))
                    .child(icon(Icon::ChevronRight, 11., hex(theme.faint)))
                    .on_click(cx.listener(move |v, _, _, cx| v.open_review(path.clone(), cx)))
                    .into_any_element()
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .px(px(4.))
            .py(px(8.))
            .rounded(px(10.))
            .border_1()
            .border_color(alpha(theme.warning, 0.5))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .pb(px(4.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(hex(theme.faint))
                    .child(format!("Cambios por revisar · {title}"))
                    .child(
                        div()
                            .text_color(hex(theme.warning))
                            .child("entra en cada uno para aprobarlo"),
                    ),
            )
            .children(rows)
            .into_any_element()
    }

    fn render_conversation(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let items: Vec<AnyElement> = self
            .items
            .iter()
            // Un bloque de archivos ya revisados no deja hueco.
            .filter(|item| !matches!(item, Item::Files(t) if self.waiting_files(*t).is_empty()))
            .map(|item| self.render_item(item, &theme, cx))
            .collect();
        let empty = items.is_empty();
        div()
            .id("manual-conversation")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(scrollbar("manual-conversation-bar", &self.scroll))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .px(px(16.))
                    .py(px(14.))
                    .when(empty, |d| d.child(self.render_welcome(&theme)))
                    .children(items),
            )
    }

    fn render_welcome(&self, theme: &Theme) -> impl IntoElement + use<> {
        let missing = self.phase == Phase::Missing;
        let line = |text: &'static str| {
            div()
                .flex()
                .gap(px(8.))
                .child(div().text_color(hex(theme.accent)).child("•"))
                .child(div().flex_1().min_w_0().child(text))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .max_w(px(560.))
            .pt(px(8.))
            .text_size(px(13.))
            .text_color(hex(theme.muted))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(15.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(hex(theme.text))
                    .child(icon(Icon::Review, 16., hex(theme.accent)))
                    .child("Modo Manual"),
            )
            .when(missing, |d| {
                d.child(
                    div()
                        .text_color(hex(theme.critical))
                        .child("Necesita Claude Code. Instálalo y abre otra pestaña en Modo Manual."),
                )
            })
            .when(!missing, |d| {
                d.child(line("Escribe abajo qué necesitas y elige el modelo arriba."))
                    .child(line(
                        "No responde con explicaciones: solo propone cambios en los archivos, y su razón se ve en el código.",
                    ))
                    .child(line(
                        "Nada se escribe hasta que entras en cada archivo y apruebas su cambio.",
                    ))
                    .child(line(
                        "Si le falta algo para hacerlos, te lo preguntará aquí con sus opciones.",
                    ))
                    .child(line("Solo puede leer y proponer cambios en esta carpeta: no ejecuta comandos."))
                    .child(line(
                        "Puedes adjuntar imágenes: arrástralas aquí, pégalas o usa el botón junto a «Enviar». Los vídeos no los puede ver.",
                    ))
            })
            .child(
                div()
                    .pt(px(4.))
                    .text_size(px(12.))
                    .text_color(hex(theme.faint))
                    .child(label(format!("Carpeta: {}", self.cwd.display()))),
            )
    }

    fn render_item(&self, item: &Item, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        match item {
            Item::User(text, images) => div()
                .flex()
                .justify_end()
                .child(
                    div()
                        .max_w(gpui::relative(0.85))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(10.))
                        .bg(alpha(theme.accent, 0.14))
                        .text_size(px(13.))
                        .when(!images.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(6.))
                                    .children(images.iter().map(|n| image_chip(n, theme))),
                            )
                        })
                        .when(!text.is_empty(), |d| {
                            d.child(div().children(paragraphs(text, theme)))
                        }),
                )
                .into_any_element(),
            Item::Text(text) => div()
                .text_size(px(13.))
                .children(markdown(text, theme, &Settings::get(cx).font_family))
                .into_any_element(),
            Item::Notice(text, error) => div()
                .flex()
                .items_start()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(hex(if *error { theme.critical } else { theme.muted }))
                .child(icon(
                    if *error { Icon::Bell } else { Icon::Check },
                    12.,
                    hex(if *error { theme.critical } else { theme.faint }),
                ))
                .child(div().flex_1().min_w_0().children(paragraphs(text, theme)))
                .into_any_element(),
            Item::Files(turn) => self.render_files(*turn, theme, cx),
            Item::Question(q) => self.render_question(*q, theme, cx),
            Item::Request(r) => self.render_request(*r, theme, cx),
        }
    }

    fn render_question(&self, q: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(question) = self.questions.get(q) else {
            return div().into_any_element();
        };
        let open = question.state == Asked::Open;
        let ready = open && self.answers(q, cx).is_some();
        let single = question.asks.len() == 1 && !question.asks[0].multi;
        let asks: Vec<AnyElement> = question
            .asks
            .iter()
            .enumerate()
            .map(|(a, ask)| {
                let options: Vec<AnyElement> = ask
                    .options
                    .iter()
                    .enumerate()
                    .map(|(o, (name, description))| {
                        let selected = ask.chosen.contains(&o);
                        div()
                            .id(("manual-option", q * 1_000 + a * 50 + o))
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .px(px(10.))
                            .py(px(7.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(if selected {
                                alpha(theme.accent, 0.7)
                            } else {
                                hex(theme.border_strong)
                            })
                            .when(selected, |d| d.bg(alpha(theme.accent, 0.1)))
                            .when(open, |d| {
                                d.cursor_pointer()
                                    .hover(|s| s.bg(theme.wash(0.06)))
                                    .on_click(cx.listener(move |v, _, _, cx| v.pick(q, a, o, cx)))
                            })
                            .child(div().pt(px(2.)).child(mark(selected, ask.multi, theme)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .text_color(hex(theme.text))
                                            .child(name.clone()),
                                    )
                                    .when(!description.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .text_size(px(12.))
                                                .text_color(hex(theme.muted))
                                                .child(description.clone()),
                                        )
                                    }),
                            )
                            .into_any_element()
                    })
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .when(!ask.header.is_empty(), |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .px(px(7.))
                                        .py(px(1.))
                                        .rounded(px(6.))
                                        .bg(alpha(theme.accent, 0.14))
                                        .text_size(px(11.))
                                        .text_color(hex(theme.accent))
                                        .child(ask.header.clone()),
                                )
                            })
                            .when(ask.multi, |d| {
                                d.child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(hex(theme.faint))
                                        .child("puedes elegir varias"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(ask.question.clone()),
                    )
                    .children(options)
                    .when(open, |d| {
                        d.child(
                            field(theme)
                                .when(ask.use_other, |f| f.border_color(alpha(theme.accent, 0.7)))
                                .child(ask.other.clone()),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        let answered = match &question.state {
            Asked::Answered(list) => Some(format!("Respondiste: {}", list.join(" · "))),
            Asked::Skipped => Some("No respondiste a esta pregunta.".into()),
            Asked::Withdrawn => Some("Ya no espera respuesta.".into()),
            Asked::Open => None,
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(12.))
            .rounded(px(10.))
            .border_1()
            .border_color(if open {
                alpha(theme.warning, 0.55)
            } else {
                hex(theme.border)
            })
            .bg(hex(theme.raised))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(11.))
                    .text_color(hex(if open { theme.warning } else { theme.faint }))
                    .child(icon(
                        Icon::Bell,
                        11.,
                        hex(if open { theme.warning } else { theme.faint }),
                    ))
                    .child("Claude pregunta"),
            )
            .when(!open, |d| d.opacity(0.75))
            .children(asks)
            .children(answered.map(|text| {
                div()
                    .text_size(px(12.))
                    .text_color(hex(theme.muted))
                    .child(text)
            }))
            .when(open, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            button(
                                ("manual-skip", q),
                                "No responder",
                                Kind::Secondary,
                                true,
                                theme,
                            )
                            .on_click(cx.listener(move |v, _, _, cx| v.skip(q, cx))),
                        )
                        // Con una sola pregunta de una opción, elegirla ya responde.
                        .when(!single || ready, |d| {
                            d.child(
                                button(
                                    ("manual-answer", q),
                                    "Responder",
                                    Kind::Primary,
                                    ready,
                                    theme,
                                )
                                .when(ready, |b| {
                                    b.on_click(cx.listener(move |v, _, _, cx| v.answer(q, cx)))
                                }),
                            )
                        }),
                )
            })
            .into_any_element()
    }

    fn render_request(&self, r: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(req) = self.requests.get(r) else {
            return div().into_any_element();
        };
        let detail = req
            .input
            .get("file_path")
            .or_else(|| req.input.get("path"))
            .and_then(Value::as_str)
            .map(String::from)
            .unwrap_or_else(|| {
                let mut text = req.input.to_string();
                if text.chars().count() > 240 {
                    text = text.chars().take(240).collect::<String>() + "…";
                }
                text
            });
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(10.))
            .border_1()
            .border_color(if req.state.is_none() {
                alpha(theme.warning, 0.55)
            } else {
                hex(theme.border)
            })
            .bg(hex(theme.raised))
            .child(
                div()
                    .text_size(px(13.))
                    .child(format!("Claude quiere usar «{}»", req.tool)),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .font_family(Settings::get(cx).font_family.clone())
                    .text_color(hex(theme.muted))
                    .child(detail),
            )
            .child(match req.state {
                None => div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        button(
                            ("manual-deny", r),
                            "No permitir",
                            Kind::Secondary,
                            true,
                            theme,
                        )
                        .on_click(cx.listener(move |v, _, _, cx| v.permit(r, false, cx))),
                    )
                    .child(
                        button(("manual-allow", r), "Permitir", Kind::Primary, true, theme)
                            .on_click(cx.listener(move |v, _, _, cx| v.permit(r, true, cx))),
                    ),
                Some(allowed) => div()
                    .text_size(px(12.))
                    .text_color(hex(theme.faint))
                    .child(if allowed { "Permitido" } else { "No permitido" }),
            })
            .into_any_element()
    }

    /// Revisión de un archivo: sus cambios, con aprobar y rechazar.
    fn render_review(&self, path: &Path, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let mono: SharedString = Settings::get(cx).font_family.clone().into();
        let mine: Vec<usize> = (0..self.changes.len())
            .filter(|i| self.changes[*i].path == path)
            .collect();
        let open = mine.iter().filter(|i| self.changes[**i].open()).count();
        let (added, removed) = mine
            .iter()
            .fold((0, 0), |t, i| match &self.changes[*i].preview {
                Ok((h, _)) => {
                    let (a, r) = diff::totals(h);
                    (t.0 + a, t.1 + r)
                }
                Err(_) => t,
            });
        let file = path.to_path_buf();
        let many = mine.len() > 1;
        let cards: Vec<AnyElement> = mine
            .iter()
            .enumerate()
            .map(|(n, i)| self.render_change_card(*i, n, many, &mono, &theme, cx))
            .collect();
        let folder = path
            .parent()
            .map(|p| relative(p, &self.cwd))
            .filter(|p| p != &self.cwd.display().to_string())
            .unwrap_or_default();

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(44.))
                    .px(px(10.))
                    .border_b_1()
                    .border_color(hex(theme.border))
                    .child(
                        icon_button("manual-back", Icon::ChevronLeft, "Volver (Esc)", &theme)
                            .on_click(cx.listener(|v, _, _, cx| v.back(cx))),
                    )
                    .child(icon(Icon::FileText, 14., hex(theme.muted)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_baseline()
                            .gap(px(8.))
                            .child(
                                div()
                                    .ellipsis()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(label(
                                        path.file_name()
                                            .map(|n| n.to_string_lossy().into_owned())
                                            .unwrap_or_default(),
                                    )),
                            )
                            .child(
                                div()
                                    .ellipsis()
                                    .text_size(px(11.))
                                    .text_color(hex(theme.faint))
                                    .child(label(folder)),
                            ),
                    )
                    .child(counts(added, removed, &theme))
                    .child(
                        button(
                            "manual-open-file",
                            "Abrir archivo",
                            Kind::Secondary,
                            path.exists(),
                            &theme,
                        )
                        .when(path.exists(), |b| {
                            b.on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(ManualEvent::OpenFile(file.clone()))
                            }))
                        }),
                    ),
            )
            .child(
                div()
                    .id("manual-review")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.review_scroll)
                    .child(scrollbar("manual-review-bar", &self.review_scroll))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .p(px(12.))
                            .children(cards),
                    ),
            )
            .when(open > 0, |d| {
                d.child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(10.))
                        .border_t_1()
                        .border_color(hex(theme.border))
                        .child(
                            div()
                                .flex_1()
                                .child(field(&theme).child(self.reason.clone())),
                        )
                        .child(
                            button(
                                "manual-reject-file",
                                if open > 1 {
                                    "Rechazar todos"
                                } else {
                                    "Rechazar"
                                },
                                Kind::Danger,
                                true,
                                &theme,
                            )
                            .on_click(cx.listener(|v, _, _, cx| v.reject_file(cx))),
                        )
                        .child(
                            button(
                                "manual-approve-file",
                                if open > 1 { "Aprobar todos" } else { "Aprobar" },
                                Kind::Primary,
                                true,
                                &theme,
                            )
                            .child(icon(Icon::Check, 12., hex(theme.on_accent)))
                            .on_click(
                                cx.listener(|v, _, _, cx| v.decide_file(Decision::Allow, cx)),
                            ),
                        ),
                )
            })
    }

    fn render_change_card(
        &self,
        i: usize,
        n: usize,
        many: bool,
        mono: &SharedString,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = &self.changes[i];
        let (text, t) = c.status();
        let reason = match (&c.decision, &c.outcome) {
            (_, Some(Outcome::Failed(why))) => Some(why.clone()),
            (Some(Decision::Deny(why)), _) if !why.is_empty() => Some(format!("Motivo: {why}")),
            _ => None,
        };
        let body: AnyElement = match &c.preview {
            Ok((hunks, _)) if hunks.is_empty() => div()
                .p(px(10.))
                .text_size(px(12.))
                .text_color(hex(theme.faint))
                .child("El archivo quedaría igual.")
                .into_any_element(),
            Ok((hunks, _)) => diff_lines(hunks, mono, theme).into_any_element(),
            Err(why) => div()
                .p(px(10.))
                .text_size(px(12.))
                .text_color(hex(theme.warning))
                .child(why.clone())
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .rounded(px(9.))
            .border_1()
            .border_color(if c.open() {
                alpha(theme.warning, 0.5)
            } else {
                hex(theme.border)
            })
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(34.))
                    .px(px(10.))
                    .bg(hex(theme.raised))
                    .border_b_1()
                    .border_color(hex(theme.border))
                    .text_size(px(12.))
                    .when(many, |d| {
                        d.child(
                            div()
                                .text_color(hex(theme.muted))
                                .child(format!("Cambio {}", n + 1)),
                        )
                    })
                    .child(chip(text, t, theme))
                    .children(reason.map(|r| {
                        div()
                            .flex_1()
                            .ellipsis()
                            .text_size(px(11.))
                            .text_color(hex(theme.muted))
                            .child(label(r))
                    }))
                    .child(div().flex_1())
                    .when(c.open() && many, |d| {
                        d.child(
                            button(
                                ("manual-reject", i),
                                "Rechazar",
                                Kind::Secondary,
                                true,
                                theme,
                            )
                            .on_click(cx.listener(move |v, _, _, cx| v.reject(i, cx))),
                        )
                        .child(
                            button(("manual-approve", i), "Aprobar", Kind::Primary, true, theme)
                                .on_click(
                                    cx.listener(move |v, _, _, cx| {
                                        v.decide(i, Decision::Allow, cx)
                                    }),
                                ),
                        )
                    }),
            )
            .child(body)
            .into_any_element()
    }

    fn render_composer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let can_send = self.phase != Phase::Missing
            && (!self.input.read(cx).text().trim().is_empty() || !self.attachments.is_empty());
        let chips: Vec<AnyElement> = self
            .attachments
            .iter()
            .enumerate()
            .map(|(i, a)| {
                image_chip(&a.name, &theme)
                    .pr(px(4.))
                    .child(
                        div()
                            .id(("manual-unattach", i))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(16.))
                            .rounded(px(4.))
                            .cursor_pointer()
                            .hover(|s| s.bg(hex(theme.border_strong)))
                            .child(icon(Icon::Close, 10., hex(theme.muted)))
                            .tooltip(|_, cx| tip("Quitar".into(), cx))
                            .on_click(cx.listener(move |v, _, _, cx| v.unattach(i, cx))),
                    )
                    .into_any_element()
            })
            .collect();
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(6.))
            .px(px(12.))
            .pt(px(10.))
            .pb(px(10.))
            .border_t_1()
            .border_color(hex(theme.border))
            .when(!chips.is_empty(), |d| {
                d.child(div().flex().flex_wrap().gap(px(6.)).children(chips))
            })
            .children(self.attach_error.clone().map(|e| {
                div()
                    .text_size(px(12.))
                    .text_color(hex(theme.critical))
                    .child(label(e))
            }))
            .child(
                field(&theme)
                    .items_end()
                    .gap(px(8.))
                    .line_height(px(18.))
                    .child(div().flex_1().min_w_0().child(self.input.clone()))
                    .child(
                        icon_button("manual-attach", Icon::Image, "Adjuntar imágenes", &theme)
                            .on_click(cx.listener(|v, _, _, cx| v.pick_images(cx))),
                    )
                    .child(
                        button("manual-send", "Enviar", Kind::Primary, can_send, &theme)
                            .when(can_send, |b| {
                                b.on_click(cx.listener(|v, _, _, cx| v.submit(cx)))
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .text_size(px(11.))
                    .text_color(hex(theme.faint))
                    .child(if cfg!(target_os = "macos") {
                        "↩ envía · ⇧↩ salto de línea · arrastra o pega imágenes"
                    } else {
                        "Intro envía · Mayús+Intro salto de línea · arrastra o pega imágenes"
                    })
                    .child(div().flex_1())
                    .child(
                        div()
                            .ellipsis()
                            .child(label(crate::ui::components::short_path(
                                &self.cwd.to_string_lossy(),
                            ))),
                    ),
            )
    }
}

impl gpui::Render for ManualView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let review = self.review.clone();
        let dropping = hex(theme.raised);
        div()
            .track_focus(&self.focus)
            // Pegar una imagen en el campo de instrucciones la adjunta; el
            // texto lo sigue pegando el campo.
            .capture_key_down(cx.listener(|v, e: &gpui::KeyDownEvent, window, cx| {
                if e.keystroke.key == "v"
                    && crate::actions::text::command(&e.keystroke.modifiers)
                    && v.input.focus_handle(cx).is_focused(window)
                    && v.paste_images(cx)
                {
                    cx.stop_propagation();
                }
            }))
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(dropping))
            .on_drop(cx.listener(|v, paths: &ExternalPaths, window, cx| {
                v.attach_paths(paths.paths(), cx);
                window.focus(&v.input.focus_handle(cx));
            }))
            .on_key_down(cx.listener(|v, e: &gpui::KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && (v.review.is_some() || v.model_menu) {
                    v.model_menu = false;
                    v.back(cx);
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(hex(theme.surface))
            .text_color(hex(theme.text))
            .child(self.render_toolbar(cx))
            .map(|d| match &review {
                Some(path) => d.child(self.render_review(path, cx)),
                None => d.child(self.render_conversation(cx)),
            })
            .child(self.render_composer(cx))
    }
}

/// Casilla (varias) o botón de opción (una).
fn mark(selected: bool, multi: bool, theme: &Theme) -> gpui::Div {
    let color = if selected {
        hex(theme.accent)
    } else {
        hex(theme.border_strong)
    };
    div()
        .size(px(14.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .border_1()
        .border_color(color)
        .map(|d| {
            if multi {
                d.rounded(px(3.))
            } else {
                d.rounded_full()
            }
        })
        .when(selected, |d| {
            d.bg(color).child(if multi {
                icon(Icon::Check, 10., hex(theme.on_accent)).into_any_element()
            } else {
                div()
                    .size(px(6.))
                    .rounded_full()
                    .bg(hex(theme.on_accent))
                    .into_any_element()
            })
        })
}

fn paragraphs(text: &str, theme: &Theme) -> Vec<AnyElement> {
    text.lines()
        .map(|line| {
            if line.trim().is_empty() {
                div().h(px(6.)).into_any_element()
            } else {
                div().child(rich(line, theme)).into_any_element()
            }
        })
        .collect()
}

/// Lo justo de Markdown para leer respuestas: bloques de código, listas,
/// títulos, `código` y **negrita**.
fn markdown(text: &str, theme: &Theme, mono: &str) -> Vec<AnyElement> {
    let mut out = Vec::new();
    let mut code: Option<Vec<String>> = None;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            match code.take() {
                Some(lines) => out.push(code_block(&lines, theme, mono)),
                None => code = Some(Vec::new()),
            }
            continue;
        }
        if let Some(lines) = &mut code {
            lines.push(printable(line));
            continue;
        }
        let trimmed = line.trim_start();
        let indent = (line.len() - trimmed.len()) as f32 * 5.0;
        let bullet = ["- ", "* ", "• "]
            .iter()
            .find_map(|b| trimmed.strip_prefix(b));
        let numbered = trimmed
            .split_once(". ")
            .filter(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        out.push(if trimmed.is_empty() {
            div().h(px(6.)).into_any_element()
        } else if let Some(title) = trimmed.strip_prefix('#') {
            div()
                .pt(px(4.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(rich(title.trim_start_matches('#').trim(), theme))
                .into_any_element()
        } else if let Some(rest) = bullet {
            div()
                .flex()
                .gap(px(8.))
                .pl(px(indent))
                .child(div().text_color(hex(theme.accent)).child("•"))
                .child(div().flex_1().min_w_0().child(rich(rest, theme)))
                .into_any_element()
        } else if let Some((n, rest)) = numbered {
            div()
                .flex()
                .gap(px(8.))
                .pl(px(indent))
                .child(div().text_color(hex(theme.muted)).child(format!("{n}.")))
                .child(div().flex_1().min_w_0().child(rich(rest, theme)))
                .into_any_element()
        } else {
            div().child(rich(line, theme)).into_any_element()
        });
    }
    if let Some(lines) = code {
        out.push(code_block(&lines, theme, mono));
    }
    out
}

fn code_block(lines: &[String], theme: &Theme, mono: &str) -> AnyElement {
    div()
        .my(px(4.))
        .px(px(10.))
        .py(px(8.))
        .rounded(px(8.))
        .bg(hex(theme.raised))
        .font_family(mono.to_string())
        .text_size(px(12.))
        .children(lines.iter().map(|l| {
            if l.is_empty() {
                div().h(px(16.))
            } else {
                div().child(l.clone())
            }
        }))
        .into_any_element()
}

fn diff_lines(hunks: &[Hunk], mono: &SharedString, theme: &Theme) -> impl IntoElement + use<> {
    let mut rows: Vec<AnyElement> = Vec::new();
    let mut shown = 0;
    let total: usize = hunks.iter().map(|h| h.lines.len()).sum();
    for (h, hunk) in hunks.iter().enumerate() {
        if shown >= MAX_LINES {
            break;
        }
        if h > 0 {
            rows.push(
                div()
                    .h(px(18.))
                    .pl(px(12.))
                    .flex()
                    .items_center()
                    .bg(alpha(theme.series[1], 0.08))
                    .text_size(px(11.))
                    .text_color(hex(theme.faint))
                    .child(label(hunk.header.clone()))
                    .into_any_element(),
            );
        }
        for line in &hunk.lines {
            if shown >= MAX_LINES {
                break;
            }
            shown += 1;
            let (bg, sign, color) = match line.kind {
                LineKind::Added => (Some(alpha(theme.good, 0.13)), "+", hex(theme.good)),
                LineKind::Removed => (Some(alpha(theme.critical, 0.13)), "−", hex(theme.critical)),
                LineKind::Context | LineKind::Note => (None, "", hex(theme.faint)),
            };
            let number = |n: Option<u32>| {
                div()
                    .w(px(40.))
                    .flex_none()
                    .pr(px(6.))
                    .text_right()
                    .text_color(hex(theme.faint))
                    .child(n.map(|n| n.to_string()).unwrap_or_default())
            };
            let text = if line.kind == LineKind::Note {
                "Sin salto de línea al final".to_string()
            } else {
                printable(&line.text)
            };
            rows.push(
                div()
                    .flex()
                    .items_start()
                    .min_h(px(18.))
                    .when_some(bg, |d, bg| d.bg(bg))
                    .child(number(line.old))
                    .child(number(line.new))
                    .child(div().w(px(14.)).flex_none().text_color(color).child(sign))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .pr(px(8.))
                            .text_color(hex(if line.kind == LineKind::Note {
                                theme.faint
                            } else {
                                theme.text
                            }))
                            .child(text),
                    )
                    .into_any_element(),
            );
        }
    }
    div()
        .flex()
        .flex_col()
        .py(px(4.))
        .font_family(mono.clone())
        .text_size(px(12.))
        .line_height(px(18.))
        .children(rows)
        .when(total > shown, |d| {
            d.child(
                div()
                    .px(px(12.))
                    .py(px(6.))
                    .font_family(".SystemUIFont")
                    .text_color(hex(theme.faint))
                    .child(format!(
                        "… {} líneas más: abre el archivo para verlas.",
                        total - shown
                    )),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_reads_and_searches() {
        let cwd = Path::new("/p");
        assert_eq!(
            describe("Read", &json!({"file_path": "/p/src/a.rs"}), cwd),
            "Leyendo src/a.rs…"
        );
        assert_eq!(
            describe("Grep", &json!({"pattern": "fn main"}), cwd),
            "Buscando «fn main»…"
        );
        assert_eq!(describe("Otra", &json!({}), cwd), "Usando Otra…");
        assert_eq!(relative(Path::new("/q/b.rs"), cwd), "/q/b.rs");
        assert_eq!(relative(Path::new("/p"), cwd), "/p");
    }

    #[test]
    fn the_agent_text_only_shows_without_changes() {
        // Con cambios o preguntas, lo que escriba sobra.
        assert_eq!(leftover(Some("Corregí la línea 2."), 2), None);
        assert_eq!(leftover(None, 1), None);
        // Sin ellos, hay que saber por qué.
        assert_eq!(
            leftover(Some(" No encuentro ese archivo. "), 0).as_deref(),
            Some("No encuentro ese archivo.")
        );
        let nothing = Some("No propuso ningún cambio.");
        assert_eq!(leftover(Some("Listo."), 0).as_deref(), nothing);
        assert_eq!(leftover(None, 0).as_deref(), nothing);
    }

    #[test]
    fn inline_marks_for_code_and_bold() {
        assert_eq!(
            inline_marks("usa `cargo test` ya"),
            ("usa cargo test ya".into(), vec![(4..14, true)])
        );
        assert_eq!(
            inline_marks("**ojo**: `a` y `b`"),
            (
                "ojo: a y b".into(),
                vec![(0..3, false), (5..6, true), (9..10, true)]
            )
        );
        // Sin cierre, o vacías, se dejan tal cual.
        assert_eq!(inline_marks("sin cerrar `aquí").0, "sin cerrar `aquí");
        assert_eq!(inline_marks("vacío `` nada").0, "vacío `` nada");
        assert_eq!(inline_marks("ñandú `ñ`").1, vec![(8..10, true)]);
    }
}
