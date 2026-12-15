//! Ventana principal: Raíz y proyectos → pestañas → paneles divididos.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Context, Entity, FocusHandle, Focusable, MouseMoveEvent, Pixels, PromptLevel,
    ScrollHandle, SharedString, Subscription, Task, Window, prelude::*, px,
};

use super::changes::{ChangesEvent, ChangesPanel};
use super::commands::{CommandsModel, Dialog, TerminalMenu};
use super::dashboard::{Dashboard, DashboardEvent, UsageEvent, UsageModel};
use super::diff_view::{DiffEvent, DiffView};
use super::editor::{EditorEvent, EditorView};
use super::files::{FilesEvent, FilesPanel, OpenHow};
use super::github_model::{GithubEvent, GithubModel};
use super::input::{InputEvent, TextInput};
use super::manual::{ManualEvent, ManualView};
use super::palette::{Command, Entry, Palette, PaletteEvent};
use super::projects::{OpenIn, ProjectMenu};
use super::pulls::{PullsEvent, PullsPanel};
use super::repo_model::{RepoEvent, RepoModel};
use super::sessions::{SessionsEvent, SessionsPanel};
use super::settings::{Section, SettingsEvent, SettingsView};
use super::updates::Updater;
use crate::actions::*;
use crate::agents::{AgentKind, AgentState, Monitor, PaneProcess};
use crate::assets::Icon;
use crate::config::{self, Config, Settings};
use crate::git::diff::Source;
use crate::git::log::Commit;
use crate::git::ops;
use crate::layout::{Axis, Direction, Divider, Node, PaneId, Preset, Rect};
use crate::limits::{self, Snapshot};
use crate::platform;
use crate::projects::{self, Projects};
use crate::session::{AgentRun, ManualState, Session, TabState, WorkspaceState};
use crate::sessions;
use crate::terminal::view::{PaneEvent, TerminalView};
use crate::theme::{ActiveTheme, THEMES, Theme};
use crate::usage::{LiveQuery, Request, RunSample, SessionKey, Sources};

/// Separación entre paneles; también es el grosor del divisor arrastrable.
pub const GAP: f32 = 6.0;
const TICK: Duration = Duration::from_millis(150);
const TICKS_PER_SCAN: usize = 7;
const PROJECT_CHECK: Duration = Duration::from_secs(4);
const LIMITS_CHECK: Duration = Duration::from_secs(3);
/// Cada cuántas lecturas se miran los registros de Codex.
const CODEX_EVERY: usize = 10;
const PR_CHECK: Duration = Duration::from_secs(60);
const AUTO_FETCH: Duration = Duration::from_secs(300);
const MIN_SIDE_WIDTH: f32 = 300.0;
/// Cuánto tienen que llevar en espera todos los agentes antes de reiniciar para
/// actualizar: algunos solo se sabe que trabajan porque escriben en pantalla.
const RESTART_QUIET_MS: i64 = 8_000;
/// Qué pasa al dejar los agentes en segundo plano (ver `keep_in_background`).
const BACKGROUND_NOTE: &str = if cfg!(target_os = "macos") {
    "En segundo plano, Larviterm oculta la ventana sin cerrar nada y el Dock avisa al \
     terminar."
} else {
    "En segundo plano, Larviterm minimiza la ventana sin cerrar nada y la barra de \
     tareas avisa al terminar."
};

pub struct Tab {
    pub id: u64,
    pub root: Node,
    pub active: PaneId,
    pub zoomed: bool,
}

/// Nombre del espacio que no es de ningún proyecto.
pub(super) const ROOT_NAME: &str = "Raíz";

/// Espacio de un proyecto, o Raíz. Hay como mucho uno de cada.
pub struct Workspace {
    pub id: u64,
    pub name: String,
    /// Proyecto al que pertenece; sin él es Raíz.
    pub project: Option<PathBuf>,
    pub tabs: Vec<Tab>,
    pub active: usize,
}

impl Workspace {
    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn panes(&self) -> Vec<PaneId> {
        self.tabs.iter().flat_map(|t| t.root.panes()).collect()
    }

    /// Pone la pestaña `moved` en el sitio de `target`, sin cambiar cuál está
    /// activa. Devuelve si cambió el orden.
    pub fn move_tab(&mut self, moved: u64, target: u64) -> bool {
        let find = |id| self.tabs.iter().position(|t| t.id == id);
        let (Some(from), Some(to)) = (find(moved), find(target)) else {
            return false;
        };
        if from == to {
            return false;
        }
        let active = self.tabs[self.active].id;
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = self.tabs.iter().position(|t| t.id == active).unwrap_or(0);
        true
    }
}

struct PaneEntry {
    view: Entity<TerminalView>,
    _subscription: Subscription,
}

struct EditorEntry {
    view: Entity<EditorView>,
    _subscription: Subscription,
}

struct ManualEntry {
    view: Entity<ManualView>,
    _subscription: Subscription,
}

pub struct Drag {
    pub divider: Divider,
    last: f32,
}

pub struct Rename {
    pub project: PathBuf,
    pub input: Entity<TextInput>,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Files,
    Changes,
    Sessions,
    PullRequests,
}

/// Vista que ocupa el área central en lugar de los paneles.
#[derive(Clone)]
pub enum Overlay {
    Stats(Entity<Dashboard>),
    Settings(Entity<SettingsView>),
    Diff(Entity<DiffView>),
}

