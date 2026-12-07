//! Panel del historial de sesiones de agentes: buscar, ver y reanudar.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Datelike, Local};
use gpui::{
    AnyElement, ClickEvent, ClipboardItem, Context, Div, Entity, EventEmitter, FontWeight,
    HighlightStyle, ListAlignment, ListState, MouseButton, MouseDownEvent, Pixels, Point,
    SharedString, StyledText, Task, Window, anchored, deferred, div, list, prelude::*, px,
};

use super::components::{
    Ellipsis, agent_badge, dot, format_span, format_tokens, icon, icon_button, short_path,
    state_color, tip,
};
use super::controls::{
    Kind, button, field, menu_item, menu_panel, menu_separator, segment, segmented,
};
use super::diff_view::when;
use super::input::{InputEvent, TextInput};
use super::label::label;
use super::limits::percent;
use super::projects::OpenIn;
use super::scrollbar::with_scrollbar;
use crate::agents::{AgentKind, AgentState};
use crate::assets::Icon;
use crate::config::{self, Settings};
use crate::layout::PaneId;
use crate::limits::ContextUse;
use crate::sessions::store::Session;
use crate::sessions::{self, Item, Query, Request, Service, Update};
use crate::theme::{ActiveTheme, Theme, alpha, hex};
use crate::usage::Sources;

pub enum SessionsEvent {
    Close,
    /// Devolver el teclado a la terminal.
    Blur,
    Resume {
        kind: AgentKind,
        session: Arc<Session>,
        place: OpenIn,
        fork: bool,
    },
    /// La sesión ya está abierta en un panel.
    Reveal(PaneId),
    OpenFolder(PathBuf),
    EnableIndex,
    Notice(SharedString),
}

/// Qué carpetas se muestran.
#[derive(Clone, Debug, PartialEq)]
enum Scope {
    All,
    /// La del panel activo, y la sigue cuando cambia.
    Here,
    Folder(PathBuf),
}

#[derive(Clone, Debug, PartialEq)]
enum Row {
    Header(SharedString, usize),
    Item(usize),
}

struct Menu {
    key: String,
    position: Point<Pixels>,
}

/// Sesiones abiertas ahora mismo en algún panel, por clave de sesión.
pub type Live = HashMap<String, (PaneId, AgentState)>;

pub struct SessionsPanel {
    search: Entity<TextInput>,
    service: Service,
    active: bool,
    enabled: bool,
    /// Última búsqueda pedida y la que corresponde a lo que se ve.
    query: Query,
    shown: Query,
    items: Vec<Item>,
    rows: Vec<Row>,
    kinds: Vec<AgentKind>,
    total: usize,
    loaded: bool,
    progress: f32,
    error: Option<SharedString>,
    agent: Option<AgentKind>,
    scope: Scope,
    here: Option<PathBuf>,
    selected: Option<String>,
    expanded: Option<String>,
    live: Live,
    contexts: HashMap<String, ContextUse>,
    menu: Option<Menu>,
    list: ListState,
    _updates: Task<()>,
}

impl EventEmitter<SessionsEvent> for SessionsPanel {}

