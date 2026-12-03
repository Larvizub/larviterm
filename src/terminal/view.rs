//! Vista de un panel: entrada, ratón, búsqueda y bloques.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Direction, Line, Point as GridPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::search::{RegexIter, RegexSearch};
use gpui::{
    App, ClipboardItem, Context, Entity, EventEmitter, ExternalPaths, FocusHandle, Focusable,
    KeyDownEvent, ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, ScrollWheelEvent, SharedString, Subscription, Task, Window, div, prelude::*, px,
};

use super::blocks::{self, BlockState};
use super::element::{Geometry, SearchMatches, TerminalElement};
use super::mouse::{self, Button, Link};
use super::{SpawnOptions, TermEvent, Terminal, keys};
use crate::actions::*;
use crate::agents::PaneProcess;
use crate::assets::Icon;
use crate::config::Settings;
use crate::layout::PaneId;
use crate::theme::{ActiveTheme, alpha, hex};
use crate::ui::components::{Ellipsis, icon, icon_button};
use crate::ui::input::{InputEvent, TextInput};
use crate::ui::label::label;
use crate::usage::SessionUsage;

const BLINK: Duration = Duration::from_millis(530);
const MAX_MATCHES: usize = 1_000;
const READY_TIMEOUT: Duration = Duration::from_millis(1_500);
/// Entre pegar un mensaje y pulsar ↩: algunos agentes toman un ↩ que llega
/// junto con lo pegado como un salto de línea más.
const SUBMIT_DELAY: Duration = Duration::from_millis(300);
const FAILED_START: Duration = Duration::from_secs(2);

#[derive(Clone, Debug)]
pub enum PaneEvent {
    Focused,
    Exited,
    /// Cambió algo que se muestra fuera del panel (título, carpeta…).
    Changed,
    /// El programa reclama atención, quizá con un mensaje.
    Attention(Option<String>),
    /// Clic derecho.
    Menu {
        position: Point<Pixels>,
        selection: Option<String>,
        /// Comando del bloque bajo el ratón o, si no hay, el último.
        command: Option<String>,
        link: Option<String>,
    },
}

/// Qué pasó al usar un comando guardado.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Used {
    Written,
    Ran,
    /// Se pidió ejecutarlo, pero hay un programa en marcha.
    Busy,
}

struct Search {
    input: Entity<TextInput>,
    matches: SearchMatches,
    /// Expresión inválida: se muestra en lugar del contador.
    error: bool,
    _subscription: Subscription,
}