pub struct Root {
    pub(super) focus: FocusHandle,
    pub(super) workspaces: Vec<Workspace>,
    pub(super) active: usize,
    /// Espacios visitados, el último al final: al cerrar uno se vuelve al anterior.
    visited: Vec<u64>,
    panes: HashMap<PaneId, PaneEntry>,
    /// Paneles que editan un archivo en lugar de una terminal.
    editors: HashMap<PaneId, EditorEntry>,
    /// Paneles en Modo Manual.
    manuals: HashMap<PaneId, ManualEntry>,
    pub(super) files: Entity<FilesPanel>,
    next_id: u64,
    pub(super) sidebar: bool,
    pub(super) overlay: Option<(Overlay, Subscription)>,
    pub(super) github: Entity<GithubModel>,
    pub(super) repo: Entity<RepoModel>,
    pub(super) changes: Entity<ChangesPanel>,
    pub(super) sessions: Entity<SessionsPanel>,
    pub(super) pulls: Entity<PullsPanel>,
    /// Panel abierto a la derecha.
    pub(super) side: Option<Side>,
    pub(super) side_width: f32,
    pub(super) resizing_side: bool,
    /// Commit desde el que se creará la próxima rama.
    branch_from: Option<String>,
    scans: usize,
    last_fetch: Instant,
    last_pr_check: Instant,
    pub(super) projects: Projects,
    /// Rama y existencia de cada proyecto, según el último vistazo al disco.
    pub(super) project_info: HashMap<PathBuf, projects::Info>,
    pub(super) project_menu: Option<ProjectMenu>,
    /// Menú del botón + de las pestañas: dónde se abrió.
    pub(super) new_tab_menu: Option<gpui::Point<Pixels>>,
    /// Desplazamiento de las listas de la barra lateral y del menú de comandos.
    pub(super) agents_scroll: ScrollHandle,
    pub(super) projects_scroll: ScrollHandle,
    pub(super) menu_scroll: ScrollHandle,
    pub(super) category_scroll: ScrollHandle,
    /// Carpeta del panel activo y el repositorio que la contiene.
    repository: Option<(PathBuf, PathBuf)>,
    pub(super) usage: Entity<UsageModel>,
    /// Uso del plan publicado por los agentes.
    pub(super) limits: Snapshot,
    limits_minute: i64,
    pub(super) palette: Option<(Entity<Palette>, Subscription)>,
    pub(super) rename: Option<Rename>,
    pub(super) commands: Entity<CommandsModel>,
    pub(super) terminal_menu: Option<TerminalMenu>,
    pub(super) dialog: Option<(Dialog, Subscription)>,
    pub(super) area: Bounds<Pixels>,
    pub(super) drag: Option<Drag>,
    pub(super) toast: Option<SharedString>,
    toast_generation: usize,
    pub(super) tick: usize,
    installed_agents: Vec<AgentKind>,
    badge: usize,
    /// Mientras algún agente trabaja: sin App Nap y, si se pide, sin reposo.
    /// Guarda si impide el reposo, para rehacerla cuando cambia el ajuste.
    activity: Option<(bool, platform::Activity)>,
    dirty: bool,
    quitting: bool,
    /// Al salir, instalar la actualización preparada y volver a abrir la app.
    install_on_quit: bool,
    /// Desde cuándo están en espera todos los agentes, mientras se aguarda
    /// para reiniciar.
    idle_since: Option<i64>,
    pub(super) updater: Entity<Updater>,
    window_bounds: [f32; 4],
    _tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for Root {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

pub fn session_path() -> PathBuf {
    config::data_dir().join("session.json")
}

impl Root {
    pub fn new(
        session: Session,
        usage: Entity<UsageModel>,
        notice: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let github = cx.new(GithubModel::new);
        let updater = cx.new(Updater::new);
        let repo = cx.new(|_| RepoModel::new());
        let changes = cx.new(|cx| ChangesPanel::new(repo.clone(), github.clone(), window, cx));
        let sessions = cx.new(SessionsPanel::new);
        let pulls = cx.new(|cx| PullsPanel::new(repo.clone(), github.clone(), cx));
        let files = cx.new(FilesPanel::new);
        let mut commands_notice = None;
        let commands = cx.new(|cx| {
            let (model, notice) = CommandsModel::new(cx);
            commands_notice = notice;
            model
        });
        let (projects, projects_notice) = Projects::load(config::data_dir().join("projects.json"));
        let mut root = Self {
            focus: cx.focus_handle(),
            projects,
            project_info: HashMap::new(),
            project_menu: None,
            new_tab_menu: None,
            agents_scroll: ScrollHandle::new(),
            projects_scroll: ScrollHandle::new(),
            menu_scroll: ScrollHandle::new(),
            category_scroll: ScrollHandle::new(),
            repository: None,
            github: github.clone(),
            repo: repo.clone(),
            changes: changes.clone(),
            sessions: sessions.clone(),
            pulls: pulls.clone(),
            side: match (
                session.changes_open,
                session.sessions_open,
                session.pulls_open,
            ) {
                (true, _, _) => Some(Side::Changes),
                (_, true, _) => Some(Side::Sessions),
                (_, _, true) => Some(Side::PullRequests),
                _ => session.files_open.then_some(Side::Files),
            },
            side_width: session.changes_width.unwrap_or(380.0),
            resizing_side: false,
            branch_from: None,
            scans: 0,
            last_fetch: Instant::now(),
            last_pr_check: Instant::now(),
            workspaces: Vec::new(),
            active: 0,
            visited: Vec::new(),
            panes: HashMap::new(),
            editors: HashMap::new(),
            manuals: HashMap::new(),
            files: files.clone(),
            next_id: 0,
            sidebar: session.sidebar.unwrap_or(true),
            overlay: None,
            usage: usage.clone(),
            limits: Snapshot::default(),
            limits_minute: 0,
            palette: None,
            rename: None,
            commands: commands.clone(),
            terminal_menu: None,
            dialog: None,
            area: Bounds::default(),
            drag: None,
            toast: None,
            toast_generation: 0,
            tick: 0,
            installed_agents: installed_agents(),
            badge: 0,
            activity: None,
            dirty: false,
            quitting: false,
            install_on_quit: false,
            idle_since: None,
            updater: updater.clone(),
            window_bounds: session.window.unwrap_or_default(),
            _tasks: Vec::new(),
            _subscriptions: Vec::new(),
        };
        root.restore(session, window, cx);
        if let Some(text) = notice.or(projects_notice).or(commands_notice) {
            root.show_toast(text, cx);
        }

        root._subscriptions
            .push(cx.observe(&updater, |_, _, cx| cx.notify()));
        root._subscriptions
            .push(cx.subscribe(&github, |root, _, event, cx| match event {
                GithubEvent::Notice(text) => root.show_toast(text.clone(), cx),
                GithubEvent::AccountChanged => {
                    root.repo.update(cx, |r, cx| r.refresh_pull_request(cx))
                }
            }));
        root._subscriptions
            .push(cx.subscribe(&repo, |root, _, event, cx| match event {
                RepoEvent::Notice(text) => root.show_toast(text.clone(), cx),
                RepoEvent::Switched => {
                    root.last_pr_check = Instant::now();
                    root.repo.update(cx, |r, cx| r.refresh_pull_request(cx));
                }
            }));
        root._subscriptions.push(cx.subscribe_in(
            &changes,
            window,
            |root, _, event, window, cx| root.on_changes_event(event, window, cx),
        ));
        root._subscriptions.push(cx.subscribe_in(
            &sessions,
            window,
            |root, _, event, window, cx| root.on_sessions_event(event, window, cx),
        ));
        root._subscriptions.push(
            cx.subscribe_in(&files, window, |root, _, event, window, cx| {
                root.on_files_event(event, window, cx)
            }),
        );
        root._subscriptions.push(
            cx.subscribe_in(&pulls, window, |root, _, event, window, cx| {
                root.on_pulls_event(event, window, cx)
            }),
        );
        match root.side {
            Some(Side::Sessions) => sessions.update(cx, |s, cx| s.set_active(true, cx)),
            Some(Side::Files) => files.update(cx, |f, cx| f.set_active(true, cx)),
            Some(Side::PullRequests) => {
                root.follow_repo(cx);
                pulls.update(cx, |p, cx| p.set_active(true, cx));
            }
            _ => {}
        }
        root._subscriptions
            .push(cx.observe(&usage, |_, _, cx| cx.notify()));
        root._subscriptions
            .push(cx.subscribe(&usage, |root, _, event, cx| {
                let UsageEvent::Live(live) = event;
                for (id, pane) in &root.panes {
                    let usage = live.get(id).cloned();
                    pane.view.update(cx, |v, cx| {
                        if v.usage != usage {
                            v.usage = usage;
                            cx.notify();
                        }
                    });
                }
                cx.notify();
            }));
        root._subscriptions
            .push(cx.observe_window_bounds(window, |root, window, _| {
                root.remember_bounds(window);
                root.dirty = true;
            }));
        root._subscriptions.push(cx.on_app_quit(|root, cx| {
            root.save(cx);
            // Sus procesos van en su propio grupo: no se irían con la app.
            for m in root.manuals.values() {
                m.view.update(cx, |v, _| v.shutdown());
            }
            async {}
        }));
        root.remember_bounds(window);
        // Aparte del vistazo a los procesos: un disco de red lento no debe frenarlo.
        root._tasks.push(cx.spawn(async move |this, cx| {
            while this.update(cx, |r, cx| r.refresh_projects(cx)).is_ok() {
                cx.background_executor().timer(PROJECT_CHECK).await;
            }
        }));

        root._tasks.push(cx.spawn(async move |this, cx| {
            let (dir, logs) = (limits::dir(), crate::usage::Sources::detect().codex);
            let mut codex = None;
            for round in 0.. {
                let Ok(on) =
                    this.read_with(cx, |_, cx| Settings::get(cx).config.agents.plan_limits)
                else {
                    break;
                };
                let (dir, logs) = (dir.clone(), logs.clone());
                let found = cx
                    .background_executor()
                    .spawn(async move {
                        if !on {
                            return Snapshot::default();
                        }
                        let mut s = limits::read(&dir);
                        if usize::is_multiple_of(round, CODEX_EVERY) {
                            codex = limits::read_codex(&logs);
                        }
                        s.codex = codex;
                        s
                    })
                    .await;
                codex = found.codex;
                if this.update(cx, |r, cx| r.apply_limits(found, cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(LIMITS_CHECK).await;
            }
        }));

        let monitor = Arc::new(Mutex::new(Monitor::default()));
        root._tasks.push(cx.spawn_in(window, async move |this, cx| {
            let mut count = 0usize;
            let mut last_scan = now_ms();
            loop {
                cx.background_executor().timer(TICK).await;
                count += 1;
                if this.update(cx, |r, cx| r.animate(cx)).is_err() {
                    break;
                }
                if !count.is_multiple_of(TICKS_PER_SCAN) {
                    continue;
                }
                let Ok(targets) = this.update(cx, |r, cx| r.scan_targets(cx)) else {
                    break;
                };
                let monitor = monitor.clone();
                let found = cx
                    .background_executor()
                    .spawn(async move { scan(&monitor, targets) })
                    .await;
                let now = now_ms();
                let elapsed = now - last_scan;
                last_scan = now;
                let applied = this.update_in(cx, |r, window, cx| {
                    r.apply_scan(found, elapsed, window, cx);
                    r.update_activity(cx);
                    r.restart_if_idle(window, cx);
                    if std::mem::take(&mut r.dirty) {
                        r.save(cx);
                    }
                });
                if applied.is_err() {
                    break;
                }
            }
        }));
        root
    }

    fn remember_bounds(&mut self, window: &Window) {
        if window.is_fullscreen() {
            return;
        }
        let b = window.bounds();
        self.window_bounds = [
            b.origin.x.into(),
            b.origin.y.into(),
            b.size.width.into(),
            b.size.height.into(),
        ];
    }

    pub(super) fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    // --- Sesión -----------------------------------------------------------------

    fn restore(&mut self, mut session: Session, window: &mut Window, cx: &mut Context<Self>) {
        let restore = Settings::get(cx).config.window.restore_session;
        if restore {
            session.group(|p| self.projects.get(p).is_some());
            let sources = Sources::detect();
            let mut resumed = HashSet::new();
            for w in session.workspaces {
                let id = self.id();
                let mut tabs = Vec::new();
                for t in w.tabs {
                    let mut ids = HashMap::new();
                    let root = t.root.map_panes(&mut |old| {
                        let new = match (t.files.get(&old), t.manual.get(&old)) {
                            (Some(file), _) => self.create_editor(file.clone(), false, window, cx),
                            (None, Some(m)) => {
                                self.create_manual(m.cwd.clone(), m.model.clone(), window, cx)
                            }
                            (None, None) => {
                                let pane = self.create_pane(t.cwds.get(&old).cloned(), window, cx);
                                if let Some(command) = t.agents.get(&old).and_then(|run| {
                                    let kind = AgentKind::from_id(&run.kind)?;
                                    // La misma conversación en dos paneles: solo
                                    // la retoma el primero.
                                    let session = run
                                        .session
                                        .as_deref()
                                        .filter(|s| resumed.insert((kind, s.to_string())));
                                    sessions::reopen_command(kind, session, &sources)
                                }) {
                                    self.run_in(pane, command, cx);
                                }
                                pane
                            }
                        };
                        ids.insert(old, new);
                        new
                    });
                    let active = ids
                        .get(&t.active)
                        .copied()
                        .unwrap_or_else(|| root.panes()[0]);
                    tabs.push(Tab {
                        id: self.id(),
                        root,
                        active,
                        zoomed: false,
                    });
                }
                let project = w.project.as_deref().and_then(|p| self.projects.get(p));
                self.workspaces.push(Workspace {
                    id,
                    name: project.map_or(ROOT_NAME.into(), |p| p.label()),
                    project: w.project,
                    tabs,
                    active: w.active,
                });
            }
            self.activate(session.active);
        }
        if self.workspaces.is_empty() {
            let cwd = dirs::home_dir();
            self.add_workspace(ROOT_NAME.into(), None, cwd, window, cx);
        }
        self.focus_active(window, cx);
    }

    fn snapshot(&self, cx: &App) -> Session {
        Session {
            workspaces: self
                .workspaces
                .iter()
                .map(|w| WorkspaceState {
                    name: w.name.clone(),
                    project: w.project.clone(),
                    active: w.active,
                    tabs: w
                        .tabs
                        .iter()
                        .map(|t| TabState {
                            root: t.root.clone(),
                            active: t.active,
                            cwds: t
                                .root
                                .panes()
                                .into_iter()
                                .filter_map(|p| Some((p, self.pane(p)?.read(cx).cwd()?)))
                                .collect(),
                            files: t
                                .root
                                .panes()
                                .into_iter()
                                .filter_map(|p| {
                                    Some((p, self.editor(p)?.read(cx).path().to_path_buf()))
                                })
                                .collect(),
                            manual: t
                                .root
                                .panes()
                                .into_iter()
                                .filter_map(|p| {
                                    let m = self.manual(p)?.read(cx);
                                    Some((
                                        p,
                                        ManualState {
                                            cwd: m.cwd().to_path_buf(),
                                            model: m.model().map(String::from),
                                        },
                                    ))
                                })
                                .collect(),
                            agents: t
                                .root
                                .panes()
                                .into_iter()
                                .filter_map(|p| {
                                    let view = self.pane(p)?.read(cx);
                                    let agent = view.process.agent.as_ref()?;
                                    // Solo Claude dice cuál es; de los demás se
                                    // deduce por su consumo en la carpeta.
                                    let session = agent.session_id.clone().or_else(|| {
                                        view.usage.as_ref().and_then(|u| u.session.clone())
                                    });
                                    Some((
                                        p,
                                        AgentRun {
                                            kind: agent.kind.id().into(),
                                            session,
                                        },
                                    ))
                                })
                                .collect(),
                        })
                        .collect(),
                })
                .collect(),
            active: self.active,
            sidebar: Some(self.sidebar),
            theme: None,
            font_size: None,
            changes_open: self.side == Some(Side::Changes),
            sessions_open: self.side == Some(Side::Sessions),
            files_open: self.side == Some(Side::Files),
            pulls_open: self.side == Some(Side::PullRequests),
            changes_width: Some(self.side_width),
            window: Some(self.window_bounds),
        }
    }

    fn save(&self, cx: &App) {
        // Al cerrar el último panel no hay sesión que valga la pena guardar.
        if !self.workspaces.is_empty() {
            let _ = self.snapshot(cx).save(&session_path());
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        cx.notify();
    }

    // --- Paneles -----------------------------------------------------------------

    pub(super) fn pane(&self, id: PaneId) -> Option<&Entity<TerminalView>> {
        self.panes.get(&id).map(|p| &p.view)
    }

    fn create_pane(
        &mut self,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneId {
        let id = self.id();
        let view = cx.new(|cx| TerminalView::new(id, cwd, window, cx));
        let subscription =
            cx.subscribe_in(
                &view,
                window,
                move |root, _, event, window, cx| match event {
                    PaneEvent::Focused => root.on_pane_focused(id, cx),
                    PaneEvent::Exited => root.remove_pane(id, window, cx),
                    PaneEvent::Changed => root.changed(cx),
                    PaneEvent::Menu {
                        position,
                        selection,
                        command,
                        link,
                    } => {
                        root.menu_scroll.set_offset(Default::default());
                        root.category_scroll.set_offset(Default::default());
                        root.terminal_menu = Some(TerminalMenu::new(
                            id,
                            *position,
                            selection.clone(),
                            command.clone(),
                            link.clone(),
                        ));
                        cx.notify();
                    }
                    PaneEvent::Attention(message) => {
                        if let Some(text) = message {
                            root.show_toast(text.clone(), cx);
                        }
                        cx.notify();
                    }
                },
            );
        self.panes.insert(
            id,
            PaneEntry {
                view,
                _subscription: subscription,
            },
        );
        id
    }

    pub(super) fn editor(&self, id: PaneId) -> Option<&Entity<EditorView>> {
        self.editors.get(&id).map(|e| &e.view)
    }

    fn create_editor(
        &mut self,
        path: PathBuf,
        preview: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneId {
        let id = self.id();
        self.put_editor(id, path, preview, window, cx);
        id
    }

    /// Coloca un editor en un panel; si ya había otro, lo sustituye.
    fn put_editor(
        &mut self,
        id: PaneId,
        path: PathBuf,
        preview: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.new(|cx| EditorView::new(path, preview, window, cx));
        let subscription =
            cx.subscribe_in(
                &view,
                window,
                move |root, view, event, window, cx| match event {
                    EditorEvent::Focused => root.on_pane_focused(id, cx),
                    EditorEvent::Changed => {
                        root.sync_files(cx);
                        root.changed(cx);
                    }
                    EditorEvent::Saved => {
                        root.files.update(cx, |f, cx| f.refresh(true, cx));
                        if root.side == Some(Side::Changes) {
                            root.repo.update(cx, |r, cx| r.refresh(cx));
                        }
                        let path = view.read(cx).path().to_path_buf();
                        root.apply_saved(&path, window, cx);
                    }
                    EditorEvent::Notice(text) => root.show_toast(text.clone(), cx),
                    EditorEvent::OpenExternal(path) => cx.open_with_system(path),
                    EditorEvent::ToggleDiff => {
                        let shown = Settings::get(cx).config.editor.diff;
                        root.store_config("editor.diff", !shown, window, cx);
                    }
                },
            );
        self.editors.insert(
            id,
            EditorEntry {
                view,
                _subscription: subscription,
            },
        );
    }

    pub(super) fn manual(&self, id: PaneId) -> Option<&Entity<ManualView>> {
        self.manuals.get(&id).map(|m| &m.view)
    }

    /// Un panel en Modo Manual espera que el usuario revise o conteste algo.
    pub(super) fn manual_waits(&self, id: PaneId, cx: &App) -> bool {
        self.manual(id)
            .is_some_and(|m| m.read(cx).state() == Some(AgentState::NeedsInput))
    }

    fn create_manual(
        &mut self,
        cwd: PathBuf,
        model: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneId {
        let id = self.id();
        let view = cx.new(|cx| ManualView::new(cwd, model, window, cx));
        let subscription =
            cx.subscribe_in(
                &view,
                window,
                move |root, _, event, window, cx| match event {
                    ManualEvent::Focused => root.on_pane_focused(id, cx),
                    ManualEvent::Changed => root.changed(cx),
                    ManualEvent::OpenFile(path) => {
                        root.reveal(id, window, cx);
                        root.open_file(path, OpenHow::Right, window, cx);
                    }
                },
            );
        self.manuals.insert(
            id,
            ManualEntry {
                view,
                _subscription: subscription,
            },
        );
        id
    }

    /// Suelta lo que haya en un panel: una terminal, un editor o el Modo Manual.
    fn drop_pane(&mut self, id: PaneId) {
        self.panes.remove(&id);
        self.editors.remove(&id);
        self.manuals.remove(&id);
    }

    /// Carpeta de un panel: la de su shell o la del archivo que edita.
    pub(super) fn pane_folder(&self, id: PaneId, cx: &App) -> Option<PathBuf> {
        if let Some(v) = self.pane(id) {
            return v.read(cx).cwd();
        }
        if let Some(m) = self.manual(id) {
            return Some(m.read(cx).cwd().to_path_buf());
        }
        let file = self.editor(id)?.read(cx).path().to_path_buf();
        // Una terminal junto a un archivo del proyecto empieza en el proyecto.
        self.projects
            .owner(&file)
            .map(|p| p.path.clone())
            .or_else(|| file.parent().map(Path::to_path_buf))
    }

    pub(super) fn workspace(&self) -> &Workspace {
        &self.workspaces[self.active]
    }

    fn tab_mut(&mut self) -> &mut Tab {
        let w = &mut self.workspaces[self.active];
        &mut w.tabs[w.active]
    }

    pub(super) fn active_pane(&self) -> PaneId {
        self.workspace().tab().active
    }

    fn active_view(&self) -> Option<Entity<TerminalView>> {
        if self.workspaces.is_empty() {
            return None;
        }
        self.pane(self.active_pane()).cloned()
    }

    /// Ubicación de un panel: (espacio, pestaña).
    pub(super) fn locate(&self, id: PaneId) -> Option<(usize, usize)> {
        self.workspaces.iter().enumerate().find_map(|(w, ws)| {
            let t = ws.tabs.iter().position(|t| t.root.panes().contains(&id))?;
            Some((w, t))
        })
    }

    pub(super) fn focus_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some()
            || self.rename.is_some()
            || self.overlay.is_some()
            || self.dialog.is_some()
        {
            return;
        }
        if let Some(view) = self.active_view() {
            window.focus(&view.focus_handle(cx));
        } else if let Some(view) = self.editor(self.active_pane()) {
            window.focus(&view.focus_handle(cx));
        } else if let Some(view) = self.manual(self.active_pane()) {
            window.focus(&view.focus_handle(cx));
        }
        self.sync_files(cx);
        cx.notify();
    }

    fn on_pane_focused(&mut self, id: PaneId, cx: &mut Context<Self>) {
        if let Some((w, t)) = self.locate(id) {
            self.workspaces[w].tabs[t].active = id;
        }
        cx.notify();
    }

    pub(super) fn reveal(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((w, t)) = self.locate(id) {
            self.activate(w);
            let ws = &mut self.workspaces[w];
            ws.active = t;
            let tab = &mut ws.tabs[t];
            if tab.active != id {
                tab.zoomed = false;
            }
            tab.active = id;
            self.overlay = None;
            self.focus_active(window, cx);
            self.changed(cx);
        }
    }

    fn current_cwd(&self, cx: &App) -> Option<PathBuf> {
        self.current_folder(cx).or_else(dirs::home_dir)
    }

    pub(super) fn split(
        &mut self,
        target: PaneId,
        axis: Axis,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PaneId> {
        let cwd = self.pane_folder(target, cx);
        self.split_in(target, axis, cwd, window, cx)
    }

    pub(super) fn split_in(
        &mut self,
        target: PaneId,
        axis: Axis,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PaneId> {
        let (w, t) = self.locate(target)?;
        let new = self.create_pane(cwd, window, cx);
        let tab = &mut self.workspaces[w].tabs[t];
        tab.root.split(target, axis, new);
        tab.active = new;
        tab.zoomed = false;
        self.overlay = None;
        self.focus_active(window, cx);
        self.changed(cx);
        Some(new)
    }

    /// Cierra un panel, pidiendo confirmación si hay un agente dentro.
    pub(super) fn close_pane(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor(id).is_some() {
            return self.guard_unsaved(&[id], window, cx, move |root, window, cx| {
                root.remove_pane(id, window, cx)
            });
        }
        let agent = self
            .pane(id)
            .and_then(|v| v.read(cx).process.agent.as_ref().map(|a| a.kind));
        let manual = self.manual(id).map(|m| m.read(cx));
        let question = match (agent, manual) {
            (Some(a), _) => Some((
                format!("{} sigue abierto en este panel", a.label()),
                "Al cerrarlo se termina su proceso.".to_string(),
                "Cerrar panel",
            )),
            (None, Some(m)) if m.waiting_for_you() > 0 => Some((
                "El Modo Manual tiene cambios o preguntas sin responder".to_string(),
                "Al cerrarlo se descartan y se termina la sesión.".to_string(),
                "Cerrar panel",
            )),
            (None, Some(m)) if m.busy() => Some((
                "El Modo Manual está trabajando".to_string(),
                "Al cerrarlo se termina la sesión.".to_string(),
                "Cerrar panel",
            )),
            _ => None,
        };
        self.confirm(question, window, cx, move |root, window, cx| {
            root.remove_pane(id, window, cx)
        });
    }

    fn confirm(
        &mut self,
        question: Option<(String, String, &'static str)>,
        window: &mut Window,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some((message, detail, accept)) = question else {
            action(self, window, cx);
            return;
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            &message,
            Some(&detail),
            &[accept, "Cancelar"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(0) = answer.await {
                let _ = this.update_in(cx, action);
            }
        })
        .detach();
    }

    fn remove_pane(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let Some((w, t)) = self.locate(id) else {
            return;
        };
        let tab = &mut self.workspaces[w].tabs[t];
        let neighbor = [
            Direction::Left,
            Direction::Up,
            Direction::Right,
            Direction::Down,
        ]
        .into_iter()
        .find_map(|d| tab.root.neighbor(id, d));
        let root = std::mem::replace(&mut tab.root, Node::leaf(0));
        match root.remove(id) {
            Some(root) => {
                let panes = root.panes();
                tab.root = root;
                if tab.active == id {
                    tab.active = neighbor.filter(|n| panes.contains(n)).unwrap_or(panes[0]);
                    tab.zoomed = false;
                }
                self.drop_pane(id);
            }
            None => {
                self.drop_pane(id);
                self.workspaces[w].tabs.remove(t);
                self.after_tab_removed(w, cx);
            }
        }
        if self.workspaces.is_empty() {
            return;
        }
        self.focus_active(window, cx);
        self.changed(cx);
    }

    fn after_tab_removed(&mut self, w: usize, cx: &mut Context<Self>) {
        let ws = &mut self.workspaces[w];
        if ws.tabs.is_empty() {
            self.workspaces.remove(w);
            if self.workspaces.is_empty() {
                cx.quit();
                return;
            }
            if self.active > w {
                self.active -= 1;
            } else if self.active == w {
                // Se vuelve al espacio en el que se estaba antes.
                let back = self
                    .visited
                    .iter()
                    .rev()
                    .find_map(|id| self.workspaces.iter().position(|w| w.id == *id));
                self.activate(back.unwrap_or(w.min(self.workspaces.len() - 1)));
            }
        } else {
            ws.active = ws.active.min(ws.tabs.len() - 1);
        }
    }

    // --- Espacios y pestañas ------------------------------------------------------

    /// Cambia de espacio y lo recuerda como el último visitado.
    fn activate(&mut self, index: usize) {
        self.active = index;
        if let Some(id) = self.workspaces.get(index).map(|w| w.id) {
            self.visited.retain(|v| *v != id);
            self.visited.push(id);
        }
    }

    /// Espacio de un proyecto (o Raíz, sin él), si está abierto.
    pub(super) fn space_of(&self, project: Option<&Path>) -> Option<usize> {
        self.workspaces
            .iter()
            .position(|w| w.project.as_deref() == project)
    }

    /// Índices de los espacios tal como se ven en la barra lateral.
    fn ordered_spaces(&self) -> Vec<usize> {
        let spaces: Vec<Option<&Path>> = self
            .workspaces
            .iter()
            .map(|w| w.project.as_deref())
            .collect();
        projects::sidebar_order(&spaces, self.projects.list())
    }

    fn cycle_workspace(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let order = self.ordered_spaces();
        let Some(at) = order.iter().position(|i| *i == self.active) else {
            return;
        };
        let next = (at as isize + step).rem_euclid(order.len() as isize) as usize;
        self.select_workspace(order[next], window, cx);
    }

    fn add_workspace(
        &mut self,
        name: String,
        project: Option<PathBuf>,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.create_pane(cwd, window, cx);
        let (id, tab) = (self.id(), self.id());
        self.workspaces.push(Workspace {
            id,
            name,
            project,
            tabs: vec![Tab {
                id: tab,
                root: Node::leaf(pane),
                active: pane,
                zoomed: false,
            }],
            active: 0,
        });
        self.activate(self.workspaces.len() - 1);
    }

    pub(super) fn new_workspace_in(
        &mut self,
        name: String,
        project: Option<PathBuf>,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_workspace(name, project, cwd, window, cx);
        self.overlay = None;
        self.focus_active(window, cx);
        self.changed(cx);
    }

    /// Carpeta del panel activo, si la tiene.
    pub(super) fn current_folder(&self, cx: &App) -> Option<PathBuf> {
        if self.workspaces.is_empty() {
            return None;
        }
        self.pane_folder(self.active_pane(), cx)
    }

    pub(super) fn installed_agents(&self) -> &[AgentKind] {
        &self.installed_agents
    }

    /// Ejecuta una orden en un panel recién abierto.
    pub(super) fn run_in(&mut self, id: PaneId, command: String, cx: &mut Context<Self>) {
        if let Some(view) = self.pane(id).cloned() {
            view.update(cx, |v, cx| v.run_when_ready(command, cx));
        }
    }

    /// Mira en segundo plano la rama y la existencia de cada proyecto.
    pub(super) fn refresh_projects(&mut self, cx: &mut Context<Self>) {
        let paths: Vec<PathBuf> = self
            .projects
            .list()
            .iter()
            .map(|p| p.path.clone())
            .collect();
        if paths.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let found: HashMap<PathBuf, projects::Info> = cx
                .background_executor()
                .spawn(async move {
                    paths
                        .into_iter()
                        .map(|p| {
                            let info = projects::inspect(&p);
                            (p, info)
                        })
                        .collect()
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                if r.project_info != found {
                    r.project_info = found;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn select_workspace(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if index < self.workspaces.len() {
            self.activate(index);
            self.overlay = None;
            self.focus_active(window, cx);
            self.changed(cx);
        }
    }

    pub(super) fn close_workspace(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.workspaces.get(index) else {
            return;
        };
        let (id, panes) = (ws.id, ws.panes());
        self.guard_unsaved(&panes, window, cx, move |root, window, cx| {
            root.close_saved_workspace(id, window, cx)
        });
    }

    fn close_saved_workspace(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.workspaces.iter().find(|w| w.id == id) else {
            return;
        };
        let name = ws.name.clone();
        let agents = self.agents_in(&ws.panes(), cx);
        self.confirm(
            (agents > 0).then(|| {
                (
                    format!("«{name}» tiene {}", plural_agents(agents)),
                    "Al cerrar sus pestañas se terminan sus procesos.".into(),
                    "Cerrar pestañas",
                )
            }),
            window,
            cx,
            move |root, window, cx| {
                let Some(i) = root.workspaces.iter().position(|w| w.id == id) else {
                    return;
                };
                for p in root.workspaces[i].panes() {
                    root.drop_pane(p);
                }
                root.workspaces[i].tabs.clear();
                root.after_tab_removed(i, cx);
                if !root.workspaces.is_empty() {
                    root.focus_active(window, cx);
                    root.changed(cx);
                }
            },
        );
    }

    fn agents_in(&self, panes: &[PaneId], cx: &App) -> usize {
        panes
            .iter()
            .filter(|p| {
                self.pane(**p)
                    .is_some_and(|v| v.read(cx).process.agent.is_some())
                    || self.manual(**p).is_some_and(|m| m.read(cx).busy())
            })
            .count()
    }

    /// Renombra el proyecto en el que se está.
    fn rename_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.workspace().project.clone() {
            Some(path) => self.begin_project_rename(&path, window, cx),
            None => self.show_toast("Raíz no se puede renombrar, solo los proyectos", cx),
        }
    }

    pub(super) fn begin_project_rename(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self.projects.get(path).map(|p| p.label()) else {
            return;
        };
        self.sidebar = true;
        let input = cx.new(|cx| {
            let mut i = TextInput::new("Nombre del proyecto", cx);
            i.set_text(name, cx);
            i
        });
        let focus = input.focus_handle(cx);
        window.focus(&focus);
        let subscriptions = vec![
            cx.subscribe_in(&input, window, |root, _, event, window, cx| match event {
                InputEvent::Submit { .. } => root.finish_rename(true, window, cx),
                InputEvent::Cancel => root.finish_rename(false, window, cx),
                _ => {}
            }),
            cx.on_blur(&focus, window, |root, window, cx| {
                root.finish_rename(true, window, cx)
            }),
        ];
        self.rename = Some(Rename {
            project: path.to_path_buf(),
            input,
            _subscriptions: subscriptions,
        });
        cx.notify();
    }

    fn finish_rename(&mut self, accept: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rename) = self.rename.take() else {
            return;
        };
        let text = rename.input.read(cx).text().trim().to_string();
        if accept {
            let path = rename.project;
            // Vacío: recupera el nombre de la carpeta.
            if let Err(e) = self.projects.rename(&path, &text) {
                self.show_toast(format!("No se pudo guardar la lista: {e}"), cx);
            }
            let label = self.projects.get(&path).map(|p| p.label());
            if let (Some(i), Some(label)) = (self.space_of(Some(&path)), label) {
                self.workspaces[i].name = label;
            }
        }
        self.focus_active(window, cx);
        self.changed(cx);
    }

    pub(super) fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_tab_menu = None;
        // En el espacio de un proyecto, las pestañas empiezan en su carpeta.
        let cwd = self.new_tab_folder(cx);
        self.new_tab_in(cwd, window, cx);
    }

    pub(super) fn new_tab_in(
        &mut self,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.create_pane(cwd, window, cx);
        self.insert_tab(pane, window, cx);
    }

    /// Carpeta de una pestaña nueva: la del proyecto o la del panel activo.
    fn new_tab_folder(&self, cx: &App) -> Option<PathBuf> {
        let project = self.workspace().project.clone().filter(|p| p.is_dir());
        project.or_else(|| self.current_cwd(cx))
    }

    /// Pestaña nueva que arranca con un agente.
    pub(super) fn new_agent_tab(
        &mut self,
        kind: AgentKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_tab_menu = None;
        self.new_tab(window, cx);
        self.run_in(self.active_pane(), kind.id_command().into(), cx);
    }

    /// Pestaña nueva en Modo Manual.
    pub(super) fn new_manual_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_tab_menu = None;
        let Some(cwd) = self.new_tab_folder(cx) else {
            return;
        };
        let pane = self.create_manual(cwd, None, window, cx);
        self.insert_tab(pane, window, cx);
    }

    /// Añade una pestaña con un panel ya creado, junto a la activa.
    fn insert_tab(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id();
        let ws = &mut self.workspaces[self.active];
        let at = ws.active + 1;
        ws.tabs.insert(
            at,
            Tab {
                id,
                root: Node::leaf(pane),
                active: pane,
                zoomed: false,
            },
        );
        ws.active = at;
        self.overlay = None;
        self.focus_active(window, cx);
        self.changed(cx);
    }

    /// Pasa a Raíz las pestañas de un proyecto, sin tocar lo que corre en ellas.
    pub(super) fn move_to_root(&mut self, from: usize, cx: &mut Context<Self>) {
        if self.space_of(None).is_none() {
            let ws = &mut self.workspaces[from];
            ws.project = None;
            ws.name = ROOT_NAME.into();
        } else {
            let current = self.workspace().id;
            let moved = self.workspaces.remove(from);
            let root = self.space_of(None).expect("Raíz no es la que se quitó");
            let ws = &mut self.workspaces[root];
            let offset = ws.tabs.len();
            ws.tabs.extend(moved.tabs);
            if moved.id == current {
                ws.active = offset + moved.active;
                self.activate(root);
            } else if let Some(i) = self.workspaces.iter().position(|w| w.id == current) {
                self.active = i;
            }
        }
        self.changed(cx);
    }

    /// Lleva las pestañas de Raíz que son de un proyecto a su espacio, sin tocar lo
    /// que corre en ellas.
    fn group_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.active_pane();
        let mut moved = 0;
        if let Some(from) = self.space_of(None) {
            let mut stay = Vec::new();
            let mut leave: Vec<(PathBuf, Tab)> = Vec::new();
            for tab in std::mem::take(&mut self.workspaces[from].tabs) {
                let mut owners = tab.root.panes().into_iter().map(|p| {
                    let cwd = self.pane_folder(p, cx)?;
                    Some(self.projects.owner(&cwd)?.path.clone())
                });
                // Una pestaña con paneles de varios sitios se queda donde está.
                let first = owners.next().flatten();
                let same = owners.all(|o| o == first);
                match first.filter(|_| same) {
                    Some(project) => leave.push((project, tab)),
                    None => stay.push(tab),
                }
            }
            let ws = &mut self.workspaces[from];
            ws.active = ws.active.min(stay.len().saturating_sub(1));
            ws.tabs = stay;
            for (project, tab) in leave {
                moved += 1;
                match self.space_of(Some(&project)) {
                    Some(i) => self.workspaces[i].tabs.push(tab),
                    None => {
                        let name = self.projects.get(&project).map(|p| p.label());
                        let id = self.id();
                        self.workspaces.push(Workspace {
                            id,
                            name: name.unwrap_or_default(),
                            project: Some(project),
                            tabs: vec![tab],
                            active: 0,
                        });
                    }
                }
            }
            if self.workspaces[from].tabs.is_empty() {
                self.after_tab_removed(from, cx);
            }
        }
        if moved > 0 {
            self.reveal(current, window, cx);
        }
        self.show_toast(
            match moved {
                0 => "No hay pestañas de proyectos en Raíz".to_string(),
                1 => "1 pestaña movida a su proyecto".into(),
                n => format!("{n} pestañas movidas a sus proyectos"),
            },
            cx,
        );
    }

    /// Suelta una pestaña arrastrada sobre otra del espacio activo.
    pub(super) fn move_tab(
        &mut self,
        moved: u64,
        target: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspaces[self.active].move_tab(moved, target) {
            self.changed(cx);
        }
        self.focus_active(window, cx);
    }

    pub(super) fn select_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let ws = &mut self.workspaces[self.active];
        if index < ws.tabs.len() {
            ws.active = index;
            self.overlay = None;
            self.focus_active(window, cx);
            self.changed(cx);
        }
    }

    pub(super) fn close_tab(&mut self, tab_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let panes: Vec<PaneId> = self
            .workspaces
            .iter()
            .flat_map(|w| &w.tabs)
            .find(|t| t.id == tab_id)
            .map(|t| t.root.panes())
            .unwrap_or_default();
        self.guard_unsaved(&panes.clone(), window, cx, move |root, window, cx| {
            root.close_saved_tab(tab_id, panes, window, cx)
        });
    }

    fn close_saved_tab(
        &mut self,
        tab_id: u64,
        panes: Vec<PaneId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let agents = self.agents_in(&panes, cx);
        self.confirm(
            (agents > 0).then(|| {
                (
                    format!("La pestaña tiene {}", plural_agents(agents)),
                    "Al cerrarla se terminan sus procesos.".into(),
                    "Cerrar pestaña",
                )
            }),
            window,
            cx,
            move |root, window, cx| {
                let found =
                    root.workspaces.iter().enumerate().find_map(|(w, ws)| {
                        Some((w, ws.tabs.iter().position(|t| t.id == tab_id)?))
                    });
                let Some((w, t)) = found else { return };
                for p in root.workspaces[w].tabs[t].root.panes() {
                    root.drop_pane(p);
                }
                root.workspaces[w].tabs.remove(t);
                root.after_tab_removed(w, cx);
                if !root.workspaces.is_empty() {
                    root.focus_active(window, cx);
                    root.changed(cx);
                }
            },
        );
    }

    // --- Disposición ---------------------------------------------------------------

    pub(super) fn area_rect(&self) -> Rect {
        Rect::new(
            0.0,
            0.0,
            self.area.size.width.into(),
            self.area.size.height.into(),
        )
    }

    fn apply_preset(&mut self, preset: Preset, window: &mut Window, cx: &mut Context<Self>) {
        let mut panes = self.workspace().tab().root.panes();
        while panes.len() < preset.pane_count() {
            let cwd = self.current_cwd(cx);
            let new = self.create_pane(cwd, window, cx);
            panes.push(new);
        }
        if let Some(root) = Node::from_preset(preset, &panes) {
            let tab = self.tab_mut();
            tab.root = root;
            tab.zoomed = false;
        }
        self.overlay = None;
        self.focus_active(window, cx);
        self.changed(cx);
    }

    fn focus_direction(&mut self, d: Direction, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        if let Some(next) = tab.root.neighbor(tab.active, d) {
            tab.active = next;
            tab.zoomed = false;
            self.focus_active(window, cx);
        }
    }

    fn cycle_pane(&mut self, step: i32, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        let panes = tab.root.panes();
        let i = panes.iter().position(|p| *p == tab.active).unwrap_or(0) as i32;
        tab.active = panes[(i + step).rem_euclid(panes.len() as i32) as usize];
        self.focus_active(window, cx);
    }

    fn grow(&mut self, d: Direction, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        tab.root.nudge(tab.active, d, 0.04);
        self.changed(cx);
    }

    pub(super) fn toggle_zoom(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((w, t)) = self.locate(id) {
            let tab = &mut self.workspaces[w].tabs[t];
            let same = tab.active == id;
            tab.active = id;
            tab.zoomed = !(tab.zoomed && same) && tab.root.panes().len() > 1;
            self.focus_active(window, cx);
            self.changed(cx);
        }
    }

    pub(super) fn equalize_split(&mut self, path: &[usize], cx: &mut Context<Self>) {
        self.tab_mut().root.equalize_at(path);
        self.changed(cx);
    }

    pub(super) fn begin_drag(&mut self, divider: Divider, position: gpui::Point<Pixels>) {
        let last = match divider.axis {
            Axis::Horizontal => position.x,
            Axis::Vertical => position.y,
        };
        self.drag = Some(Drag {
            divider,
            last: last.into(),
        });
    }

    pub(super) fn on_drag(
        &mut self,
        event: &MouseMoveEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.resizing_side {
            if event.pressed_button.is_none() {
                self.resizing_side = false;
                self.changed(cx);
                return;
            }
            let total = f32::from(window.viewport_size().width);
            let width = total - f32::from(event.position.x) - GAP;
            self.side_width = width.clamp(MIN_SIDE_WIDTH, (total * 0.6).max(MIN_SIDE_WIDTH));
            cx.notify();
            return;
        }
        let Some(mut drag) = self.drag.take() else {
            return;
        };
        if event.pressed_button.is_none() {
            self.changed(cx);
            return;
        }
        let area = self.area_rect();
        let now: f32 = match drag.divider.axis {
            Axis::Horizontal => event.position.x,
            Axis::Vertical => event.position.y,
        }
        .into();
        let tab = self.tab_mut();
        if let Some(extent) = tab.root.split_extent(&drag.divider.path, area, GAP)
            && extent > 0.0
        {
            let delta = (now - drag.last) / extent;
            tab.root
                .resize(&drag.divider.path, drag.divider.index, delta);
        }
        drag.last = now;
        self.drag = Some(drag);
        cx.notify();
    }

    pub(super) fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() | std::mem::take(&mut self.resizing_side) {
            self.changed(cx);
        }
    }

    // --- Agentes --------------------------------------------------------------------

    fn scan_targets(&self, cx: &App) -> Vec<ScanTarget> {
        self.panes
            .iter()
            .filter_map(|(id, p)| {
                let t = p.view.read(cx);
                let t = t.terminal()?;
                Some(ScanTarget {
                    pane: *id,
                    root: t.foreground()?,
                    activity: t.activity(),
                })
            })
            .collect()
    }

    fn apply_scan(
        &mut self,
        found: Vec<(PaneId, PaneProcess)>,
        elapsed_ms: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspaces.is_empty() {
            return;
        }
        let visible = self.visible_panes();
        let window_active = window.is_window_active();
        let (mut live, mut runs) = (Vec::new(), Vec::new());
        let mut finished: Option<(PaneId, AgentKind, AgentState)> = None;
        let mut changed = false;

        for (id, process) in found {
            let Some(view) = self.pane(id).cloned() else {
                continue;
            };
            if let Some(a) = &process.agent {
                let cwd = a
                    .cwd
                    .clone()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                if a.kind.has_usage() {
                    live.push(LiveQuery {
                        pane: id,
                        agent: a.kind.id(),
                        key: match &a.session_id {
                            Some(s) => SessionKey::Id(s.clone()),
                            None => SessionKey::Project {
                                cwd: cwd.clone(),
                                since_ms: a.started_ms,
                            },
                        },
                    });
                }
                runs.push(RunSample {
                    key: format!("{}-{}", a.pid, a.started_ms),
                    agent: a.kind.id(),
                    cwd,
                    started_ms: a.started_ms,
                    busy_delta_ms: if a.state == AgentState::Working {
                        elapsed_ms.min(5_000)
                    } else {
                        0
                    },
                });
            }
            view.update(cx, |v, cx| {
                if v.process == process {
                    return;
                }
                let was = v.process.agent.as_ref().map(|a| (a.pid, a.state));
                if let Some(a) = &process.agent
                    && was == Some((a.pid, AgentState::Working))
                    && a.state != AgentState::Working
                {
                    let watching = window_active && v.focus.is_focused(window);
                    if !watching {
                        v.attention = true;
                        if !(window_active && visible.contains(&id)) {
                            finished = Some((id, a.kind, a.state));
                        }
                    }
                }
                if process.agent.is_none() {
                    v.usage = None;
                }
                v.process = process;
                changed = true;
                cx.notify();
            });
        }

        if let Some((id, kind, state)) = finished {
            let place = self
                .locate(id)
                .map(|(w, _)| self.workspaces[w].name.clone())
                .unwrap_or_default();
            let verb = match state {
                AgentState::NeedsInput => "te necesita",
                _ => "terminó",
            };
            self.show_toast(
                format!(
                    "{} {verb} en «{place}» · {} para ir",
                    kind.label(),
                    crate::actions::label("cmd-j")
                ),
                cx,
            );
            if !window_active {
                platform::request_attention();
            }
        }
        let usage = self.usage.read(cx);
        usage.send(Request::SetLive(live));
        if !runs.is_empty() {
            usage.send(Request::Runs(runs));
        }
        self.update_badge(cx);
        self.poll_repo(window_active, cx);
        self.poll_sessions(cx);
        self.files
            .update(cx, |f, _| f.window_active = window_active);
        self.sync_files(cx);
        if changed {
            cx.notify();
        }
    }

    fn apply_limits(&mut self, found: Snapshot, cx: &mut Context<Self>) {
        // La cuenta atrás avanza por minutos.
        let minute = now_ms() / 60_000;
        let ticking = self.limits.claude.is_some() || self.limits.codex.is_some();
        if found != self.limits || (ticking && minute != self.limits_minute) {
            self.limits = found;
            self.limits_minute = minute;
            let contexts = self.limits.contexts.clone();
            self.sessions
                .update(cx, |s, cx| s.set_contexts(contexts, cx));
            cx.notify();
        }
    }

    /// Con algún agente trabajando, que el sistema no frene la app ni, con
    /// `agents.keep_awake`, duerma el equipo por inactividad. Los que esperan
    /// una respuesta no cuentan: sin el usuario no avanzan.
    fn update_activity(&mut self, cx: &App) {
        let running = self.panes.values().any(|p| {
            let v = p.view.read(cx);
            v.process
                .agent
                .as_ref()
                .is_some_and(|a| a.state == AgentState::Working)
        }) || self
            .manuals
            .values()
            .any(|m| m.view.read(cx).state() == Some(AgentState::Working));
        let wanted = running.then(|| Settings::get(cx).config.agents.keep_awake);
        if self.activity.as_ref().map(|(awake, _)| *awake) != wanted {
            // La anterior se suelta antes de pedir la nueva.
            self.activity = None;
            self.activity = wanted.map(|awake| (awake, platform::Activity::begin(awake)));
        }
    }

    /// El Dock muestra cuántos paneles esperan al usuario.
    fn update_badge(&mut self, cx: &App) {
        let count = self
            .panes
            .values()
            .filter(|p| p.view.read(cx).attention)
            .count()
            + self
                .manuals
                .keys()
                .filter(|id| self.manual_waits(**id, cx))
                .count();
        if count != self.badge {
            self.badge = count;
            platform::set_badge(count);
        }
    }

    fn visible_panes(&self) -> HashSet<PaneId> {
        if self.overlay.is_some() {
            return HashSet::new();
        }
        let tab = self.workspace().tab();
        if tab.zoomed {
            HashSet::from([tab.active])
        } else {
            tab.root.panes().into_iter().collect()
        }
    }

    /// Avanza los indicadores animados solo si hay algún agente trabajando.
    fn animate(&mut self, cx: &mut Context<Self>) {
        let working = self.panes.values().any(|p| {
            p.view
                .read(cx)
                .process
                .agent
                .as_ref()
                .is_some_and(|a| a.state == AgentState::Working)
        }) || self
            .manuals
            .values()
            .any(|m| m.view.read(cx).state() == Some(AgentState::Working));
        if working {
            self.tick = self.tick.wrapping_add(1);
            cx.notify();
        }
    }

    /// Paneles con agentes, en el orden en que aparecen en la barra lateral.
    pub(super) fn live_agents(&self, cx: &App) -> Vec<PaneId> {
        self.workspaces
            .iter()
            .flat_map(|w| w.panes())
            .filter(|p| {
                self.pane(*p)
                    .is_some_and(|v| v.read(cx).process.agent.is_some())
            })
            .collect()
    }

    /// Salta al agente que espera atención o, si no hay, al siguiente.
    fn next_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let agents = self.live_agents(cx);
        let current = self.active_pane();
        let waiting = agents.iter().copied().find(|p| {
            *p != current
                && self.pane(*p).is_some_and(|v| {
                    let v = v.read(cx);
                    let asks = |a: &crate::agents::LiveAgent| a.state == AgentState::NeedsInput;
                    v.attention || v.process.agent.as_ref().is_some_and(asks)
                })
        });
        let next = waiting.or_else(|| {
            let i = agents.iter().position(|p| *p == current);
            let start = i.map_or(0, |i| i + 1);
            agents.get(start % agents.len().max(1)).copied()
        });
        match next {
            Some(id) => self.reveal(id, window, cx),
            None => self.show_toast("No hay agentes abiertos en ningún panel", cx),
        }
    }

    fn launch_agent(&mut self, kind: AgentKind, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.active_pane();
        if let Some(id) = self.split(target, Axis::Horizontal, window, cx) {
            self.run_in(id, kind.id_command().into(), cx);
        }
    }

    // --- Paleta, estadísticas, avisos -------------------------------------------------

    fn open_palette(
        &mut self,
        placeholder: &'static str,
        entries: Vec<Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let palette = cx.new(|cx| Palette::new(placeholder, entries, window, cx));
        self.show_palette(palette, window, cx);
    }

    pub(super) fn show_palette(
        &mut self,
        palette: Entity<Palette>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&palette.focus_handle(cx));
        let subscription =
            cx.subscribe_in(&palette, window, |root, _, event, window, cx| match event {
                PaletteEvent::Dismiss => root.close_palette(window, cx),
                PaletteEvent::Run(command) => {
                    let command = command.clone();
                    root.close_palette(window, cx);
                    root.run_command(command, window, cx);
                }
            });
        self.palette = Some((palette, subscription));
        cx.notify();
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.take().is_some() {
            let focus = match &self.overlay {
                Some((Overlay::Settings(v), _)) => v.focus_handle(cx),
                Some((Overlay::Diff(v), _)) => v.focus_handle(cx),
                _ => self.focus.clone(),
            };
            window.focus(&focus);
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    fn run_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            Command::Action(a) => window.dispatch_action(a, cx),
            Command::Root => self.visit_root(window, cx),
            Command::Pane(id) => self.reveal(id, window, cx),
            Command::Insert(text) => {
                if let Some(v) = self.active_view() {
                    v.update(cx, |v, cx| v.insert_command(&text, cx));
                }
            }
            Command::LaunchAgent(kind) => self.launch_agent(kind, window, cx),
            Command::Branch(branch) if branch.current => {}
            Command::Branch(branch) => self.repo.update(cx, |r, cx| {
                let notice = format!("Ahora en «{}»", branch.name);
                r.run(
                    "Cambiando de rama…",
                    move |git| ops::switch(git, &branch),
                    move |r, _, cx| {
                        r.notice(notice, cx);
                        r.refresh_pull_request(cx);
                    },
                    cx,
                )
            }),
            Command::CreateBranch(name) => {
                let from = self.branch_from.take();
                self.repo.update(cx, |r, cx| {
                    let notice = format!("Rama «{name}» creada");
                    r.run(
                        "Creando rama…",
                        move |git| match from {
                            Some(hash) => ops::branch_at(git, &name, &hash),
                            None => ops::create_branch(git, &name),
                        },
                        move |r, _, cx| r.notice(notice, cx),
                        cx,
                    )
                })
            }
            Command::Font(family) => self.store_config("font.family", family, window, cx),
            Command::Project(path) => self.visit_project(&path, window, cx),
            Command::Saved(c) => self.use_saved(self.active_pane(), &c, false, window, cx),
        }
    }

    fn palette_entries(&self, cx: &App) -> Vec<Entry> {
        let action = |icon, label: &'static str, a: Box<dyn gpui::Action>| Entry {
            icon,
            label: label.into(),
            detail: "".into(),
            command: Command::Action(a),
            mono: false,
        };
        let mut out = vec![
            action(
                Icon::SplitRight,
                "Dividir a la derecha",
                Box::new(SplitRight),
            ),
            action(Icon::SplitDown, "Dividir hacia abajo", Box::new(SplitDown)),
            action(Icon::Plus, "Nueva pestaña", Box::new(NewTab)),
            action(
                Icon::Review,
                "Nueva pestaña en Modo Manual",
                Box::new(NewManualTab),
            ),
            action(
                Icon::Terminal,
                "Nueva terminal en Raíz",
                Box::new(NewRootTab),
            ),
            action(Icon::Folder, "Abrir un proyecto…", Box::new(OpenProject)),
            action(
                Icon::Terminal,
                "Comandos guardados…",
                Box::new(SavedCommands),
            ),
            action(
                Icon::Plus,
                "Añadir carpeta a proyectos…",
                Box::new(AddProject),
            ),
            action(
                Icon::Plus,
                "Añadir la carpeta actual a proyectos",
                Box::new(AddCurrentProject),
            ),
            action(
                Icon::Layers,
                "Repartir las pestañas en sus proyectos",
                Box::new(GroupTabs),
            ),
            action(Icon::Files, "Archivos del proyecto", Box::new(ToggleFiles)),
            action(Icon::Branch, "Panel de cambios", Box::new(ToggleChanges)),
            action(
                Icon::PullRequest,
                "Pull requests",
                Box::new(TogglePullRequests),
            ),
            action(
                Icon::History,
                "Historial de sesiones",
                Box::new(ToggleSessions),
            ),
            action(
                Icon::Chart,
                "Estadísticas de agentes",
                Box::new(ToggleStats),
            ),
            action(
                Icon::Agent,
                "Ir al agente que te espera",
                Box::new(NextAgent),
            ),
        ];
        for kind in &self.installed_agents {
            out.push(Entry {
                icon: Icon::Agent,
                label: format!("Abrir {} en un panel nuevo", kind.label()).into(),
                detail: "agente".into(),
                command: Command::LaunchAgent(*kind),
                mono: false,
            });
        }
        out.extend([
            action(
                Icon::Clock,
                "Historial de comandos",
                Box::new(CommandHistory),
            ),
            action(
                Icon::Grid,
                "Disposición: cuadrícula 2×2",
                Box::new(LayoutGrid),
            ),
            action(
                Icon::SplitRight,
                "Disposición: dos columnas",
                Box::new(LayoutColumns),
            ),
            action(
                Icon::SplitRight,
                "Disposición: tres columnas",
                Box::new(LayoutThreeColumns),
            ),
            action(
                Icon::SplitDown,
                "Disposición: dos filas",
                Box::new(LayoutRows),
            ),
            action(
                Icon::Grid,
                "Disposición: principal y pila",
                Box::new(LayoutMainStack),
            ),
            action(
                Icon::Grid,
                "Igualar tamaño de paneles",
                Box::new(EqualizePanes),
            ),
            action(
                Icon::Maximize,
                "Ampliar o restaurar panel",
                Box::new(ToggleZoom),
            ),
            action(
                Icon::Arrow,
                "Intercambiar con el panel siguiente",
                Box::new(SwapNext),
            ),
            action(Icon::Close, "Cerrar panel", Box::new(ClosePane)),
            action(Icon::Close, "Cerrar pestaña", Box::new(CloseTab)),
            action(
                Icon::Close,
                "Cerrar todas las pestañas del proyecto",
                Box::new(CloseWorkspace),
            ),
            action(Icon::Folder, "Renombrar proyecto", Box::new(RenameProject)),
            action(Icon::Search, "Buscar en el panel", Box::new(Find)),
            action(Icon::Terminal, "Limpiar panel", Box::new(ClearBuffer)),
            action(Icon::ChevronUp, "Bloque anterior", Box::new(PreviousBlock)),
            action(Icon::ChevronDown, "Bloque siguiente", Box::new(NextBlock)),
            action(
                Icon::Sidebar,
                "Mostrar u ocultar barra lateral",
                Box::new(ToggleSidebar),
            ),
            action(Icon::Settings, "Cambiar tema", Box::new(CycleTheme)),
            action(
                Icon::Settings,
                "Aumentar tamaño de letra",
                Box::new(IncreaseFont),
            ),
            action(
                Icon::Settings,
                "Reducir tamaño de letra",
                Box::new(DecreaseFont),
            ),
            action(Icon::Settings, "Configuración", Box::new(OpenSettings)),
            action(Icon::User, "Cuenta de GitHub", Box::new(GithubAccount)),
            action(Icon::Settings, "Editar config.toml", Box::new(OpenConfig)),
            action(
                Icon::Settings,
                "Recargar configuración",
                Box::new(ReloadConfig),
            ),
        ]);
        for id in self.live_agents(cx) {
            let Some(view) = self.pane(id) else { continue };
            let v = view.read(cx);
            let (Some(a), Some((w, _))) = (&v.process.agent, self.locate(id)) else {
                continue;
            };
            out.push(Entry {
                icon: Icon::Agent,
                label: format!("Ir a {} · {}", a.kind.label(), self.workspaces[w].name).into(),
                detail: format!("agente · {}", a.state.label().to_lowercase()).into(),
                command: Command::Pane(id),
                mono: false,
            });
        }
        out.push(Entry {
            icon: Icon::Terminal,
            label: format!("Ir a {ROOT_NAME}").into(),
            detail: "~".into(),
            command: Command::Root,
            mono: false,
        });
        out.extend(self.project_entries("Ir al proyecto "));
        out
    }

    /// Primero lo ejecutado aquí (el panel activo delante) y luego el historial
    /// del shell.
    fn history_entries(&self, cx: &App) -> Vec<Entry> {
        let mut seen = HashSet::new();
        let active = self.active_pane();
        let mut ids: Vec<PaneId> = self.panes.keys().copied().collect();
        ids.sort_by_key(|id| (*id != active, *id));
        let home = dirs::home_dir().unwrap_or_default();
        ids.into_iter()
            .filter_map(|id| self.pane(id))
            .flat_map(|v| v.read(cx).recent_commands())
            .chain(crate::terminal::history::load(&home))
            .filter(|c| seen.insert(c.clone()))
            .map(|c| Entry {
                icon: Icon::Clock,
                label: c.lines().collect::<Vec<_>>().join(" ↩ ").into(),
                detail: "".into(),
                command: Command::Insert(c),
                mono: true,
            })
            .collect()
    }

    fn set_overlay(
        &mut self,
        overlay: Overlay,
        subscription: Subscription,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = match &overlay {
            Overlay::Stats(_) => self.focus.clone(),
            Overlay::Settings(v) => v.focus_handle(cx),
            Overlay::Diff(v) => v.focus_handle(cx),
        };
        self.overlay = Some((overlay, subscription));
        window.focus(&focus);
        cx.notify();
    }

    pub(super) fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay.take().is_some() {
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    pub(super) fn stats_open(&self) -> bool {
        matches!(self.overlay, Some((Overlay::Stats(_), _)))
    }

    pub(super) fn settings_open(&self) -> bool {
        matches!(self.overlay, Some((Overlay::Settings(_), _)))
    }

    pub(super) fn toggle_stats(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.stats_open() {
            return self.close_overlay(window, cx);
        }
        let usage = self.usage.clone();
        usage.read(cx).send(Request::Refresh);
        let installed = self.installed_agents.clone();
        let view = cx.new(|cx| Dashboard::new(usage, installed, cx));
        let subscription = cx.subscribe_in(
            &view,
            window,
            |root, _, DashboardEvent::Close, window, cx| root.close_overlay(window, cx),
        );
        self.set_overlay(Overlay::Stats(view), subscription, window, cx);
    }

    pub(super) fn open_settings(
        &mut self,
        section: Option<Section>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((Overlay::Settings(view), _)) = &self.overlay {
            match section {
                Some(s) => view.clone().update(cx, |v, cx| v.show(s, cx)),
                // Repetir ⌘, la cierra.
                None => self.close_overlay(window, cx),
            }
            return;
        }
        let (github, installed) = (self.github.clone(), self.installed_agents.clone());
        let section = section.unwrap_or(Section::General);
        let (commands, updater) = (self.commands.clone(), self.updater.clone());
        let view =
            cx.new(|cx| SettingsView::new(section, github, installed, commands, updater, cx));
        let subscription =
            cx.subscribe_in(&view, window, |root, _, event, window, cx| match event {
                SettingsEvent::Close => root.close_overlay(window, cx),
                SettingsEvent::Changed => root.reload_config(false, window, cx),
                SettingsEvent::PickFont => root.pick_font(window, cx),
                SettingsEvent::EditFile(path) => root.edit_settings_file(path.clone(), window, cx),
                SettingsEvent::RevealFolder(path) => cx.open_with_system(path),
                SettingsEvent::Notice(text) => root.show_toast(text.clone(), cx),
                SettingsEvent::RestartToUpdate => root.quit(true, window, cx),
                SettingsEvent::RestartNow => root.restart_now(window, cx),
                SettingsEvent::CancelRestart => root.cancel_restart(cx),
                SettingsEvent::Suggest(command) => {
                    root.close_overlay(window, cx);
                    if let Some(v) = root.active_view() {
                        v.update(cx, |v, cx| v.insert_command(command, cx));
                    }
                }
            });
        self.set_overlay(Overlay::Settings(view), subscription, window, cx);
    }

    fn pick_font(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = Settings::get(cx).font_family.clone();
        let mut fonts = cx.text_system().all_font_names();
        fonts.sort();
        fonts.dedup();
        let entries = fonts
            .into_iter()
            .filter(|f| is_monospace(f, cx))
            .map(|f| Entry {
                icon: if f == current {
                    Icon::Check
                } else {
                    Icon::Terminal
                },
                label: f.clone().into(),
                detail: "".into(),
                command: Command::Font(f),
                mono: false,
            })
            .collect();
        let palette = cx.new(|cx| Palette::new("Elige una fuente…", entries, window, cx));
        self.show_palette(palette, window, cx);
    }

    // --- Cambios (git) ------------------------------------------------------------------

    pub(super) fn toggle_side(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        let next = (self.side != Some(side)).then_some(side);
        self.show_side(next, window, cx);
    }

    pub(super) fn show_side(
        &mut self,
        side: Option<Side>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.side = side;
        self.sessions
            .update(cx, |s, cx| s.set_active(side == Some(Side::Sessions), cx));
        self.files
            .update(cx, |f, cx| f.set_active(side == Some(Side::Files), cx));
        if side == Some(Side::PullRequests) {
            // Primero el repositorio: la sección muestra el del panel activo.
            self.follow_repo(cx);
        }
        self.pulls.update(cx, |p, cx| {
            p.set_active(side == Some(Side::PullRequests), cx)
        });
        match side {
            Some(Side::Files) => {
                self.sync_files(cx);
                self.files.update(cx, |f, cx| f.focus_search(window, cx));
            }
            Some(Side::Changes) => {
                self.focus_active(window, cx);
                self.follow_repo(cx);
                self.repo.update(cx, |r, cx| {
                    r.refresh(cx);
                    r.refresh_pull_request(cx);
                });
            }
            Some(Side::Sessions) => {
                self.poll_sessions(cx);
                self.sessions.update(cx, |s, cx| s.focus_search(window, cx));
            }
            Some(Side::PullRequests) => {
                self.repo.update(cx, |r, cx| {
                    r.refresh(cx);
                    r.refresh_pull_request(cx);
                });
                self.pulls.update(cx, |p, cx| p.focus_search(window, cx));
            }
            None => self.focus_active(window, cx),
        }
        self.changed(cx);
    }

    /// El panel de cambios muestra el repositorio del panel activo.
    fn follow_repo(&mut self, cx: &mut Context<Self>) {
        let dir = self.current_folder(cx);
        self.repo.update(cx, |r, cx| r.set_dir(dir, cx));
        let agents = self.agents_here(cx);
        self.pulls
            .update(cx, |p, cx| p.set_live_agents(agents.clone(), cx));
        self.changes
            .update(cx, |c, cx| c.set_live_agents(agents, cx));
    }

    /// Agentes de la sesión del panel de cambios: los del proyecto y los que estén
    /// en el repositorio, con el del panel activo primero.
    fn agents_here(&self, cx: &App) -> Vec<AgentKind> {
        if self.workspaces.is_empty() {
            return Vec::new();
        }
        let active = self.active_pane();
        let project = self.workspace().project.is_some();
        let here = self.workspace().panes();
        let repo = self.repo.read(cx).git.as_ref().map(|g| g.root());
        let mut panes = self.live_agents(cx);
        panes.sort_by_key(|id| *id != active);
        let mut kinds = Vec::new();
        for id in panes {
            let Some(view) = self.pane(id).map(|v| v.read(cx)) else {
                continue;
            };
            let Some(agent) = &view.process.agent else {
                continue;
            };
            let inside = match (&agent.cwd, repo) {
                (Some(cwd), Some(root)) => cwd.starts_with(root),
                _ => false,
            };
            let counts = id == active || inside || (project && here.contains(&id));
            if counts && !kinds.contains(&agent.kind) {
                kinds.push(agent.kind);
            }
        }
        kinds
    }

    fn poll_repo(&mut self, window_active: bool, cx: &mut Context<Self>) {
        if !matches!(self.side, Some(Side::Changes | Side::PullRequests)) {
            return;
        }
        self.follow_repo(cx);
        if !window_active {
            return;
        }
        self.scans += 1;
        if self.scans.is_multiple_of(2) {
            self.repo.update(cx, |r, cx| r.refresh(cx));
        }
        if self.side == Some(Side::Changes) {
            self.changes.update(cx, |c, cx| c.poll(cx));
        }
        if self.last_pr_check.elapsed() > PR_CHECK {
            self.last_pr_check = Instant::now();
            self.repo.update(cx, |r, cx| r.refresh_pull_request(cx));
            self.pulls.update(cx, |p, cx| p.poll(cx));
        }
        if Settings::get(cx).config.git.auto_fetch && self.last_fetch.elapsed() > AUTO_FETCH {
            self.last_fetch = Instant::now();
            self.repo.update(cx, |r, cx| {
                let has_remote = r.status.as_ref().is_some_and(|s| !s.remotes.is_empty());
                if has_remote {
                    r.run("Consultando remoto…", ops::fetch, |_, _, _| {}, cx);
                }
            });
        }
    }

    fn on_changes_event(
        &mut self,
        event: &ChangesEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ChangesEvent::Close => self.show_side(None, window, cx),
            ChangesEvent::OpenFile(path) => self.open_file(path, OpenHow::Pinned, window, cx),
            ChangesEvent::PickBranch => self.pick_branch(window, cx),
            ChangesEvent::NewBranch => self.new_branch(None, window, cx),
            ChangesEvent::OpenGithubSettings => {
                self.open_settings(Some(Section::Github), window, cx)
            }
            ChangesEvent::OpenDiff {
                source,
                title,
                commit,
            } => self.open_diff(source.clone(), title.clone(), commit.clone(), window, cx),
            ChangesEvent::ShowPullRequest(number) => {
                self.show_side(Some(Side::PullRequests), window, cx);
                self.pulls.update(cx, |p, cx| p.reveal(*number, cx));
            }
        }
    }

    fn open_diff(
        &mut self,
        source: Source,
        title: SharedString,
        commit: Option<Commit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(git) = self.repo.read(cx).git.clone() else {
            return;
        };
        let repo = self.repo.clone();
        let view = cx.new(|cx| DiffView::new(repo, git, source, title, commit, cx));
        let subscription =
            cx.subscribe_in(&view, window, |root, _, event, window, cx| match event {
                DiffEvent::Close => root.close_overlay(window, cx),
                DiffEvent::BranchFrom(hash) => root.new_branch(Some(hash.clone()), window, cx),
                DiffEvent::Notice(text) => root.show_toast(text.clone(), cx),
            });
        self.set_overlay(Overlay::Diff(view), subscription, window, cx);
    }

    // --- Pull requests ------------------------------------------------------------------

    fn on_pulls_event(&mut self, event: &PullsEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            PullsEvent::Close => self.show_side(None, window, cx),
            PullsEvent::Blur => self.focus_active(window, cx),
            PullsEvent::Notice(text) => self.show_toast(text.clone(), cx),
            PullsEvent::OpenGithubSettings => self.open_settings(Some(Section::Github), window, cx),
            PullsEvent::OpenDiff { number, title } => self.open_diff(
                Source::PullRequest(*number),
                title.clone(),
                None,
                window,
                cx,
            ),
        }
    }

    // --- Historial de sesiones ----------------------------------------------------------

    /// Proyecto en el que se está trabajando: el del espacio, el que contiene a
    /// la carpeta actual, su repositorio o la propia carpeta.
    fn project_folder(&mut self, cx: &App) -> Option<PathBuf> {
        if let Some(p) = self.workspaces.get(self.active)?.project.clone() {
            return Some(p);
        }
        let dir = self.current_folder(cx)?;
        if let Some(p) = self.projects.owner(&dir) {
            return Some(p.path.clone());
        }
        // El disco solo se mira al cambiar de carpeta.
        if let Some((known, root)) = &self.repository
            && *known == dir
        {
            return Some(root.clone());
        }
        let root = projects::repository(&dir).unwrap_or_else(|| dir.clone());
        self.repository = Some((dir, root.clone()));
        Some(root)
    }

    // --- Archivos ---------------------------------------------------------------------

    /// Mantiene al día el panel de archivos: su carpeta y lo que se edita.
    fn sync_files(&mut self, cx: &mut Context<Self>) {
        if self.side != Some(Side::Files) || self.workspaces.is_empty() {
            return;
        }
        let root = self.project_folder(cx);
        let current = self
            .editor(self.active_pane())
            .map(|e| e.read(cx).path().to_path_buf());
        let unsaved = self
            .editors
            .values()
            .map(|e| e.view.read(cx))
            .filter(|v| v.is_dirty())
            .map(|v| v.path().to_path_buf())
            .collect();
        self.files.update(cx, |f, cx| {
            f.set_root(root, cx);
            f.set_current(current, unsaved, cx);
        });
    }

    fn on_files_event(&mut self, event: &FilesEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            FilesEvent::Close => self.show_side(None, window, cx),
            FilesEvent::Blur => self.focus_active(window, cx),
            FilesEvent::Notice(text) => self.show_toast(text.clone(), cx),
            FilesEvent::OpenTerminal(dir) => {
                self.open_project(dir, OpenIn::Tab, window, cx);
            }
            FilesEvent::Open(path, how) => self.open_file(path, *how, window, cx),
            FilesEvent::Renamed(from, to) => {
                for e in self.editors.values() {
                    e.view.update(cx, |v, cx| {
                        if let Ok(rest) = v.path().strip_prefix(from) {
                            let path = if rest.as_os_str().is_empty() {
                                to.clone()
                            } else {
                                to.join(rest)
                            };
                            v.set_path(path, cx);
                        }
                    });
                }
                self.sync_files(cx);
            }
        }
    }

    pub(super) fn open_file(
        &mut self,
        path: &Path,
        how: OpenHow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if how == OpenHow::Neovim {
            let folder = path.parent().unwrap_or(path).to_path_buf();
            let folder = self.project_folder(cx).unwrap_or(folder);
            self.new_tab_in(Some(folder), window, cx);
            let command = format!(
                "nvim {}",
                crate::terminal::view::shell_escape(&path.to_string_lossy())
            );
            self.run_in(self.active_pane(), command, cx);
            return;
        }
        // Un archivo abierto dos veces en el espacio daría dos versiones.
        let here = self.workspace().panes();
        let open = here
            .iter()
            .copied()
            .find(|id| self.editor(*id).is_some_and(|e| e.read(cx).path() == path));
        if let Some(id) = open {
            if how != OpenHow::Preview
                && let Some(e) = self.editor(id).cloned()
            {
                e.update(cx, |e, _| e.preview = false);
            }
            return self.reveal(id, window, cx);
        }
        let preview = how == OpenHow::Preview;
        if how == OpenHow::Right {
            let target = self.active_pane();
            let Some((w, t)) = self.locate(target) else {
                return;
            };
            let id = self.create_editor(path.to_path_buf(), false, window, cx);
            let tab = &mut self.workspaces[w].tabs[t];
            tab.root.split(target, Axis::Horizontal, id);
            tab.active = id;
            tab.zoomed = false;
            return self.reveal(id, window, cx);
        }
        let reuse = here.iter().copied().find(|id| {
            self.editor(*id)
                .is_some_and(|e| e.read(cx).preview && !e.read(cx).is_dirty())
        });
        if let Some(id) = reuse {
            self.put_editor(id, path.to_path_buf(), preview, window, cx);
            return self.reveal(id, window, cx);
        }
        let id = self.create_editor(path.to_path_buf(), preview, window, cx);
        self.insert_tab(id, window, cx);
    }

    /// Abre config.toml o commands.toml en el editor de Larviterm, por encima
    /// de la configuración si estaba abierta. Se aplican al guardarlos.
    fn edit_settings_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlay(window, cx);
        self.open_file(&path, OpenHow::Pinned, window, cx);
    }

    /// Aplica la configuración o los comandos guardados desde el editor.
    fn apply_saved(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if path == Config::path() {
            self.reload_config(true, window, cx);
        } else if path == crate::commands::path() {
            let notice = self.commands.update(cx, |m, cx| {
                cx.notify();
                m.library.reload()
            });
            self.show_toast(
                notice.unwrap_or_else(|| "Comandos guardados aplicados".into()),
                cx,
            );
        }
    }

    /// ⌘S con el editor activo, aunque el teclado esté en otro panel lateral.
    fn save_active(&mut self, cx: &mut Context<Self>) {
        if let Some(e) = self.editor(self.active_pane()).cloned() {
            e.update(cx, |e, cx| e.save(cx));
        }
    }

    /// Pregunta qué hacer con los archivos sin guardar antes de cerrarlos.
    fn guard_unsaved(
        &mut self,
        panes: &[PaneId],
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let unsaved: Vec<Entity<EditorView>> = panes
            .iter()
            .filter_map(|id| self.editor(*id).cloned())
            .filter(|e| e.read(cx).is_dirty())
            .collect();
        let message = match unsaved.as_slice() {
            [] => return then(self, window, cx),
            [one] => format!("«{}» tiene cambios sin guardar", one.read(cx).name()),
            many => format!("{} archivos tienen cambios sin guardar", many.len()),
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            &message,
            Some("Si no los guardas, se perderán."),
            &["Guardar", "No guardar", "Cancelar"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let choice = answer.await;
            let _ = this.update_in(cx, |root, window, cx| {
                let go = match choice {
                    // Si uno no se puede guardar, no se cierra nada.
                    Ok(0) => unsaved.iter().all(|e| e.update(cx, |e, cx| e.save(cx))),
                    Ok(1) => true,
                    _ => false,
                };
                if go {
                    then(root, window, cx);
                }
            });
        })
        .detach();
    }

    /// Mantiene al día la carpeta actual y las sesiones abiertas del panel.
    fn poll_sessions(&mut self, cx: &mut Context<Self>) {
        if self.side != Some(Side::Sessions) {
            return;
        }
        let here = self
            .project_folder(cx)
            // Casi todo cuelga de la carpeta personal: no sirve de filtro.
            .filter(|d| Some(d) != dirs::home_dir().as_ref());
        let live = self
            .panes
            .iter()
            .filter_map(|(id, p)| {
                let agent = p.view.read(cx).process.agent.as_ref()?;
                let session = agent.session_id.as_ref()?;
                Some((format!("{}:{session}", agent.kind.id()), (*id, agent.state)))
            })
            .collect();
        self.sessions.update(cx, |s, cx| {
            s.set_here(here, cx);
            s.set_live(live, cx);
        });
    }

    fn on_sessions_event(
        &mut self,
        event: &SessionsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SessionsEvent::Close => self.show_side(None, window, cx),
            SessionsEvent::Blur => self.focus_active(window, cx),
            SessionsEvent::Reveal(pane) => self.reveal(*pane, window, cx),
            SessionsEvent::Notice(text) => self.show_toast(text.clone(), cx),
            SessionsEvent::OpenFolder(path) => {
                self.open_project(path, OpenIn::Tab, window, cx);
            }
            SessionsEvent::EnableIndex => {
                self.store_config("agents.index_sessions", true, window, cx)
            }
            SessionsEvent::Resume {
                kind,
                session,
                place,
                fork,
            } => {
                let Some(command) = sessions::resume_command(*kind, &session.id, *fork) else {
                    self.show_toast("Esta sesión no se puede reanudar", cx);
                    return;
                };
                // Cada agente busca la sesión a partir de su carpeta.
                if let Some(id) = self.open_project(&session.cwd, *place, window, cx) {
                    self.run_in(id, command, cx);
                }
            }
        }
    }