impl SessionsPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new("Buscar en las conversaciones…", cx));
        cx.subscribe(&search, |p, input, event, cx| match event {
            InputEvent::Changed => p.ask(cx),
            InputEvent::Submit { shift } => p.submit(*shift, cx),
            InputEvent::Up => p.step(-1, cx),
            InputEvent::Down => p.step(1, cx),
            InputEvent::Cancel if input.read(cx).text().is_empty() => cx.emit(SessionsEvent::Blur),
            InputEvent::Cancel => p.clear_search(cx),
        })
        .detach();
        let data = config::data_dir();
        let (service, updates) = Service::start(
            data.join("sessions.db"),
            data.join("usage.db"),
            Sources::detect(),
        );
        let _updates = cx.spawn(async move |this, cx| {
            while let Ok(update) = updates.recv().await {
                if this.update(cx, |p, cx| p.apply(update, cx)).is_err() {
                    break;
                }
            }
        });
        let enabled = Settings::get(cx).config.agents.index_sessions;
        if !enabled {
            service.send(Request::Wipe);
        }
        Self {
            search,
            service,
            active: false,
            enabled,
            query: Query::default(),
            shown: Query::default(),
            items: Vec::new(),
            rows: Vec::new(),
            kinds: Vec::new(),
            total: 0,
            loaded: false,
            progress: 1.0,
            error: None,
            agent: None,
            scope: Scope::Here,
            here: None,
            selected: None,
            expanded: None,
            live: Live::new(),
            contexts: HashMap::new(),
            menu: None,
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            _updates,
        }
    }

    // --- Estado ---------------------------------------------------------------------

    /// El índice solo se mantiene al día mientras el panel está a la vista.
    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        self.menu = None;
        if !active && matches!(self.scope, Scope::Folder(_)) {
            self.scope = Scope::Here;
            self.ask(cx);
        }
        if self.enabled {
            self.service.send(Request::Active(active));
        }
        cx.notify();
    }

    /// Desactivar el índice también lo borra del disco.
    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        self.loaded = false;
        self.error = None;
        self.items.clear();
        self.total = 0;
        self.kinds.clear();
        self.rebuild();
        self.service.send(if enabled {
            Request::Active(self.active)
        } else {
            Request::Wipe
        });
        cx.notify();
    }

    pub fn set_live(&mut self, live: Live, cx: &mut Context<Self>) {
        if self.live != live {
            self.live = live;
            cx.notify();
        }
    }

    pub fn set_contexts(&mut self, contexts: HashMap<String, ContextUse>, cx: &mut Context<Self>) {
        if self.contexts != contexts {
            self.contexts = contexts;
            cx.notify();
        }
    }

    /// Carpeta de trabajo actual, para el filtro por carpeta.
    pub fn set_here(&mut self, here: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.here != here {
            self.here = here;
            if self.scope == Scope::Here {
                self.ask(cx);
            }
            cx.notify();
        }
    }

    pub fn show_folder(&mut self, folder: &Path, cx: &mut Context<Self>) {
        self.scope = if self.here.as_deref() == Some(folder) {
            Scope::Here
        } else {
            Scope::Folder(folder.to_path_buf())
        };
        self.agent = None;
        self.search.update(cx, |s, cx| s.set_text("", cx));
        self.ask(cx);
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = gpui::Focusable::focus_handle(self.search.read(cx), cx);
        window.focus(&focus);
    }

    fn clear_search(&mut self, cx: &mut Context<Self>) {
        self.search.update(cx, |s, cx| s.set_text("", cx));
        self.ask(cx);
    }

    fn scope_folder(&self) -> Option<PathBuf> {
        match &self.scope {
            Scope::All => None,
            Scope::Here => self.here.clone(),
            Scope::Folder(p) => Some(p.clone()),
        }
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        let query = Query {
            text: self.search.read(cx).text().trim().to_string(),
            agent: self.agent,
            scope: self.scope_folder(),
        };
        if query != self.query {
            self.query = query.clone();
            self.service.send(Request::Search(query));
        }
        cx.notify();
    }

    fn apply(&mut self, update: Update, cx: &mut Context<Self>) {
        match update {
            _ if !self.enabled => return,
            // Respuesta a una búsqueda ya superada.
            Update::Results { query, .. } if query != self.query => return,
            Update::Results {
                items,
                total,
                kinds,
                ..
            } => {
                self.loaded = true;
                self.error = None;
                self.total = total;
                self.kinds = kinds;
                let same = self.shown == self.query
                    && self.items.len() == items.len()
                    && self
                        .items
                        .iter()
                        .zip(&items)
                        .all(|(a, b)| a.session.key() == b.session.key());
                self.shown = self.query.clone();
                self.items = items;
                let top = self.list.logical_scroll_top();
                self.rebuild();
                // Una actualización en segundo plano no mueve la lista.
                if same {
                    self.list.scroll_to(top);
                }
            }
            Update::Progress(f) => self.progress = f,
            Update::Failed(e) => {
                self.error = Some(format!("No se pudo leer el historial: {e}").into());
                self.progress = 1.0;
            }
        }
        cx.notify();
    }

    fn rebuild(&mut self) {
        let now = Local::now();
        self.rows.clear();
        let mut header: Option<usize> = None;
        for (i, item) in self.items.iter().enumerate() {
            let title = period(item.session.updated_ms, now);
            match header {
                Some(h) if matches!(&self.rows[h], Row::Header(t, _) if *t == title) => {
                    if let Row::Header(_, n) = &mut self.rows[h] {
                        *n += 1;
                    }
                }
                _ => {
                    header = Some(self.rows.len());
                    self.rows.push(Row::Header(title, 1));
                }
            }
            self.rows.push(Row::Item(i));
        }
        self.list.reset(self.rows.len());
        let present = |key: &Option<String>| {
            key.as_ref()
                .is_some_and(|k| self.items.iter().any(|i| i.session.key() == *k))
        };
        if !present(&self.selected) {
            self.selected = None;
        }
        if !present(&self.expanded) {
            self.expanded = None;
        }
    }

    // --- Acciones -------------------------------------------------------------------

    fn index_of(&self, key: &str) -> Option<usize> {
        self.items.iter().position(|i| i.session.key() == key)
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.items.is_empty() {
            return;
        }
        let last = self.items.len() as isize - 1;
        let next = match self.selected.as_deref().and_then(|k| self.index_of(k)) {
            Some(i) => (i as isize + delta).clamp(0, last),
            None if delta > 0 => 0,
            None => last,
        } as usize;
        self.selected = Some(self.items[next].session.key());
        if let Some(row) = self.rows.iter().position(|r| *r == Row::Item(next)) {
            // Con el primero de un grupo se ve también su título.
            let row = match row.checked_sub(1).map(|i| &self.rows[i]) {
                Some(Row::Header(..)) if delta < 0 => row - 1,
                _ => row,
            };
            self.list.scroll_to_reveal_item(row);
        }
        cx.notify();
    }

    /// Enter: reanuda la elegida o, si se está buscando, la primera.
    fn submit(&mut self, shift: bool, cx: &mut Context<Self>) {
        let index = match self.selected.as_deref() {
            Some(k) => self.index_of(k),
            None if !self.query.text.is_empty() => Some(0),
            None => None,
        };
        let place = if shift {
            OpenIn::SplitRight
        } else {
            OpenIn::Tab
        };
        if let Some(i) = index {
            self.resume(i, place, false, cx);
        }
    }

    fn resume(&mut self, index: usize, place: OpenIn, fork: bool, cx: &mut Context<Self>) {
        self.menu = None;
        let Some(item) = self.items.get(index) else {
            return;
        };
        let key = item.session.key();
        self.selected = Some(key.clone());
        // Dos copias de la misma conversación se pisarían.
        cx.emit(match self.live.get(&key) {
            Some((pane, _)) if !fork => SessionsEvent::Reveal(*pane),
            _ => SessionsEvent::Resume {
                kind: item.kind,
                session: item.session.clone(),
                place,
                fork,
            },
        });
        cx.notify();
    }

    fn toggle(&mut self, key: String, cx: &mut Context<Self>) {
        self.menu = None;
        self.expanded = (self.expanded.as_ref() != Some(&key)).then(|| key.clone());
        self.selected = Some(key);
        cx.notify();
    }

    fn copy(&mut self, text: String, notice: &'static str, cx: &mut Context<Self>) {
        self.menu = None;
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        cx.emit(SessionsEvent::Notice(notice.into()));
        cx.emit(SessionsEvent::Blur);
        cx.notify();
    }

    // --- Dibujo ---------------------------------------------------------------------

    fn header(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let shown = self.items.len();
        let count = if !self.loaded {
            String::new()
        } else if shown == self.total {
            shown.to_string()
        } else {
            format!("{shown} de {}", self.total)
        };
        let indexing = self.enabled && self.progress < 1.0;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(40.))
            .pl(px(12.))
            .pr(px(8.))
            .child(icon(Icon::History, 14., hex(theme.accent)))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .child("Sesiones"),
            )
            .child(
                div()
                    .flex_1()
                    .ellipsis()
                    .text_size(px(11.))
                    .text_color(hex(theme.faint))
                    .child(label(if indexing {
                        format!("indexando… {:.0}%", self.progress * 100.0)
                    } else {
                        count
                    })),
            )
            .child(
                icon_button(
                    "sessions-close",
                    Icon::Close,
                    crate::actions::with_key("Cerrar", "cmd-shift-h"),
                    theme,
                )
                .on_click(cx.listener(|_, _, _, cx| cx.emit(SessionsEvent::Close))),
            )
    }

    fn filters(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let searching = !self.search.read(cx).text().is_empty();
        let folder = match &self.scope {
            Scope::Folder(p) => Some(p.clone()),
            _ => self.here.clone(),
        };
        // La carpeta va primero: es lo que se muestra al abrir el panel.
        let scopes = segmented(theme)
            .min_w_0()
            .flex_shrink()
            .children(folder.map(|f| {
                let name = short_path(&f.to_string_lossy());
                let hint: SharedString = format!("Solo las de {}", f.display()).into();
                segment("scope-here", "", self.scope != Scope::All, theme)
                    .min_w_0()
                    .gap(px(5.))
                    .tooltip(move |_, cx| tip(hint.clone(), cx))
                    .child(icon(Icon::Folder, 12., hex(theme.muted)))
                    .child(div().ellipsis().max_w(px(130.)).child(label(name)))
                    .on_click(cx.listener(|p, _, w, cx| {
                        if p.scope == Scope::All {
                            p.scope = Scope::Here;
                        }
                        p.focus_search(w, cx);
                        p.ask(cx);
                    }))
            }))
            .child(
                segment("scope-all", "Todas", self.scope_folder().is_none(), theme)
                    .flex_none()
                    .on_click(cx.listener(|p, _, w, cx| {
                        p.scope = Scope::All;
                        p.focus_search(w, cx);
                        p.ask(cx);
                    })),
            );
        // Con un solo agente no hay nada que filtrar.
        let agents: Vec<AgentKind> = if self.kinds.len() > 1 {
            self.kinds.clone()
        } else {
            Vec::new()
        };
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(8.))
            .px(px(10.))
            .pb(px(8.))
            .child(
                field(theme)
                    .gap(px(7.))
                    .child(icon(Icon::Search, 13., hex(theme.faint)))
                    .child(self.search.clone())
                    .when(searching, |d| {
                        d.child(
                            icon_button("sessions-clear", Icon::Close, "Borrar búsqueda", theme)
                                .size(px(18.))
                                .on_click(cx.listener(|p, _, w, cx| {
                                    p.clear_search(cx);
                                    p.focus_search(w, cx);
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(scopes)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .gap(px(4.))
                            .children(agents.into_iter().map(|kind| {
                                let on = self.agent == Some(kind);
                                let dim = self.agent.is_some() && !on;
                                let hint: SharedString = if on {
                                    "Mostrar todos los agentes".into()
                                } else {
                                    format!("Solo {}", kind.label()).into()
                                };
                                div()
                                    .id(("agent-filter", kind as usize))
                                    .p(px(3.))
                                    .rounded(px(7.))
                                    .border_1()
                                    .border_color(if on {
                                        theme.series_color(kind)
                                    } else {
                                        gpui::transparent_black()
                                    })
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme.wash(0.1)))
                                    .when(dim, |d| d.opacity(0.45))
                                    .tooltip(move |_, cx| tip(hint.clone(), cx))
                                    .child(agent_badge(kind, px(18.), theme))
                                    .on_click(cx.listener(move |p, _, w, cx| {
                                        p.agent = (p.agent != Some(kind)).then_some(kind);
                                        p.focus_search(w, cx);
                                        p.ask(cx);
                                    }))
                            })),
                    ),
            )
    }

    fn render_row(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        match self.rows.get(ix).cloned() {
            Some(Row::Header(title, n)) => div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .h(px(28.))
                .px(px(12.))
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(hex(theme.faint))
                .child(title)
                .child(n.to_string())
                .into_any_element(),
            Some(Row::Item(i)) if i < self.items.len() => self.render_item(i, &theme, cx),
            _ => div().into_any_element(),
        }
    }

    fn render_item(&self, index: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let item = &self.items[index];
        let s = &item.session;
        let key = s.key();
        let selected = self.selected.as_ref() == Some(&key);
        let expanded = self.expanded.as_ref() == Some(&key);
        let menu_open = self.menu.as_ref().is_some_and(|m| m.key == key);
        let live = self.live.get(&key).copied();
        let group = SharedString::from(format!("session-{index}"));

        let mut meta = vec![short_path(&s.cwd.to_string_lossy())];
        if !s.branch.is_empty() {
            meta.push(s.branch.clone());
        }
        meta.push(match s.prompts {
            1 => "1 mensaje".into(),
            n => format!("{n} mensajes"),
        });

        let (k_click, k_menu) = (key.clone(), key);
        div()
            .w_full()
            .px(px(6.))
            .pb(px(2.))
            .child(
                div()
                    .id(("session", index))
                    .group(group.clone())
                    .relative()
                    .flex()
                    .gap(px(9.))
                    .px(px(8.))
                    .py(px(7.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .map(|d| {
                        if expanded {
                            d.bg(theme.wash(0.03))
                                .border_color(hex(theme.border_strong))
                        } else {
                            d.when(selected || menu_open, |d| d.bg(theme.wash(0.1)))
                                .hover(|s| s.bg(theme.wash(0.1)))
                        }
                    })
                    .child(
                        div()
                            .pt(px(1.))
                            .child(agent_badge(item.kind, px(18.), theme)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .ellipsis()
                                            .text_size(px(13.))
                                            .child(label(item.label.clone())),
                                    )
                                    .child(match live {
                                        Some((_, state)) => div()
                                            .flex()
                                            .flex_none()
                                            .items_center()
                                            .gap(px(5.))
                                            .text_size(px(11.))
                                            .text_color(hex(theme.accent))
                                            .child(dot(state_color(state, theme), 6.))
                                            .child("abierta"),
                                        None => div()
                                            .flex_none()
                                            .text_size(px(11.))
                                            .text_color(hex(theme.faint))
                                            .child(when(s.updated_ms / 1000)),
                                    }),
                            )
                            .child(
                                div()
                                    .ellipsis()
                                    .text_size(px(11.))
                                    .text_color(hex(theme.muted))
                                    .child(label(meta.join(" · "))),
                            )
                            .when(!item.snippet.is_empty() && !expanded, |d| {
                                d.child(snippet(item, theme))
                            })
                            .when(expanded, |d| {
                                d.child(self.details(index, live.is_some(), theme, cx))
                            }),
                    )
                    .when(!expanded, |d| {
                        d.child(
                            div()
                                .absolute()
                                .right(px(6.))
                                .top(px(6.))
                                .invisible()
                                .group_hover(group, |s| s.visible())
                                .rounded(px(6.))
                                .bg(hex(theme.raised))
                                .child(
                                    icon_button(
                                        ("session-go", index),
                                        if live.is_some() {
                                            Icon::Arrow
                                        } else {
                                            Icon::Play
                                        },
                                        if live.is_some() {
                                            "Ir a la terminal"
                                        } else {
                                            "Reanudar"
                                        },
                                        theme,
                                    )
                                    .on_click(cx.listener(
                                        move |p, _, _, cx| {
                                            cx.stop_propagation();
                                            p.resume(index, OpenIn::Tab, false, cx);
                                        },
                                    )),
                                ),
                        )
                    })
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |p, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            p.menu = Some(Menu {
                                key: k_menu.clone(),
                                position: e.position,
                            });
                            cx.notify();
                        }),
                    )
                    .on_click(cx.listener(move |p, e: &ClickEvent, w, cx| {
                        if e.is_right_click() {
                            return;
                        }
                        match e.click_count() {
                            1 => {
                                p.focus_search(w, cx);
                                p.toggle(k_click.clone(), cx);
                            }
                            2 => p.resume(index, OpenIn::Tab, false, cx),
                            _ => {}
                        }
                    })),
            )
            .into_any_element()
    }

    fn details(&self, index: usize, live: bool, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let item = &self.items[index];
        let s = &item.session;
        let quote = |title: &'static str, text: &str| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(hex(theme.faint))
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(hex(theme.text))
                        .child(one_line(text, 200)),
                )
        };
        let mut facts = vec![item.kind.label().to_string()];
        if !s.model.is_empty() {
            facts.push(s.model.clone());
        }
        if item.tokens > 0 {
            facts.push(format!("{} tokens", format_tokens(item.tokens)));
        }
        let context = match self.contexts.get(&s.id) {
            Some(c) => Some(format!(
                "Contexto {} · quedan {} tokens",
                percent(c.used),
                format_tokens(c.size.saturating_sub(c.tokens))
            )),
            None if item.context > 0 => Some(format!(
                "Contexto de {} tokens",
                format_tokens(item.context)
            )),
            None => None,
        };
        let folder = home_path(&s.cwd);
        let hit = !item.snippet.is_empty();

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .pt(px(6.))
            .when(hit, |d| d.child(snippet(item, theme)))
            .when(!s.first_prompt.is_empty(), |d| {
                d.child(quote("Empezó con", &s.first_prompt))
            })
            .when(
                !s.last_prompt.is_empty() && s.last_prompt != s.first_prompt,
                |d| d.child(quote("Lo último que pediste", &s.last_prompt)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .text_size(px(11.))
                    .text_color(hex(theme.muted))
                    .child(div().ellipsis().child(label(folder)))
                    .child(div().ellipsis().child(label(facts.join(" · "))))
                    .children(context.map(|c| div().ellipsis().child(label(c))))
                    .child(
                        div()
                            .ellipsis()
                            .child(label(span_text(s.started_ms, s.updated_ms))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(
                        button(
                            ("resume", index),
                            if live { "Ir a la terminal" } else { "Reanudar" },
                            Kind::Primary,
                            true,
                            theme,
                        )
                        .on_click(cx.listener(move |p, _, _, cx| {
                            cx.stop_propagation();
                            p.resume(index, OpenIn::Tab, false, cx);
                        })),
                    )
                    .when(!live, |d| {
                        d.child(
                            button(
                                ("resume-split", index),
                                "Dividir",
                                Kind::Secondary,
                                true,
                                theme,
                            )
                            .on_click(cx.listener(
                                move |p, _, _, cx| {
                                    cx.stop_propagation();
                                    p.resume(index, OpenIn::SplitRight, false, cx);
                                },
                            )),
                        )
                    })
                    .when(item.kind == AgentKind::Claude, |d| {
                        d.child(
                            button(
                                ("resume-fork", index),
                                "Bifurcar",
                                Kind::Secondary,
                                true,
                                theme,
                            )
                            .tooltip(|_, cx| {
                                tip("Sigue en una copia; la original queda igual".into(), cx)
                            })
                            .on_click(cx.listener(
                                move |p, _, _, cx| {
                                    cx.stop_propagation();
                                    p.resume(index, OpenIn::Tab, true, cx);
                                },
                            )),
                        )
                    }),
            )
    }

    fn render_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let menu = self.menu.as_ref()?;
        let index = self.index_of(&menu.key)?;
        let item = &self.items[index];
        let live = self.live.contains_key(&menu.key);
        let open = |id: &'static str, text: &'static str, place: OpenIn, cx: &mut Context<Self>| {
            menu_item(id, text, true, theme)
                .on_click(cx.listener(move |p, _, _, cx| p.resume(index, place, false, cx)))
        };
        let mut panel = menu_panel(theme);
        if live {
            panel = panel.child(open("s-go", "Ir a la terminal", OpenIn::Tab, cx));
        } else {
            panel = panel
                .child(open("s-tab", "Reanudar en pestaña nueva", OpenIn::Tab, cx))
                .child(open(
                    "s-right",
                    "Reanudar a la derecha",
                    OpenIn::SplitRight,
                    cx,
                ))
                .child(open("s-down", "Reanudar abajo", OpenIn::SplitDown, cx));
        }
        if item.kind == AgentKind::Claude {
            panel = panel.child(
                menu_item("s-fork", "Bifurcar en una sesión nueva", true, theme).on_click(
                    cx.listener(move |p, _, _, cx| p.resume(index, OpenIn::Tab, true, cx)),
                ),
            );
        }
        let (folder, only, id) = (
            item.session.cwd.clone(),
            item.session.cwd.clone(),
            item.session.id.clone(),
        );
        let command = sessions::resume_command(item.kind, &id, false);
        panel = panel
            .child(menu_separator(theme))
            .child(
                menu_item("s-folder", "Abrir terminal en su carpeta", true, theme).on_click(
                    cx.listener(move |p, _, _, cx| {
                        p.menu = None;
                        cx.emit(SessionsEvent::OpenFolder(folder.clone()));
                        cx.notify();
                    }),
                ),
            )
            .child(
                menu_item("s-only", "Ver solo las de esta carpeta", true, theme).on_click(
                    cx.listener(move |p, _, w, cx| {
                        p.menu = None;
                        p.scope = Scope::Folder(only.clone());
                        p.focus_search(w, cx);
                        p.ask(cx);
                    }),
                ),
            )
            .child(menu_separator(theme))
            .children(command.map(|c| {
                menu_item("s-command", "Copiar comando para reanudar", true, theme).on_click(
                    cx.listener(move |p, _, _, cx| p.copy(c.clone(), "Comando copiado", cx)),
                )
            }))
            .child(
                menu_item("s-id", "Copiar identificador", true, theme).on_click(
                    cx.listener(move |p, _, _, cx| p.copy(id.clone(), "Identificador copiado", cx)),
                ),
            )
            .on_mouse_down_out(cx.listener(|p, _, _, cx| {
                p.menu = None;
                cx.notify();
            }));
        Some(deferred(
            anchored()
                .position(menu.position)
                .snap_to_window_with_margin(px(8.))
                .child(panel),
        ))
    }

    /// Lo que se muestra en lugar de la lista.
    fn placeholder(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let base = || {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .px(px(28.))
                .text_center()
                .text_size(px(12.))
                .text_color(hex(theme.muted))
        };
        if !self.enabled {
            return Some(
                base()
                    .child(
                        "El historial de sesiones está desactivado. Al activarlo se crea un \
                         índice de tus conversaciones que no sale de esta Mac.",
                    )
                    .child(
                        button("enable-index", "Activar", Kind::Primary, true, theme).on_click(
                            cx.listener(|_, _, _, cx| cx.emit(SessionsEvent::EnableIndex)),
                        ),
                    ),
            );
        }
        if let Some(e) = &self.error {
            return Some(base().child(e.clone()).child(
                button("retry-index", "Reintentar", Kind::Secondary, true, theme).on_click(
                    cx.listener(|p, _, _, cx| {
                        p.error = None;
                        p.service.send(Request::Active(true));
                        cx.notify();
                    }),
                ),
            ));
        }
        if !self.loaded {
            return Some(base().child("Leyendo tus sesiones…"));
        }
        if self.total == 0 {
            return Some(base().child(
                "Aquí aparecerán tus sesiones de Claude Code, Codex, OpenCode \
                 y Kimi Code, para buscarlas y reanudarlas.",
            ));
        }
        if !self.items.is_empty() {
            return None;
        }
        let filtered = self.scope_folder().is_some() || self.agent.is_some();
        let text = if self.query.text.is_empty() {
            "No hay sesiones con estos filtros.".to_string()
        } else {
            format!("Ninguna sesión contiene «{}».", self.query.text)
        };
        Some(base().child(text).when(filtered, |d| {
            d.child(
                button(
                    "clear-filters",
                    "Buscar en todas",
                    Kind::Secondary,
                    true,
                    theme,
                )
                .on_click(cx.listener(|p, _, w, cx| {
                    p.scope = Scope::All;
                    p.agent = None;
                    p.focus_search(w, cx);
                    p.ask(cx);
                })),
            )
        }))
    }
}

