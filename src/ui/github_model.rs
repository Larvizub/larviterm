//! Estado de la cuenta de GitHub, compartido por los ajustes y el panel de cambios.

use gpui::{Context, EventEmitter, SharedString};

use crate::git::GitError;
use crate::git::github::{self, Auth, Login, LoginEvent};

#[derive(Clone, Debug, PartialEq)]
pub enum LoginState {
    Idle,
    Starting,
    Waiting {
        code: SharedString,
        url: SharedString,
    },
}

pub enum GithubEvent {
    Notice(SharedString),
    AccountChanged,
}

pub struct GithubModel {
    /// `None` mientras se consulta por primera vez.
    pub auth: Option<Auth>,
    pub login: LoginState,
    pub error: Option<SharedString>,
    pub busy: bool,
    handle: Option<Login>,
    generation: u64,
}

impl EventEmitter<GithubEvent> for GithubModel {}

impl GithubModel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut model = Self {
            auth: None,
            login: LoginState::Idle,
            error: None,
            busy: false,
            handle: None,
            generation: 0,
        };
        model.refresh(cx);
        model
    }

    pub fn login_name(&self) -> Option<&str> {
        self.auth.as_ref()?.active().map(|a| a.login.as_str())
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let auth = cx
                .background_executor()
                .spawn(async { github::auth() })
                .await;
            let _ = this.update(cx, |m, cx| {
                if m.auth.as_ref() != Some(&auth) {
                    m.auth = Some(auth);
                    cx.emit(GithubEvent::AccountChanged);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn start_login(&mut self, cx: &mut Context<Self>) {
        if self.login != LoginState::Idle {
            return;
        }
        self.login = LoginState::Starting;
        self.error = None;
        self.generation += 1;
        let generation = self.generation;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let started = cx
                .background_executor()
                .spawn(async { github::login() })
                .await;
            let events = match started {
                Ok((handle, events)) => {
                    let keep = this.update(cx, |m, _| {
                        // Si se canceló mientras arrancaba, soltarlo lo detiene.
                        if m.generation == generation {
                            m.handle = Some(handle);
                        }
                    });
                    if keep.is_err() {
                        return;
                    }
                    events
                }
                Err(e) => {
                    let _ = this.update(cx, |m, cx| m.login_failed(generation, e.message, cx));
                    return;
                }
            };
            while let Ok(event) = events.recv().await {
                let alive = this.update(cx, |m, cx| {
                    if m.generation != generation {
                        return;
                    }
                    match event {
                        LoginEvent::Code { code, url } => {
                            m.login = LoginState::Waiting {
                                code: code.into(),
                                url: url.into(),
                            };
                            cx.notify();
                        }
                        LoginEvent::Done => {
                            m.login = LoginState::Idle;
                            m.handle = None;
                            m.refresh(cx);
                            cx.emit(GithubEvent::Notice("Sesión de GitHub iniciada".into()));
                        }
                        LoginEvent::Failed(message) => m.login_failed(generation, message, cx),
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn login_failed(&mut self, generation: u64, message: String, cx: &mut Context<Self>) {
        if self.generation == generation {
            self.login = LoginState::Idle;
            self.handle = None;
            self.error = Some(message.into());
            cx.notify();
        }
    }

    pub fn cancel_login(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.login = LoginState::Idle;
        self.handle = None;
        cx.notify();
    }

    fn run(
        &mut self,
        notice: &'static str,
        f: impl FnOnce() -> Result<(), GitError> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { f() }).await;
            let _ = this.update(cx, |m, cx| {
                m.busy = false;
                match result {
                    Ok(()) => cx.emit(GithubEvent::Notice(notice.into())),
                    Err(e) => m.error = Some(e.message.into()),
                }
                m.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn logout(&mut self, login: String, cx: &mut Context<Self>) {
        self.run("Sesión cerrada", move || github::logout(&login), cx);
    }

    pub fn switch(&mut self, login: String, cx: &mut Context<Self>) {
        self.run(
            "Cuenta cambiada",
            move || github::switch_account(&login),
            cx,
        );
    }

    pub fn setup_git(&mut self, cx: &mut Context<Self>) {
        self.run(
            "git usará esta cuenta también en la terminal",
            github::setup_git,
            cx,
        );
    }
}