    fn pick_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(git) = self.repo.read(cx).git.clone() else {
            return;
        };
        self.branch_from = None;
        cx.spawn_in(window, async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { ops::branches(&git) })
                .await;
            let _ = this.update_in(cx, |root, window, cx| {
                let entries = found
                    .unwrap_or_default()
                    .into_iter()
                    .map(|b| Entry {
                        icon: if b.current { Icon::Check } else { Icon::Branch },
                        label: b.name.clone().into(),
                        detail: if b.current {
                            "actual".into()
                        } else if b.remote {
                            "remota".into()
                        } else {
                            "".into()
                        },
                        command: Command::Branch(b),
                        mono: false,
                    })
                    .collect();
                let palette = cx.new(|cx| {
                    Palette::new(
                        "Cambia de rama o escribe un nombre nuevo…",
                        entries,
                        window,
                        cx,
                    )
                    .with_create(create_branch_entry)
                });
                root.show_palette(palette, window, cx);
            });
        })
        .detach();
    }

    fn new_branch(&mut self, from: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.branch_from = from;
        let palette = cx.new(|cx| {
            Palette::new("Nombre de la rama nueva…", Vec::new(), window, cx)
                .with_create(create_branch_entry)
        });
        self.show_palette(palette, window, cx);
    }

    pub(super) fn show_toast(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.toast = Some(text.into());
        self.toast_generation += 1;
        let generation = self.toast_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let _ = this.update(cx, |r, cx| {
                if r.toast_generation == generation {
                    r.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    // --- Configuración ------------------------------------------------------------------

    fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        cx.set_global(theme);
        for p in self.panes.values() {
            p.view.update(cx, |v, cx| v.apply_settings(cx));
        }
        cx.refresh_windows();
    }

    /// Guarda un valor en config.toml y lo aplica.
    fn store_config(
        &mut self,
        key: &str,
        value: impl Into<toml_edit::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match Config::store(key, value) {
            Ok(()) => self.reload_config(false, window, cx),
            Err(e) => self.show_toast(e, cx),
        }
    }

    fn cycle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let i = THEMES
            .iter()
            .position(|t| t.id == cx.theme().id)
            .unwrap_or(0);
        let theme = &THEMES[(i + 1) % THEMES.len()];
        self.show_toast(format!("Tema: {}", theme.name), cx);
        self.store_config("theme", theme.id, window, cx);
    }

    fn set_font_size(&mut self, size: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.store_config("font.size", size.clamp(7.0, 48.0) as f64, window, cx);
    }

    fn reload_config(&mut self, announce: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (config, error) = Config::load();
        if let Some(e) = error {
            self.show_toast(format!("No se aplicó la configuración. {e}"), cx);
            return;
        }
        let fonts = cx.text_system().all_font_names();
        apply_background(&config, window);
        self.usage
            .read(cx)
            .send(Request::SetPrices(config.prices()));
        let theme = Theme::by_id(&config.theme);
        cx.update_global::<Settings, _>(|s, _| {
            s.font_family = Settings::resolve_font(&config.font.family, &fonts);
            s.font_size = config.font.size;
            s.config = config;
        });
        let index = Settings::get(cx).config.agents.index_sessions;
        self.sessions.update(cx, |s, cx| s.set_enabled(index, cx));
        self.set_theme(theme, cx);
        if announce {
            self.show_toast("Configuración recargada", cx);
        }
        self.changed(cx);
    }

    fn request_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quit(false, window, cx);
    }

    /// Sale con las mismas preguntas de siempre (agentes trabajando, cambios sin
    /// guardar). Con `update`, antes instala la versión preparada.
    fn quit(&mut self, update: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.install_on_quit = update;
        let working = self.working_agents(cx);
        if working == 0 {
            return self.quit_unsaved(window, cx);
        }
        // Los agentes van primero: si siguen en segundo plano, no se cierra nada
        // y no hace falta preguntar por los archivos sin guardar.
        let title = format!("Hay {} trabajando", plural_agents(working));
        let resume = Settings::get(cx).config.window.restore_session;
        if update {
            let detail = if resume {
                "Larviterm puede esperar a que terminen y reiniciarse solo. Si reinicias \
                 ahora, se interrumpe lo que están haciendo. En los dos casos, al volver \
                 cada uno retoma su conversación."
            } else {
                "Larviterm puede esperar a que terminen y reiniciarse solo. Si reinicias \
                 ahora, se terminan sus procesos."
            };
            let answer = window.prompt(
                PromptLevel::Warning,
                &title,
                Some(detail),
                &["Reiniciar al terminar", "Reiniciar ahora", "Cancelar"],
                cx,
            );
            cx.spawn_in(window, async move |this, cx| {
                let answer = answer.await;
                let _ = this.update_in(cx, |root, window, cx| match answer {
                    Ok(0) => root.wait_for_agents(cx),
                    Ok(1) => root.quit_unsaved(window, cx),
                    _ => root.install_on_quit = false,
                });
            })
            .detach();
            return;
        }
        let detail = format!(
            "{BACKGROUND_NOTE} Si sales, lo que está en curso se interrumpe{}",
            if resume {
                "; cuando vuelvas a abrir Larviterm, se retoma cada conversación."
            } else {
                " y se terminan los procesos de los agentes."
            }
        );
        let answer = window.prompt(
            PromptLevel::Warning,
            &title,
            Some(&detail),
            &["Seguir en segundo plano", "Salir", "Cancelar"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |root, window, cx| match answer {
                Ok(0) => root.keep_in_background(window, cx),
                Ok(1) => root.quit_unsaved(window, cx),
                _ => {}
            });
        })
        .detach();
    }

    /// Sale después de preguntar por los archivos sin guardar.
    fn quit_unsaved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editors: Vec<PaneId> = self.editors.keys().copied().collect();
        self.guard_unsaved(&editors, window, cx, |root, _, cx| root.finish_quit(cx));
    }

    /// Quita la ventana de la vista sin cerrar nada: los agentes siguen y avisan
    /// al terminar, como con la ventana en segundo plano.
    fn keep_in_background(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // En Windows, GPUI no sabe ocultar la app.
        if cfg!(target_os = "macos") {
            cx.hide();
        } else {
            window.minimize_window();
        }
    }

    /// Agentes y paneles en Modo Manual que trabajan o esperan una respuesta.
    fn working_agents(&self, cx: &App) -> usize {
        self.panes
            .values()
            .filter(|p| {
                let v = p.view.read(cx);
                v.process
                    .agent
                    .as_ref()
                    .is_some_and(|a| a.state != AgentState::Idle)
            })
            .count()
            + self
                .manuals
                .values()
                .filter(|m| m.view.read(cx).busy())
                .count()
    }

    fn finish_quit(&mut self, cx: &mut Context<Self>) {
        self.updater.update(cx, |u, cx| u.set_waiting(false, cx));
        if self.install_on_quit
            && let Err(e) = self.updater.read(cx).apply()
        {
            self.install_on_quit = false;
            self.show_toast(format!("No se pudo actualizar. {e}"), cx);
            return;
        }
        self.quitting = true;
        self.save(cx);
        cx.quit();
    }

    // --- Reiniciar al terminar los agentes ------------------------------------------

    fn wait_for_agents(&mut self, cx: &mut Context<Self>) {
        self.idle_since = None;
        self.updater.update(cx, |u, cx| u.set_waiting(true, cx));
        self.show_toast("Larviterm se reiniciará cuando terminen los agentes", cx);
    }

    fn cancel_restart(&mut self, cx: &mut Context<Self>) {
        self.install_on_quit = false;
        self.updater.update(cx, |u, cx| u.set_waiting(false, cx));
        self.show_toast("Ya no se reiniciará al terminar los agentes", cx);
    }

    /// Reinicia sin esperar a los agentes, pero sin perder cambios sin guardar.
    fn restart_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.install_on_quit = true;
        let editors: Vec<PaneId> = self.editors.keys().copied().collect();
        self.guard_unsaved(&editors, window, cx, |root, _, cx| root.finish_quit(cx));
    }

    /// Con un reinicio pendiente, lo hace cuando todos los agentes llevan un
    /// rato en espera.
    fn restart_if_idle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.updater.read(cx).waiting {
            return;
        }
        if self.working_agents(cx) > 0 {
            self.idle_since = None;
            return;
        }
        let now = now_ms();
        if now - *self.idle_since.get_or_insert(now) < RESTART_QUIET_MS {
            return;
        }
        self.idle_since = None;
        self.updater.update(cx, |u, cx| u.set_waiting(false, cx));
        // Las mismas preguntas que al salir: puede haber cambios sin guardar.
        self.quit(true, window, cx);
    }

    /// `false` si el cierre de la ventana debe esperar una confirmación.
    pub fn should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.quitting {
            self.request_quit(window, cx);
        }
        self.quitting
    }

    /// Registra los manejadores de acciones sobre el elemento raíz.
    pub(super) fn with_actions(&self, el: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        use Direction::*;
        macro_rules! on {
            ($el:expr, $($action:ident => |$r:ident, $w:ident, $c:ident| $body:expr;)*) => {
                $el$(.on_action(cx.listener(|$r, _: &$action, $w, $c| { let _ = (&$r, &$w, &$c); $body; })))*
            };
        }
        on!(el,
            Quit => |r, w, cx| r.request_quit(w, cx);
            OpenConfig => |r, w, cx| match Config::ensure_file() {
                Ok(path) => r.edit_settings_file(path, w, cx),
                Err(e) => r.show_toast(format!("No se pudo crear la configuración: {e}"), cx),
            };
            ReloadConfig => |r, w, cx| r.reload_config(true, w, cx);
            OpenSettings => |r, w, cx| r.open_settings(None, w, cx);
            GithubAccount => |r, w, cx| r.open_settings(Some(Section::Github), w, cx);
            ToggleChanges => |r, w, cx| r.toggle_side(Side::Changes, w, cx);
            ToggleSessions => |r, w, cx| r.toggle_side(Side::Sessions, w, cx);
            ToggleFiles => |r, w, cx| r.toggle_side(Side::Files, w, cx);
            TogglePullRequests => |r, w, cx| r.toggle_side(Side::PullRequests, w, cx);
            SaveFile => |r, w, cx| r.save_active(cx);
            CycleTheme => |r, w, cx| r.cycle_theme(w, cx);
            NewRootTab => |r, w, cx| r.open_root(w, cx);
            RenameProject => |r, w, cx| r.rename_current(w, cx);
            CloseWorkspace => |r, w, cx| r.close_workspace(r.active, w, cx);
            NextWorkspace => |r, w, cx| r.cycle_workspace(1, w, cx);
            PreviousWorkspace => |r, w, cx| r.cycle_workspace(-1, w, cx);
            GroupTabs => |r, w, cx| r.group_tabs(w, cx);
            AddProject => |r, w, cx| r.choose_project_folder(cx);
            AddCurrentProject => |r, w, cx| r.add_current_folder(cx);
            OpenProject => |r, w, cx| r.pick_project(w, cx);
            SavedCommands => |r, w, cx| r.pick_command(w, cx);
            NewTab => |r, w, cx| r.new_tab(w, cx);
            NewManualTab => |r, w, cx| r.new_manual_tab(w, cx);
            CloseTab => |r, w, cx| r.close_tab(r.workspace().tab().id, w, cx);
            NextTab => |r, w, cx| {
                let ws = r.workspace();
                r.select_tab((ws.active + 1) % ws.tabs.len(), w, cx)
            };
            PreviousTab => |r, w, cx| {
                let ws = r.workspace();
                r.select_tab((ws.active + ws.tabs.len() - 1) % ws.tabs.len(), w, cx)
            };
            SplitRight => |r, w, cx| { r.split(r.active_pane(), Axis::Horizontal, w, cx); };
            SplitDown => |r, w, cx| { r.split(r.active_pane(), Axis::Vertical, w, cx); };
            ClosePane => |r, w, cx| {
                if r.overlay.is_some() { r.close_overlay(w, cx) }
                else { r.close_pane(r.active_pane(), w, cx) }
            };
            ToggleZoom => |r, w, cx| r.toggle_zoom(r.active_pane(), w, cx);
            EqualizePanes => |r, w, cx| { r.tab_mut().root.equalize(); r.changed(cx) };
            FocusLeft => |r, w, cx| r.focus_direction(Left, w, cx);
            FocusRight => |r, w, cx| r.focus_direction(Right, w, cx);
            FocusUp => |r, w, cx| r.focus_direction(Up, w, cx);
            FocusDown => |r, w, cx| r.focus_direction(Down, w, cx);
            NextPane => |r, w, cx| r.cycle_pane(1, w, cx);
            PreviousPane => |r, w, cx| r.cycle_pane(-1, w, cx);
            GrowLeft => |r, w, cx| r.grow(Left, cx);
            GrowRight => |r, w, cx| r.grow(Right, cx);
            GrowUp => |r, w, cx| r.grow(Up, cx);
            GrowDown => |r, w, cx| r.grow(Down, cx);
            SwapNext => |r, w, cx| {
                let tab = r.tab_mut();
                let panes = tab.root.panes();
                if let Some(i) = panes.iter().position(|p| *p == tab.active) {
                    let other = panes[(i + 1) % panes.len()];
                    let active = tab.active;
                    tab.root.swap(active, other);
                    r.changed(cx)
                }
            };
            LayoutColumns => |r, w, cx| r.apply_preset(Preset::Columns(2), w, cx);
            LayoutThreeColumns => |r, w, cx| r.apply_preset(Preset::Columns(3), w, cx);
            LayoutRows => |r, w, cx| r.apply_preset(Preset::Rows(2), w, cx);
            LayoutGrid => |r, w, cx| r.apply_preset(Preset::Grid, w, cx);
            LayoutMainStack => |r, w, cx| r.apply_preset(Preset::MainStack, w, cx);
            ToggleSidebar => |r, w, cx| { r.sidebar = !r.sidebar; r.changed(cx) };
            ToggleStats => |r, w, cx| r.toggle_stats(w, cx);
            TogglePalette => |r, w, cx| {
                if r.palette.is_some() { r.close_palette(w, cx) }
                else {
                    let entries = r.palette_entries(cx);
                    r.open_palette("Busca una acción, un proyecto o un agente…", entries, w, cx)
                }
            };
            CommandHistory => |r, w, cx| {
                let entries = r.history_entries(cx);
                r.open_palette("Busca en el historial de comandos…", entries, w, cx)
            };
            NextAgent => |r, w, cx| r.next_agent(w, cx);
            IncreaseFont => |r, w, cx| r.set_font_size(Settings::get(cx).font_size + 1.0, w, cx);
            DecreaseFont => |r, w, cx| r.set_font_size(Settings::get(cx).font_size - 1.0, w, cx);
            ResetFont => |r, w, cx| r.set_font_size(crate::config::FontConfig::default().size, w, cx);
            Minimize => |r, w, cx| w.minimize_window();
            ToggleFullscreen => |r, w, cx| w.toggle_fullscreen();
        )
        .on_action(cx.listener(|r, a: &SelectWorkspace, w, cx| {
            // Raíz es siempre la primera, aunque no esté abierta.
            if a.0 == 0 {
                return r.visit_root(w, cx);
            }
            let mut projects = r.ordered_spaces();
            projects.retain(|i| r.workspaces[*i].project.is_some());
            if let Some(i) = projects.get(a.0 - 1) {
                r.select_workspace(*i, w, cx)
            }
        }))
        .on_action(cx.listener(|r, a: &SelectProject, w, cx| r.open_nth_project(a.0, w, cx)))
    }

    /// Tamaño de área aproximado antes del primer dibujo.
    pub(super) fn set_area(&mut self, bounds: Bounds<Pixels>) {
        if bounds.size.width > px(0.) {
            self.area = bounds;
        }
    }
}

