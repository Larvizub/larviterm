//! Panel de cambios: estado del repositorio, commits y sincronización.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, ListAlignment,
    ListState, PathBuilder, PromptLevel, ScrollHandle, SharedString, Subscription,
    UniformListScrollHandle, Window, canvas, div, list, point, prelude::*, px, uniform_list,
};

use super::components::{Ellipsis, agent_badge, icon, icon_button, short_path, tip};
use super::controls::{
    Kind, button, check_box, field, menu, menu_item, menu_row, menu_separator, segment, segmented,
    toggle,
};
use super::diff_view::{counts, when};
use super::github_model::GithubModel;
use super::label::label;
use super::pr_form::{PrForm, PrFormEvent};
use super::repo_model::{RepoEvent, RepoModel};
use super::scrollbar::{scrollbar, with_scrollbar};
use super::text_area::{AreaEvent, TextArea};
use crate::agents::AgentKind;
use crate::assets::Icon;
use crate::config::{self, Settings};
use crate::git::GitError;
use crate::git::diff::Source;
use crate::git::github::{self, Auth, PullRequest};
use crate::git::log::{Commit, Ref, Row};
use crate::git::message::{self, Choice, Scope};
use crate::git::ops::{self, PullMode};
use crate::git::sessions::{self as by_session, Group};
use crate::git::status::{Area, Entry, Operation, Primary, Status, primary};
use crate::platform;
use crate::sessions::edits::{Tracker, WINDOW_MS};
use crate::theme::{ActiveTheme, Theme, alpha, hex};

const FILE_ROW: f32 = 28.0;
const COMMIT_ROW: f32 = 46.0;
const LANE: f32 = 12.0;
const MAX_LANES: usize = 8;
/// Cada cuánto se vuelven a leer los registros de los agentes con la pestaña
/// de sesiones a la vista, aunque git no vea cambios.
const SESSIONS_RESCAN: Duration = Duration::from_secs(10);

pub enum ChangesEvent {
    Close,
    PickBranch,
    NewBranch,
    OpenDiff {
        source: Source,
        title: SharedString,
        commit: Option<Commit>,
    },
    OpenGithubSettings,
    OpenFile(PathBuf),
    /// Abrir el pull request en su sección.
    ShowPullRequest(u64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Changes,
    History,
    /// Los cambios separados por la sesión de agente que los hizo.
    Sessions,
}

/// Grupo elegido en la pestaña de sesiones.
#[derive(Clone, Debug, PartialEq)]
enum Pick {
    Session(String),
    /// Lo que no hizo ninguna sesión.
    Unowned,
}

#[derive(Clone)]
enum SessionRow {
    Group(usize),
    File(usize, usize),
}

#[derive(Clone)]
enum ListRow {
    Section(Area, usize),
    File(usize),
    Truncated,
}

pub struct ChangesPanel {
    focus: FocusHandle,
    repo: Entity<RepoModel>,
    github: Entity<GithubModel>,
    message: Entity<TextArea>,
    /// Mensajes a medio escribir de otros repositorios.
    drafts: HashMap<PathBuf, String>,
    root: Option<PathBuf>,
    tab: Tab,
    amend: bool,
    menu_open: bool,
    error_expanded: bool,
    /// Agente que está redactando el mensaje, y cómo interrumpirlo.
    generating: Option<(AgentKind, Arc<AtomicBool>)>,
    /// Agentes instalados que saben redactar.
    writers: Vec<AgentKind>,
    /// Agentes abiertos en la sesión, con el del panel activo primero.
    live: Vec<AgentKind>,
    /// El último elegido para redactar en cada repositorio.
    chosen: HashMap<PathBuf, AgentKind>,
    writers_open: bool,
    pr_form: Option<(Entity<PrForm>, Subscription)>,
    rows: Vec<ListRow>,
    rows_revision: Option<u64>,
    files_scroll: UniformListScrollHandle,
    history_scroll: UniformListScrollHandle,
    error_scroll: ScrollHandle,
    /// Cambios separados por sesión.
    groups: Arc<Vec<Group>>,
    /// Repositorio y revisión con que se calcularon.
    groups_for: Option<(PathBuf, u64)>,
    scanning: bool,
    scan_again: bool,
    last_scan: Option<Instant>,
    tracker: Arc<Mutex<Tracker>>,
    picked: Option<Pick>,
    /// Archivos del grupo elegido que se dejan fuera del commit.
    left_out: HashSet<String>,
    session_rows: Vec<SessionRow>,
    sessions_list: ListState,
}

impl EventEmitter<ChangesEvent> for ChangesPanel {}

impl Focusable for ChangesPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ChangesPanel {
    pub fn new(
        repo: Entity<RepoModel>,
        github: Entity<GithubModel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let message = cx.new(|cx| {
            TextArea::new(
                format!(
                    "Mensaje del commit ({})",
                    crate::actions::label("cmd-enter")
                ),
                54.,
                180.,
                cx,
            )
        });
        cx.subscribe_in(&message, window, |p, _, event, window, cx| match event {
            AreaEvent::Submit => p.submit(window, cx),
            AreaEvent::Changed => cx.notify(),
            AreaEvent::Cancel => {}
        })
        .detach();
        cx.observe(&repo, |p, _, cx| {
            if p.tab == Tab::Sessions {
                p.scan_sessions(false, cx);
            }
            cx.notify()
        })
        .detach();
        cx.observe(&github, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&repo, |p, _, event, cx| {
            if let RepoEvent::Switched = event {
                p.switch_repo(cx);
            }
        })
        .detach();
        let mut panel = Self {
            focus: cx.focus_handle(),
            repo,
            github,
            message,
            drafts: HashMap::new(),
            root: None,
            tab: Tab::Changes,
            amend: false,
            menu_open: false,
            error_expanded: false,
            generating: None,
            writers: Vec::new(),
            live: Vec::new(),
            chosen: HashMap::new(),
            writers_open: false,
            pr_form: None,
            rows: Vec::new(),
            rows_revision: None,
            files_scroll: UniformListScrollHandle::new(),
            history_scroll: UniformListScrollHandle::new(),
            error_scroll: ScrollHandle::new(),
            groups: Arc::default(),
            groups_for: None,
            scanning: false,
            scan_again: false,
            last_scan: None,
            tracker: Arc::new(Mutex::new(Tracker::new(crate::usage::Sources::detect()))),
            picked: None,
            left_out: HashSet::new(),
            session_rows: Vec::new(),
            sessions_list: ListState::new(0, ListAlignment::Top, px(400.)),
        };
        panel.switch_repo(cx);
        panel.find_writers(cx);
        panel
    }