impl Render for SessionsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let body = match self.placeholder(&theme, cx) {
            Some(p) => p.into_any_element(),
            None => with_scrollbar(
                list(self.list.clone(), cx.processor(Self::render_row))
                    .flex_1()
                    .min_h_0()
                    .w_full(),
                "sessions-bar",
                &self.list,
            )
            .into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .rounded(px(10.))
            .bg(hex(theme.surface))
            .border_1()
            .border_color(hex(theme.border))
            .overflow_hidden()
            .text_color(hex(theme.text))
            // Un clic en cualquier sitio del panel deja lista la búsqueda, y con
            // ella las flechas y Enter.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|p, _, w, cx| {
                    if p.enabled {
                        p.focus_search(w, cx);
                        w.prevent_default();
                    }
                }),
            )
            .child(self.header(&theme, cx))
            .when(self.enabled, |d| d.child(self.filters(&theme, cx)))
            .child(body)
            .children(self.render_menu(&theme, cx))
    }
}

/// Fragmento encontrado, con las coincidencias resaltadas.
fn snippet(item: &Item, theme: &Theme) -> Div {
    let mut text = String::new();
    let mut marks = Vec::new();
    for span in &item.snippet {
        let start = text.len();
        text.push_str(&span.text);
        if span.hit {
            marks.push((
                start..text.len(),
                HighlightStyle {
                    color: Some(hex(theme.text)),
                    background_color: Some(alpha(theme.accent, 0.28)),
                    ..Default::default()
                },
            ));
        }
    }
    div()
        .text_size(px(11.))
        .text_color(hex(theme.muted))
        .child(StyledText::new(text).with_highlights(marks))
}