/// Entrada de la paleta para crear una rama con lo escrito.
fn create_branch_entry(text: &str) -> Option<Entry> {
    let name = ops::branch_name(text);
    (!name.is_empty()).then(|| Entry {
        icon: Icon::Plus,
        label: format!("Crear rama «{name}»").into(),
        detail: "".into(),
        command: Command::CreateBranch(name),
        mono: false,
    })
}

/// Una fuente es monoespaciada si «i» y «M» ocupan lo mismo.
fn is_monospace(family: &str, cx: &App) -> bool {
    let text = cx.text_system();
    let id = text.resolve_font(&gpui::font(family.to_string()));
    let width = |c| text.advance(id, px(16.), c).map(|s| f32::from(s.width));
    match (width('i'), width('M')) {
        (Ok(a), Ok(b)) => a > 0.0 && (a - b).abs() < 0.01,
        _ => false,
    }
}

pub fn background_for(config: &Config) -> gpui::WindowBackgroundAppearance {
    use gpui::WindowBackgroundAppearance::*;
    match (config.window.opacity < 1.0, config.window.blur) {
        // En macOS desenfoca `platform::set_blur`: el efecto de GPUI apenas se nota.
        (true, true) if cfg!(not(target_os = "macos")) => Blurred,
        (true, _) => Transparent,
        _ => Opaque,
    }
}

