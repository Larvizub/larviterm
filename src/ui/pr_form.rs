//! Formulario para crear el pull request de la rama actual. Lo usan el panel de
//! cambios y el de pull requests.

use gpui::{Context, Entity, EventEmitter, Focusable, Window, div, prelude::*, px};

use super::controls::{Kind, button, field, toggle};
use super::input::{InputEvent, TextInput};
use super::repo_model::RepoModel;
use super::text_area::TextArea;
use crate::git::github::{self, NewPullRequest};
use crate::git::ops;
use crate::theme::{ActiveTheme, hex};

pub enum PrFormEvent {
    /// Creado; lleva su dirección.
    Created(String),
    Cancel,
}

pub struct PrForm {
    repo: Entity<RepoModel>,
    title: Entity<TextInput>,
    body: Entity<TextArea>,
    base: Entity<TextInput>,
    draft: bool,
}

impl EventEmitter<PrFormEvent> for PrForm {}

impl PrForm {
    pub fn new(repo: Entity<RepoModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let title = cx.new(|cx| TextInput::new("Título", cx));
        let body = cx.new(|cx| TextArea::new("Descripción (opcional)", 72., 200., cx));
        let base = cx.new(|cx| {
            let mut i = TextInput::new("Rama de destino", cx);
            i.set_text("main", cx);
            i
        });
        // «Crear» se activa en cuanto hay título.
        cx.subscribe(&title, |_, _, event, cx| {
            if *event == InputEvent::Changed {
                cx.notify()
            }
        })
        .detach();
        window.focus(&title.focus_handle(cx));
        if let Some(git) = repo.read(cx).git.clone() {
            let (title, base) = (title.downgrade(), base.downgrade());
            cx.spawn(async move |_, cx| {
                let (subject, default) = cx
                    .background_executor()
                    .spawn(async move {
                        (
                            git.query(&["log", "-1", "--format=%s"]),
                            github::default_branch(&git).ok(),
                        )
                    })
                    .await;
                if let Some(s) = subject {
                    let _ = title.update(cx, |t, cx| {
                        if t.text().is_empty() {
                            t.set_text(s, cx)
                        }
                    });
                }
                if let Some(b) = default {
                    let _ = base.update(cx, |i, cx| i.set_text(b, cx));
                }
            })
            .detach();
        }
        Self {
            repo,
            title,
            body,
            base,
            draft: false,
        }
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let pr = NewPullRequest {
            title: self.title.read(cx).text().trim().to_string(),
            body: self.body.read(cx).text().trim().to_string(),
            base: self.base.read(cx).text().trim().to_string(),
            draft: self.draft,
        };
        if pr.title.is_empty() || pr.base.is_empty() {
            return;
        }
        let form = cx.entity().downgrade();
        self.repo.update(cx, |r, cx| {
            r.run(
                "Creando pull request…",
                move |git| {
                    let s = crate::git::status::read(git)?;
                    // GitHub solo ve lo que está subido.
                    if s.head.ahead > 0 || s.head.upstream.is_none() || s.head.upstream_gone {
                        ops::push(git, &s)?;
                    }
                    github::create_pull_request(git, &pr)
                },
                move |r, url: String, cx| {
                    r.notice("Pull request creado", cx);
                    r.refresh_pull_request(cx);
                    // Quien escucha puede leer el repositorio, que aún se está actualizando.
                    cx.defer(move |cx| {
                        let _ = form.update(cx, |_, cx| cx.emit(PrFormEvent::Created(url)));
                    });
                },
                cx,
            )
        });
    }
}

impl Render for PrForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let busy = self.repo.read(cx).busy.is_some();
        let ready = !busy && !self.title.read(cx).text().trim().is_empty();
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(8.))
            .mx(px(12.))
            .mt(px(8.))
            .p(px(10.))
            .rounded(px(9.))
            .bg(hex(theme.raised))
            .text_size(px(12.))
            .child(
                div()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child("Nuevo pull request"),
            )
            .child(field(&theme).child(self.title.clone()))
            .child(field(&theme).line_height(px(17.)).child(self.body.clone()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().text_color(hex(theme.muted)).child("Hacia"))
                    .child(field(&theme).flex_1().min_w_0().child(self.base.clone())),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(toggle("pr-draft", self.draft, &theme).on_click(cx.listener(
                        |f, _, _, cx| {
                            f.draft = !f.draft;
                            cx.notify();
                        },
                    )))
                    .child("Borrador")
                    .child(div().flex_1())
                    .child(
                        button("pr-cancel", "Cancelar", Kind::Secondary, true, &theme)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(PrFormEvent::Cancel))),
                    )
                    .child(
                        button("pr-create", "Crear", Kind::Primary, ready, &theme)
                            .when(ready, |d| {
                                d.on_click(cx.listener(|f, _, _, cx| f.create(cx)))
                            }),
                    ),
            )
    }
}
