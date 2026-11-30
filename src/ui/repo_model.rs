//! Repositorio del panel activo: estado, historial y operaciones en curso.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{Context, EventEmitter, SharedString};

use crate::git::github::{self, PullRequest};
use crate::git::log::{self, Commit, Row};
use crate::git::status::{self, Status};
use crate::git::{Git, GitError, Result};

const HISTORY: usize = 400;

pub enum RepoEvent {
    Notice(SharedString),
    /// Cambió el repositorio mostrado.
    Switched,
}

pub struct RepoModel {
    dir: Option<PathBuf>,
    pub git: Option<Git>,
    /// Ya se averiguó si la carpeta es un repositorio.
    pub resolved: bool,
    pub status: Option<Arc<Status>>,
    pub commits: Arc<Vec<Commit>>,
    pub graph: Arc<Vec<Row>>,
    pub want_log: bool,
    pub all_branches: bool,
    pub error: Option<GitError>,
    pub busy: Option<SharedString>,
    pub slug: Option<String>,
    pub pull_request: Option<PullRequest>,
    /// Aumenta cada vez que cambia algo visible del repositorio.
    pub revision: u64,
    generation: u64,
    refreshing: bool,
    again: bool,
}

impl EventEmitter<RepoEvent> for RepoModel {}

impl RepoModel {
    pub fn new() -> Self {
        Self {
            dir: None,
            git: None,
            resolved: false,
            status: None,
            commits: Arc::default(),
            graph: Arc::default(),
            want_log: false,
            all_branches: false,
            error: None,
            busy: None,
            slug: None,
            pull_request: None,
            revision: 0,
            generation: 0,
            refreshing: false,
            again: false,
        }
    }

    pub fn dir(&self) -> Option<&PathBuf> {
        self.dir.as_ref()
    }

    pub fn set_dir(&mut self, dir: Option<PathBuf>, cx: &mut Context<Self>) {
        if dir == self.dir {
            return;
        }
        self.dir = dir.clone();
        self.discover(cx);
    }

    /// Vuelve a buscar el repositorio de la carpeta actual.
    pub fn discover(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let Some(dir) = self.dir.clone() else {
            self.replace(None, cx);
            return;
        };
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { Git::discover(&dir).ok().flatten() })
                .await;
            let _ = this.update(cx, |m, cx| {
                if m.generation == generation {
                    m.replace(found, cx);
                }
            });
        })
        .detach();
    }

    fn replace(&mut self, git: Option<Git>, cx: &mut Context<Self>) {
        self.resolved = true;
        // Moverse dentro del mismo repositorio no reinicia nada.
        if self.git != git {
            self.git = git;
            self.status = None;
            self.commits = Arc::default();
            self.graph = Arc::default();
            self.error = None;
            self.slug = None;
            self.pull_request = None;
            self.revision += 1;
            cx.emit(RepoEvent::Switched);
        }
        cx.notify();
        self.refresh(cx);
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(git) = self.git.clone() else { return };
        if self.refreshing {
            self.again = true;
            return;
        }
        self.refreshing = true;
        let (want_log, all) = (self.want_log, self.all_branches);
        cx.spawn(async move |this, cx| {
            let (git, status, log, slug) = cx
                .background_executor()
                .spawn(async move {
                    let status = status::read(&git);
                    let log = want_log.then(|| {
                        log::read(&git, all, HISTORY).map(|c| {
                            let rows = log::graph(&c);
                            (c, rows)
                        })
                    });
                    let slug = status
                        .as_ref()
                        .ok()
                        .and_then(|s| s.publish_remote())
                        .and_then(|r| github::repo_slug(&git, r));
                    (git, status, log, slug)
                })
                .await;
            let _ = this.update(cx, |m, cx| {
                m.refreshing = false;
                if m.git.as_ref() == Some(&git) {
                    m.apply(status, log, slug, cx);
                }
                if std::mem::take(&mut m.again) {
                    m.refresh(cx);
                }
            });
        })
        .detach();
    }

    #[allow(clippy::type_complexity)]
    fn apply(
        &mut self,
        status: Result<Status>,
        log: Option<Result<(Vec<Commit>, Vec<Row>)>>,
        slug: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        match status {
            Ok(s) => {
                if self.status.as_deref() != Some(&s) {
                    let branch = |s: &Status| s.head.branch.clone();
                    let moved = self.status.as_deref().map(branch) != Some(branch(&s));
                    self.status = Some(Arc::new(s));
                    changed = true;
                    if moved {
                        self.pull_request = None;
                    }
                }
            }
            Err(e) => self.error = Some(e),
        }
        if let Some(Ok((commits, graph))) = log
            && *self.commits != commits
        {
            self.commits = Arc::new(commits);
            self.graph = Arc::new(graph);
            changed = true;
        }
        if self.slug != slug {
            self.slug = slug;
            changed = true;
        }
        if changed {
            self.revision += 1;
            cx.notify();
        }
    }

    /// Ejecuta una operación fuera del hilo de la interfaz. Solo una a la vez.
    pub fn run<T: Send + 'static>(
        &mut self,
        label: impl Into<SharedString>,
        op: impl FnOnce(&Git) -> Result<T> + Send + 'static,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(git) = self.git.clone() else { return };
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(label.into());
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { op(&git) })
                .await;
            let _ = this.update(cx, |m, cx| {
                m.busy = None;
                match result {
                    Ok(value) => then(m, value, cx),
                    Err(e) => m.error = Some(e),
                }
                m.revision += 1;
                m.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn notice(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        cx.emit(RepoEvent::Notice(text.into()));
    }

    pub fn init(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.dir.clone() else { return };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { Git::init(&dir) })
                .await;
            let _ = this.update(cx, |m, cx| match result {
                Ok(_) => {
                    m.notice("Repositorio creado", cx);
                    m.discover(cx);
                }
                Err(e) => {
                    m.error = Some(e);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Consulta el pull request de la rama. Requiere sesión de GitHub.
    pub fn refresh_pull_request(&mut self, cx: &mut Context<Self>) {
        let (Some(git), Some(_), true) = (self.git.clone(), &self.slug, github::is_available())
        else {
            return;
        };
        let branch = self.status.as_ref().and_then(|s| s.head.branch.clone());
        if branch.is_none() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let probe = git.clone();
            let found = cx
                .background_executor()
                .spawn(async move { github::pull_request(&probe) })
                .await;
            let _ = this.update(cx, |m, cx| {
                let same = m.git.as_ref() == Some(&git)
                    && m.status.as_ref().and_then(|s| s.head.branch.clone()) == branch;
                // Un fallo de red no borra lo último que se sabía.
                if let (true, Ok(pr)) = (same, found)
                    && m.pull_request != pr
                {
                    m.pull_request = pr;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