/// Aplica a la ventana el fondo de la configuración: transparencia y desenfoque.
pub fn apply_background(config: &Config, window: &mut Window) {
    window.set_background_appearance(background_for(config));
    #[cfg(target_os = "macos")]
    crate::platform::set_blur(window, config.window.opacity < 1.0 && config.window.blur);
}

fn plural_agents(n: usize) -> String {
    if n == 1 {
        "1 agente".into()
    } else {
        format!("{n} agentes")
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

struct ScanTarget {
    pane: PaneId,
    /// Grupo en primer plano (Unix) o shell del panel (Windows).
    root: i32,
    activity: crate::agents::Activity,
}

fn claude_sessions_dir() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".claude"))
        .join("sessions")
}

fn scan(monitor: &Mutex<Monitor>, targets: Vec<ScanTarget>) -> Vec<(PaneId, PaneProcess)> {
    let mut monitor = monitor.lock().unwrap();
    let dir = claude_sessions_dir();
    let now = now_ms();
    let found: Vec<_> = targets
        .into_iter()
        .map(|t| (t.pane, monitor.inspect(t.root, t.activity, &dir, now)))
        .collect();
    let alive: HashSet<i32> = found
        .iter()
        .filter_map(|(_, p)| p.agent.as_ref().map(|a| a.pid))
        .collect();
    monitor.retain(|pid| alive.contains(&pid));
    found
}