    /// Busca los agentes instalados sin hacer esperar a la interfaz.
    fn find_writers(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async { message::available() })
                .await;
            let _ = this.update(cx, |p, cx| {
                if p.writers != found {
                    p.writers = found;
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
        let unknown = |a: &AgentKind| message::WRITERS.contains(a) && !self.writers.contains(a);
        if self.live.iter().any(unknown) {
            self.find_writers(cx);
        }
        cx.notify();
    }

    fn writer(&self) -> Choice {
        let last = self.root.as_ref().and_then(|r| self.chosen.get(r).copied());
        message::choose(&self.live, &self.writers, last)
    }

    /// Cada repositorio conserva su propio borrador.
    fn switch_repo(&mut self, cx: &mut Context<Self>) {
        let next = self
            .repo
            .read(cx)
            .git
            .as_ref()
            .map(|g| g.root().to_path_buf());
        if next == self.root {
            return;
        }
        let text = self.message.read(cx).text().to_string();
        if let Some(old) = self.root.take()
            && !self.amend
        {
            self.drafts.insert(old, text);
        }
        let draft = next
            .as_ref()
            .and_then(|r| self.drafts.remove(r))
            .unwrap_or_default();
        self.message.update(cx, |m, cx| m.set_text(draft, cx));
        self.root = next;
        self.amend = false;
        self.menu_open = false;
        self.writers_open = false;
        self.pr_form = None;
        self.error_expanded = false;
        self.groups = Arc::default();
        self.groups_for = None;
        self.picked = None;
        self.left_out.clear();
        self.rebuild_session_rows();
        if self.tab == Tab::Sessions {
            self.scan_sessions(true, cx);
        }
        cx.notify();
    }

    fn status(&self, cx: &App) -> Option<std::sync::Arc<Status>> {
        self.repo.read(cx).status.clone()
    }

    fn show_history(&mut self, cx: &mut Context<Self>) {
        self.tab = Tab::History;
        self.repo.update(cx, |r, cx| {
            r.want_log = true;
            r.refresh(cx);
        });
        cx.notify();
    }

    fn show_sessions(&mut self, cx: &mut Context<Self>) {
        self.tab = Tab::Sessions;
        // Enmendar mezcla el último commit con lo nuevo: no es de una sesión.
        if self.amend {
            self.amend = false;
            self.message.update(cx, |m, cx| m.set_text("", cx));
        }
        let stale = self
            .last_scan
            .is_none_or(|t| t.elapsed() > Duration::from_secs(2));
        self.scan_sessions(stale, cx);
        cx.notify();
    }

    /// Con la pestaña de sesiones a la vista, vuelve a mirar los registros de
    /// los agentes de vez en cuando.
    pub fn poll(&mut self, cx: &mut Context<Self>) {
        let due = self
            .last_scan
            .is_some_and(|t| t.elapsed() > SESSIONS_RESCAN);
        if self.tab == Tab::Sessions && due {
            self.scan_sessions(true, cx);
        }
    }

    /// Reparte los cambios entre las sesiones, fuera del hilo de la interfaz.
    fn scan_sessions(&mut self, force: bool, cx: &mut Context<Self>) {
        let repo = self.repo.read(cx);
        let (Some(git), Some(status)) = (repo.git.clone(), repo.status.clone()) else {
            return;
        };
        let stamp = (git.root().to_path_buf(), repo.revision);
        if !force && self.groups_for.as_ref() == Some(&stamp) {
            return;
        }
        if self.scanning {
            self.scan_again = true;
            return;
        }
        self.scanning = true;
        let tracker = self.tracker.clone();
        cx.spawn(async move |this, cx| {
            let groups = cx
                .background_executor()
                .spawn(async move {
                    let now = chrono::Utc::now().timestamp_millis();
                    let root = git.root();
                    let touched = tracker
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .scan(root, now);
                    let committed = by_session::last_commits(&git, now - WINDOW_MS);
                    by_session::group(&status, root, &touched, &committed, |p| {
                        by_session::modified(root, p)
                    })
                })
                .await;
            let _ = this.update(cx, |p, cx| {
                p.scanning = false;
                p.last_scan = Some(Instant::now());
                if p.root.as_ref() == Some(&stamp.0) {
                    p.set_groups(groups, stamp);
                }
                if std::mem::take(&mut p.scan_again) {
                    p.scan_sessions(false, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_groups(&mut self, groups: Vec<Group>, stamp: (PathBuf, u64)) {
        self.groups_for = Some(stamp);
        if *self.groups == groups {
            return;
        }
        self.groups = Arc::new(groups);
        match self.picked_group().cloned() {
            Some(g) => self.left_out.retain(|p| g.paths.contains(p)),
            None => {
                self.picked = None;
                self.left_out.clear();
            }
        }
        self.rebuild_session_rows();
    }

    fn rebuild_session_rows(&mut self) {
        self.session_rows.clear();
        for (g, group) in self.groups.iter().enumerate() {
            self.session_rows.push(SessionRow::Group(g));
            self.session_rows
                .extend((0..group.paths.len()).map(|f| SessionRow::File(g, f)));
        }
        // Una actualización en segundo plano no mueve la lista.
        let top = self.sessions_list.logical_scroll_top();
        self.sessions_list.reset(self.session_rows.len());
        if top.item_ix < self.session_rows.len() {
            self.sessions_list.scroll_to(top);
        }
    }

    fn is_picked(&self, group: &Group) -> bool {
        match (&self.picked, group.key()) {
            (Some(Pick::Session(k)), Some(key)) => k == key,
            (Some(Pick::Unowned), None) => true,
            _ => false,
        }
    }

    fn picked_group(&self) -> Option<&Group> {
        self.groups.iter().find(|g| self.is_picked(g))
    }

    fn pick(&mut self, group: usize, cx: &mut Context<Self>) {
        let Some(g) = self.groups.get(group) else {
            return;
        };
        let picked = self.is_picked(g);
        self.picked = match g.key() {
            _ if picked => None,
            Some(key) => Some(Pick::Session(key.to_string())),
            None => Some(Pick::Unowned),
        };
        self.left_out.clear();
        cx.notify();
    }

    /// En la pestaña de sesiones, el commit es solo del grupo elegido.
    fn session_mode(&self, s: &Status) -> bool {
        self.tab == Tab::Sessions && !s.is_clean() && !self.amend
    }

    /// El grupo elegido y sus archivos marcados que siguen cambiados.
    fn selection(&self, s: &Status) -> Option<(Group, Vec<String>)> {
        let group = self.picked_group()?.clone();
        let changed: HashSet<&str> = s.entries.iter().map(|e| e.path.as_str()).collect();
        let included = group
            .paths
            .iter()
            .filter(|p| !self.left_out.contains(*p) && changed.contains(p.as_str()))
            .cloned()
            .collect();
        Some((group, included))
    }

    /// Lo que describe «Redactar»: en la pestaña de sesiones, solo lo elegido.
    fn scope(&self, cx: &App) -> Option<Scope> {
        let s = self.status(cx)?;
        if !self.session_mode(&s) {
            return Some(Scope::All);
        }
        let (_, included) = self.selection(&s)?;
        let untracked: HashSet<&str> = s
            .in_area(Area::Untracked)
            .map(|e| e.path.as_str())
            .collect();
        let (untracked, tracked) = included
            .into_iter()
            .partition(|p| untracked.contains(p.as_str()));
        Some(Scope::Paths { tracked, untracked })
    }

    /// Commit (y subida) solo de los archivos marcados del grupo elegido.
    fn commit_session(&mut self, push: bool, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.message.read(cx).text().trim().to_string();
        let Some(s) = self.status(cx) else { return };
        let Some((group, included)) = self.selection(&s) else {
            return;
        };
        if text.is_empty() || included.is_empty() || by_session::has_conflict(&s, &included) {
            return;
        }
        let shared: Vec<String> = included
            .iter()
            .filter(|p| group.shared.contains(p))
            .cloned()
            .collect();
        if shared.is_empty() {
            return self.confirm_push(text, included, push, window, cx);
        }
        let others: Vec<String> = self
            .groups
            .iter()
            .filter(|g| !self.is_picked(g) && g.paths.iter().any(|p| shared.contains(p)))
            .filter_map(|g| g.owner.as_ref().map(|o| format!("«{}»", o.label)))
            .collect();
        let who = if others.is_empty() {
            "otra sesión".to_string()
        } else {
            others.join(", ")
        };
        let (title, answers, detail) = match shared.as_slice() {
            [one] => (
                format!("«{}» también tiene cambios de otra sesión", short_path(one)),
                ["Incluirlo", "Dejarlo fuera", "Cancelar"],
                format!(
                    "También lo cambió {who}. El archivo va entero en el commit: si lo \
                     incluyes, esos cambios se suben con este; si lo dejas fuera, sigue \
                     pendiente."
                ),
            ),
            many => (
                format!(
                    "{} archivos también tienen cambios de otra sesión",
                    many.len()
                ),
                ["Incluirlos", "Dejarlos fuera", "Cancelar"],
                format!(
                    "También los cambió {who}. Cada archivo va entero en el commit: si \
                     los incluyes, esos cambios se suben con este; si los dejas fuera, \
                     siguen pendientes."
                ),
            ),
        };
        self.ask(
            PromptLevel::Warning,
            title,
            &detail,
            &answers,
            move |p, choice, window, cx| match choice {
                0 => p.confirm_push(text, included, push, window, cx),
                1 => {
                    let rest: Vec<String> = included
                        .into_iter()
                        .filter(|f| !shared.contains(f))
                        .collect();
                    if !rest.is_empty() {
                        p.confirm_push(text, rest, push, window, cx);
                    }
                }
                _ => {}
            },
            window,
            cx,
        );
    }

    /// Git sube la rama entera: se avisa si van también otros commits, y antes
    /// de subir a la rama principal si así se configuró.
    fn confirm_push(
        &mut self,
        text: String,
        paths: Vec<String>,
        push: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(s) = self.status(cx) else { return };
        let branch = s.head.branch.clone().unwrap_or_default();
        let main = matches!(branch.as_str(), "main" | "master")
            && Settings::get(cx).config.git.confirm_main_push;
        let ahead = s.head.ahead;
        if !push || (!main && ahead == 0) {
            return self.run_session_commit(text, paths, push, cx);
        }
        let pending = match ahead {
            1 => "1 commit que ya tenías sin subir".to_string(),
            n => format!("{n} commits que ya tenías sin subir"),
        };
        let (title, detail) = match (main, ahead) {
            (true, 0) => (
                format!("¿Subir a «{branch}»?"),
                "Es la rama principal del repositorio.".to_string(),
            ),
            (true, _) => (
                format!("¿Subir a «{branch}»?"),
                format!(
                    "Es la rama principal del repositorio. Con este commit sube también {pending}."
                ),
            ),
            (false, _) => (
                "¿Subir también los commits pendientes?".to_string(),
                format!("Git sube la rama entera: con este commit va también {pending}."),
            ),
        };
        self.ask(
            PromptLevel::Info,
            title,
            &detail,
            &["Subir", "Solo commit", "Cancelar"],
            move |p, choice, _, cx| match choice {
                0 => p.run_session_commit(text, paths, true, cx),
                1 => p.run_session_commit(text, paths, false, cx),
                _ => {}
            },
            window,
            cx,
        );
    }

    fn run_session_commit(
        &mut self,
        text: String,
        paths: Vec<String>,
        push: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(s) = self.status(cx) else { return };
        let (paths, untracked) = by_session::commit_paths(&s, &paths);
        let message = self.message.clone();
        let panel = cx.entity().downgrade();
        self.repo.update(cx, |r, cx| {
            r.run(
                "Creando commit…",
                move |git| ops::commit_only(git, &text, &paths, &untracked),
                move |r, _, cx| {
                    message.update(cx, |m, cx| m.set_text("", cx));
                    let _ = panel.update(cx, |p, cx| {
                        p.picked = None;
                        p.left_out.clear();
                        cx.notify();
                        if push {
                            p.push_after_commit(cx);
                        }
                    });
                    if !push {
                        r.notice("Commit creado con los cambios de la sesión", cx);
                    }
                },
                cx,
            )
        });
    }

    // --- Acciones -------------------------------------------------------------

    /// ⌘↩ en el mensaje: lo mismo que el botón principal.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.status(cx) else { return };
        if self.session_mode(&s) {
            return self.commit_session(can_push(&s), window, cx);
        }
        if self.amend || primary(&s) == Primary::Commit {
            self.commit(false, cx);
        } else if primary(&s) == Primary::StageAll {
            self.stage_all(cx);
        }
    }

    fn stage_all(&mut self, cx: &mut Context<Self>) {
        self.repo.update(cx, |r, cx| {
            r.run("Preparando…", ops::stage_all, |_, _, _| {}, cx)
        });
    }

    fn commit(&mut self, push_after: bool, cx: &mut Context<Self>) {
        let text = self.message.read(cx).text().trim().to_string();
        let Some(s) = self.status(cx) else { return };
        if text.is_empty() {
            return;
        }
        let amend = self.amend;
        // «Commit y subir» sin nada preparado incluye todos los cambios.
        let stage_first = push_after && !amend && s.count(Area::Staged) == 0;
        let message = self.message.clone();
        let panel = cx.entity().downgrade();
        self.repo.update(cx, |r, cx| {
            r.run(
                "Creando commit…",
                move |git| {
                    if stage_first {
                        ops::stage_all(git)?;
                    }
                    ops::commit(git, &text, amend)
                },
                move |r, _, cx| {
                    message.update(cx, |m, cx| m.set_text("", cx));
                    let _ = panel.update(cx, |p, cx| {
                        p.amend = false;
                        cx.notify();
                        if push_after {
                            p.push_after_commit(cx);
                        }
                    });
                    if !push_after {
                        r.notice(
                            if amend {
                                "Commit enmendado"
                            } else {
                                "Commit creado"
                            },
                            cx,
                        );
                    }
                },
                cx,
            )
        });
    }

    /// El commit ya está hecho; la subida va aparte para que un fallo de red no
    /// parezca un fallo del commit.
    fn push_after_commit(&mut self, cx: &mut Context<Self>) {
        let panel = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = panel.update(cx, |p, cx| p.push_now(cx));
        });
    }

    fn push_now(&mut self, cx: &mut Context<Self>) {
        self.repo.update(cx, |r, cx| {
            r.run(
                "Subiendo…",
                |git| {
                    let status = crate::git::status::read(git)?;
                    ops::push(git, &status)
                },
                |r, _, cx| {
                    r.notice("Commits subidos", cx);
                    r.refresh_pull_request(cx);
                },
                cx,
            )
        });
    }

    fn push(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let branch = self.status(cx).and_then(|s| s.head.branch.clone());
        let main = matches!(branch.as_deref(), Some("main" | "master"));
        if main && Settings::get(cx).config.git.confirm_main_push {
            self.ask(
                PromptLevel::Info,
                format!("¿Subir a «{}»?", branch.unwrap_or_default()),
                "Es la rama principal del repositorio.",
                &["Subir", "Cancelar"],
                |p, choice, _, cx| {
                    if choice == 0 {
                        p.push_now(cx);
                    }
                },
                window,
                cx,
            );
        } else {
            self.push_now(cx);
        }
    }

    fn pull(&mut self, mode: PullMode, push_after: bool, cx: &mut Context<Self>) {
        self.repo.update(cx, |r, cx| {
            r.run(
                "Trayendo cambios…",
                move |git| {
                    ops::pull(git, mode)?;
                    if push_after {
                        let status = crate::git::status::read(git)?;
                        ops::push(git, &status)?;
                    }
                    Ok(())
                },
                move |r, _, cx| {
                    r.notice(
                        if push_after {
                            "Rama sincronizada"
                        } else {
                            "Cambios traídos"
                        },
                        cx,
                    )
                },
                cx,
            )
        });
    }

    /// Ambos lados avanzaron: hay que elegir cómo unirlos.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask(
            PromptLevel::Info,
            "Tu rama y la del remoto avanzaron por separado".into(),
            "Rebase coloca tus commits después de los del remoto. Fusión los une con un commit nuevo. Después se suben.",
            &["Rebase", "Fusión", "Cancelar"],
            |p, choice, _, cx| match choice {
                0 => p.pull(PullMode::Rebase, true, cx),
                1 => p.pull(PullMode::Merge, true, cx),
                _ => {}
            },
            window,
            cx,
        );
    }

    fn fetch(&mut self, cx: &mut Context<Self>) {
        self.repo.update(cx, |r, cx| {
            r.run(
                "Consultando remoto…",
                ops::fetch,
                |r, _, cx| r.refresh_pull_request(cx),
                cx,
            )
        });
    }

    fn force_push(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask(
            PromptLevel::Warning,
            "¿Forzar la subida?".into(),
            "Reemplaza la rama del remoto por la tuya. Se rechaza si alguien subió algo que aún no has traído.",
            &["Forzar subida", "Cancelar"],
            |p, choice, _, cx| {
                if choice == 0 {
                    p.repo.update(cx, |r, cx| {
                        r.run(
                            "Forzando subida…",
                            ops::force_push,
                            |r, _, cx| r.notice("Rama del remoto reemplazada", cx),
                            cx,
                        )
                    });
                }
            },
            window,
            cx,
        );
    }

    fn publish_repo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.github.read(cx).login_name().is_none() {
            cx.emit(ChangesEvent::OpenGithubSettings);
            return;
        }
        let Some(name) = self.repo.read(cx).git.as_ref().map(|g| g.name()) else {
            return;
        };
        self.ask(
            PromptLevel::Info,
            format!("Publicar «{name}» en GitHub"),
            "Se crea el repositorio en tu cuenta, se añade como «origin» y se sube la rama actual.",
            &["Privado", "Público", "Cancelar"],
            move |p, choice, _, cx| {
                if choice > 1 {
                    return;
                }
                let name = name.clone();
                p.repo.update(cx, |r, cx| {
                    r.run(
                        "Publicando…",
                        move |git| github::publish(git, &name, choice == 0),
                        |r, _, cx| r.notice("Repositorio publicado en GitHub", cx),
                        cx,
                    )
                });
            },
            window,
            cx,
        );
    }

    fn toggle_amend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.amend {
            self.amend = false;
            self.message.update(cx, |m, cx| m.set_text("", cx));
            cx.notify();
            return;
        }
        let Some(git) = self.repo.read(cx).git.clone() else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let (last, pushed) = cx
                .background_executor()
                .spawn(async move { (ops::last_message(&git), ops::last_is_pushed(&git)) })
                .await;
            let _ = this.update_in(cx, |p, window, cx| {
                let Some(last) = last else { return };
                if !pushed {
                    p.start_amend(last, cx);
                    return;
                }
                p.ask(
                    PromptLevel::Warning,
                    "El último commit ya está en el remoto".into(),
                    "Si lo enmiendas tendrás que forzar la subida, y quien lo haya traído verá historias distintas.",
                    &["Enmendar igualmente", "Cancelar"],
                    move |p, choice, _, cx| {
                        if choice == 0 {
                            p.start_amend(last.clone(), cx);
                        }
                    },
                    window,
                    cx,
                );
            });
        })
        .detach();
    }

