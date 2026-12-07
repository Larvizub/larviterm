//! Sección de pull requests: los del repositorio del panel activo, para
//! revisarlos, fusionarlos o cambiar a su rama sin salir de la terminal.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, ClickEvent, ClipboardItem, Context, Div, Entity, EventEmitter, Focusable,
    FontWeight, Hsla, ListAlignment, ListState, MouseButton, MouseDownEvent, Pixels, Point,
    PromptLevel, ScrollHandle, SharedString, Stateful, Subscription, Window, anchored, deferred,
    div, list, prelude::*, px,
};

use super::components::{Ellipsis, agent_badge, dot, icon, icon_button, tip};
use super::controls::{
    Kind, button, field, menu_item, menu_panel, menu_row, menu_separator, segment, segmented,
    toggle,
};
use super::diff_view::{counts, when};
use super::github_model::GithubModel;
use super::input::{InputEvent, TextInput};
use super::label::label;
use super::pr_form::{PrForm, PrFormEvent};
use super::repo_model::RepoModel;
use super::scrollbar::{scrollbar, with_scrollbar};
use super::text_area::{AreaEvent, TextArea};
use crate::agents::AgentKind;
use crate::assets::Icon;
use crate::git::github::{Auth, Outcome};
use crate::git::message::{self, Choice};
use crate::git::ops::{self, PullMode};
use crate::git::pulls::{self, Decision, Detail, Merge, Method, RepoInfo, State, Summary, Verdict};
use crate::git::review::{self, Finding, Review, Severity};
use crate::git::{Git, GitError};
use crate::theme::{ActiveTheme, Theme, alpha, hex};

mod agent_review;

use agent_review::{AgentReview, review_chip};

/// Una lista más vieja que esto se vuelve a pedir al mostrarla.
const STALE: Duration = Duration::from_secs(30);
/// Comprobaciones que se ven en el detalle; el resto, en GitHub.
const MAX_CHECKS: usize = 6;