pub struct TerminalView {
    pub id: PaneId,
    pub(super) terminal: Option<Terminal>,
    error: Option<SharedString>,
    pub focus: FocusHandle,
    title: Option<String>,
    title_set_ms: i64,
    started: Instant,
    cwd: Option<PathBuf>,
    pub process: PaneProcess,
    pub usage: Option<SessionUsage>,
    /// El agente terminó o pide algo y aún no se ha mirado este panel.
    pub attention: bool,
    pub(super) marked: Option<String>,
    pub(super) focused: bool,
    pub(super) blink_on: bool,
    last_activity: Instant,
    pub(super) geometry: Geometry,
    pub(super) hovered_block: Option<u64>,
    pub(super) hovered_link: Option<Link>,
    dragging: bool,
    mouse_captured: Option<Button>,
    last_report: Option<(usize, usize)>,
    /// Orden que espera a que el shell esté listo.
    queued: Option<String>,
    scroll_rest: f32,
    search: Option<Search>,
    _tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PaneEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TerminalView {
    pub fn new(
        id: PaneId,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = Settings::get(cx);
        let t = &settings.config.terminal;
        let options = SpawnOptions {
            shell: Some(t.shell.clone()),
            cwd: cwd.clone(),
            scrollback: t.scrollback,
            theme: cx.theme().clone(),
            cursor_blink: t.cursor_blink,
            cursor: t.cursor.into(),
            shell_dir: settings.shell_dir.clone().filter(|_| t.shell_integration),
            extra_env: [("LARVITERM_PANE".to_string(), id.to_string())]
                .into_iter()
                .chain(
                    settings
                        .claude_settings
                        .as_ref()
                        .filter(|_| settings.config.agents.plan_limits)
                        .map(|p| {
                            (
                                "LARVITERM_CLAUDE_SETTINGS".into(),
                                p.to_string_lossy().into_owned(),
                            )
                        }),
                )
                .collect(),
        };

        let focus = cx.focus_handle();
        let mut tasks = Vec::new();
        let (terminal, error) = match Terminal::spawn(options) {
            Ok((terminal, events)) => {
                tasks.push(cx.spawn(async move |this, cx| {
                    while let Ok(event) = events.recv().await {
                        let wake = matches!(event, TermEvent::Wake);
                        if this.update(cx, |v, cx| v.on_event(event, cx)).is_err() {
                            break;
                        }
                        // Agrupa ráfagas: como mucho un redibujo por cuadro.
                        if wake {
                            cx.background_executor()
                                .timer(Duration::from_millis(6))
                                .await;
                        }
                    }
                }));
                (Some(terminal), None)
            }
            Err(e) => (None, Some(format!("{e:#}").into())),
        };
        tasks.push(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK).await;
                if this.update(cx, |v, cx| v.tick_blink(cx)).is_err() {
                    break;
                }
            }
        }));

        let subscriptions = vec![
            cx.on_focus(&focus, window, |v, _, cx| {
                v.report_focus(true);
                v.attention = false;
                cx.emit(PaneEvent::Focused);
                cx.notify();
            }),
            cx.on_blur(&focus, window, |v, _, cx| {
                v.report_focus(false);
                cx.notify();
            }),
            cx.observe_window_activation(window, |v, window, cx| {
                if v.focus.is_focused(window) {
                    v.report_focus(window.is_window_active());
                    v.attention &= !window.is_window_active();
                }
                cx.notify();
            }),
        ];

        Self {
            id,
            terminal,
            error,
            focus,
            title: None,
            title_set_ms: 0,
            started: Instant::now(),
            cwd,
            process: PaneProcess::default(),
            usage: None,
            attention: false,
            marked: None,
            focused: false,
            blink_on: true,
            last_activity: Instant::now(),
            geometry: Geometry::default(),
            hovered_block: None,
            hovered_link: None,
            dragging: false,
            mouse_captured: None,
            last_report: None,
            queued: None,
            scroll_rest: 0.0,
            search: None,
            _tasks: tasks,
            _subscriptions: subscriptions,
        }
    }

    pub fn terminal(&self) -> Option<&Terminal> {
        self.terminal.as_ref()
    }

    /// Carpeta actual: la que anuncia el shell o, si no, la del proceso.
    pub fn cwd(&self) -> Option<PathBuf> {
        // Un agente puede haberse lanzado tras un `cd` que el shell aún no anunció.
        let agent = self.process.agent.as_ref().and_then(|a| a.cwd.clone());
        agent
            .or_else(|| self.cwd.clone())
            .or_else(|| self.process.cwd.clone())
    }

    pub fn title(&self) -> Option<&str> {
        self.title.as_deref().filter(|t| !t.trim().is_empty())
    }

    /// Título que puso un programa iniciado en `since_ms` (no el shell antes).
    pub fn title_since(&self, since_ms: i64) -> Option<&str> {
        (self.title_set_ms > since_ms)
            .then(|| self.title())
            .flatten()
    }

    /// Comando en ejecución según la integración del shell.
    pub fn running_command(&self) -> Option<String> {
        let blocks = self.terminal.as_ref()?.blocks();
        let current = blocks.current()?;
        (current.state == BlockState::Running && !current.command.is_empty())
            .then(|| current.command.clone())
    }

    pub fn recent_commands(&self) -> Vec<String> {
        self.terminal
            .as_ref()
            .map(|t| t.blocks().recent_commands().map(str::to_string).collect())
            .unwrap_or_default()
    }

    pub fn apply_settings(&mut self, cx: &mut Context<Self>) {
        if let Some(t) = &self.terminal {
            let c = &Settings::get(cx).config.terminal;
            t.set_options(c.scrollback, c.cursor.into(), c.cursor_blink);
            t.set_theme(cx.theme().clone());
        }
        cx.notify();
    }

    fn on_event(&mut self, event: TermEvent, cx: &mut Context<Self>) {
        match event {
            TermEvent::Wake => {
                if let Some(t) = &self.terminal {
                    t.acknowledge_wake();
                }
                if self.search.is_some() {
                    self.run_search(false, cx);
                }
            }
            TermEvent::Ready => self.flush_queued(cx),
            TermEvent::Title(title) => {
                self.title = title;
                self.title_set_ms = chrono::Utc::now().timestamp_millis();
                cx.emit(PaneEvent::Changed);
            }
            TermEvent::Cwd(path) => {
                self.cwd = Some(path);
                cx.emit(PaneEvent::Changed);
            }
            TermEvent::Bell => self.call_attention(None, cx),
            TermEvent::Notification(text) => self.call_attention(Some(text), cx),
            TermEvent::ClipboardStore(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            TermEvent::Exit(code) => {
                // Un shell que muere nada más arrancar deja el motivo a la vista
                // en lugar de cerrar el panel (y quizá la app) sin explicación.
                let failed = code.is_none_or(|c| c != 0);
                if failed && self.started.elapsed() < FAILED_START {
                    let code = code.map_or("una señal".into(), |c| format!("el código {c}"));
                    self.error = Some(
                        format!(
                            "El shell terminó al arrancar con {code}. Revisa `terminal.shell` en la configuración ({}).",
                            crate::actions::label("cmd-,")
                        )
                        .into(),
                    );
                } else {
                    cx.emit(PaneEvent::Exited);
                }
            }
        }
        cx.notify();
    }

    fn call_attention(&mut self, message: Option<String>, cx: &mut Context<Self>) {
        if !self.focused {
            self.attention = true;
            cx.emit(PaneEvent::Attention(message));
        }
    }

    fn tick_blink(&mut self, cx: &mut Context<Self>) {
        let recent = self.last_activity.elapsed() < BLINK;
        let next = !self.focused || recent || !self.blink_on;
        if next != self.blink_on {
            self.blink_on = next;
            cx.notify();
        }
    }

    fn touch(&mut self) {
        self.last_activity = Instant::now();
        self.blink_on = true;
    }

    fn mode(&self) -> TermMode {
        self.terminal
            .as_ref()
            .map(|t| *t.term.lock().mode())
            .unwrap_or(TermMode::NONE)
    }

    fn report_focus(&self, gained: bool) {
        if let Some(t) = &self.terminal
            && self.mode().contains(TermMode::FOCUS_IN_OUT)
        {
            t.report(if gained { b"\x1b[I" } else { b"\x1b[O" }.to_vec());
        }
    }

    // --- Entrada -----------------------------------------------------------

    /// Envía texto del usuario: vuelve al final y limpia la selección.
    pub fn send(&mut self, bytes: impl Into<Vec<u8>>, cx: &mut Context<Self>) {
        self.touch();
        if let Some(t) = &self.terminal {
            {
                let mut term = t.term.lock();
                term.selection = None;
                term.scroll_display(Scroll::Bottom);
            }
            t.write(bytes);
        }
        cx.notify();
    }

    /// Ejecuta una orden en cuanto el shell muestra su prompt. Escribirla antes
    /// la dejaría duplicada en pantalla.
    pub fn run_when_ready(&mut self, command: String, cx: &mut Context<Self>) {
        self.queued = Some(command);
        // Los shells sin integración no avisan.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(READY_TIMEOUT).await;
            let _ = this.update(cx, |v, cx| v.flush_queued(cx));
        })
        .detach();
    }

    fn flush_queued(&mut self, cx: &mut Context<Self>) {
        if let Some(command) = self.queued.take() {
            self.send(format!("{command}\r").into_bytes(), cx);
        }
    }

    pub(super) fn commit_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.marked = None;
        if !text.is_empty() {
            self.send(text.as_bytes().to_vec(), cx);
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.marked.is_some() {
            return;
        }
        let meta = Settings::get(cx).config.terminal.option_as_meta;
        if let Some(bytes) = keys::to_escape(&event.keystroke, self.mode(), meta) {
            self.send(bytes, cx);
            cx.stop_propagation();
        }
    }

    pub fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let bytes = if self.mode().contains(TermMode::BRACKETED_PASTE) {
            // Sin ESC: el contenido no puede cerrar el pegado antes de tiempo.
            let clean = text.replace('\x1b', "").replace("\r\n", "\n");
            format!("\x1b[200~{clean}\x1b[201~")
        } else {
            text.replace("\r\n", "\r").replace('\n', "\r")
        };
        self.send(bytes.into_bytes(), cx);
    }

    /// Escribe un mensaje en el programa del panel (un agente), como si se
    /// pegara, y lo envía.
    pub fn submit_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.paste_text(text, cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SUBMIT_DELAY).await;
            let _ = this.update(cx, |v, cx| v.send(b"\r".to_vec(), cx));
        })
        .detach();
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        match item.text() {
            Some(text) if !text.is_empty() => self.paste_text(&text, cx),
            // Solo hay una imagen: los agentes la leen del portapapeles con Ctrl-V.
            _ if self.process.agent.is_some() => self.send(vec![0x16], cx),
            _ => {}
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn selected_text(&self) -> Option<String> {
        self.terminal
            .as_ref()?
            .term
            .lock()
            .selection_to_string()
            .filter(|t| !t.is_empty())
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = &self.terminal {
            let mut term = t.term.lock();
            let start = GridPoint::new(term.grid().topmost_line(), Column(0));
            let end = GridPoint::new(term.grid().bottommost_line(), term.grid().last_column());
            let mut s = Selection::new(SelectionType::Simple, start, Side::Left);
            s.update(end, Side::Right);
            term.selection = Some(s);
        }
        cx.notify();
    }

    fn clear(&mut self, _: &ClearBuffer, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = &self.terminal {
            t.term.lock().grid_mut().clear_history();
        }
        // Ctrl-L: el shell limpia y redibuja su prompt.
        self.send(vec![0x0c], cx);
    }

    fn on_drop(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        let text = paths
            .paths()
            .iter()
            .map(|p| shell_escape(&p.to_string_lossy()))
            .collect::<Vec<_>>()
            .join(" ");
        window.focus(&self.focus);
        self.paste_text(&format!("{text} "), cx);
    }

    // --- Ratón ----------------------------------------------------------------

    fn grid_point(&self, p: Point<Pixels>) -> (GridPoint, Side) {
        let (row, col, right) = self.geometry.cell_at(p);
        let line = Line(row as i32 - self.geometry.display_offset as i32);
        let side = if right { Side::Right } else { Side::Left };
        (GridPoint::new(line, Column(col)), side)
    }

    fn captures_mouse(&self, shift: bool) -> bool {
        !shift && self.mode().intersects(TermMode::MOUSE_MODE)
    }

    fn send_mouse(
        &mut self,
        button: Button,
        position: Point<Pixels>,
        pressed: bool,
        motion: bool,
        modifiers: &gpui::Modifiers,
    ) {
        let (row, col, _) = self.geometry.cell_at(position);
        if motion {
            if self.last_report == Some((row, col)) {
                return;
            }
            self.last_report = Some((row, col));
        }
        if let Some(t) = &self.terminal
            && let Some(bytes) =
                mouse::report(button, row, col, pressed, motion, modifiers, self.mode())
        {
            t.report(bytes);
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus);
        let button = match event.button {
            MouseButton::Left => Button::Left,
            MouseButton::Right => Button::Right,
            MouseButton::Middle => Button::Middle,
            _ => return,
        };
        if event.modifiers.secondary() && button == Button::Left {
            if let Some(link) = self.link_under(event.position) {
                cx.open_url(&link.url);
            }
            return;
        }
        if self.captures_mouse(event.modifiers.shift) {
            self.mouse_captured = Some(button);
            self.last_report = None;
            self.send_mouse(button, event.position, true, false, &event.modifiers);
            return;
        }
        match button {
            Button::Left => {
                let (point, side) = self.grid_point(event.position);
                if let Some(t) = &self.terminal {
                    let mut term = t.term.lock();
                    let extend = event.modifiers.shift && term.selection.is_some();
                    if extend {
                        if let Some(s) = term.selection.as_mut() {
                            s.update(point, side);
                        }
                    } else {
                        let kind = match event.click_count {
                            1 if event.modifiers.alt => SelectionType::Block,
                            1 => SelectionType::Simple,
                            2 => SelectionType::Semantic,
                            _ => SelectionType::Lines,
                        };
                        term.selection = Some(Selection::new(kind, point, side));
                    }
                }
                self.dragging = true;
            }
            Button::Right => {
                let command = self
                    .hovered_block
                    .and_then(|id| self.block_command(id))
                    .or_else(|| self.recent_commands().into_iter().next());
                cx.emit(PaneEvent::Menu {
                    position: event.position,
                    selection: self.selected_text(),
                    command,
                    link: self.link_under(event.position).map(|l| l.url.to_string()),
                });
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn is_dragging(&self) -> bool {
        self.dragging || self.mouse_captured.is_some()
    }

    pub(super) fn drag(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.pressed_button.is_none() {
            self.dragging = false;
            self.mouse_captured = None;
            return;
        }
        if let Some(button) = self.mouse_captured {
            self.send_mouse(button, event.position, true, true, &event.modifiers);
            return;
        }
        let g = &self.geometry;
        let above = event.position.y < g.origin.y;
        let below = event.position.y > g.row_y(g.lines);
        let Some(t) = &self.terminal else { return };
        {
            let mut term = t.term.lock();
            if above {
                term.scroll_display(Scroll::Delta(1));
            } else if below {
                term.scroll_display(Scroll::Delta(-1));
            }
            let offset = term.grid().display_offset();
            self.geometry.display_offset = offset;
        }
        let (point, side) = self.grid_point(event.position);
        let mut term = self.terminal.as_ref().unwrap().term.lock();
        if let Some(s) = term.selection.as_mut() {
            s.update(point, side);
        }
        drop(term);
        cx.notify();
    }

    pub(super) fn end_drag(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if let Some(button) = self.mouse_captured.take() {
            self.send_mouse(button, event.position, false, false, &event.modifiers);
            return;
        }
        self.dragging = false;
        if let Some(t) = &self.terminal {
            let mut term = t.term.lock();
            if term.selection.as_ref().is_some_and(|s| s.is_empty()) {
                term.selection = None;
            }
        }
        if Settings::get(cx).config.terminal.copy_on_select
            && let Some(text) = self.selected_text()
        {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_dragging() {
            return;
        }
        if self.captures_mouse(event.modifiers.shift) {
            self.send_mouse(Button::None, event.position, true, true, &event.modifiers);
        }
        let link = event
            .modifiers
            .secondary()
            .then(|| self.link_under(event.position))
            .flatten();
        let (row, ..) = self.geometry.cell_at(event.position);
        let block = self
            .geometry
            .spans
            .iter()
            .find(|s| s.rows.contains(&row))
            .map(|s| s.id);
        if link != self.hovered_link || block != self.hovered_block {
            self.hovered_link = link;
            self.hovered_block = block;
            cx.notify();
        }
    }

    fn on_hover(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if !hovered && (self.hovered_block.take().is_some() | self.hovered_link.take().is_some()) {
            cx.notify();
        }
    }

    fn on_modifiers(
        &mut self,
        event: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = window.mouse_position();
        let link = (event.modifiers.secondary() && self.geometry.bounds.contains(&position))
            .then(|| self.link_under(position))
            .flatten();
        if link != self.hovered_link {
            self.hovered_link = link;
            cx.notify();
        }
    }

    fn link_under(&self, position: Point<Pixels>) -> Option<Link> {
        let (row, col, _) = self.geometry.cell_at(position);
        let term = self.terminal.as_ref()?.term.lock();
        if row >= term.grid().screen_lines() || col >= term.grid().columns() {
            return None;
        }
        mouse::link_at(term.grid(), row, col)
    }

    fn on_scroll(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let cell = self.geometry.cell.height;
        if cell <= px(0.) {
            return;
        }
        let delta = event.delta.pixel_delta(cell).y / cell;
        if delta == 0.0 {
            return;
        }
        // Cambiar de sentido descarta la fracción acumulada.
        if self.scroll_rest * delta < 0.0 {
            self.scroll_rest = 0.0;
        }
        self.scroll_rest += delta;
        let lines = self.scroll_rest.trunc() as i32;
        self.scroll_rest -= lines as f32;
        if lines == 0 {
            return;
        }
        let mode = self.mode();
        if self.captures_mouse(event.modifiers.shift) {
            let button = if lines > 0 {
                Button::WheelUp
            } else {
                Button::WheelDown
            };
            for _ in 0..lines.abs() {
                self.send_mouse(button, event.position, true, false, &event.modifiers);
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            let c = if lines > 0 { 'A' } else { 'B' };
            let key = if mode.contains(TermMode::APP_CURSOR) {
                format!("\x1bO{c}")
            } else {
                format!("\x1b[{c}")
            };
            if let Some(t) = &self.terminal {
                t.report(key.repeat(lines.unsigned_abs() as usize).into_bytes());
            }
        } else {
            self.scroll(Scroll::Delta(lines), cx);
        }
    }

    fn scroll(&mut self, scroll: Scroll, cx: &mut Context<Self>) {
        if let Some(t) = &self.terminal {
            t.term.lock().scroll_display(scroll);
        }
        cx.notify();
    }

    // --- Bloques -------------------------------------------------------------

    fn jump_block(&mut self, up: bool, cx: &mut Context<Self>) {
        if let Some(t) = &self.terminal {
            let mut term = t.term.lock();
            let offset = term.grid().display_offset() as i32;
            let top = Line(-offset);
            match blocks::neighbor_head(term.grid(), top, up) {
                // Deja la cabecera en la primera fila visible.
                Some(line) => term.scroll_display(Scroll::Delta(-line.0 - offset)),
                None if !up => term.scroll_display(Scroll::Bottom),
                None => {}
            }
        }
        cx.notify();
    }

    fn block_command(&self, id: u64) -> Option<String> {
        let blocks = self.terminal.as_ref()?.blocks();
        blocks
            .get(id)
            .map(|b| b.command.clone())
            .filter(|c| !c.is_empty())
    }

    fn copy_block_output(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(head) = self
            .geometry
            .spans
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.head)
        else {
            return;
        };
        let Some(t) = &self.terminal else { return };
        let text = {
            let term = t.term.lock();
            if head < term.grid().topmost_line() {
                return;
            }
            blocks::output_text(&term, id, head)
        };
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn rerun_block(&mut self, id: u64, cx: &mut Context<Self>) {
        let idle = self.terminal.as_ref().is_some_and(|t| {
            t.blocks()
                .current()
                .is_some_and(|b| b.state == BlockState::Editing)
        });
        // Nunca teclea dentro de un programa en ejecución.
        if idle && let Some(cmd) = self.block_command(id) {
            // Ctrl-U descarta lo que hubiera a medio escribir.
            self.send(vec![0x15], cx);
            self.paste_text(&cmd, cx);
            self.send(b"\r".to_vec(), cx);
        }
    }

    /// `true` si el shell espera una orden.
    fn is_idle(&self) -> bool {
        let Some(t) = &self.terminal else {
            return false;
        };
        match t.blocks().current() {
            Some(b) => b.state == BlockState::Editing,
            // Sin integración solo se sabe qué programa está delante.
            None => {
                let name = self.process.command.trim_start_matches('-');
                self.process.agent.is_none()
                    && ["zsh", "bash", "fish", "sh", "dash", "ksh", "nu"].contains(&name)
            }
        }
    }

    /// Escribe un comando guardado y, si se pide, lo ejecuta. Nunca pulsa Enter
    /// dentro de un programa en marcha.
    pub fn use_command(&mut self, command: &str, run: bool, cx: &mut Context<Self>) -> Used {
        let idle = self.is_idle();
        // Sin pegado delimitado, cada salto de línea ejecutaría su línea.
        let text = if self.mode().contains(TermMode::BRACKETED_PASTE) {
            command.to_string()
        } else {
            command.lines().collect::<Vec<_>>().join("; ")
        };
        match (run, idle) {
            (true, true) => {
                // Ctrl-U descarta lo que hubiera a medio escribir.
                self.send(vec![0x15], cx);
                self.paste_text(&text, cx);
                self.send(b"\r".to_vec(), cx);
                Used::Ran
            }
            (true, false) => {
                self.paste_text(&text, cx);
                Used::Busy
            }
            (false, _) => {
                self.paste_text(&text, cx);
                Used::Written
            }
        }
    }

    pub fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
            self.paste_text(&text, cx);
        }
    }

    /// Escribe un comando en el prompt sin ejecutarlo.
    pub fn insert_command(&mut self, command: &str, cx: &mut Context<Self>) {
        self.paste_text(command, cx);
    }

    // --- Búsqueda -------------------------------------------------------------

    pub(super) fn search_matches(&self) -> SearchMatches {
        self.search
            .as_ref()
            .map(|s| s.matches.clone())
            .unwrap_or_default()
    }

    fn open_search(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = &self.search {
            window.focus(&s.input.focus_handle(cx));
            return;
        }
        let input = cx.new(|cx| TextInput::new("Buscar en el panel (regex)", cx));
        let subscription = cx.subscribe_in(&input, window, |v, _, event, window, cx| match event {
            InputEvent::Changed => v.run_search(true, cx),
            InputEvent::Submit { shift } => v.step_search(*shift, cx),
            InputEvent::Up => v.step_search(true, cx),
            InputEvent::Down => v.step_search(false, cx),
            InputEvent::Cancel => v.close_search(window, cx),
        });
        window.focus(&input.focus_handle(cx));
        self.search = Some(Search {
            input,
            matches: SearchMatches::default(),
            error: false,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search = None;
        window.focus(&self.focus);
        cx.notify();
    }

    fn run_search(&mut self, jump: bool, cx: &mut Context<Self>) {
        let (Some(search), Some(t)) = (&mut self.search, &self.terminal) else {
            return;
        };
        let query = search.input.read(cx).text().to_string();
        search.error = false;
        if query.is_empty() {
            search.matches = SearchMatches::default();
            cx.notify();
            return;
        }
        let Ok(mut regex) = RegexSearch::new(&query) else {
            search.error = true;
            search.matches = SearchMatches::default();
            cx.notify();
            return;
        };
        let term = t.term.lock();
        let start = GridPoint::new(term.grid().topmost_line(), Column(0));
        let end = GridPoint::new(term.grid().bottommost_line(), term.grid().last_column());
        let ranges: Vec<_> = RegexIter::new(start, end, Direction::Right, &term, &mut regex)
            .take(MAX_MATCHES)
            .collect();
        drop(term);
        // La coincidencia más reciente suele ser la que se busca.
        let last = ranges.len().saturating_sub(1);
        let current = if jump {
            last
        } else {
            search.matches.current.min(last)
        };
        search.matches = SearchMatches { ranges, current };
        if jump {
            self.reveal_match(cx);
        }
        cx.notify();
    }

    fn step_search(&mut self, back: bool, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.search {
            let n = s.matches.ranges.len();
            if n > 0 {
                s.matches.current = (s.matches.current + if back { n - 1 } else { 1 }) % n;
            }
        }
        self.reveal_match(cx);
    }

    fn reveal_match(&mut self, cx: &mut Context<Self>) {
        if let (Some(s), Some(t)) = (&self.search, &self.terminal)
            && let Some(m) = s.matches.ranges.get(s.matches.current)
        {
            t.term.lock().scroll_to_point(*m.start());
        }
        cx.notify();
    }

    fn render_search(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let s = self.search.as_ref()?;
        let theme = cx.theme().clone();
        let n = s.matches.ranges.len();
        let counter = if s.error {
            "regex inválida".to_string()
        } else if n == 0 {
            "0".into()
        } else {
            let plus = if n == MAX_MATCHES { "+" } else { "" };
            format!("{} / {n}{plus}", s.matches.current + 1)
        };
        Some(
            div()
                .absolute()
                .top(px(8.))
                .right(px(12.))
                .w(px(320.))
                .h(px(34.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(8.))
                .bg(hex(theme.raised))
                .border_1()
                .border_color(hex(theme.border_strong))
                .shadow_lg()
                .occlude()
                .text_size(px(12.))
                .text_color(hex(theme.text))
                .child(icon(Icon::Search, 13., hex(theme.faint)))
                .child(s.input.clone())
                .child(
                    div()
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(hex(theme.muted))
                        .child(counter),
                )
                .child(
                    icon_button("search-up", Icon::ChevronUp, "Anterior", &theme)
                        .on_click(cx.listener(|v, _, _, cx| v.step_search(true, cx))),
                )
                .child(
                    icon_button("search-down", Icon::ChevronDown, "Siguiente", &theme)
                        .on_click(cx.listener(|v, _, _, cx| v.step_search(false, cx))),
                )
                .child(
                    icon_button("search-close", Icon::Close, "Cerrar", &theme)
                        .on_click(cx.listener(|v, _, window, cx| v.close_search(window, cx))),
                ),
        )
    }

    /// Acciones sobre el bloque bajo el puntero.
    fn render_block_tools(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let id = self.hovered_block?;
        let g = &self.geometry;
        if g.alt_screen || self.is_dragging() || self.search.is_some() {
            return None;
        }
        let span = g.spans.iter().find(|s| s.id == id)?;
        let command = self.block_command(id)?;
        let running = self
            .terminal
            .as_ref()?
            .blocks()
            .get(id)
            .is_some_and(|b| b.state == BlockState::Running);
        // Un programa en ejecución (o un agente) ocupa su panel: sin estorbos.
        if running {
            return None;
        }
        let theme = cx.theme().clone();
        let y = g.row_y(span.rows.start) - g.bounds.top();
        Some(
            div()
                .absolute()
                .top(y.max(px(2.)))
                .right(px(10.))
                .flex()
                .items_center()
                .rounded(px(7.))
                .bg(hex(theme.raised))
                .border_1()
                .border_color(hex(theme.border_strong))
                .shadow_md()
                .occlude()
                .child(
                    icon_button("block-cmd", Icon::Terminal, "Copiar comando", &theme).on_click(
                        cx.listener(move |_, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(command.clone()));
                        }),
                    ),
                )
                .child(
                    icon_button("block-out", Icon::Copy, "Copiar salida", &theme)
                        .on_click(cx.listener(move |v, _, _, cx| v.copy_block_output(id, cx))),
                )
                .child(
                    icon_button("block-run", Icon::Rerun, "Volver a ejecutar", &theme)
                        .on_click(cx.listener(move |v, _, _, cx| v.rerun_block(id, cx))),
                ),
        )
    }

    /// Comando del bloque que se está leyendo cuando su cabecera quedó arriba.
    fn render_sticky(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let g = &self.geometry;
        if g.display_offset == 0 || g.alt_screen {
            return None;
        }
        let first = g.spans.first().filter(|s| !s.head_visible)?;
        let command = self.block_command(first.id)?;
        let line = command.lines().next().unwrap_or_default().to_string();
        let theme = cx.theme().clone();
        Some(
            div()
                .id("sticky")
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(28.))
                .px(px(14.))
                .flex()
                .items_center()
                .gap(px(8.))
                .bg(hex(theme.raised))
                .border_b_1()
                .border_color(hex(theme.border))
                .cursor_pointer()
                .occlude()
                .text_size(px(12.))
                .text_color(hex(theme.muted))
                .font_family(Settings::get(cx).font_family.clone())
                .child(icon(Icon::Arrow, 12., hex(theme.accent)))
                .child(div().ellipsis().child(label(line)))
                .on_click(cx.listener(|v, _, _, cx| v.jump_block(true, cx))),
        )
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.focused = self.focus.is_focused(window) && window.is_window_active();
        let theme = cx.theme().clone();
        let base = div()
            .id(("terminal", self.id))
            .key_context("Terminal")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .overflow_hidden();

        if let Some(error) = &self.error {
            return base
                .flex()
                .items_center()
                .justify_center()
                .p(px(24.))
                .text_size(px(13.))
                .text_color(hex(theme.critical))
                .child(error.clone());
        }

        base.on_key_down(cx.listener(Self::on_key))
            .on_modifiers_changed(cx.listener(Self::on_modifiers))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::clear))
            .on_action(cx.listener(Self::open_search))
            .on_action(cx.listener(|v, _: &PreviousBlock, _, cx| v.jump_block(true, cx)))
            .on_action(cx.listener(|v, _: &NextBlock, _, cx| v.jump_block(false, cx)))
            .on_action(cx.listener(|v, _: &ScrollPageUp, _, cx| v.scroll(Scroll::PageUp, cx)))
            .on_action(cx.listener(|v, _: &ScrollPageDown, _, cx| v.scroll(Scroll::PageDown, cx)))
            .on_action(cx.listener(|v, _: &ScrollTop, _, cx| v.scroll(Scroll::Top, cx)))
            .on_action(cx.listener(|v, _: &ScrollBottom, _, cx| v.scroll(Scroll::Bottom, cx)))
            .on_any_mouse_down(cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_hover(cx.listener(Self::on_hover))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .on_drop(cx.listener(Self::on_drop))
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(alpha(theme.accent, 0.08)))
            .child(TerminalElement::new(cx.entity()))
            .children(self.render_sticky(cx))
            .children(self.render_block_tools(cx))
            .children(self.render_search(cx))
    }
}

/// Escapa una ruta para pegarla en un shell POSIX.
pub fn shell_escape(path: &str) -> String {
    let safe = |c: char| c.is_alphanumeric() || "/._-+@%:,=".contains(c);
    if !path.is_empty() && path.chars().all(safe) {
        path.to_string()
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::shell_escape;

    #[test]
    fn escapes_paths() {
        assert_eq!(shell_escape("/a/b.txt"), "/a/b.txt");
        assert_eq!(shell_escape("/a b/ñ"), "'/a b/ñ'");
        assert_eq!(shell_escape("it's; rm -rf ~"), r"'it'\''s; rm -rf ~'");
        assert_eq!(shell_escape(""), "''");
    }
}