    fn start_amend(&mut self, last: String, cx: &mut Context<Self>) {
        self.amend = true;
        let empty = self.message.read(cx).text().trim().is_empty();
        if empty {
            self.message.update(cx, |m, cx| m.set_text(last, cx));
        }
        cx.notify();
    }

    /// Redacta con el agente de la sesión, o deja elegir si hay varios.
    fn draft_message(&mut self, cx: &mut Context<Self>) {
        match self.writer() {
            Choice::Use(agent) => self.generate(agent, cx),
            Choice::Ask => {
                self.writers_open = true;
                cx.notify();
            }
            Choice::Nobody => {}
        }
    }

    fn generate(&mut self, agent: AgentKind, cx: &mut Context<Self>) {
        self.writers_open = false;
        let Some(git) = self.repo.read(cx).git.clone() else {
            return;
        };
        if self.generating.is_some() {
            return;
        }
        let Some(scope) = self.scope(cx) else { return };
        let cancel = Arc::new(AtomicBool::new(false));
        self.generating = Some((agent, cancel.clone()));
        cx.notify();
        let root = git.root().to_path_buf();
        cx.spawn(async move |this, cx| {
            let result =
                cx.background_executor()
                    .spawn({
                        let cancel = cancel.clone();
                        async move {
                            message::generate(&git, agent, &config::data_dir(), &cancel, &scope)
                        }
                    })
                    .await;
            let _ = this.update(cx, |p, cx| {
                p.generating = None;
                if cancel.load(Ordering::Relaxed) {
                    return cx.notify();
                }
                match result {
                    // Si entretanto se cambió de repositorio, el texto no aplica.
                    Ok(text) if p.root.as_ref() == Some(&root) => {
                        p.message.update(cx, |m, cx| m.set_text(text, cx))
                    }
                    Ok(_) => {}
                    Err(e) => p.fail(e, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn fail(&mut self, e: GitError, cx: &mut Context<Self>) {
        self.repo.update(cx, |r, cx| {
            r.error = Some(e);
            cx.notify();
        });
    }

    fn stage(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        self.repo.update(cx, |r, cx| {
            r.run(
                "Preparando…",
                move |git| ops::stage(git, &paths),
                |_, _, _| {},
                cx,
            )
        });
    }

    fn unstage(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        self.repo.update(cx, |r, cx| {
            r.run(
                "Quitando…",
                move |git| ops::unstage(git, &paths),
                |_, _, _| {},
                cx,
            )
        });
    }

    fn discard(
        &mut self,
        area: Area,
        paths: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let what = match paths.as_slice() {
            [one] => format!("«{}»", short_path(one)),
            many => format!("{} archivos", many.len()),
        };
        let (title, detail, accept) = if area == Area::Untracked {
            (
                format!("¿Mover {what} a la papelera?"),
                "Git no los sigue, así que solo podrás recuperarlos desde la papelera.",
                "Mover a la papelera",
            )
        } else {
            (
                format!("¿Descartar los cambios de {what}?"),
                "Vuelven a como estaban. No se puede deshacer.",
                "Descartar",
            )
        };
        self.ask(
            PromptLevel::Warning,
            title,
            detail,
            &[accept, "Cancelar"],
            move |p, choice, _, cx| {
                if choice != 0 {
                    return;
                }
                let paths = paths.clone();
                p.repo.update(cx, |r, cx| {
                    r.run(
                        "Descartando…",
                        move |git| {
                            if area == Area::Untracked {
                                for path in &paths {
                                    platform::trash(&git.root().join(path))
                                        .map_err(GitError::new)?;
                                }
                                Ok(())
                            } else {
                                ops::discard(git, &paths)
                            }
                        },
                        |_, _, _| {},
                        cx,
                    )
                });
            },
            window,
            cx,
        );
    }

    fn operation(
        &mut self,
        op: Operation,
        proceed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if proceed {
            self.repo.update(cx, |r, cx| {
                r.run(
                    "Continuando…",
                    move |git| ops::continue_operation(git, op),
                    |_, _, _| {},
                    cx,
                )
            });
            return;
        }
        self.ask(
            PromptLevel::Warning,
            format!("¿Abortar {}?", op.label().to_lowercase()),
            "Se pierde lo que hayas resuelto y la rama vuelve a como estaba antes.",
            &["Abortar", "Cancelar"],
            move |p, choice, _, cx| {
                if choice == 0 {
                    p.repo.update(cx, |r, cx| {
                        r.run(
                            "Abortando…",
                            move |git| ops::abort_operation(git, op),
                            |_, _, _| {},
                            cx,
                        )
                    });
                }
            },
            window,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn ask(
        &mut self,
        level: PromptLevel,
        message: String,
        detail: &str,
        answers: &[&'static str],
        then: impl FnOnce(&mut Self, usize, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let answer = window.prompt(level, &message, Some(detail), answers, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(choice) = answer.await {
                let _ = this.update_in(cx, |p, window, cx| then(p, choice, window, cx));
            }
        })
        .detach();
    }

    fn open_pr_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.repo.read(cx).git.is_none() {
            return;
        }
        let form = cx.new(|cx| PrForm::new(self.repo.clone(), window, cx));
        let subscription = cx.subscribe(&form, |p, _, event, cx| {
            if let PrFormEvent::Created(url) = event {
                cx.open_url(url);
            }
            p.pr_form = None;
            cx.notify();
        });
        self.pr_form = Some((form, subscription));
        cx.notify();
    }

    // --- Dibujo -------------------------------------------------------------------

    fn rebuild_rows(&mut self, cx: &App) {
        let repo = self.repo.read(cx);
        if self.rows_revision == Some(repo.revision) {
            return;
        }
        self.rows_revision = Some(repo.revision);
        self.rows.clear();
        let Some(s) = &repo.status else { return };
        for area in [
            Area::Conflict,
            Area::Staged,
            Area::Unstaged,
            Area::Untracked,
        ] {
            let n = s.count(area);
            if n == 0 {
                continue;
            }
            self.rows.push(ListRow::Section(area, n));
            self.rows.extend(
                s.entries
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| e.area == area)
                    .map(|(i, _)| ListRow::File(i)),
            );
        }
        if s.truncated {
            self.rows.push(ListRow::Truncated);
        }
    }

    fn header(&self, s: Option<&Status>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let repo = self.repo.read(cx);
        let name = repo
            .git
            .as_ref()
            .map(|g| g.name())
            .unwrap_or_else(|| "Cambios".into());
        let has_repo = repo.git.is_some();
        let busy = repo.busy.clone();
        let totals = s.map(|s| s.totals()).unwrap_or_default();
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(12.))
            .pt(px(8.))
            .pb(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .ellipsis()
                            .text_size(px(13.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(label(name)),
                    )
                    .children(busy.map(|b| {
                        div()
                            .flex_none()
                            .text_size(px(11.))
                            .text_color(hex(theme.accent))
                            .child(b)
                    }))
                    .when(has_repo, |d| {
                        d.child(
                            icon_button("fetch", Icon::Refresh, "Consultar el remoto", &theme)
                                .on_click(cx.listener(|p, _, _, cx| p.fetch(cx))),
                        )
                    })
                    .child(
                        icon_button(
                            "close-changes",
                            Icon::Close,
                            crate::actions::with_key("Cerrar", "cmd-shift-g"),
                            &theme,
                        )
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ChangesEvent::Close))),
                    ),
            )
            .children(s.map(|s| {
                let branch = s.head.branch.clone();
                let (text, hint) = match &branch {
                    Some(b) => (b.clone(), "Cambiar o crear rama"),
                    None => ("HEAD separado".into(), "No estás en ninguna rama"),
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("branch")
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .min_w_0()
                            .h(px(26.))
                            .px(px(8.))
                            .rounded(px(7.))
                            .cursor_pointer()
                            .bg(hex(theme.raised))
                            .hover(|d| d.bg(hex(theme.hover)))
                            .text_size(px(12.))
                            .tooltip(move |_, cx| tip(hint.into(), cx))
                            .child(icon(Icon::Branch, 13., hex(theme.accent)))
                            .child(div().ellipsis().child(label(text)))
                            .child(icon(Icon::ChevronDown, 11., hex(theme.muted)))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ChangesEvent::PickBranch))),
                    )
                    .when(s.head.ahead + s.head.behind > 0, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(px(11.))
                                .text_color(hex(theme.muted))
                                .child(format!("↑{} ↓{}", s.head.ahead, s.head.behind)),
                        )
                    })
                    .child(div().flex_1())
                    .child(counts(totals.0, totals.1, &theme))
            }))
    }