pub enum PullsEvent {
    Close,
    /// Devolver el teclado a la terminal.
    Blur,
    Notice(SharedString),
    OpenGithubSettings,
    OpenDiff {
        number: u64,
        title: SharedString,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Filter {
    Open,
    /// Te han pedido revisarlos.
    Review,
    Mine,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reply {
    Comment,
    Approve,
    RequestChanges,
}

/// Comentario o revisión a medio escribir.
struct Composer {
    number: u64,
    reply: Reply,
    text: Entity<TextArea>,
    /// Lleva las sugerencias de la revisión del agente, cada una en su línea.
    suggestions: bool,
    _subscription: Subscription,
}

struct Merger {
    number: u64,
    method: Method,
    delete_branch: bool,
}

struct Menu {
    number: u64,
    position: Point<Pixels>,
}

/// Lo que se muestra depende del repositorio, de la cuenta y de que tenga
/// remoto en GitHub: si cambia algo, se empieza de cero.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    root: PathBuf,
    login: String,
    slug: String,
}

#[derive(Default)]
struct Loaded {
    /// `None` hasta la primera respuesta.
    items: Option<Vec<Summary>>,
    loading: bool,
    at: Option<Instant>,
}

impl Loaded {
    fn stale(&self) -> bool {
        self.at.is_none_or(|t| t.elapsed() > STALE)
    }

    fn find(&self, number: u64) -> Option<&Summary> {
        self.items.as_ref()?.iter().find(|p| p.number == number)
    }
}

pub struct PullsPanel {
    repo: Entity<RepoModel>,
    github: Entity<GithubModel>,
    search: Entity<TextInput>,
    active: bool,
    key: Option<Key>,
    info: Option<RepoInfo>,
    open: Loaded,
    closed: Loaded,
    to_review: HashSet<u64>,
    /// Fallo al pedir la lista.
    error: Option<GitError>,
    error_expanded: bool,
    generation: u64,
    filter: Filter,
    shown: Vec<Summary>,
    selected: Option<u64>,
    expanded: Option<u64>,
    /// Con la fecha de actualización a la que corresponden.
    details: HashMap<u64, (i64, Detail)>,
    detail_errors: HashMap<u64, SharedString>,
    fetching: HashSet<u64>,
    composer: Option<Composer>,
    merger: Option<Merger>,
    form: Option<(Entity<PrForm>, Subscription)>,
    menu: Option<Menu>,
    /// Elegir con qué agente revisar uno.
    agent_menu: Option<Menu>,
    agent_reviews: HashMap<u64, AgentReview>,
    /// Agentes instalados que pueden revisar aislados.
    reviewers: Vec<AgentKind>,
    /// Agentes abiertos en la sesión, con el del panel activo primero.
    live: Vec<AgentKind>,
    /// El último elegido para revisar.
    last_reviewer: Option<AgentKind>,
    /// Rama en la que se acaba de fusionar algo desde aquí: si es la tuya y se
    /// quedó atrás, se ofrece traer lo fusionado.
    catch_up: Option<String>,
    /// Mostrar este en cuanto llegue la lista.
    reveal: Option<u64>,
    list: ListState,
    error_scroll: ScrollHandle,
}

impl EventEmitter<PullsEvent> for PullsPanel {}

impl PullsPanel {
    pub fn new(
        repo: Entity<RepoModel>,
        github: Entity<GithubModel>,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| TextInput::new("Buscar por título, autor, rama o #número…", cx));
        cx.subscribe(&search, |p, input, event, cx| match event {
            InputEvent::Changed => p.rebuild(cx),
            InputEvent::Submit { .. } => p.submit(cx),
            InputEvent::Up => p.step(-1, cx),
            InputEvent::Down => p.step(1, cx),
            InputEvent::Cancel if input.read(cx).text().is_empty() => cx.emit(PullsEvent::Blur),
            InputEvent::Cancel => {
                p.search.update(cx, |s, cx| s.set_text("", cx));
                p.rebuild(cx);
            }
        })
        .detach();
        cx.observe(&repo, |p, _, cx| p.sync(cx)).detach();
        cx.observe(&github, |p, _, cx| p.sync(cx)).detach();
        let panel = Self {
            repo,
            github,
            search,
            active: false,
            key: None,
            info: None,
            open: Loaded::default(),
            closed: Loaded::default(),
            to_review: HashSet::new(),
            error: None,
            error_expanded: false,
            generation: 0,
            filter: Filter::Open,
            shown: Vec::new(),
            selected: None,
            expanded: None,
            details: HashMap::new(),
            detail_errors: HashMap::new(),
            fetching: HashSet::new(),
            composer: None,
            merger: None,
            form: None,
            menu: None,
            agent_menu: None,
            agent_reviews: HashMap::new(),
            reviewers: Vec::new(),
            live: Vec::new(),
            last_reviewer: None,
            catch_up: None,
            reveal: None,
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            error_scroll: ScrollHandle::new(),
        };
        panel.find_reviewers(cx);
        panel
    }

    /// Busca los agentes instalados sin hacer esperar a la interfaz.
    fn find_reviewers(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async { message::available() })
                .await;
            let _ = this.update(cx, |p, cx| {
                if p.reviewers != found {
                    p.reviewers = found;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn set_live_agents(&mut self, live: Vec<AgentKind>, cx: &mut Context<Self>) {
        if self.live == live {
            return;
        }
        self.live = live;
        // Puede ser uno instalado después de abrir la app.
        let unknown = |a: &AgentKind| message::WRITERS.contains(a) && !self.reviewers.contains(a);
        if self.live.iter().any(unknown) {
            self.find_reviewers(cx);
        }
        cx.notify();
    }

    /// El agente de la sesión; si hay varios, el último elegido o se pregunta.
    fn reviewer(&self) -> Choice {
        message::choose(&self.live, &self.reviewers, self.last_reviewer)
    }

    // --- Estado ---------------------------------------------------------------------

    /// Solo se consulta GitHub mientras la sección está a la vista.
    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        self.menu = None;
        if active {
            self.sync(cx);
            if self.current().stale() {
                self.load(self.filter == Filter::Closed, cx);
            }
        }
        cx.notify();
    }

    /// Vuelve a pedir la lista que se ve. Lo llama la ventana cada minuto.
    pub fn poll(&mut self, cx: &mut Context<Self>) {
        if self.active {
            self.load(self.filter == Filter::Closed, cx);
        }
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = gpui::Focusable::focus_handle(self.search.read(cx), cx);
        window.focus(&focus);
    }

    /// Selecciona y despliega uno, buscándolo en abiertos y cerrados.
    pub fn reveal(&mut self, number: u64, cx: &mut Context<Self>) {
        self.search.update(cx, |s, cx| s.set_text("", cx));
        self.reveal = Some(number);
        self.try_reveal(cx);
    }

    fn try_reveal(&mut self, cx: &mut Context<Self>) {
        let Some(n) = self.reveal else { return };
        let filter = if self.open.find(n).is_some() {
            let visible = self.shown.iter().any(|p| p.number == n);
            if visible && self.filter != Filter::Closed {
                self.filter
            } else {
                Filter::Open
            }
        } else if self.closed.find(n).is_some() {
            Filter::Closed
        } else {
            if self.open.items.is_none() || self.open.loading || self.closed.loading {
                return;
            }
            // Si no está entre los abiertos, quizá esté entre los cerrados. Si
            // pedirlos falla, no se insiste.
            if self.closed.items.is_none() && self.error.is_none() {
                self.load(true, cx);
                return;
            }
            self.reveal = None;
            return;
        };
        self.reveal = None;
        self.filter = filter;
        self.rebuild(cx);
        self.selected = Some(n);
        self.expanded = Some(n);
        self.ensure_detail(n, cx);
        if let Some(i) = self.shown.iter().position(|p| p.number == n) {
            self.list.scroll_to_reveal_item(i);
        }
        cx.notify();
    }

    fn current(&self) -> &Loaded {
        match self.filter {
            Filter::Closed => &self.closed,
            _ => &self.open,
        }
    }

    fn login(&self) -> &str {
        self.key.as_ref().map_or("", |k| k.login.as_str())
    }

    fn branch(&self, cx: &App) -> Option<String> {
        self.repo.read(cx).status.as_ref()?.head.branch.clone()
    }

    /// Se compara con lo que se mostraba: cambiar de repositorio o de cuenta
    /// empieza de cero.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let repo = self.repo.read(cx);
        let key = match (&repo.git, &repo.slug, self.github.read(cx).login_name()) {
            (Some(git), Some(slug), Some(login)) => Some(Key {
                root: git.root().to_path_buf(),
                login: login.to_string(),
                slug: slug.clone(),
            }),
            _ => None,
        };
        if key == self.key {
            cx.notify();
            return;
        }
        self.key = key;
        self.generation += 1;
        self.info = None;
        self.open = Loaded::default();
        self.closed = Loaded::default();
        self.to_review.clear();
        self.error = None;
        self.details.clear();
        self.detail_errors.clear();
        self.fetching.clear();
        self.selected = None;
        self.expanded = None;
        self.composer = None;
        self.merger = None;
        self.form = None;
        self.menu = None;
        self.agent_menu = None;
        self.catch_up = None;
        for r in self.agent_reviews.values() {
            r.stop();
        }
        self.agent_reviews.clear();
        self.rebuild(cx);
        if self.active && self.key.is_some() {
            self.load(self.filter == Filter::Closed, cx);
        }
    }

    fn load(&mut self, closed: bool, cx: &mut Context<Self>) {
        let Some(git) = self.repo.read(cx).git.clone() else {
            return;
        };
        if self.key.is_none() {
            return;
        }
        let list = if closed {
            &mut self.closed
        } else {
            &mut self.open
        };
        if list.loading {
            return;
        }
        list.loading = true;
        let generation = self.generation;
        let need_info = self.info.is_none();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { fetch(&git, closed, need_info) })
                .await;
            let _ = this.update(cx, |p, cx| {
                if p.generation == generation {
                    p.apply(closed, found, cx);
                }
            });
        })
        .detach();
    }

    fn apply(&mut self, closed: bool, found: Fetched, cx: &mut Context<Self>) {
        let (info, items, review) = found;
        if let Some(Ok(info)) = info {
            self.info = Some(info);
        }
        if let Some(set) = review {
            self.to_review = set;
        }
        let list = if closed {
            &mut self.closed
        } else {
            &mut self.open
        };
        list.loading = false;
        match items {
            Ok(items) => {
                list.at = Some(Instant::now());
                // El detalle de los que cambiaron ya no vale.
                self.details.retain(|n, (stamp, _)| {
                    items
                        .iter()
                        .find(|p| p.number == *n)
                        .is_none_or(|p| p.updated == *stamp)
                });
                list.items = Some(items);
                self.error = None;
            }
            // Un fallo de red no borra lo último que se sabía.
            Err(e) => self.error = Some(e),
        }
        self.rebuild(cx);
        if let Some(n) = self.expanded {
            self.ensure_detail(n, cx);
        }
        self.try_reveal(cx);
    }

    fn reload_all(&mut self, cx: &mut Context<Self>) {
        self.load(false, cx);
        if self.closed.items.is_some() || self.filter == Filter::Closed {
            self.load(true, cx);
        }
    }

    fn in_filter(&self, pr: &Summary) -> bool {
        match self.filter {
            Filter::Open | Filter::Closed => true,
            Filter::Review => self.to_review.contains(&pr.number),
            Filter::Mine => pr.author == self.login(),
        }
    }

    fn count(&self, filter: Filter) -> Option<usize> {
        let open = self.open.items.as_ref()?;
        Some(match filter {
            Filter::Open => open.len(),
            Filter::Review => open
                .iter()
                .filter(|p| self.to_review.contains(&p.number))
                .count(),
            Filter::Mine => open.iter().filter(|p| p.author == self.login()).count(),
            Filter::Closed => return None,
        })
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).text().trim().to_lowercase();
        let shown: Vec<Summary> = self
            .current()
            .items
            .iter()
            .flatten()
            .filter(|p| self.in_filter(p) && p.matches(&query))
            .cloned()
            .collect();
        let same = shown.len() == self.shown.len()
            && shown
                .iter()
                .zip(&self.shown)
                .all(|(a, b)| a.number == b.number);
        let top = self.list.logical_scroll_top();
        self.shown = shown;
        self.list.reset(self.shown.len());
        // Una actualización en segundo plano no mueve la lista.
        if same {
            self.list.scroll_to(top);
        }
        let present = |n: Option<u64>| n.filter(|n| self.shown.iter().any(|p| p.number == *n));
        self.selected = present(self.selected);
        self.expanded = present(self.expanded);
        cx.notify();
    }

    fn set_filter(&mut self, filter: Filter, window: &mut Window, cx: &mut Context<Self>) {
        self.filter = filter;
        self.menu = None;
        // Fusionar se decide viendo el pull request; un comentario a medias se conserva.
        self.merger = None;
        if self.current().stale() {
            self.load(filter == Filter::Closed, cx);
        }
        self.rebuild(cx);
        self.list.scroll_to_reveal_item(0);
        self.focus_search(window, cx);
    }

    fn ensure_detail(&mut self, number: u64, cx: &mut Context<Self>) {
        let Some(updated) = self.summary(number).map(|p| p.updated) else {
            return;
        };
        let fresh = self.details.get(&number).is_some_and(|d| d.0 == updated);
        if fresh || !self.fetching.insert(number) {
            return;
        }
        let Some(git) = self.repo.read(cx).git.clone() else {
            return;
        };
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { pulls::detail(&git, number) })
                .await;
            let _ = this.update(cx, |p, cx| {
                if p.generation != generation {
                    return;
                }
                p.fetching.remove(&number);
                match found {
                    Ok(d) => {
                        p.detail_errors.remove(&number);
                        p.details.insert(number, (updated, d));
                    }
                    Err(e) => {
                        p.detail_errors.insert(number, e.message.into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn summary(&self, number: u64) -> Option<&Summary> {
        self.open.find(number).or_else(|| self.closed.find(number))
    }

    // --- Navegación -----------------------------------------------------------------

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.shown.is_empty() {
            return;
        }
        let last = self.shown.len() as isize - 1;
        let next = match self
            .selected
            .and_then(|n| self.shown.iter().position(|p| p.number == n))
        {
            Some(i) => (i as isize + delta).clamp(0, last),
            None if delta > 0 => 0,
            None => last,
        } as usize;
        self.selected = Some(self.shown[next].number);
        self.list.scroll_to_reveal_item(next);
        cx.notify();
    }

    /// ↩: despliega el elegido o, si se está buscando, el primero.
    fn submit(&mut self, cx: &mut Context<Self>) {
        let searching = !self.search.read(cx).text().trim().is_empty();
        let number = self.selected.or_else(|| {
            searching
                .then(|| self.shown.first().map(|p| p.number))
                .flatten()
        });
        if let Some(n) = number {
            self.toggle(n, cx);
        }
    }

    fn toggle(&mut self, number: u64, cx: &mut Context<Self>) {
        self.menu = None;
        self.selected = Some(number);
        self.expanded = (self.expanded != Some(number)).then_some(number);
        if self.expanded.is_some() {
            self.ensure_detail(number, cx);
        }
        cx.notify();
    }

    // --- Acciones -------------------------------------------------------------------

    /// Una operación con `gh`, de una en una con las del panel de cambios.
    fn act(
        &mut self,
        number: u64,
        busy: &'static str,
        done: String,
        op: impl FnOnce(&Git) -> crate::git::Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.act_then(number, busy, done, op, |_, _| {}, cx);
    }

    /// Como `act`, con algo más que hacer si sale bien.
    fn act_then(
        &mut self,
        number: u64,
        busy: &'static str,
        done: String,
        op: impl FnOnce(&Git) -> crate::git::Result<()> + Send + 'static,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        let panel = cx.entity().downgrade();
        self.repo.update(cx, |r, cx| {
            r.run(
                busy,
                op,
                move |r, _, cx| {
                    r.notice(done, cx);
                    r.refresh_pull_request(cx);
                    // El repositorio aún se está actualizando y el panel lo lee.
                    cx.defer(move |cx| {
                        let _ = panel.update(cx, |p, cx| {
                            p.after_action(number, cx);
                            then(p, cx);
                        });
                    });
                },
                cx,
            )
        });
        cx.notify();
    }

    fn after_action(&mut self, number: u64, cx: &mut Context<Self>) {
        if self.composer.as_ref().is_some_and(|c| c.number == number) {
            self.composer = None;
        }
        if self.merger.as_ref().is_some_and(|m| m.number == number) {
            self.merger = None;
        }
        // Sigue desplegado si sigue en la lista; el aviso ya dice qué pasó.
        self.details.remove(&number);
        self.reload_all(cx);
    }

    fn checkout(&mut self, number: u64, cx: &mut Context<Self>) {
        let Some(head) = self.summary(number).map(|p| p.head.clone()) else {
            return;
        };
        self.act(
            number,
            "Cambiando de rama…",
            format!("Ahora estás en «{head}»"),
            move |git| pulls::checkout(git, number),
            cx,
        );
    }

    fn set_ready(&mut self, number: u64, ready: bool, cx: &mut Context<Self>) {
        let (busy, done) = if ready {
            (
                "Marcando como listo…",
                format!("#{number} está listo para revisión"),
            )
        } else {
            (
                "Volviendo a borrador…",
                format!("#{number} vuelve a ser un borrador"),
            )
        };
        self.act(
            number,
            busy,
            done,
            move |git| pulls::set_ready(git, number, ready),
            cx,
        );
    }

    fn reopen(&mut self, number: u64, cx: &mut Context<Self>) {
        self.act(
            number,
            "Reabriendo…",
            format!("#{number} reabierto"),
            move |git| pulls::reopen(git, number),
            cx,
        );
    }

    fn confirm_close(&mut self, number: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("¿Cerrar el pull request #{number} sin fusionarlo?"),
            Some("Su rama se conserva y se puede reabrir más tarde."),
            &["Cerrar pull request", "Cancelar"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if let Ok(0) = answer.await {
                let _ = this.update(cx, |p, cx| {
                    p.act(
                        number,
                        "Cerrando…",
                        format!("#{number} cerrado"),
                        move |git| pulls::close(git, number),
                        cx,
                    )
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn open_merger(&mut self, number: u64, cx: &mut Context<Self>) {
        let info = self.info.as_ref();
        self.menu = None;
        self.composer = None;
        self.merger = Some(Merger {
            number,
            method: info.map_or(Method::Merge, |i| i.preferred),
            delete_branch: info.is_some_and(|i| i.delete_branch),
        });
        self.ensure_detail(number, cx);
        cx.notify();
    }

    fn merge(&mut self, cx: &mut Context<Self>) {
        let Some(m) = &self.merger else { return };
        let Some(pr) = self.summary(m.number) else {
            return;
        };
        let (number, method, oid) = (m.number, m.method, pr.head_oid.clone());
        let delete = m.delete_branch && !pr.from_fork;
        let base = pr.base.clone();
        self.act_then(
            number,
            "Fusionando…",
            format!("#{number} fusionado en «{base}»"),
            move |git| {
                pulls::merge(git, number, method, delete, &oid)?;
                // Para saber enseguida si tu copia de la rama se quedó atrás.
                let _ = ops::fetch(git);
                Ok(())
            },
            move |p, cx| {
                p.catch_up = Some(base);
                cx.notify();
            },
            cx,
        );
    }

    /// Trae lo fusionado a tu copia de la rama, solo si avanza sin mezclar.
    fn bring_merged(&mut self, cx: &mut Context<Self>) {
        let Some(branch) = self.catch_up.clone() else {
            return;
        };
        let panel = cx.entity().downgrade();
        self.repo.update(cx, |r, cx| {
            r.run(
                "Trayendo cambios…",
                |git| ops::pull(git, PullMode::FastForward),
                move |r, _, cx| {
                    r.notice(format!("«{branch}» al día con GitHub"), cx);
                    cx.defer(move |cx| {
                        let _ = panel.update(cx, |p, cx| {
                            p.catch_up = None;
                            cx.notify();
                        });
                    });
                },
                cx,
            )
        });
        cx.notify();
    }

    fn open_composer(
        &mut self,
        number: u64,
        reply: Reply,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        self.merger = None;
        let text = cx.new(|cx| TextArea::new(placeholder(reply), 54., 160., cx));
        let subscription = cx.subscribe(&text, |p, _, event, cx| match event {
            AreaEvent::Submit => p.send(cx),
            AreaEvent::Cancel => {
                p.composer = None;
                cx.notify();
            }
            AreaEvent::Changed => cx.notify(),
        });
        window.focus(&text.focus_handle(cx));
        self.composer = Some(Composer {
            number,
            reply,
            text,
            suggestions: false,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn set_reply(&mut self, reply: Reply, cx: &mut Context<Self>) {
        if let Some(c) = &mut self.composer {
            c.reply = reply;
            c.text
                .update(cx, |t, cx| t.set_placeholder(placeholder(reply), cx));
        }
        cx.notify();
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let Some(c) = &self.composer else { return };
        let body = c.text.read(cx).text().trim().to_string();
        let (number, reply) = (c.number, c.reply);
        if body.is_empty() && reply != Reply::Approve {
            return;
        }
        let (busy, done) = match reply {
            Reply::Comment => ("Comentando…", format!("Comentario publicado en #{number}")),
            Reply::Approve => ("Aprobando…", format!("#{number} aprobado")),
            Reply::RequestChanges => ("Pidiendo cambios…", format!("Cambios pedidos en #{number}")),
        };
        if c.suggestions
            && let Some(AgentReview::Done {
                review, left_out, ..
            }) = self.agent_reviews.get(&number)
        {
            let oid = review.head_oid.clone();
            let findings: Vec<_> = (review.findings.iter().enumerate())
                .filter(|(i, _)| !left_out.contains(i))
                .map(|(_, f)| f.clone())
                .collect();
            let event = match reply {
                Reply::Comment => review::Event::Comment,
                Reply::Approve => review::Event::Approve,
                Reply::RequestChanges => review::Event::RequestChanges,
            };
            self.act_then(
                number,
                busy,
                done,
                move |git| review::publish(git, number, &oid, event, &body, &findings),
                move |p, cx| {
                    if let Some(AgentReview::Done { published, .. }) =
                        p.agent_reviews.get_mut(&number)
                    {
                        *published = true;
                    }
                    cx.notify();
                },
                cx,
            );
            return;
        }
        self.act(
            number,
            busy,
            done,
            move |git| match reply {
                Reply::Comment => pulls::comment(git, number, &body),
                Reply::Approve => pulls::review(git, number, true, &body),
                Reply::RequestChanges => pulls::review(git, number, false, &body),
            },
            cx,
        );
    }

    /// Solo se ofrece crear uno desde una rama propia que aún no lo tiene.
    fn can_create(&self, cx: &App) -> bool {
        let repo = self.repo.read(cx);
        let Some(s) = &repo.status else { return false };
        let Some(branch) = s.head.branch.as_deref() else {
            return false;
        };
        let default = self
            .info
            .as_ref()
            .map(|i| i.default_branch.as_str())
            .filter(|d| !d.is_empty());
        let main = match default {
            Some(d) => branch == d,
            None => matches!(branch, "main" | "master"),
        };
        let has_pr = repo
            .pull_request
            .as_ref()
            .is_some_and(|p| p.state == "OPEN")
            || self
                .open
                .items
                .iter()
                .flatten()
                .any(|p| p.head == branch && !p.from_fork);
        self.key.is_some() && s.head.oid.is_some() && !main && !has_pr
    }

    fn open_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let form = cx.new(|cx| PrForm::new(self.repo.clone(), window, cx));
        let subscription = cx.subscribe(&form, |p, _, event, cx| {
            p.form = None;
            if let PrFormEvent::Created(url) = event {
                // «…/pull/123»
                p.reveal = url.rsplit('/').next().and_then(|n| n.parse().ok());
                p.filter = Filter::Open;
                p.load(false, cx);
            }
            cx.notify();
        });
        self.form = Some((form, subscription));
        cx.notify();
    }

    fn copy(&mut self, text: String, notice: &'static str, cx: &mut Context<Self>) {
        self.menu = None;
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        cx.emit(PullsEvent::Notice(notice.into()));
        cx.notify();
    }

    fn open_diff(&mut self, number: u64, cx: &mut Context<Self>) {
        self.menu = None;
        let Some(pr) = self.summary(number) else {
            return;
        };
        let title = format!("#{number} · {}", pr.title).into();
        cx.emit(PullsEvent::OpenDiff { number, title });
        cx.notify();
    }

    // --- Dibujo ---------------------------------------------------------------------

    fn header(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let busy = self.repo.read(cx).busy.clone();
        let loading = self.open.loading || self.closed.loading;
        let slug = self
            .info
            .as_ref()
            .map(|i| i.slug.clone())
            .or_else(|| self.key.as_ref().map(|k| k.slug.clone()));
        let (status, color) = match (&busy, loading, slug) {
            (Some(b), _, _) => (b.to_string(), theme.accent),
            (None, true, _) => ("actualizando…".to_string(), theme.faint),
            (None, false, Some(s)) => (s, theme.faint),
            _ => (String::new(), theme.faint),
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(40.))
            .pl(px(12.))
            .pr(px(8.))
            .child(icon(Icon::PullRequest, 14., hex(theme.accent)))
            .child(
                div()
                    .flex_none()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .child("Pull requests"),
            )
            .child(
                div()
                    .flex_1()
                    .ellipsis()
                    .text_size(px(11.))
                    .text_color(hex(color))
                    .child(label(status)),
            )
            .when(self.key.is_some(), |d| {
                d.child(
                    icon_button("pulls-refresh", Icon::Refresh, "Actualizar", theme).on_click(
                        cx.listener(|p, _, _, cx| {
                            p.error = None;
                            p.reload_all(cx);
                        }),
                    ),
                )
            })
            .when(self.can_create(cx) && self.form.is_none(), |d| {
                d.child(
                    icon_button(
                        "pulls-new",
                        Icon::Plus,
                        "Nuevo pull request de esta rama",
                        theme,
                    )
                    .on_click(cx.listener(|p, _, w, cx| p.open_form(w, cx))),
                )
            })
            .child(
                icon_button(
                    "pulls-close",
                    Icon::Close,
                    crate::actions::with_key("Cerrar", "cmd-alt-g"),
                    theme,
                )
                .on_click(cx.listener(|_, _, _, cx| cx.emit(PullsEvent::Close))),
            )
    }

    fn filters(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let searching = !self.search.read(cx).text().is_empty();
        let tab = |id: &'static str, text: &'static str, filter: Filter, cx: &mut Context<Self>| {
            let on = self.filter == filter;
            segment(id, "", on, theme)
                .flex_1()
                .min_w_0()
                .gap(px(5.))
                .px(px(6.))
                .child(div().ellipsis().child(label(text)))
                .children(self.count(filter).filter(|n| *n > 0).map(|n| {
                    div()
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(hex(if filter == Filter::Review {
                            theme.accent
                        } else {
                            theme.faint
                        }))
                        .child(n.to_string())
                }))
                .on_click(cx.listener(move |p, _, w, cx| p.set_filter(filter, w, cx)))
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
                            icon_button("pulls-clear", Icon::Close, "Borrar búsqueda", theme)
                                .size(px(18.))
                                .on_click(cx.listener(|p, _, w, cx| {
                                    p.search.update(cx, |s, cx| s.set_text("", cx));
                                    p.rebuild(cx);
                                    p.focus_search(w, cx);
                                })),
                        )
                    }),
            )
            .child(
                segmented(theme)
                    .w_full()
                    .child(tab("f-open", "Abiertos", Filter::Open, cx))
                    .child(tab("f-review", "Revisar", Filter::Review, cx))
                    .child(tab("f-mine", "Míos", Filter::Mine, cx))
                    .child(tab("f-closed", "Cerrados", Filter::Closed, cx)),
            )
    }

    fn render_row(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        if ix >= self.shown.len() {
            return div().into_any_element();
        }
        self.render_item(ix, &theme, cx)
    }

    fn render_item(&self, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let pr = &self.shown[ix];
        let n = pr.number;
        let selected = self.selected == Some(n);
        let expanded = self.expanded == Some(n);
        let menu_open = self.menu.as_ref().is_some_and(|m| m.number == n);
        let yours = self.branch(cx).as_deref() == Some(pr.head.as_str()) && !pr.from_fork;
        let color = state_color(pr, theme);
        let head = if pr.from_fork {
            format!("{}:{}", pr.author, pr.head)
        } else {
            pr.head.clone()
        };
        let meta = format!("#{n} · {} · {head} → {}", pr.author, pr.base);
        let asked = pr.state == State::Open && self.to_review.contains(&n);
        let badges = self.badges(pr, asked, theme);
        div()
            .w_full()
            .px(px(6.))
            .pb(px(2.))
            .child(
                div()
                    .id(("pr", n))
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
                            .pt(px(2.))
                            .child(icon(Icon::PullRequest, 15., hex(color))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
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
                                            .child(label(pr.title.clone())),
                                    )
                                    .child(if yours {
                                        chip("tu rama", theme.accent)
                                    } else {
                                        div()
                                            .flex_none()
                                            .text_size(px(11.))
                                            .text_color(hex(theme.faint))
                                            .child(when(pr.updated))
                                    }),
                            )
                            .child(
                                div()
                                    .ellipsis()
                                    .text_size(px(11.))
                                    .text_color(hex(theme.muted))
                                    .child(label(meta)),
                            )
                            .when(!badges.is_empty(), |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap(px(5.))
                                        .pt(px(2.))
                                        .children(badges),
                                )
                            })
                            .when(expanded, |d| d.child(self.details(pr, yours, theme, cx))),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |p, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            p.selected = Some(n);
                            p.menu = Some(Menu {
                                number: n,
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
                                p.toggle(n, cx);
                            }
                            2 => p.open_diff(n, cx),
                            _ => {}
                        }
                    })),
            )
            .into_any_element()
    }

    /// Revisión, comprobaciones, borrador y etiquetas.
    fn badges(&self, pr: &Summary, asked: bool, theme: &Theme) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if let Some(r) = self.agent_reviews.get(&pr.number) {
            out.push(review_chip(r, pr, theme).into_any_element());
        }
        if asked {
            out.push(chip("te piden revisión", theme.accent).into_any_element());
        }
        match pr.state {
            State::Merged => out.push(chip("fusionado", theme.series[5]).into_any_element()),
            State::Closed => out.push(chip("cerrado", theme.critical).into_any_element()),
            State::Open if pr.draft => out.push(chip("borrador", theme.muted).into_any_element()),
            State::Open => match pr.decision {
                Decision::Approved => out.push(chip("aprobado", theme.good).into_any_element()),
                Decision::ChangesRequested => {
                    out.push(chip("cambios pedidos", theme.critical).into_any_element())
                }
                Decision::Required => {
                    out.push(chip("falta revisión", theme.warning).into_any_element())
                }
                Decision::None => {}
            },
        }
        let c = &pr.checks;
        if c.total() > 0 {
            let hint: SharedString = format!(
                "Comprobaciones: {} bien, {} mal, {} en curso",
                c.passed, c.failed, c.pending
            )
            .into();
            out.push(
                div()
                    .id(("checks", pr.number))
                    .flex()
                    .flex_none()
                    .gap(px(5.))
                    .text_size(px(11.))
                    .tooltip(move |_, cx| tip(hint.clone(), cx))
                    .children(
                        [
                            (c.failed, "✗", theme.critical),
                            (c.pending, "●", theme.warning),
                            (c.passed, "✓", theme.good),
                        ]
                        .into_iter()
                        .filter(|c| c.0 > 0)
                        .map(|(n, mark, color)| {
                            div().text_color(hex(color)).child(format!("{mark}{n}"))
                        }),
                    )
                    .into_any_element(),
            );
        }
        for l in pr.labels.iter().take(3) {
            out.push(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .max_w(px(120.))
                    .px(px(5.))
                    .rounded(px(4.))
                    .bg(theme.wash(0.06))
                    .text_size(px(10.))
                    .text_color(hex(theme.muted))
                    .child(dot(hex(l.color), 6.))
                    .child(div().ellipsis().child(label(l.name.clone())))
                    .into_any_element(),
            );
        }
        if pr.labels.len() > 3 {
            out.push(
                div()
                    .text_size(px(10.))
                    .text_color(hex(theme.faint))
                    .child(format!("+{}", pr.labels.len() - 3))
                    .into_any_element(),
            );
        }
        out
    }

    fn details(&self, pr: &Summary, yours: bool, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let n = pr.number;
        let detail = self.details.get(&n).map(|d| &d.1);
        let idle = self.repo.read(cx).busy.is_none();
        let info = self.info.as_ref();
        let can_write = info.is_some_and(|i| i.can_write);
        let mine = pr.author == self.login();
        let open = pr.state == State::Open;
        let small = |text: String| {
            div()
                .ellipsis()
                .text_size(px(11.))
                .text_color(hex(theme.muted))
                .child(label(text))
        };

        let mut facts = vec![match pr.files {
            1 => "1 archivo".to_string(),
            n => format!("{n} archivos"),
        }];
        if let Some(d) = detail {
            facts.push(plural(d.commits, "commit", "commits"));
            if d.comments > 0 {
                facts.push(plural(d.comments, "comentario", "comentarios"));
            }
        }
        let dates = match pr.state {
            State::Open => format!(
                "Abierto {} · actualizado {}",
                when(pr.created),
                when(pr.updated)
            ),
            State::Merged => format!("Fusionado {}", when(pr.updated)),
            State::Closed => format!("Cerrado {}", when(pr.updated)),
        };
        let body = detail.map(|d| excerpt(&d.body)).filter(|b| !b.is_empty());

        let mut buttons: Vec<AnyElement> = Vec::new();
        let busy_here = self.merger.as_ref().is_some_and(|m| m.number == n)
            || self.composer.as_ref().is_some_and(|c| c.number == n);
        if open && !busy_here {
            if pr.draft && (can_write || mine) {
                buttons.push(
                    button(
                        ("ready", n),
                        "Listo para revisión",
                        Kind::Primary,
                        idle,
                        theme,
                    )
                    .when(idle, |b| {
                        b.on_click(cx.listener(move |p, _, _, cx| {
                            cx.stop_propagation();
                            p.set_ready(n, true, cx)
                        }))
                    })
                    .into_any_element(),
                );
            } else if !pr.draft && can_write {
                // Con problemas por resolver, lo principal es contestar.
                let objections = matches!(
                    self.agent_reviews.get(&n),
                    Some(AgentReview::Done { review, published: false, .. })
                        if !review.clean() && review.head_oid == pr.head_oid
                );
                let kind = if objections {
                    Kind::Secondary
                } else {
                    Kind::Primary
                };
                buttons.push(
                    button(("merge", n), "Fusionar…", kind, idle, theme)
                        .when(idle, |b| {
                            b.on_click(cx.listener(move |p, _, _, cx| {
                                cx.stop_propagation();
                                p.open_merger(n, cx)
                            }))
                        })
                        .into_any_element(),
                );
            }
        }
        buttons.push(
            button(("diff", n), "Ver cambios", Kind::Secondary, true, theme)
                .on_click(cx.listener(move |p, _, _, cx| {
                    cx.stop_propagation();
                    p.open_diff(n, cx)
                }))
                .into_any_element(),
        );
        if open && !yours {
            buttons.push(
                button(
                    ("checkout", n),
                    "Cambiar a su rama",
                    Kind::Secondary,
                    idle,
                    theme,
                )
                .when(idle, |b| {
                    b.on_click(cx.listener(move |p, _, _, cx| {
                        cx.stop_propagation();
                        p.checkout(n, cx)
                    }))
                })
                .into_any_element(),
            );
        }
        if open && !self.agent_reviews.contains_key(&n) {
            buttons.extend(self.review_buttons(n, theme, cx));
        }
        if open && !busy_here {
            let (text, reply) = if mine {
                ("Comentar…", Reply::Comment)
            } else {
                ("Responder…", Reply::Approve)
            };
            buttons.push(
                button(("reply", n), text, Kind::Secondary, true, theme)
                    .on_click(cx.listener(move |p, _, w, cx| {
                        cx.stop_propagation();
                        p.open_composer(n, reply, w, cx)
                    }))
                    .into_any_element(),
            );
        }
        if pr.state == State::Closed && (can_write || mine) {
            buttons.push(
                button(("reopen", n), "Reabrir", Kind::Secondary, idle, theme)
                    .when(idle, |b| {
                        b.on_click(cx.listener(move |p, _, _, cx| {
                            cx.stop_propagation();
                            p.reopen(n, cx)
                        }))
                    })
                    .into_any_element(),
            );
        }
        let url = pr.url.clone();
        buttons.push(
            button(("web", n), "GitHub", Kind::Secondary, true, theme)
                .child(icon(Icon::External, 12., hex(theme.muted)))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.open_url(&url)
                })
                .into_any_element(),
        );

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .pt(px(6.))
            .children(body.map(|b| {
                div()
                    .text_size(px(12.))
                    .text_color(hex(theme.text))
                    .child(b)
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(counts(pr.additions as u32, pr.deletions as u32, theme))
                            .child(small(facts.join(" · "))),
                    )
                    .child(small(dates)),
            )
            .children(
                detail
                    .filter(|_| open)
                    .map(|d| merge_line(d.merge, &pr.base, theme)),
            )
            .children(self.review_card(pr, theme, cx))
            .children(self.reviews(pr, detail, theme))
            .children(detail.and_then(|d| self.checks(n, d, theme, cx)))
            .when(self.fetching.contains(&n) && detail.is_none(), |d| {
                d.child(small("Leyendo el detalle…".into()))
            })
            .children(self.detail_errors.get(&n).map(|e| {
                div()
                    .text_size(px(11.))
                    .text_color(hex(theme.critical))
                    .child(e.clone())
            }))
            .child(div().flex().flex_wrap().gap(px(6.)).children(buttons))
    }

    fn reviews(&self, pr: &Summary, detail: Option<&Detail>, theme: &Theme) -> Option<Div> {
        let mut rows: Vec<(String, &'static str, Hsla)> = Vec::new();
        for r in detail.map(|d| d.reviews.as_slice()).unwrap_or_default() {
            let (text, color) = match r.verdict {
                Verdict::Approved => ("aprobó", hex(theme.good)),
                Verdict::ChangesRequested => ("pidió cambios", hex(theme.critical)),
                Verdict::Commented => ("comentó", hex(theme.muted)),
                Verdict::Dismissed => ("revisión descartada", hex(theme.faint)),
                Verdict::Pending => continue,
            };
            rows.push((r.author.clone(), text, color));
        }
        if pr.state == State::Open {
            for who in &pr.requested {
                rows.push((who.clone(), "revisión pendiente", hex(theme.warning)));
            }
        }
        if rows.is_empty() {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(section_title("Revisiones", theme))
                .children(rows.into_iter().map(|(who, text, color)| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(11.))
                        .child(dot(color, 6.))
                        .child(div().flex_none().text_color(hex(theme.text)).child(who))
                        .child(div().ellipsis().text_color(hex(theme.muted)).child(text))
                })),
        )
    }

    fn checks(&self, n: u64, d: &Detail, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        if d.checks.is_empty() {
            return None;
        }
        let rest = d.checks.len().saturating_sub(MAX_CHECKS);
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(section_title("Comprobaciones", theme))
                .children(d.checks.iter().take(MAX_CHECKS).enumerate().map(|(i, c)| {
                    let (color, text) = match c.outcome {
                        Outcome::Passed => (theme.good, "bien"),
                        Outcome::Skipped => (theme.faint, "omitida"),
                        Outcome::Failed => (theme.critical, "falla"),
                        Outcome::Pending => (theme.warning, "en curso"),
                    };
                    let url = c.url.clone();
                    div()
                        .id(("check", (n as usize) * 100 + i))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(20.))
                        .px(px(4.))
                        .mx(px(-4.))
                        .rounded(px(5.))
                        .text_size(px(11.))
                        .child(dot(hex(color), 6.))
                        .child(
                            div()
                                .flex_1()
                                .ellipsis()
                                .text_color(hex(theme.text))
                                .child(label(c.name.clone())),
                        )
                        .child(div().flex_none().text_color(hex(color)).child(text))
                        .when_some(url, |d, url| {
                            d.cursor_pointer()
                                .hover(|s| s.bg(theme.wash(0.08)))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.open_url(&url)
                                }))
                        })
                }))
                .when(rest > 0, |d| {
                    d.child(
                        div()
                            .text_size(px(11.))
                            .text_color(hex(theme.faint))
                            .child(format!("y {rest} más en GitHub")),
                    )
                }),
        )
    }

    /// Fusionar, con su método y si se borra la rama.
    fn merger_view(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let m = self.merger.as_ref()?;
        let pr = self.summary(m.number)?;
        let methods = self
            .info
            .as_ref()
            .map_or(Method::ALL.to_vec(), |i| i.methods.clone());
        let merge = self.details.get(&m.number).map(|d| d.1.merge);
        let blocked = matches!(merge, Some(Merge::Conflicts | Merge::Draft));
        let idle = self.repo.read(cx).busy.is_none();
        let ready = idle && !blocked && !methods.is_empty();
        let warning = match merge {
            Some(Merge::Conflicts) => Some((
                format!("Tiene conflictos con «{}»: resuélvelos antes.", pr.base),
                theme.critical,
            )),
            Some(Merge::Blocked) => Some((
                "GitHub lo bloquea: faltan revisiones o comprobaciones obligatorias.".to_string(),
                theme.warning,
            )),
            Some(Merge::Behind) => Some((
                format!("«{}» avanzó desde que se abrió.", pr.base),
                theme.warning,
            )),
            Some(Merge::Unstable) => {
                Some(("Alguna comprobación falla.".to_string(), theme.warning))
            }
            _ => None,
        };
        Some(
            sheet(theme)
                .child(sheet_title(
                    format!("Fusionar #{} en «{}»", pr.number, pr.base),
                    &pr.title,
                    theme,
                ))
                .child(
                    segmented(theme)
                        .w_full()
                        .children(methods.into_iter().map(|method| {
                            let hint: SharedString = method.hint().into();
                            segment(
                                ("method", method as usize),
                                method.label(),
                                m.method == method,
                                theme,
                            )
                            .flex_1()
                            .tooltip(move |_, cx| tip(hint.clone(), cx))
                            .on_click(cx.listener(
                                move |p, _, _, cx| {
                                    if let Some(m) = &mut p.merger {
                                        m.method = method;
                                    }
                                    cx.notify();
                                },
                            ))
                        })),
                )
                .when(!pr.from_fork, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(toggle("merge-delete", m.delete_branch, theme).on_click(
                                cx.listener(|p, _, _, cx| {
                                    if let Some(m) = &mut p.merger {
                                        m.delete_branch = !m.delete_branch;
                                    }
                                    cx.notify();
                                }),
                            ))
                            .child(
                                div()
                                    .ellipsis()
                                    .child(label(format!("Borrar la rama «{}»", pr.head))),
                            ),
                    )
                })
                .children(warning.map(|(text, color)| {
                    div().text_size(px(11.)).text_color(hex(color)).child(text)
                }))
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .justify_end()
                        .child(
                            button("merge-cancel", "Cancelar", Kind::Secondary, true, theme)
                                .on_click(cx.listener(|p, _, _, cx| {
                                    p.merger = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            button("merge-go", "Fusionar", Kind::Primary, ready, theme)
                                .when(ready, |b| {
                                    b.on_click(cx.listener(|p, _, _, cx| p.merge(cx)))
                                }),
                        ),
                ),
        )
    }

    /// Comentario o revisión.
    fn composer_view(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let c = self.composer.as_ref()?;
        let pr = self.summary(c.number)?;
        let mine = pr.author == self.login();
        let idle = self.repo.read(cx).busy.is_none();
        let empty = c.text.read(cx).text().trim().is_empty();
        let ready = idle && (!empty || c.reply == Reply::Approve);
        let send = match c.reply {
            Reply::Comment => "Comentar",
            Reply::Approve => "Aprobar",
            Reply::RequestChanges => "Pedir cambios",
        };
        let reply_tab =
            |id: &'static str, text: &'static str, reply: Reply, cx: &mut Context<Self>| {
                segment(id, text, c.reply == reply, theme)
                    .flex_1()
                    .on_click(cx.listener(move |p, _, _, cx| p.set_reply(reply, cx)))
            };
        Some(
            sheet(theme)
                .child(sheet_title(
                    if mine {
                        format!("Comentar en #{}", pr.number)
                    } else {
                        format!("Responder a #{}", pr.number)
                    },
                    &pr.title,
                    theme,
                ))
                .when(c.suggestions, |d| {
                    d.children(self.composer_note(c.number, theme))
                })
                // En los tuyos GitHub no deja aprobar ni pedir cambios.
                .when(!mine, |d| {
                    d.child(
                        segmented(theme)
                            .w_full()
                            .child(reply_tab("reply-approve", "Aprobar", Reply::Approve, cx))
                            .child(reply_tab(
                                "reply-changes",
                                "Pedir cambios",
                                Reply::RequestChanges,
                                cx,
                            ))
                            .child(reply_tab("reply-comment", "Comentar", Reply::Comment, cx)),
                    )
                })
                .child(field(theme).line_height(px(17.)).child(c.text.clone()))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .ellipsis()
                                .text_size(px(11.))
                                .text_color(hex(theme.faint))
                                .child(label(crate::actions::with_key("Enviar", "cmd-enter"))),
                        )
                        .child(
                            button("reply-cancel", "Cancelar", Kind::Secondary, true, theme)
                                .on_click(cx.listener(|p, _, _, cx| {
                                    p.composer = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            button(
                                "reply-send",
                                send,
                                if c.reply == Reply::RequestChanges {
                                    Kind::Danger
                                } else {
                                    Kind::Primary
                                },
                                ready,
                                theme,
                            )
                            .when(ready, |b| b.on_click(cx.listener(|p, _, _, cx| p.send(cx)))),
                        ),
                ),
        )
    }

    fn render_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let menu = self.menu.as_ref()?;
        let pr = self.summary(menu.number)?.clone();
        let n = pr.number;
        let idle = self.repo.read(cx).busy.is_none();
        let can_write = self.info.as_ref().is_some_and(|i| i.can_write);
        let mine = pr.author == self.login();
        let allowed = can_write || mine;
        let open = pr.state == State::Open;
        let yours = self.branch(cx).as_deref() == Some(pr.head.as_str()) && !pr.from_fork;
        let (url, link, branch) = (pr.url.clone(), pr.url.clone(), pr.head.clone());
        let mut panel = menu_panel(theme)
            .child(
                menu_item("m-web", "Abrir en GitHub", true, theme).on_click(cx.listener(
                    move |p, _, _, cx| {
                        p.menu = None;
                        cx.open_url(&url);
                        cx.notify();
                    },
                )),
            )
            .child(
                menu_item("m-diff", "Ver cambios", true, theme)
                    .on_click(cx.listener(move |p, _, _, cx| p.open_diff(n, cx))),
            );
        if open && !yours {
            panel = panel.child(
                menu_item("m-checkout", "Cambiar a su rama", idle, theme).when(idle, |d| {
                    d.on_click(cx.listener(move |p, _, _, cx| p.checkout(n, cx)))
                }),
            );
        }
        if open {
            panel = panel
                .child(menu_separator(theme))
                .children(self.review_menu_item(n, menu.position, theme, cx))
                .child(
                    menu_item(
                        "m-reply",
                        if mine { "Comentar…" } else { "Responder…" },
                        true,
                        theme,
                    )
                    .on_click(cx.listener(move |p, _, w, cx| {
                        p.selected = Some(n);
                        let reply = if mine { Reply::Comment } else { Reply::Approve };
                        p.open_composer(n, reply, w, cx)
                    })),
                );
            if !pr.draft && can_write {
                panel = panel.child(
                    menu_item("m-merge", "Fusionar…", idle, theme).when(idle, |d| {
                        d.on_click(cx.listener(move |p, _, _, cx| p.open_merger(n, cx)))
                    }),
                );
            }
            if allowed {
                panel = panel.child(
                    menu_item(
                        "m-draft",
                        if pr.draft {
                            "Marcar como listo para revisión"
                        } else {
                            "Volver a borrador"
                        },
                        idle,
                        theme,
                    )
                    .when(idle, |d| {
                        let ready = pr.draft;
                        d.on_click(cx.listener(move |p, _, _, cx| p.set_ready(n, ready, cx)))
                    }),
                );
                panel = panel.child(
                    menu_item("m-close", "Cerrar sin fusionar…", idle, theme).when(idle, |d| {
                        d.on_click(cx.listener(move |p, _, w, cx| p.confirm_close(n, w, cx)))
                    }),
                );
            }
        } else if pr.state == State::Closed && allowed {
            panel = panel.child(menu_separator(theme)).child(
                menu_item("m-reopen", "Reabrir", idle, theme).when(idle, |d| {
                    d.on_click(cx.listener(move |p, _, _, cx| p.reopen(n, cx)))
                }),
            );
        }
        panel = panel
            .child(menu_separator(theme))
            .child(menu_item("m-link", "Copiar enlace", true, theme).on_click(
                cx.listener(move |p, _, _, cx| p.copy(link.clone(), "Enlace copiado", cx)),
            ))
            .child(
                menu_item("m-branch", "Copiar nombre de la rama", true, theme).on_click(
                    cx.listener(move |p, _, _, cx| p.copy(branch.clone(), "Rama copiada", cx)),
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
        let settings =
            |id: &'static str, text: &'static str, kind: Kind, cx: &mut Context<Self>| {
                button(id, text, kind, true, theme)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(PullsEvent::OpenGithubSettings)))
            };
        match &self.github.read(cx).auth {
            None => return Some(base().child("Consultando GitHub…")),
            Some(Auth::MissingCli) => {
                return Some(
                    base()
                        .child(icon(Icon::PullRequest, 24., hex(theme.faint)))
                        .child(
                            "Para ver y gestionar los pull requests hace falta GitHub CLI \
                             (gh), la herramienta oficial de GitHub.",
                        )
                        .child(settings("pulls-gh", "Cómo instalarlo", Kind::Secondary, cx)),
                );
            }
            Some(a) if a.active().is_none() => {
                return Some(
                    base()
                        .child(icon(Icon::PullRequest, 24., hex(theme.faint)))
                        .child("Inicia sesión en GitHub para ver y gestionar los pull requests.")
                        .child(settings("pulls-login", "Iniciar sesión", Kind::Primary, cx)),
                );
            }
            Some(_) => {}
        }
        let repo = self.repo.read(cx);
        if repo.git.is_none() {
            return Some(base().child(if repo.resolved {
                "El panel activo no está en un repositorio de git."
            } else {
                "Buscando repositorio…"
            }));
        }
        if repo.status.is_none() {
            return Some(base().child("Leyendo el repositorio…"));
        }
        if repo.slug.is_none() {
            return Some(
                base()
                    .child(icon(Icon::PullRequest, 24., hex(theme.faint)))
                    .child(
                        "Este repositorio no tiene un remoto en GitHub. Puedes publicarlo \
                         desde el panel de cambios.",
                    ),
            );
        }
        if self.current().items.is_none() {
            return Some(match &self.error {
                Some(e) => base()
                    .child(
                        div()
                            .text_color(hex(theme.critical))
                            .child(e.message.clone()),
                    )
                    .child(
                        button("pulls-retry", "Reintentar", Kind::Secondary, true, theme).on_click(
                            cx.listener(|p, _, _, cx| {
                                p.error = None;
                                p.load(p.filter == Filter::Closed, cx);
                            }),
                        ),
                    ),
                None => base().child("Consultando GitHub…"),
            });
        }
        if !self.shown.is_empty() {
            return None;
        }
        let query = self.search.read(cx).text().trim().to_string();
        let text = if !query.is_empty() {
            format!("Ningún pull request coincide con «{query}».")
        } else {
            match self.filter {
                Filter::Open => "No hay pull requests abiertos.".into(),
                Filter::Review => "Nadie te ha pedido revisar nada. 🎉".into(),
                Filter::Mine => "No tienes pull requests abiertos.".into(),
                Filter::Closed => "No hay pull requests cerrados.".into(),
            }
        };
        Some(base().child(text))
    }

    /// Tras fusionar en la rama en la que estás, tu copia sigue sin lo fusionado
    /// hasta traerlo: compilar o desplegar antes dejaría fuera esos cambios.
    fn catch_up_banner(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let branch = self.catch_up.as_deref()?;
        let repo = self.repo.read(cx);
        let head = &repo.status.as_ref()?.head;
        if head.branch.as_deref() != Some(branch) || head.behind == 0 || head.upstream_gone {
            return None;
        }
        let idle = repo.busy.is_none();
        let diverged = head.ahead > 0;
        let title = format!(
            "Tu «{branch}» va {} por detrás",
            plural(head.behind as usize, "commit", "commits")
        );
        let detail = if diverged {
            "Lo fusionado está en GitHub, pero también tienes commits sin subir: únelos desde \
             el panel de cambios."
        } else {
            "Lo fusionado está en GitHub: tráelo antes de compilar o desplegar."
        };
        Some(
            div()
                .flex_none()
                .mx(px(10.))
                .mb(px(8.))
                .p(px(10.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(8.))
                .bg(alpha(theme.accent, 0.12))
                .text_size(px(12.))
                .child(icon(Icon::Download, 14., hex(theme.accent)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().font_weight(FontWeight::MEDIUM).child(title))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(hex(theme.muted))
                                .child(detail),
                        ),
                )
                .when(!diverged, |d| {
                    d.child(
                        button("pulls-bring", "Traer", Kind::Primary, idle, theme)
                            .when(idle, |b| {
                                b.on_click(cx.listener(|p, _, _, cx| p.bring_merged(cx)))
                            }),
                    )
                })
                .child(
                    icon_button("pulls-bring-x", Icon::Close, "Ocultar", theme)
                        .size(px(18.))
                        .on_click(cx.listener(|p, _, _, cx| {
                            p.catch_up = None;
                            cx.notify();
                        })),
                ),
        )
    }

    /// Fallos de una acción (en el repositorio) o de la última actualización.
    fn error_banner(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let (e, from_repo) = match (&self.repo.read(cx).error, &self.error) {
            (Some(e), _) => (e.clone(), true),
            // Sin lista, el fallo ya ocupa el panel.
            (None, Some(e)) if self.current().items.is_some() => (e.clone(), false),
            _ => return None,
        };
        let more = e.output.trim() != e.message.trim() && !e.output.is_empty();
        let message = if from_repo {
            e.message.clone()
        } else {
            format!("No se pudo actualizar: {}", e.message)
        };
        Some(
            div()
                .flex_none()
                .mx(px(10.))
                .mb(px(8.))
                .p(px(10.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .rounded(px(8.))
                .bg(alpha(theme.critical, 0.12))
                .text_size(px(12.))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(hex(theme.critical))
                                .child(message),
                        )
                        .child(
                            icon_button("pulls-dismiss", Icon::Close, "Ocultar", theme)
                                .size(px(18.))
                                .on_click(cx.listener(move |p, _, _, cx| {
                                    p.error_expanded = false;
                                    if from_repo {
                                        p.repo.update(cx, |r, cx| {
                                            r.error = None;
                                            cx.notify();
                                        });
                                    } else {
                                        p.error = None;
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .when(more, |d| {
                    d.child(
                        div()
                            .id("pulls-error-more")
                            .cursor_pointer()
                            .text_size(px(11.))
                            .text_color(hex(theme.muted))
                            .child(if self.error_expanded {
                                "Menos detalle"
                            } else {
                                "Ver detalle"
                            })
                            .on_click(cx.listener(|p, _, _, cx| {
                                p.error_expanded = !p.error_expanded;
                                cx.notify();
                            })),
                    )
                })
                .when(more && self.error_expanded, |d| {
                    d.child(
                        div()
                            .id("pulls-error-output")
                            .max_h(px(160.))
                            .overflow_y_scroll()
                            .track_scroll(&self.error_scroll)
                            .font_family(crate::config::Settings::get(cx).font_family.clone())
                            .text_size(px(11.))
                            .text_color(hex(theme.text))
                            .child(e.output.clone())
                            .child(scrollbar("pulls-error-bar", &self.error_scroll)),
                    )
                }),
        )
    }

    fn account_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let login = self.github.read(cx).login_name()?.to_string();
        let full = self.current().items.as_ref().map(Vec::len) == Some(pulls::LIMIT);
        Some(
            div()
                .id("pulls-account")
                .flex_none()
                .flex()
                .items_center()
                .gap(px(7.))
                .h(px(34.))
                .px(px(14.))
                .border_t_1()
                .border_color(hex(theme.border))
                .cursor_pointer()
                .hover(|s| s.bg(hex(theme.hover)))
                .text_size(px(12.))
                .text_color(hex(theme.muted))
                .child(icon(Icon::User, 13., hex(theme.muted)))
                .child(div().flex_1().ellipsis().child(label(format!("@{login}"))))
                .when(full, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .text_size(px(11.))
                            .text_color(hex(theme.faint))
                            .child(format!("los {} más recientes", pulls::LIMIT)),
                    )
                })
                .on_click(cx.listener(|_, _, _, cx| cx.emit(PullsEvent::OpenGithubSettings))),
        )
    }
}

impl Render for PullsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let placeholder = self.placeholder(&theme, cx);
        let ready = placeholder.is_none() || self.current().items.is_some();
        let body = match placeholder {
            Some(p) => p.into_any_element(),
            None => with_scrollbar(
                list(self.list.clone(), cx.processor(Self::render_row))
                    .flex_1()
                    .min_h_0()
                    .w_full(),
                "pulls-bar",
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
            .child(self.header(&theme, cx))
            .when(ready && self.key.is_some(), |d| {
                d.child(self.filters(&theme, cx))
            })
            .children(
                self.form
                    .as_ref()
                    .map(|(f, _)| div().pb(px(8.)).child(f.clone())),
            )
            .children(self.error_banner(&theme, cx))
            .children(self.catch_up_banner(&theme, cx))
            .child(body)
            .children(self.merger_view(&theme, cx))
            .children(self.composer_view(&theme, cx))
            .children(self.account_bar(&theme, cx))
            .children(self.render_menu(&theme, cx))
            .children(self.render_agent_menu(&theme, cx))
    }
}

type Fetched = (
    Option<crate::git::Result<RepoInfo>>,
    crate::git::Result<Vec<Summary>>,
    Option<HashSet<u64>>,
);

/// Las consultas van a la vez: cada una cuesta un viaje a GitHub.
fn fetch(git: &Git, closed: bool, need_info: bool) -> Fetched {
    let failed = || Err(GitError::new("La consulta a GitHub se interrumpió."));
    std::thread::scope(|s| {
        let info = need_info.then(|| s.spawn(|| pulls::repo_info(git)));
        let review = (!closed).then(|| s.spawn(|| pulls::review_requested(git)));
        let items = pulls::list(git, closed);
        (
            info.map(|h| h.join().unwrap_or_else(|_| failed())),
            items,
            review.and_then(|h| h.join().ok()).and_then(Result::ok),
        )
    })
}

fn state_color(pr: &Summary, theme: &Theme) -> u32 {
    match pr.state {
        State::Merged => theme.series[5],
        State::Closed => theme.critical,
        State::Open if pr.draft => theme.muted,
        State::Open => theme.good,
    }
}

fn chip(text: &'static str, color: u32) -> Div {
    div()
        .flex_none()
        .px(px(5.))
        .rounded(px(4.))
        .bg(alpha(color, 0.16))
        .text_size(px(10.))
        .text_color(hex(color))
        .child(text)
}

fn section_title(text: &'static str, theme: &Theme) -> Div {
    div()
        .text_size(px(10.))
        .text_color(hex(theme.faint))
        .child(text)
}

/// Caja fija bajo la lista, para fusionar o escribir una revisión.
fn sheet(theme: &Theme) -> Div {
    div()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(8.))
        .mx(px(10.))
        .mb(px(10.))
        .p(px(10.))
        .rounded(px(9.))
        .bg(hex(theme.raised))
        .border_1()
        .border_color(hex(theme.border_strong))
        .text_size(px(12.))
}

fn sheet_title(title: String, subtitle: &str, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .ellipsis()
                .font_weight(FontWeight::MEDIUM)
                .child(label(title)),
        )
        .child(
            div()
                .ellipsis()
                .text_size(px(11.))
                .text_color(hex(theme.muted))
                .child(label(subtitle.to_string())),
        )
}