/// Agentes disponibles en las carpetas habituales (las apps de macOS no
/// heredan el PATH del shell).
fn installed_agents() -> Vec<AgentKind> {
    // En Windows el PATH ya es el de la cuenta; los de npm son `.cmd`.
    #[cfg(windows)]
    {
        let home = dirs::home_dir().unwrap_or_default();
        AgentKind::ALL
            .into_iter()
            .filter(|k| {
                crate::git::env::find(k.id_command()).is_some()
                    || [".local/bin", ".kimi-code/bin"].iter().any(|d| {
                        home.join(d)
                            .join(format!("{}.exe", k.id_command()))
                            .is_file()
                    })
            })
            .collect()
    }
    #[cfg(not(windows))]
    {
        let home = dirs::home_dir().unwrap_or_default();
        let mut paths: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        paths.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
        paths.extend(
            [
                ".local/bin",
                ".bun/bin",
                ".cargo/bin",
                ".npm-global/bin",
                ".claude/local",
                ".kimi-code/bin",
            ]
            .map(|p| home.join(p)),
        );
        AgentKind::ALL
            .into_iter()
            .filter(|k| paths.iter().any(|p| p.join(k.id_command()).is_file()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn space(ids: &[u64], active: usize) -> Workspace {
        Workspace {
            id: 0,
            name: String::new(),
            project: None,
            tabs: ids
                .iter()
                .map(|&id| Tab {
                    id,
                    root: Node::leaf(id),
                    active: id,
                    zoomed: false,
                })
                .collect(),
            active,
        }
    }

    fn order(ws: &Workspace) -> Vec<u64> {
        ws.tabs.iter().map(|t| t.id).collect()
    }

    #[test]
    fn move_tab_takes_the_target_place_and_keeps_the_active_one() {
        let mut ws = space(&[1, 2, 3, 4], 1);
        // Hacia la derecha queda detrás del destino.
        assert!(ws.move_tab(1, 3));
        assert_eq!(order(&ws), [2, 3, 1, 4]);
        assert_eq!(ws.tab().id, 2);
        // Hacia la izquierda, delante.
        assert!(ws.move_tab(4, 2));
        assert_eq!(order(&ws), [4, 2, 3, 1]);
        assert_eq!(ws.tab().id, 2);
        // La activa también se mueve, y sigue activa.
        assert!(ws.move_tab(2, 1));
        assert_eq!(order(&ws), [4, 3, 1, 2]);
        assert_eq!(ws.tab().id, 2);
    }

    #[test]
    fn move_tab_ignores_itself_and_unknown_tabs() {
        let mut ws = space(&[1, 2, 3], 2);
        assert!(!ws.move_tab(2, 2));
        assert!(!ws.move_tab(9, 1));
        assert!(!ws.move_tab(1, 9));
        assert_eq!(order(&ws), [1, 2, 3]);
        assert_eq!(ws.active, 2);
    }
}