    fn tabs(&self, s: &Status, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let n = s.entries.len();
        let changes = if n > 0 {
            format!("Cambios  {n}")
        } else {
            "Cambios".into()
        };
        let all = self.repo.read(cx).all_branches;
        div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px(px(12.))
            .pb(px(8.))
            .child(
                segmented(&theme)
                    .child(
                        segment("tab-changes", changes, self.tab == Tab::Changes, &theme).on_click(
                            cx.listener(|p, _, _, cx| {
                                p.tab = Tab::Changes;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        segment("tab-history", "Historial", self.tab == Tab::History, &theme)
                            .on_click(cx.listener(|p, _, _, cx| p.show_history(cx))),
                    )
                    .child(
                        segment(
                            "tab-sessions",
                            "Sesiones",
                            self.tab == Tab::Sessions,
                            &theme,
                        )
                        .tooltip(|_, cx| {
                            tip(
                                "Los cambios separados por la sesión de agente que los hizo".into(),
                                cx,
                            )
                        })
                        .on_click(cx.listener(|p, _, _, cx| p.show_sessions(cx))),
                    ),
            )
            .when(self.tab == Tab::History, |d| {
                d.child(
                    div()
                        .id("all-branches")
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .cursor_pointer()
                        .text_size(px(11.))
                        .text_color(hex(theme.muted))
                        .child("Todas las ramas")
                        .child(toggle("all-toggle", all, &theme))
                        .on_click(cx.listener(|p, _, _, cx| {
                            p.repo.update(cx, |r, cx| {
                                r.all_branches = !r.all_branches;
                                r.refresh(cx);
                                cx.notify();
                            })
                        })),
                )
            })
    }

    fn composer(&self, s: &Status, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let busy = self.repo.read(cx).busy.is_some();
        let has_text = !self.message.read(cx).text().trim().is_empty();
        let ai = Settings::get(cx).config.git.ai_messages && !self.writers.is_empty();
        let session_mode = self.session_mode(s);
        let selection = session_mode.then(|| self.selection(s)).flatten();
        let can_generate = ai
            && !s.is_clean()
            && self.generating.is_none()
            && (!session_mode || selection.as_ref().is_some_and(|(_, f)| !f.is_empty()));
        let action = if self.amend {
            Primary::Commit
        } else {
            primary(s)
        };
        let branch = s.head.branch.clone().unwrap_or_else(|| "HEAD".into());
        let plural = |n: u32| if n == 1 { "commit" } else { "commits" };
        let (text, enabled) = match action {
            Primary::ResolveConflicts => ("Resuelve los conflictos".into(), false),
            Primary::StageAll => (format!("Preparar todo ({})", s.entries.len()), true),
            Primary::Commit if self.amend => ("Enmendar último commit".into(), has_text),
            Primary::Commit => (format!("Commit en {branch}"), has_text),
            Primary::PublishRepo => ("Publicar en GitHub…".into(), true),
            Primary::PublishBranch => ("Publicar rama".into(), true),
            Primary::Push => (
                format!("Subir {} {}", s.head.ahead, plural(s.head.ahead)),
                true,
            ),
            Primary::Pull => (
                format!("Traer {} {}", s.head.behind, plural(s.head.behind)),
                true,
            ),
            Primary::Sync => (
                format!("Sincronizar ↓{} ↑{}", s.head.behind, s.head.ahead),
                true,
            ),
            Primary::UpToDate => ("Todo al día".into(), false),
        };
        let push = can_push(s);
        let (text, enabled) = if session_mode {
            session_button(s, selection.as_ref().map(|(_, f)| f.len()), has_text, push)
        } else {
            (text, enabled)
        };
        let enabled = enabled && !busy;
        let writing = !s.is_clean() || self.amend;
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(12.))
            .pb(px(10.))
            .when(writing, |d| {
                d.child(
                    field(&theme)
                        .relative()
                        .line_height(px(17.))
                        .pb(px(if ai { 24. } else { 5. }))
                        .child(self.message.clone())
                        .when(ai, |d| d.child(self.draft_button(can_generate, cx))),
                )
            })
            .children(
                selection
                    .as_ref()
                    .map(|(group, _)| picked_chip(group, &theme)),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .gap(px(1.))
                    .child(
                        button("primary", text, Kind::Primary, enabled, &theme)
                            .flex_1()
                            .min_w_0()
                            .rounded_r(px(0.))
                            .when(enabled && session_mode, |d| {
                                d.on_click(
                                    cx.listener(move |p, _, w, cx| p.commit_session(push, w, cx)),
                                )
                            })
                            .when(enabled && !session_mode, |d| {
                                d.on_click(cx.listener(move |p, _, w, cx| match action {
                                    Primary::StageAll => p.stage_all(cx),
                                    Primary::Commit => p.commit(false, cx),
                                    Primary::PublishRepo => p.publish_repo(w, cx),
                                    Primary::PublishBranch | Primary::Push => p.push(w, cx),
                                    Primary::Pull => p.pull(PullMode::FastForward, false, cx),
                                    Primary::Sync => p.sync(w, cx),
                                    Primary::ResolveConflicts | Primary::UpToDate => {}
                                }))
                            }),
                    )
                    .child(
                        button("more", "", Kind::Primary, true, &theme)
                            .px(px(8.))
                            .rounded_l(px(0.))
                            .child(icon(Icon::ChevronDown, 12., hex(theme.on_accent)))
                            .on_click(cx.listener(|p, _, _, cx| {
                                p.menu_open = !p.menu_open;
                                cx.notify();
                            })),
                    )
                    .when(self.menu_open, |d| {
                        d.child(gpui::deferred(self.more_menu(
                            s,
                            has_text && !busy,
                            busy,
                            selection.as_ref().is_some_and(|(_, f)| !f.is_empty()),
                            cx,
                        )))
                    }),
            )
    }

    /// «Redactar», con el agente que lo hará y, si hay más, la lista para cambiar.
    fn draft_button(&self, enabled: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let working = self.generating.as_ref().map(|(agent, _)| *agent);
        let agent = match (working, self.writer()) {
            (Some(agent), _) | (None, Choice::Use(agent)) => Some(agent),
            _ => None,
        };
        let hint: SharedString = match agent {
            Some(a) => format!("Envía el diff a {} para proponer un mensaje", a.label()).into(),
            None => "Hay varios agentes en la sesión: elige con cuál redactar".into(),
        };
        let part = |id: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(5.))
                .h(px(20.))
                .rounded(px(5.))
                .text_size(px(11.))
                .text_color(hex(theme.muted))
                .map(|d| {
                    if enabled {
                        d.cursor_pointer().hover(|s| s.bg(hex(theme.hover)))
                    } else {
                        d.opacity(0.5)
                    }
                })
        };
        div()
            .absolute()
            .bottom(px(3.))
            .right(px(4.))
            .flex()
            .items_center()
            .child(
                part("generate")
                    .px(px(7.))
                    .when(enabled, |d| {
                        d.on_click(cx.listener(|p, _, _, cx| p.draft_message(cx)))
                    })
                    // Con la lista abierta, la ayuda emergente la taparía.
                    .when(!self.writers_open, |d| {
                        d.tooltip(move |_, cx| tip(hint.clone(), cx))
                    })
                    .child(match agent {
                        Some(a) => agent_badge(a, px(14.), &theme).into_any_element(),
                        None => icon(Icon::Agent, 11., hex(theme.accent)).into_any_element(),
                    })
                    .child(match working {
                        Some(a) => format!("Redactando con {}…", a.label()),
                        None => "Redactar".into(),
                    }),
            )
            .children(self.generating.clone().map(|(_, cancel)| {
                icon_button("stop-draft", Icon::Close, "Cancelar", &theme)
                    .size(px(20.))
                    .on_click(move |_, _, _| cancel.store(true, Ordering::Relaxed))
            }))
            .when(self.writers.len() > 1 && working.is_none(), |d| {
                d.child(
                    part("writers")
                        .px(px(4.))
                        .child(icon(Icon::ChevronDown, 11., hex(theme.muted)))
                        .when(enabled, |d| {
                            d.on_click(cx.listener(|p, _, _, cx| {
                                p.writers_open = !p.writers_open;
                                cx.notify();
                            }))
                        }),
                )
            })
            .when(self.writers_open && enabled, |d| {
                d.child(gpui::deferred(self.writers_menu(agent, cx)))
            })
    }