fn merge_line(merge: Merge, base: &str, theme: &Theme) -> Div {
    let (color, text) = match merge {
        Merge::Ready => (theme.good, "Se puede fusionar".to_string()),
        Merge::Unstable => (
            theme.warning,
            "Se puede fusionar, pero alguna comprobación falla".to_string(),
        ),
        Merge::Blocked => (
            theme.warning,
            "Bloqueado: faltan revisiones o comprobaciones obligatorias".to_string(),
        ),
        Merge::Behind => (theme.warning, format!("Va por detrás de «{base}»")),
        Merge::Conflicts => (theme.critical, format!("Tiene conflictos con «{base}»")),
        Merge::Draft => (theme.muted, "Es un borrador".to_string()),
        Merge::Unknown => (
            theme.faint,
            "GitHub aún está calculando si se puede fusionar".to_string(),
        ),
    };
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(11.))
        .text_color(hex(color))
        .child(dot(hex(color), 6.))
        .child(div().ellipsis().child(label(text)))
}

fn placeholder(reply: Reply) -> &'static str {
    match reply {
        Reply::Comment => "Comentario",
        Reply::Approve => "Comentario (opcional)",
        Reply::RequestChanges => "Qué hay que cambiar",
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// El principio de la descripción, sin comentarios HTML (las plantillas los
/// usan para instrucciones), sin las marcas de los títulos de Markdown ni
/// líneas en blanco de sobra.
fn excerpt(body: &str) -> String {
    const MAX_LINES: usize = 10;
    const MAX_CHARS: usize = 700;
    let mut text = String::new();
    let mut rest = body;
    while let Some(start) = rest.find("<!--") {
        text.push_str(&rest[..start]);
        rest = match rest[start..].find("-->") {
            Some(end) => &rest[start + end + 3..],
            None => "",
        };
    }
    text.push_str(rest);
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines().map(str::trim_end) {
        let line = match line.trim_start().strip_prefix('#') {
            Some(rest) if rest.trim_start_matches('#').starts_with(' ') => {
                rest.trim_start_matches('#').trim_start()
            }
            _ => line,
        };
        let blank = line.trim().is_empty();
        if blank && lines.last().is_none_or(|l| l.trim().is_empty()) {
            continue;
        }
        lines.push(line);
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    let cut = lines.len() > MAX_LINES;
    let mut out = lines[..lines.len().min(MAX_LINES)].join("\n");
    if out.chars().count() > MAX_CHARS {
        out = out
            .chars()
            .take(MAX_CHARS)
            .collect::<String>()
            .trim_end()
            .to_string();
        out.push('…');
    } else if cut {
        out.push_str("\n…");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excerpts() {
        assert_eq!(excerpt(""), "");
        assert_eq!(
            excerpt("<!-- plantilla -->\n\n\nHola\n\n\n\nmundo\n\n"),
            "Hola\n\nmundo"
        );
        assert_eq!(excerpt("a <!-- sin cerrar"), "a");
        assert_eq!(
            excerpt("## Qué cambia\n#12 no es un título\n###"),
            "Qué cambia\n#12 no es un título\n###"
        );
        let long = (1..=20).map(|i| format!("línea {i}")).collect::<Vec<_>>();
        let e = excerpt(&long.join("\n"));
        assert!(e.starts_with("línea 1\n") && e.ends_with("línea 10\n…"));
        assert!(excerpt(&"x".repeat(900)).ends_with('…'));
    }

    #[test]
    fn plurals() {
        assert_eq!(plural(1, "commit", "commits"), "1 commit");
        assert_eq!(plural(3, "commit", "commits"), "3 commits");
    }
}
