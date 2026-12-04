//! Estado de las actualizaciones, compartido por la barra lateral y los ajustes.

use std::path::PathBuf;
use std::time::Duration;

use gpui::{App, Context, SharedString};

use crate::config::{self, Settings};
use crate::update::install::{self, Target};
use crate::update::{self, Release};

/// Deja arrancar la app antes de la primera consulta.
const FIRST_CHECK: Duration = Duration::from_secs(8);
const EVERY: Duration = Duration::from_secs(24 * 3600);

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Idle,
    Checking,
    UpToDate,
    /// Hay una versión nueva que se puede instalar desde aquí.
    Available(Release),
    /// Hay una versión nueva, pero se instala a mano, y por qué.
    Manual(Release, SharedString),
    Downloading(Release, f32),
    /// Descargada, comprobada y preparada: falta reiniciar.
    Ready(Release),
    Failed(SharedString),
}

impl Phase {
    /// La versión nueva de la que hay algo que decir, si la hay.
    pub fn release(&self) -> Option<&Release> {
        match self {
            Phase::Available(r)
            | Phase::Manual(r, _)
            | Phase::Downloading(r, _)
            | Phase::Ready(r) => Some(r),
            _ => None,
        }
    }
}

enum Progress {
    Fraction(f32),
    Done(Result<PathBuf, String>),
}

pub struct Updater {
    pub phase: Phase,
    /// Cuándo se consultó GitHub por última vez con éxito.
    pub checked_ms: Option<i64>,
    /// Lista para instalar: se reinicia en cuanto terminen los agentes.
    pub waiting: bool,
    target: Target,
    staged: Option<PathBuf>,
    checking: bool,
}

impl Updater {
    pub fn new(cx: &mut Context<Self>) -> Self {
        // Restos de una actualización anterior (ya instalada o abandonada).
        let _ = std::fs::remove_dir_all(dir());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIRST_CHECK).await;
            loop {
                let alive = this.update(cx, |u, cx| {
                    if Settings::get(cx).config.updates.check {
                        u.check(false, cx);
                    }
                });
                if alive.is_err() {
                    return;
                }
                cx.background_executor().timer(EVERY).await;
            }
        })
        .detach();
        Self {
            phase: Phase::Idle,
            checked_ms: None,
            waiting: false,
            target: Target::detect(),
            staged: None,
            checking: false,
        }
    }

    /// Si cuentan las versiones de prueba: lo elegido o, si no se eligió, sí
    /// cuando la instalada ya es una.
    pub fn betas(cx: &App) -> bool {
        Settings::get(cx)
            .config
            .updates
            .betas
            .unwrap_or_else(|| !update::current().pre.is_empty())
    }

    pub fn set_waiting(&mut self, waiting: bool, cx: &mut Context<Self>) {
        if self.waiting != waiting {
            self.waiting = waiting;
            cx.notify();
        }
    }

    pub fn busy(&self) -> bool {
        self.checking || matches!(self.phase, Phase::Downloading(..))
    }

    /// Consulta GitHub. `manual` si lo pidió la persona: entonces se muestra
    /// que se está buscando y, si falla, el motivo. Las automáticas callan.
    pub fn check(&mut self, manual: bool, cx: &mut Context<Self>) {
        if self.busy() || matches!(self.phase, Phase::Ready(_)) {
            return;
        }
        self.checking = true;
        if manual {
            self.phase = Phase::Checking;
            cx.notify();
        }
        let betas = Self::betas(cx);
        let package = self.target.package();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { update::find_newest(&update::current(), betas, package) })
                .await;
            let _ = this.update(cx, |u, cx| {
                u.checking = false;
                let found = match result {
                    Ok(found) => found,
                    Err(e) => {
                        if manual {
                            u.phase = Phase::Failed(e.into());
                        }
                        cx.notify();
                        return;
                    }
                };
                u.checked_ms = Some(chrono::Utc::now().timestamp_millis());
                u.phase = match found {
                    None => Phase::UpToDate,
                    Some(release) => match (&u.target, &release.download) {
                        (Target::Manual(why), _) => Phase::Manual(release, why.clone().into()),
                        (_, None) => Phase::Manual(
                            release,
                            "Esta versión no trae un archivo firmado para instalarla desde aquí."
                                .into(),
                        ),
                        _ => Phase::Available(release),
                    },
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Descarga la versión disponible, comprueba su firma y la deja preparada.
    pub fn download(&mut self, cx: &mut Context<Self>) {
        let Phase::Available(release) = self.phase.clone() else {
            return;
        };
        let Some((file, signature)) = release.download.clone() else {
            return;
        };
        self.phase = Phase::Downloading(release.clone(), 0.0);
        cx.notify();
        let (target, version) = (self.target.clone(), release.version.clone());
        let (tx, rx) = async_channel::unbounded();
        std::thread::Builder::new()
            .name("actualizacion".into())
            .spawn(move || {
                let result = (|| {
                    let dir = dir();
                    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                    let path = dir.join(&file.name);
                    update::download(&file, &path, |f| {
                        let _ = tx.try_send(Progress::Fraction(f));
                    })?;
                    let signature = update::fetch_text(&signature)?;
                    update::verify(
                        &path,
                        &signature,
                        file.digest.as_deref(),
                        &update::trusted_keys(),
                    )?;
                    install::stage(&target, &path, &dir.join("preparada"), &version)
                })();
                let _ = tx.send_blocking(Progress::Done(result));
            })
            .expect("no se pudo crear el hilo de la actualización");
        cx.spawn(async move |this, cx| {
            while let Ok(message) = rx.recv().await {
                let done = matches!(message, Progress::Done(_));
                let alive = this.update(cx, |u, cx| {
                    match message {
                        Progress::Fraction(f) => {
                            if let Phase::Downloading(r, _) = &u.phase {
                                u.phase = Phase::Downloading(r.clone(), f);
                            }
                        }
                        Progress::Done(Ok(staged)) => {
                            u.staged = Some(staged);
                            u.phase = Phase::Ready(release.clone());
                        }
                        Progress::Done(Err(e)) => {
                            let _ = std::fs::remove_dir_all(dir());
                            u.phase = Phase::Failed(e.into());
                        }
                    }
                    cx.notify();
                });
                if done || alive.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Instala lo preparado. Se llama justo antes de salir de la app.
    pub fn apply(&self) -> Result<(), String> {
        let staged = self
            .staged
            .as_ref()
            .filter(|_| matches!(self.phase, Phase::Ready(_)))
            .ok_or("No hay ninguna actualización preparada.")?;
        install::apply(&self.target, staged)
    }
}

fn dir() -> PathBuf {
    config::data_dir().join("updates")
}