    /// Primero los agentes de la sesión y después los demás instalados.
    fn writers_menu(
        &self,
        current: Option<AgentKind>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let (live, others): (Vec<AgentKind>, Vec<AgentKind>) = {
            let mut all = self.writers.clone();
            all.sort_by_key(|a| {
                let at = self.live.iter().position(|l| l == a);
                at.unwrap_or(usize::MAX)
            });
            all.into_iter().partition(|a| self.live.contains(a))
        };
        let split = !live.is_empty() && !others.is_empty();
        let row = |agent: AgentKind, live: bool| {
            menu_row(("writer", agent as usize), true, &theme)
                .gap(px(8.))
                .child(agent_badge(agent, px(16.), &theme))
                .child(
                    div()
                        .flex_1()
                        .child(format!("Redactar con {}", agent.label())),
                )
                .when(live, |d| {
                    d.child(
                        div()
                            .text_size(px(11.))
                            .text_color(hex(theme.faint))
                            .child("en la sesión"),
                    )
                })
                .when(current == Some(agent), |d| {
                    d.child(icon(Icon::Check, 12., hex(theme.accent)))
                })
                .on_click(cx.listener(move |p, _, _, cx| {
                    if let Some(root) = p.root.clone() {
                        p.chosen.insert(root, agent);
                    }
                    p.generate(agent, cx);
                }))
        };
        let live: Vec<_> = live.into_iter().map(|a| row(a, true)).collect();
        let others: Vec<_> = others.into_iter().map(|a| row(a, false)).collect();
        menu(&theme)
            .top(px(24.))
            .right_0()
            .w(px(290.))
            .on_mouse_down_out(cx.listener(|p, _, _, cx| {
                p.writers_open = false;
                cx.notify();
            }))
            .children(live)
            .when(split, |d| d.child(menu_separator(&theme)))
            .children(others)
    }

    fn more_menu(
        &self,
        s: &Status,
        can_commit: bool,
        busy: bool,
        picked: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let session_mode = self.session_mode(s);
        let theme = cx.theme().clone();
        let has_commits = s.head.oid.is_some();
        let has_remote = !s.remotes.is_empty();
        let tracked = s.head.upstream.is_some() && !s.head.upstream_gone;
        let slug = self.repo.read(cx).slug.clone();
        let staged = s.count(Area::Staged) > 0;
        let push_label = if staged || self.amend {
            "Commit y subir"
        } else {
            "Preparar todo, commit y subir"
        };
        let item = |id: &'static str,
                    text: &str,
                    enabled: bool,
                    cx: &mut Context<Self>,
                    f: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            menu_item(id, text.to_string(), enabled, &theme).when(enabled, |d| {
                d.on_click(cx.listener(move |p, _, w, cx| {
                    p.menu_open = false;
                    cx.notify();
                    f(p, w, cx);
                }))
            })
        };
        menu(&theme)
            .top(px(32.))
            .right_0()
            .on_mouse_down_out(cx.listener(|p, _, _, cx| {
                p.menu_open = false;
                cx.notify();
            }))
            .when(session_mode, |d| {
                d.child(item(
                    "m-session-commit",
                    "Commit de la selección",
                    can_commit && picked,
                    cx,
                    |p, w, cx| p.commit_session(false, w, cx),
                ))
                .child(item(
                    "m-session-push",
                    "Commit y subir la selección",
                    can_commit && picked && can_push(s),
                    cx,
                    |p, w, cx| p.commit_session(true, w, cx),
                ))
            })
            .when(!session_mode, |d| {
                d.child(item(
                    "m-commit",
                    "Commit",
                    can_commit && staged,
                    cx,
                    |p, _, cx| p.commit(false, cx),
                ))
                .child(item(
                    "m-commit-push",
                    push_label,
                    can_commit && has_remote && (!s.is_clean() || self.amend),
                    cx,
                    |p, _, cx| p.commit(true, cx),
                ))
                .child(item(
                    "m-amend",
                    if self.amend {
                        "Dejar de enmendar"
                    } else {
                        "Enmendar el último commit"
                    },
                    has_commits && !busy,
                    cx,
                    |p, w, cx| p.toggle_amend(w, cx),
                ))
            })
            .child(menu_separator(&theme))
            .child(item(
                "m-push",
                "Subir",
                has_remote && has_commits && !busy,
                cx,
                |p, w, cx| p.push(w, cx),
            ))
            .child(item("m-pull", "Traer", tracked && !busy, cx, |p, _, cx| {
                p.pull(PullMode::FastForward, false, cx)
            }))
            .child(item(
                "m-fetch",
                "Consultar remoto",
                has_remote && !busy,
                cx,
                |p, _, cx| p.fetch(cx),
            ))
            .child(item(
                "m-force",
                "Forzar subida…",
                tracked && !busy,
                cx,
                |p, w, cx| p.force_push(w, cx),
            ))
            .child(menu_separator(&theme))
            .child(item(
                "m-branch",
                "Nueva rama…",
                has_commits && !busy,
                cx,
                |_, _, cx| cx.emit(ChangesEvent::NewBranch),
            ))
            .child({
                let enabled = slug.is_some();
                menu_item("m-web", "Abrir en GitHub", enabled, &theme).when_some(slug, |d, slug| {
                    d.on_click(cx.listener(move |p, _, _, cx| {
                        p.menu_open = false;
                        cx.open_url(&format!("https://github.com/{slug}"));
                        cx.notify();
                    }))
                })
            })
    }