/// Texto de varias líneas en una sola, recortado.
fn one_line(text: &str, max: usize) -> SharedString {
    let mut out = String::new();
    for word in text.split_whitespace() {
        if out.chars().count() + word.chars().count() > max {
            if out.is_empty() {
                out.extend(word.chars().take(max));
            }
            out.push('…');
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out.into()
}

fn home_path(path: &Path) -> String {
    match dirs::home_dir().and_then(|h| path.strip_prefix(h).ok().map(Path::to_path_buf)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// «29 nov 10:12 – 18:40»
fn span_text(start_ms: i64, end_ms: i64) -> String {
    let at = |ms: i64| {
        DateTime::from_timestamp_millis(ms)
            .map(|t| t.with_timezone(&Local))
            .unwrap_or_default()
    };
    let (a, b) = (at(start_ms), at(end_ms));
    let day = |t: DateTime<Local>| crate::usage::report::short_date(t.date_naive());
    let clock = |t: DateTime<Local>| t.format("%H:%M").to_string();
    if a.date_naive() == b.date_naive() {
        format!(
            "{} {} – {} ({})",
            day(a),
            clock(a),
            clock(b),
            format_span(end_ms - start_ms)
        )
    } else {
        format!("{} – {}", day(a), day(b))
    }
}

/// Grupo de fecha al que pertenece una sesión.
fn period(updated_ms: i64, now: DateTime<Local>) -> SharedString {
    const MONTHS: [&str; 12] = [
        "Enero",
        "Febrero",
        "Marzo",
        "Abril",
        "Mayo",
        "Junio",
        "Julio",
        "Agosto",
        "Septiembre",
        "Octubre",
        "Noviembre",
        "Diciembre",
    ];
    let Some(t) = DateTime::from_timestamp_millis(updated_ms) else {
        return "Sin fecha".into();
    };
    let day = t.with_timezone(&Local).date_naive();
    match (now.date_naive() - day).num_days() {
        ..=0 => "Hoy".into(),
        1 => "Ayer".into(),
        2..=6 => "Últimos 7 días".into(),
        7..=29 => "Últimos 30 días".into(),
        _ => {
            let month = MONTHS[day.month0() as usize];
            if day.year() == now.year() {
                month.into()
            } else {
                format!("{month} {}", day.year()).into()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};

    #[test]
    fn periods() {
        let now = Local.with_ymd_and_hms(2026, 11, 30, 9, 0, 0).unwrap();
        let at = |days: i64| period((now - Duration::days(days)).timestamp_millis(), now);
        assert_eq!(at(0), "Hoy");
        assert_eq!(at(-1), "Hoy", "un reloj adelantado no rompe nada");
        assert_eq!(at(1), "Ayer");
        assert_eq!(at(6), "Últimos 7 días");
        assert_eq!(at(29), "Últimos 30 días");
        assert_eq!(at(45), "Octubre");
        assert_eq!(at(400), "Octubre 2025");
        let midnight = Local.with_ymd_and_hms(2026, 11, 29, 23, 59, 0).unwrap();
        assert_eq!(period(midnight.timestamp_millis(), now), "Ayer");
    }

    #[test]
    fn texts() {
        assert_eq!(one_line("hola\n\n  mundo", 50), "hola mundo");
        assert_eq!(one_line("uno dos tres", 7), "uno dos…");
        assert_eq!(one_line(&"x".repeat(30), 5), "xxxxx…");
        assert_eq!(home_path(Path::new("/otra/cosa")), "/otra/cosa");
        assert_eq!(home_path(&dirs::home_dir().unwrap().join("a/b")), "~/a/b");
    }
}