    fn error_banner(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let e = self.repo.read(cx).error.clone()?;
        let theme = cx.theme().clone();
        let more = e.output.trim() != e.message.trim() && !e.output.is_empty();
        Some(
            div()
                .flex_none()
                .mx(px(12.))
                .mb(px(10.))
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
                                .child(e.message.clone()),
                        )
                        .child(
                            icon_button("dismiss", Icon::Close, "Ocultar", &theme)
                                .size(px(18.))
                                .on_click(cx.listener(|p, _, _, cx| {
                                    p.error_expanded = false;
                                    p.repo.update(cx, |r, cx| {
                                        r.error = None;
                                        cx.notify();
                                    })
                                })),
                        ),
                )
                .when(more, |d| {
                    d.child(
                        div()
                            .id("error-more")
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
                            .id("error-output")
                            .max_h(px(180.))
                            .overflow_y_scroll()
                            .track_scroll(&self.error_scroll)
                            .font_family(Settings::get(cx).font_family.clone())
                            .text_size(px(11.))
                            .text_color(hex(theme.text))
                            .child(e.output.clone())
                            .child(scrollbar("error-bar", &self.error_scroll)),
                    )
                }),
        )
    }

    fn operation_banner(
        &self,
        s: &Status,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let op = s.operation?;
        let theme = cx.theme().clone();
        let conflicts = s.count(Area::Conflict);
        let busy = self.repo.read(cx).busy.is_some();
        let ready = conflicts == 0 && !busy;
        Some(
            div()
                .flex_none()
                .mx(px(12.))
                .mb(px(10.))
                .p(px(10.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(8.))
                .bg(alpha(theme.warning, 0.12))
                .text_size(px(12.))
                .child(div().flex_1().min_w_0().child(if conflicts > 0 {
                    format!(
                        "{} en curso: resuelve {conflicts} {}",
                        op.label(),
                        if conflicts == 1 {
                            "conflicto"
                        } else {
                            "conflictos"
                        }
                    )
                } else {
                    format!("{} en curso", op.label())
                }))
                .child(
                    button("op-abort", "Abortar", Kind::Danger, !busy, &theme).when(!busy, |d| {
                        d.on_click(cx.listener(move |p, _, w, cx| p.operation(op, false, w, cx)))
                    }),
                )
                .child(
                    button("op-continue", "Continuar", Kind::Primary, ready, &theme).when(
                        ready,
                        |d| {
                            d.on_click(cx.listener(move |p, _, w, cx| p.operation(op, true, w, cx)))
                        },
                    ),
                ),
        )
    }

    fn file_rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(s) = self.status(cx) else {
            return Vec::new();
        };
        let theme = cx.theme().clone();
        range
            .filter_map(|i| {
                Some(match self.rows.get(i)?.clone() {
                    ListRow::Section(area, n) => self.section_row(area, n, &s, &theme, cx),
                    ListRow::File(f) => self.file_row(i, s.entries.get(f)?, &theme, cx),
                    ListRow::Truncated => div()
                        .h(px(FILE_ROW))
                        .px(px(14.))
                        .text_size(px(11.))
                        .text_color(hex(theme.warning))
                        .child("Hay demasiados archivos: se muestra una parte.")
                        .into_any_element(),
                })
            })
            .collect()
    }

    fn section_row(
        &self,
        area: Area,
        n: usize,
        s: &Status,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = match area {
            Area::Conflict => "Conflictos",
            Area::Staged => "Preparados",
            Area::Unstaged => "Cambios",
            Area::Untracked => "Sin seguimiento",
        };
        let paths: Vec<String> = s.in_area(area).map(|e| e.path.clone()).collect();
        let (all, discard_paths) = (paths.clone(), paths);
        let key = area as usize;
        let diff = match area {
            Area::Staged => Some((Source::Staged(None), "Todo lo preparado")),
            Area::Unstaged => Some((Source::Unstaged(None), "Todos los cambios sin preparar")),
            _ => None,
        };
        div()
            .id(("section", key))
            .group("section")
            .w_full()
            .h(px(FILE_ROW))
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(14.))
            .pr(px(8.))
            .text_size(px(11.))
            .text_color(hex(theme.faint))
            .font_weight(gpui::FontWeight::MEDIUM)
            .child(title)
            .child(n.to_string())
            .child(div().flex_1())
            .children(diff.map(|(source, title)| {
                icon_button(
                    ("view-all", key),
                    Icon::Layers,
                    "Ver todas las diferencias",
                    theme,
                )
                .size(px(22.))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(ChangesEvent::OpenDiff {
                        source: source.clone(),
                        title: title.into(),
                        commit: None,
                    })
                }))
            }))
            .when(matches!(area, Area::Unstaged | Area::Untracked), |d| {
                let (glyph, text) = if area == Area::Untracked {
                    (Icon::Trash, "Mover todos a la papelera")
                } else {
                    (Icon::Undo, "Descartar todos")
                };
                d.child(
                    icon_button(("discard-all", key), glyph, text, theme)
                        .size(px(22.))
                        .on_click(cx.listener(move |p, _, w, cx| {
                            p.discard(area, discard_paths.clone(), w, cx)
                        })),
                )
            })
            .child(match area {
                Area::Staged => {
                    icon_button(("unstage-all", key), Icon::Minus, "Quitar todos", theme)
                        .size(px(22.))
                        .on_click(cx.listener(move |p, _, _, cx| p.unstage(all.clone(), cx)))
                }
                Area::Conflict => icon_button(
                    ("resolve-all", key),
                    Icon::Check,
                    "Marcar todos como resueltos",
                    theme,
                )
                .size(px(22.))
                .on_click(cx.listener(move |p, _, _, cx| p.stage(all.clone(), cx))),
                _ => icon_button(("stage-all", key), Icon::Plus, "Preparar todos", theme)
                    .size(px(22.))
                    .on_click(cx.listener(move |p, _, _, cx| p.stage(all.clone(), cx))),
            })
            .into_any_element()
    }

    fn file_row(&self, i: usize, e: &Entry, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let area = e.area;
        let (dir, name) = match e.path.rsplit_once('/') {
            Some((d, n)) => (d.to_string(), n.to_string()),
            None => (String::new(), e.path.clone()),
        };
        let color = match e.code {
            'A' | '?' => theme.good,
            'D' => theme.critical,
            'U' => theme.warning,
            'R' | 'C' => theme.series[1],
            _ => theme.warning,
        };
        let code = if e.code == '?' { 'N' } else { e.code };
        let (image, tint) = super::files::glyph(&name, e.path.ends_with('/'), false);
        let editable = e.code != 'D' && !e.path.ends_with('/');
        let file = e.path.clone();
        let source = match area {
            Area::Staged => Source::Staged(Some(e.path.clone())),
            Area::Untracked => Source::Untracked(e.path.clone()),
            _ => Source::Unstaged(Some(e.path.clone())),
        };
        let title: SharedString = e.path.clone().into();
        let hint: SharedString = match &e.original {
            Some(o) => format!("{o} → {}", e.path).into(),
            None => e.path.clone().into(),
        };
        let group = format!("file-{i}");
        let (p1, p2) = (vec![e.path.clone()], vec![e.path.clone()]);
        div()
            .id(("changed", i))
            .group(group.clone())
            .relative()
            .w_full()
            .h(px(FILE_ROW))
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(14.))
            .cursor_pointer()
            .hover(|s| s.bg(hex(theme.hover)))
            .text_size(px(12.))
            .tooltip(move |_, cx| tip(hint.clone(), cx))
            .child(
                div()
                    .w(px(12.))
                    .flex_none()
                    .text_size(px(11.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(hex(color))
                    .child(code.to_string()),
            )
            .child(icon(image, 14., tint.color(theme)))
            .child(
                div()
                    .ellipsis()
                    .when(e.code == 'D', |d| {
                        d.line_through().text_color(hex(theme.muted))
                    })
                    .child(label(name)),
            )
            .child(
                div()
                    .flex_1()
                    .ellipsis()
                    .text_size(px(11.))
                    .text_color(hex(theme.faint))
                    .child(label(dir)),
            )
            .child(counts(e.added.unwrap_or(0), e.removed.unwrap_or(0), theme))
            .child(
                div()
                    .absolute()
                    .right(px(8.))
                    .flex()
                    .bg(hex(theme.hover))
                    .invisible()
                    .group_hover(group, |s| s.visible())
                    .when(editable, |d| {
                        d.child(
                            icon_button(("edit", i), Icon::FileText, "Abrir en el editor", theme)
                                .on_click(cx.listener(move |p, _, _, cx| {
                                    cx.stop_propagation();
                                    let root = p.repo.read(cx).git.as_ref().map(|g| g.root());
                                    if let Some(path) = root.map(|r| r.join(&file)) {
                                        cx.emit(ChangesEvent::OpenFile(path));
                                    }
                                })),
                        )
                    })
                    .when(matches!(area, Area::Unstaged | Area::Untracked), |d| {
                        let (glyph, text) = if area == Area::Untracked {
                            (Icon::Trash, "Mover a la papelera")
                        } else {
                            (Icon::Undo, "Descartar cambios")
                        };
                        d.child(icon_button(("discard", i), glyph, text, theme).on_click(
                            cx.listener(move |p, _, w, cx| {
                                cx.stop_propagation();
                                p.discard(area, p1.clone(), w, cx)
                            }),
                        ))
                    })
                    .child(match area {
                        Area::Staged => {
                            icon_button(("unstage", i), Icon::Minus, "Quitar de preparados", theme)
                                .on_click(cx.listener(move |p, _, _, cx| {
                                    cx.stop_propagation();
                                    p.unstage(p2.clone(), cx)
                                }))
                        }
                        Area::Conflict => {
                            icon_button(("resolve", i), Icon::Check, "Marcar como resuelto", theme)
                                .on_click(cx.listener(move |p, _, _, cx| {
                                    cx.stop_propagation();
                                    p.stage(p2.clone(), cx)
                                }))
                        }
                        _ => icon_button(("stage", i), Icon::Plus, "Preparar", theme).on_click(
                            cx.listener(move |p, _, _, cx| {
                                cx.stop_propagation();
                                p.stage(p2.clone(), cx)
                            }),
                        ),
                    }),
            )
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(ChangesEvent::OpenDiff {
                    source: source.clone(),
                    title: title.clone(),
                    commit: None,
                })
            }))
            .into_any_element()
    }

    fn history_rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let repo = self.repo.read(cx);
        let (commits, graph) = (repo.commits.clone(), repo.graph.clone());
        range
            .filter_map(|i| {
                let c = commits.get(i)?.clone();
                let row = graph.get(i)?.clone();
                Some(self.commit_row(i, c, row, &theme, cx))
            })
            .collect()
    }

    fn commit_row(
        &self,
        i: usize,
        c: Commit,
        row: Row,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let width = LANE * row.width.min(MAX_LANES) as f32 + 6.0;
        let (colors, unpushed) = (theme.clone(), c.unpushed);
        let short: String = c.hash.chars().take(7).collect();
        let title: SharedString = c.subject.clone().into();
        let open = c.clone();
        div()
            .id(("commit", i))
            .w_full()
            .h(px(COMMIT_ROW))
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(px(10.))
            .pr(px(12.))
            .cursor_pointer()
            .hover(|s| s.bg(hex(theme.hover)))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        paint_graph(&row, unpushed, bounds, &colors, window)
                    },
                )
                .w(px(width))
                .h_full()
                .flex_none(),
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
                            .gap(px(6.))
                            .children(c.refs.iter().take(3).map(|r| ref_chip(r, theme)))
                            .child(
                                div()
                                    .flex_1()
                                    .ellipsis()
                                    .text_size(px(12.))
                                    .child(label(c.subject.clone())),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .text_size(px(11.))
                            .text_color(hex(theme.faint))
                            .child(div().ellipsis().child(label(format!(
                                "{} · {}",
                                c.author,
                                when(c.time)
                            ))))
                            .child(div().flex_1())
                            .when(unpushed, |d| {
                                d.child(div().text_color(hex(theme.accent)).child("sin subir"))
                            })
                            .child(
                                div()
                                    .flex_none()
                                    .font_family(Settings::get(cx).font_family.clone())
                                    .child(short),
                            ),
                    ),
            )
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(ChangesEvent::OpenDiff {
                    source: Source::Commit(open.hash.clone()),
                    title: title.clone(),
                    commit: Some(open.clone()),
                })
            }))
            .into_any_element()
    }

    fn session_rows(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let Some(s) = self.status(cx) else {
            return div().into_any_element();
        };
        match self.session_rows.get(ix).cloned() {
            Some(SessionRow::Group(g)) => self.group_row(g, &s, &theme, cx),
            Some(SessionRow::File(g, f)) => self.group_file_row(g, f, &s, &theme, cx),
            None => div().into_any_element(),
        }
    }

    fn group_row(&self, g: usize, s: &Status, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(group) = self.groups.get(g) else {
            return div().into_any_element();
        };
        let picked = self.is_picked(group);
        let (added, removed) = s
            .entries
            .iter()
            .filter(|e| group.paths.contains(&e.path))
            .fold((0, 0), |(a, r), e| {
                (a + e.added.unwrap_or(0), r + e.removed.unwrap_or(0))
            });
        let files = files_label(group.paths.len());
        let (title, meta) = match &group.owner {
            Some(o) => (
                o.label.clone(),
                format!(
                    "{} · {} · {files}",
                    o.kind.label(),
                    when(group.updated_ms / 1000)
                ),
            ),
            None => (
                "Sin sesión".to_string(),
                format!("A mano o sin registro de un agente · {files}"),
            ),
        };
        let hint: SharedString = if picked {
            "Quitar la selección".into()
        } else {
            "Elegir para hacer commit y subir solo estos cambios".into()
        };
        div()
            .w_full()
            .px(px(8.))
            .pt(px(if g == 0 { 2. } else { 8. }))
            .pb(px(2.))
            .child(
                div()
                    .id(("session-group", g))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .border_1()
                    .cursor_pointer()
                    .map(|d| {
                        if picked {
                            d.bg(alpha(theme.accent, 0.1))
                                .border_color(alpha(theme.accent, 0.45))
                        } else {
                            d.border_color(gpui::transparent_black())
                                .hover(|s| s.bg(hex(theme.hover)))
                        }
                    })
                    .tooltip(move |_, cx| tip(hint.clone(), cx))
                    .child(radio(picked, theme))
                    .child(match &group.owner {
                        Some(o) => agent_badge(o.kind, px(18.), theme).into_any_element(),
                        None => div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(18.))
                            .rounded(px(5.))
                            .bg(theme.wash(0.08))
                            .child(icon(Icon::User, 12., hex(theme.muted)))
                            .into_any_element(),
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .ellipsis()
                                    .text_size(px(12.))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(label(title)),
                            )
                            .child(
                                div()
                                    .ellipsis()
                                    .text_size(px(11.))
                                    .text_color(hex(theme.muted))
                                    .child(label(meta)),
                            ),
                    )
                    .child(counts(added, removed, theme))
                    .on_click(cx.listener(move |p, _, _, cx| p.pick(g, cx))),
            )
            .into_any_element()
    }

    fn group_file_row(
        &self,
        g: usize,
        f: usize,
        s: &Status,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some((group, path)) = self
            .groups
            .get(g)
            .and_then(|gr| Some((gr, gr.paths.get(f)?)))
        else {
            return div().into_any_element();
        };
        let entries: Vec<&Entry> = s.entries.iter().filter(|e| &e.path == path).collect();
        // Lo de disco primero: es lo que entra en el commit.
        let entry = entries
            .iter()
            .find(|e| e.area != Area::Staged)
            .or(entries.first())
            .copied();
        let picked = self.is_picked(group);
        let included = !self.left_out.contains(path);
        let (dir, name) = match path.rsplit_once('/') {
            Some((d, n)) => (d.to_string(), n.to_string()),
            None => (String::new(), path.clone()),
        };
        let code = entry.map(|e| e.code).unwrap_or('·');
        let color = match code {
            'A' | '?' => theme.good,
            'D' => theme.critical,
            'U' => theme.warning,
            'R' | 'C' => theme.series[1],
            _ => theme.warning,
        };
        let (image, tint) = super::files::glyph(&name, false, false);
        let (added, removed) = entries.iter().fold((0, 0), |(a, r), e| {
            (a + e.added.unwrap_or(0), r + e.removed.unwrap_or(0))
        });
        let source = entry.map(|e| match e.area {
            Area::Staged => Source::Staged(Some(e.path.clone())),
            Area::Untracked => Source::Untracked(e.path.clone()),
            _ => Source::Unstaged(Some(e.path.clone())),
        });
        let shared = group.shared.contains(path);
        let by_command = group.by_command.contains(path);
        let others: Vec<String> = self
            .groups
            .iter()
            .enumerate()
            .filter(|(i, other)| *i != g && other.paths.contains(path))
            .map(|(_, other)| match &other.owner {
                Some(o) => format!("«{}»", o.label),
                None => "otra sesión".into(),
            })
            .collect();
        let shared_hint: SharedString = format!("También lo cambió {}", others.join(", ")).into();
        let title: SharedString = path.clone().into();
        let toggled = path.clone();
        div()
            .id(("session-file", g * 100_000 + f))
            .w_full()
            .h(px(FILE_ROW))
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(px(if picked { 20. } else { 44. }))
            .pr(px(14.))
            .cursor_pointer()
            .hover(|s| s.bg(hex(theme.hover)))
            .text_size(px(12.))
            .when(picked && !included, |d| d.opacity(0.5))
            .when(picked, |d| {
                d.child(
                    check_box(("session-include", g * 100_000 + f), included, theme)
                        .tooltip(move |_, cx| {
                            tip(
                                if included {
                                    "Dejar fuera del commit".into()
                                } else {
                                    "Incluir en el commit".into()
                                },
                                cx,
                            )
                        })
                        .on_click(cx.listener(move |p, _, _, cx| {
                            cx.stop_propagation();
                            if !p.left_out.remove(&toggled) {
                                p.left_out.insert(toggled.clone());
                            }
                            cx.notify();
                        })),
                )
            })
            .child(
                div()
                    .w(px(12.))
                    .flex_none()
                    .text_size(px(11.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(hex(color))
                    .child(if code == '?' { 'N' } else { code }.to_string()),
            )
            .child(icon(image, 14., tint.color(theme)))
            .child(
                div()
                    .ellipsis()
                    .when(code == 'D', |d| d.line_through().text_color(hex(theme.muted)))
                    .child(label(name)),
            )
            .child(
                div()
                    .flex_1()
                    .ellipsis()
                    .text_size(px(11.))
                    .text_color(hex(theme.faint))
                    .child(label(dir)),
            )
            .when(by_command, |d| {
                d.child(
                    div()
                        .id(("session-command", g * 100_000 + f))
                        .flex_none()
                        .child(icon(Icon::Terminal, 12., hex(theme.faint)))
                        .tooltip(|_, cx| {
                            tip(
                                "No lo editó con sus herramientas: cambió mientras la sesión ejecutaba una orden".into(),
                                cx,
                            )
                        }),
                )
            })
            .when(shared, |d| {
                d.child(
                    div()
                        .id(("session-shared", g * 100_000 + f))
                        .flex_none()
                        .px(px(5.))
                        .rounded(px(4.))
                        .bg(alpha(theme.warning, 0.14))
                        .text_size(px(10.))
                        .text_color(hex(theme.warning))
                        .child("compartido")
                        .tooltip(move |_, cx| tip(shared_hint.clone(), cx)),
                )
            })
            .child(counts(added, removed, theme))
            .when_some(source, |d, source| {
                d.on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(ChangesEvent::OpenDiff {
                        source: source.clone(),
                        title: title.clone(),
                        commit: None,
                    })
                }))
            })
            .into_any_element()
    }

    fn pr_section(&self, s: &Status, cx: &mut Context<Self>) -> Option<AnyElement> {
        let repo = self.repo.read(cx);
        repo.slug.as_ref()?;
        self.github.read(cx).login_name()?;
        let theme = cx.theme().clone();
        if let Some((form, _)) = &self.pr_form {
            return Some(form.clone().into_any_element());
        }
        if let Some(pr) = repo.pull_request.clone() {
            let number = pr.number;
            return Some(pr_card(
                pr,
                &theme,
                cx.listener(move |_, _, _, cx| cx.emit(ChangesEvent::ShowPullRequest(number))),
            ));
        }
        let branch = s.head.branch.as_deref()?;
        if matches!(branch, "main" | "master") || s.head.oid.is_none() {
            return None;
        }
        Some(
            div()
                .flex_none()
                .px(px(12.))
                .pt(px(8.))
                .child(
                    button(
                        "new-pr",
                        "Crear pull request",
                        Kind::Secondary,
                        true,
                        &theme,
                    )
                    .w_full()
                    .on_click(cx.listener(|p, _, w, cx| p.open_pr_form(w, cx))),
                )
                .into_any_element(),
        )
    }

    fn account_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let github = self.github.read(cx);
        let (text, color) = match &github.auth {
            None => ("Consultando GitHub…".to_string(), theme.faint),
            Some(Auth::MissingCli) => ("GitHub CLI no está instalado".into(), theme.muted),
            Some(a) => match a.active() {
                Some(a) => (format!("@{}", a.login), theme.muted),
                None => ("Iniciar sesión en GitHub".into(), theme.accent),
            },
        };
        div()
            .id("account")
            .flex_none()
            .flex()
            .items_center()
            .gap(px(7.))
            .h(px(34.))
            .mt(px(8.))
            .px(px(14.))
            .border_t_1()
            .border_color(hex(theme.border))
            .cursor_pointer()
            .hover(|s| s.bg(hex(theme.hover)))
            .text_size(px(12.))
            .text_color(hex(color))
            .child(icon(Icon::User, 13., hex(color)))
            .child(text)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ChangesEvent::OpenGithubSettings)))
    }

    fn no_repo(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let repo = self.repo.read(cx);
        let dir = repo.dir().map(|d| short_path(&d.to_string_lossy()));
        let home = repo
            .dir()
            .is_some_and(|d| Some(d) == dirs::home_dir().as_ref());
        let base = div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .px(px(24.))
            .text_size(px(12.))
            .text_center()
            .text_color(hex(theme.muted));
        if !repo.resolved {
            return base.child("Buscando repositorio…");
        }
        base.child(icon(Icon::Branch, 24., hex(theme.faint)))
            .child(match dir {
                Some(d) => format!("«{d}» no es un repositorio de git."),
                None => "El panel activo no tiene carpeta.".into(),
            })
            // Nadie quiere un repositorio en su carpeta personal por accidente.
            .when(!home && repo.dir().is_some(), |d| {
                d.child(
                    button(
                        "init",
                        "Crear repositorio aquí",
                        Kind::Secondary,
                        true,
                        &theme,
                    )
                    .on_click(cx.listener(|p, _, _, cx| p.repo.update(cx, |r, cx| r.init(cx)))),
                )
            })
    }
}

impl Render for ChangesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.rebuild_rows(cx);
        let theme = cx.theme().clone();
        let status = self.status(cx);
        let has_repo = self.repo.read(cx).git.is_some();
        let commits = self.repo.read(cx).commits.len();
        let panel = div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .rounded(px(10.))
            .bg(hex(theme.surface))
            .border_1()
            .border_color(hex(theme.border))
            .overflow_hidden()
            .text_color(hex(theme.text))
            .child(self.header(status.as_deref(), cx));
        let Some(s) = status.filter(|_| has_repo) else {
            return panel
                .child(if has_repo {
                    div().flex_1()
                } else {
                    self.no_repo(cx)
                })
                .children(self.error_banner(cx))
                .child(self.account_bar(cx));
        };
        let empty = |text: &'static str| {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .text_color(hex(theme.faint))
                .child(text)
                .into_any_element()
        };
        let list: AnyElement = match self.tab {
            Tab::Changes if self.rows.is_empty() => empty("No hay cambios pendientes."),
            Tab::Changes => with_scrollbar(
                uniform_list("files", self.rows.len(), cx.processor(Self::file_rows))
                    .track_scroll(self.files_scroll.clone())
                    .flex_1()
                    .min_h_0(),
                "files-bar",
                &self.files_scroll,
            )
            .into_any_element(),
            Tab::Sessions if s.is_clean() => empty("No hay cambios pendientes."),
            Tab::Sessions if self.groups_for.is_none() => empty("Buscando qué cambió cada sesión…"),
            Tab::Sessions => with_scrollbar(
                list(self.sessions_list.clone(), cx.processor(Self::session_rows))
                    .flex_1()
                    .min_h_0()
                    .w_full(),
                "sessions-bar",
                &self.sessions_list,
            )
            .into_any_element(),
            Tab::History if commits == 0 => empty("Todavía no hay commits."),
            Tab::History => with_scrollbar(
                uniform_list("history", commits, cx.processor(Self::history_rows))
                    .track_scroll(self.history_scroll.clone())
                    .flex_1()
                    .min_h_0(),
                "history-bar",
                &self.history_scroll,
            )
            .into_any_element(),
        };
        panel
            .children(self.operation_banner(&s, cx))
            .child(self.composer(&s, cx))
            .children(self.error_banner(cx))
            .child(self.tabs(&s, cx))
            .child(list)
            .children(self.pr_section(&s, cx))
            .child(self.account_bar(cx))
    }
}

/// Texto y estado del botón principal en la pestaña de sesiones.
fn session_button(s: &Status, picked: Option<usize>, has_text: bool, push: bool) -> (String, bool) {
    if s.count(Area::Conflict) > 0 {
        return ("Resuelve los conflictos".into(), false);
    }
    if let Some(op) = s.operation {
        return (format!("{} en curso", op.label()), false);
    }
    match picked {
        None => ("Elige una sesión".into(), false),
        Some(0) => ("No hay archivos marcados".into(), false),
        Some(n) if push => (format!("Commit y subir · {}", files_label(n)), has_text),
        Some(n) => (format!("Commit · {}", files_label(n)), has_text),
    }
}

fn files_label(n: usize) -> String {
    if n == 1 {
        "1 archivo".into()
    } else {
        format!("{n} archivos")
    }
}

/// De qué sesión es el commit que se va a hacer.
fn picked_chip(group: &Group, theme: &Theme) -> impl IntoElement + use<> {
    let (badge, text) = match &group.owner {
        Some(o) => (
            agent_badge(o.kind, px(14.), theme).into_any_element(),
            o.label.clone(),
        ),
        None => (
            icon(Icon::User, 12., hex(theme.muted)).into_any_element(),
            "Sin sesión".to_string(),
        ),
    };
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .min_w_0()
        .text_size(px(11.))
        .text_color(hex(theme.muted))
        .child(div().flex_none().child("Solo"))
        .child(badge)
        .child(
            div()
                .ellipsis()
                .text_color(hex(theme.text))
                .child(label(text)),
        )
}

/// Botón de opción: el grupo elegido para el commit.
fn radio(on: bool, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(14.))
        .rounded_full()
        .border_1()
        .border_color(hex(if on {
            theme.accent
        } else {
            theme.border_strong
        }))
        .when(on, |d| {
            d.child(div().size(px(6.)).rounded_full().bg(hex(theme.accent)))
        })
}

/// Hay adónde subir la rama actual.
fn can_push(s: &Status) -> bool {
    !s.remotes.is_empty() && s.head.branch.is_some()
}

fn pr_card(
    pr: PullRequest,
    theme: &Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (state, color) = match (pr.state.as_str(), pr.draft) {
        ("MERGED", _) => ("fusionado", theme.series[5]),
        ("CLOSED", _) => ("cerrado", theme.critical),
        (_, true) => ("borrador", theme.muted),
        _ => ("abierto", theme.good),
    };
    let c = &pr.checks;
    let checks = [
        (c.failed, "✗", theme.critical),
        (c.pending, "●", theme.warning),
        (c.passed, "✓", theme.good),
    ];
    let hint: SharedString = format!(
        "{} → {} · comprobaciones: {} bien, {} mal, {} en curso",
        pr.title, pr.base, c.passed, c.failed, c.pending
    )
    .into();
    div()
        .id("pr")
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.))
        .mx(px(12.))
        .mt(px(8.))
        .px(px(10.))
        .h(px(34.))
        .rounded(px(8.))
        .bg(hex(theme.raised))
        .cursor_pointer()
        .hover(|s| s.bg(hex(theme.hover)))
        .text_size(px(12.))
        .tooltip(move |_, cx| tip(hint.clone(), cx))
        .child(icon(Icon::PullRequest, 14., hex(color)))
        .child(
            div()
                .flex_none()
                .text_color(hex(theme.muted))
                .child(format!("#{}", pr.number)),
        )
        .child(div().flex_1().ellipsis().child(label(pr.title.clone())))
        .child(
            div()
                .flex_none()
                .text_size(px(11.))
                .text_color(hex(color))
                .child(state),
        )
        .children(
            checks
                .into_iter()
                .filter(|c| c.0 > 0)
                .map(|(n, mark, color)| {
                    div()
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(hex(color))
                        .child(format!("{mark}{n}"))
                }),
        )
        .on_click(on_click)
        .into_any_element()
}

fn ref_chip(r: &Ref, theme: &Theme) -> impl IntoElement + use<> {
    let color = match r {
        Ref::Head(_) => theme.accent,
        Ref::Branch(_) => theme.series[1],
        Ref::Remote(_) => theme.muted,
        Ref::Tag(_) => theme.warning,
    };
    div()
        .flex_none()
        .max_w(px(110.))
        .ellipsis()
        .px(px(5.))
        .rounded(px(4.))
        .bg(alpha(color, 0.16))
        .text_size(px(10.))
        .text_color(hex(color))
        .child(label(r.name().to_string()))
}

fn paint_graph(
    row: &Row,
    unpushed: bool,
    bounds: gpui::Bounds<gpui::Pixels>,
    theme: &Theme,
    window: &mut Window,
) {
    let x = |lane: usize| bounds.left() + px(LANE * lane.min(MAX_LANES - 1) as f32 + LANE / 2.0);
    let mid = bounds.top() + bounds.size.height / 2.0;
    let color = |lane: usize| hex(theme.series[lane % theme.series.len()]);
    let mut line = |from: usize, y0: gpui::Pixels, to: usize, y1: gpui::Pixels, lane: usize| {
        let mut path = PathBuilder::stroke(px(1.5));
        path.move_to(point(x(from), y0));
        if from == to {
            path.line_to(point(x(to), y1));
        } else {
            let half = (y0 + y1) / 2.0;
            path.cubic_bezier_to(point(x(to), y1), point(x(from), half), point(x(to), half));
        }
        if let Ok(p) = path.build() {
            window.paint_path(p, color(lane));
        }
    };
    for (from, to) in &row.top {
        line(*from, bounds.top(), *to, mid, *from);
    }
    for (from, to) in &row.bottom {
        line(*from, mid, *to, bounds.bottom(), *to);
    }
    let r = px(4.);
    let center = point(x(row.lane), mid);
    let dot = gpui::Bounds::from_corners(center - point(r, r), center + point(r, r));
    // Relleno = ya subido; aro = solo está en esta máquina.
    window.paint_quad(gpui::quad(
        dot,
        r,
        if unpushed {
            hex(theme.surface)
        } else {
            color(row.lane)
        },
        px(1.5),
        if unpushed {
            hex(theme.accent)
        } else {
            color(row.lane)
        },
        Default::default(),
    ));
}
