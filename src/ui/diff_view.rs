//! Visor de diferencias, con operaciones por bloque.

use std::ops::Range;

use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    KeyDownEvent, PromptLevel, ScrollStrategy, ScrollWheelEvent, SharedString,
    UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};

use super::components::{Ellipsis, icon, icon_button};
use super::controls::{Kind, button};
use super::label::label;
use super::repo_model::RepoModel;
use super::scrollbar::with_scrollbar;
use crate::assets::Icon;
use crate::config::Settings;
use crate::git::diff::{self, FileDiff, LineKind, Source};
use crate::git::log::Commit;
use crate::git::{Git, GitError, ops};
use crate::theme::{ActiveTheme, Theme, alpha, hex};

const ROW: f32 = 20.0;
const MAX_ROWS: usize = 30_000;
/// Las líneas minificadas no aportan nada y encarecen el dibujo.
const MAX_CHARS: usize = 1_500;

pub enum DiffEvent {
    Close,
    /// Crear una rama desde este commit.
    BranchFrom(String),
    Notice(SharedString),
}

#[derive(Clone, Copy)]
enum RowRef {
    File(usize),
    Hunk(usize, usize),
    Line(usize, usize, usize),
    Note(&'static str),
}

pub struct DiffView {
    focus: FocusHandle,
    repo: Entity<RepoModel>,
    git: Git,
    source: Source,
    title: SharedString,
    commit: Option<Commit>,
    files: Vec<FileDiff>,
    rows: Vec<RowRef>,
    loaded: bool,
    error: Option<SharedString>,
    truncated: bool,
    scroll: UniformListScrollHandle,
    scroll_x: f32,
    first_visible: usize,
    revision: u64,
    generation: u64,
}

impl EventEmitter<DiffEvent> for DiffView {}

impl Focusable for DiffView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl DiffView {
    pub fn new(
        repo: Entity<RepoModel>,
        git: Git,
        source: Source,
        title: impl Into<SharedString>,
        commit: Option<Commit>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&repo, |v, repo, cx| {
            let revision = repo.read(cx).revision;
            // Un commit o un pull request no cambian con el disco; lo demás se vuelve a leer.
            if revision != v.revision && v.source.is_live() {
                v.revision = revision;
                v.load(cx);
            }
            cx.notify();
        })
        .detach();
        let revision = repo.read(cx).revision;
        let mut view = Self {
            focus: cx.focus_handle(),
            repo,
            git,
            source,
            title: title.into(),
            commit,
            files: Vec::new(),
            rows: Vec::new(),
            loaded: false,
            error: None,
            truncated: false,
            scroll: UniformListScrollHandle::new(),
            scroll_x: 0.0,
            first_visible: 0,
            revision,
            generation: 0,
        };
        view.load(cx);
        view
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let (git, source) = (self.git.clone(), self.source.clone());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { diff::read(&git, &source) })
                .await;
            let _ = this.update(cx, |v, cx| {
                if v.generation == generation {
                    v.apply(result, cx);
                }
            });
        })
        .detach();
    }

    fn apply(&mut self, result: Result<Vec<FileDiff>, GitError>, cx: &mut Context<Self>) {
        self.loaded = true;
        match result {
            Ok(files) => {
                self.error = None;
                self.files = files;
                self.build_rows();
            }
            Err(e) => {
                self.error = Some(e.message.into());
                self.files.clear();
                self.rows.clear();
            }
        }
        cx.notify();
    }

    fn build_rows(&mut self) {
        self.rows.clear();
        self.truncated = false;
        for (f, file) in self.files.iter().enumerate() {
            self.rows.push(RowRef::File(f));
            if file.binary {
                self.rows.push(RowRef::Note("Archivo binario"));
            } else if file.hunks.is_empty() {
                self.rows.push(RowRef::Note("Sin cambios de contenido"));
            }
            for (h, hunk) in file.hunks.iter().enumerate() {
                if self.rows.len() + hunk.lines.len() > MAX_ROWS {
                    self.truncated = true;
                    return;
                }
                self.rows.push(RowRef::Hunk(f, h));
                self.rows
                    .extend((0..hunk.lines.len()).map(|l| RowRef::Line(f, h, l)));
            }
        }
    }

    fn jump(&mut self, forward: bool, cx: &mut Context<Self>) {
        let top = self.first_visible;
        let hunks = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| matches!(r, RowRef::Hunk(..)))
            .map(|(i, _)| i);
        let target = if forward {
            hunks.into_iter().find(|i| *i > top)
        } else {
            hunks.rev().find(|i| *i < top)
        };
        if let Some(i) = target {
            self.scroll.scroll_to_item_strict(i, ScrollStrategy::Top);
            cx.notify();
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.secondary() {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" => cx.emit(DiffEvent::Close),
            "n" => self.jump(true, cx),
            "p" => self.jump(false, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn on_scroll(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(ROW));
        if delta.x.abs() > delta.y.abs() {
            let limit = MAX_CHARS as f32 * 8.0;
            self.scroll_x = (self.scroll_x - f32::from(delta.x)).clamp(0.0, limit);
            cx.notify();
        }
    }

    fn hunk_action(
        &mut self,
        f: usize,
        h: usize,
        name: &'static str,
        op: fn(&Git, &FileDiff, usize) -> crate::git::Result<()>,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.files.get(f).cloned() else {
            return;
        };
        self.repo.update(cx, |r, cx| {
            r.run(name, move |git| op(git, &file, h), |_, _, _| {}, cx)
        });
    }

    fn confirm_discard(&mut self, f: usize, h: usize, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(
            PromptLevel::Warning,
            "¿Descartar este bloque?",
            Some("El archivo vuelve a como estaba. No se puede deshacer."),
            &["Descartar", "Cancelar"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if let Ok(0) = answer.await {
                let _ = this.update(cx, |v, cx| {
                    v.hunk_action(f, h, "Descartando…", diff::discard_hunk, cx)
                });
            }
        })
        .detach();
    }

    fn rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        // La lista pide primero una fila para medirla; la última llamada es la visible.
        self.first_visible = range.start;
        let theme = cx.theme().clone();
        let mono: SharedString = Settings::get(cx).font_family.clone().into();
        range
            .filter_map(|i| {
                Some(match *self.rows.get(i)? {
                    RowRef::File(f) => self.file_row(i, f, &theme),
                    RowRef::Hunk(f, h) => self.hunk_row(i, f, h, &mono, &theme, cx),
                    RowRef::Line(f, h, l) => self.line_row(f, h, l, &mono, &theme)?,
                    RowRef::Note(text) => div()
                        .h(px(ROW))
                        .pl(px(16.))
                        .text_size(px(12.))
                        .text_color(hex(theme.faint))
                        .child(text)
                        .into_any_element(),
                })
            })
            .collect()
    }

    fn file_row(&self, i: usize, f: usize, theme: &Theme) -> AnyElement {
        let file = &self.files[f];
        let (added, removed) = file.totals();
        div()
            .id(("file", i))
            .w_full()
            .h(px(ROW))
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(14.))
            .bg(hex(theme.raised))
            .text_size(px(12.))
            .font_weight(gpui::FontWeight::MEDIUM)
            .child(div().ellipsis().child(label(match &file.original {
                Some(old) => format!("{old} → {}", file.path),
                None => file.path.clone(),
            })))
            .child(counts(added as u32, removed as u32, theme))
            .into_any_element()
    }

    fn hunk_row(
        &self,
        i: usize,
        f: usize,
        h: usize,
        mono: &SharedString,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hunk = &self.files[f].hunks[h];
        let action = |id: &'static str, text: &'static str| {
            let hover = hex(theme.border_strong);
            div()
                .id((id, i))
                .px(px(7.))
                .rounded(px(4.))
                .cursor_pointer()
                .text_size(px(11.))
                .text_color(hex(theme.text))
                .hover(move |s| s.bg(hover))
                .child(text)
        };
        let idle = self.repo.read(cx).busy.is_none();
        let tools = match self.source {
            Source::Unstaged(_) if idle => div()
                .flex()
                .gap(px(4.))
                .child(
                    action("discard", "Descartar")
                        .on_click(cx.listener(move |v, _, w, cx| v.confirm_discard(f, h, w, cx))),
                )
                .child(
                    action("stage", "Preparar").on_click(cx.listener(move |v, _, _, cx| {
                        v.hunk_action(f, h, "Preparando…", diff::stage_hunk, cx)
                    })),
                ),
            Source::Staged(_) if idle => {
                div().child(action("unstage", "Quitar").on_click(cx.listener(
                    move |v, _, _, cx| v.hunk_action(f, h, "Quitando…", diff::unstage_hunk, cx),
                )))
            }
            _ => div(),
        };
        div()
            .w_full()
            .h(px(ROW))
            .flex()
            .items_center()
            .justify_between()
            .pl(px(14.))
            .pr(px(10.))
            .bg(alpha(theme.series[1], 0.10))
            .child(
                div()
                    .flex_1()
                    .ellipsis()
                    .font_family(mono.clone())
                    .text_size(px(11.))
                    .text_color(hex(theme.muted))
                    .child(label(hunk.header.clone())),
            )
            .child(tools)
            .into_any_element()
    }

    fn line_row(
        &self,
        f: usize,
        h: usize,
        l: usize,
        mono: &SharedString,
        theme: &Theme,
    ) -> Option<AnyElement> {
        let line = self.files.get(f)?.hunks.get(h)?.lines.get(l)?;
        let (bg, sign, color) = match line.kind {
            LineKind::Added => (Some(alpha(theme.good, 0.13)), "+", hex(theme.good)),
            LineKind::Removed => (Some(alpha(theme.critical, 0.13)), "−", hex(theme.critical)),
            LineKind::Context => (None, "", hex(theme.faint)),
            LineKind::Note => (None, "", hex(theme.faint)),
        };
        let number = |n: Option<u32>| {
            div()
                .w(px(46.))
                .flex_none()
                .pr(px(8.))
                .text_right()
                .text_color(hex(theme.faint))
                .child(n.map(|n| n.to_string()).unwrap_or_default())
        };
        let text = if line.kind == LineKind::Note {
            "Sin salto de línea al final".to_string()
        } else {
            printable(&line.text)
        };
        Some(
            div()
                .w_full()
                .h(px(ROW))
                .flex()
                .items_center()
                .font_family(mono.clone())
                .text_size(px(12.))
                .when_some(bg, |d, bg| d.bg(bg))
                .child(number(line.old))
                .child(number(line.new))
                .child(div().w(px(16.)).flex_none().text_color(color).child(sign))
                .child(
                    div().flex_1().min_w_0().overflow_hidden().child(
                        div()
                            .ml(px(-self.scroll_x))
                            .whitespace_nowrap()
                            .text_color(hex(if line.kind == LineKind::Note {
                                theme.faint
                            } else {
                                theme.text
                            }))
                            .child(text),
                    ),
                )
                .into_any_element(),
        )
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let totals = self.files.iter().fold((0, 0), |t, f| {
            let (a, r) = f.totals();
            (t.0 + a, t.1 + r)
        });
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(14.))
            .h(px(44.))
            .border_b_1()
            .border_color(hex(theme.border))
            .child(icon(
                match self.source {
                    Source::PullRequest(_) => Icon::PullRequest,
                    _ if self.commit.is_some() => Icon::Clock,
                    _ => Icon::Layers,
                },
                14.,
                hex(theme.muted),
            ))
            .child(
                div()
                    .flex_1()
                    .ellipsis()
                    .text_size(px(14.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(label(self.title.clone())),
            )
            .child(counts(totals.0 as u32, totals.1 as u32, &theme))
            .child(
                icon_button("diff-prev", Icon::ChevronUp, "Bloque anterior (p)", &theme)
                    .on_click(cx.listener(|v, _, _, cx| v.jump(false, cx))),
            )
            .child(
                icon_button(
                    "diff-next",
                    Icon::ChevronDown,
                    "Bloque siguiente (n)",
                    &theme,
                )
                .on_click(cx.listener(|v, _, _, cx| v.jump(true, cx))),
            )
            .child(
                icon_button("diff-close", Icon::Close, "Cerrar (esc)", &theme)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DiffEvent::Close))),
            )
    }

    /// Datos y acciones del commit que se está viendo.
    fn commit_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let c = self.commit.clone()?;
        let theme = cx.theme().clone();
        let short: String = c.hash.chars().take(8).collect();
        let slug = self.repo.read(cx).slug.clone();
        let idle = self.repo.read(cx).busy.is_none();
        let hash = c.hash.clone();
        let copy = c.hash.clone();
        let (revert, pick, branch) = (c.hash.clone(), c.hash.clone(), c.hash.clone());
        Some(
            div()
                .flex_none()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .px(px(14.))
                .py(px(8.))
                .border_b_1()
                .border_color(hex(theme.border))
                .text_size(px(12.))
                .text_color(hex(theme.muted))
                .child(format!("{} · {}", c.author, when(c.time)))
                .child(div().flex_1())
                .child(
                    button("copy-hash", short, Kind::Secondary, true, &theme)
                        .font_family(Settings::get(cx).font_family.clone())
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                            cx.emit(DiffEvent::Notice("Hash copiado".into()));
                        })),
                )
                .children(slug.filter(|_| !c.unpushed).map(|slug| {
                    button("on-github", "Ver en GitHub", Kind::Secondary, true, &theme).on_click(
                        move |_, _, cx| {
                            cx.open_url(&format!("https://github.com/{slug}/commit/{hash}"))
                        },
                    )
                }))
                .child(
                    button(
                        "branch-here",
                        "Rama desde aquí",
                        Kind::Secondary,
                        idle,
                        &theme,
                    )
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(DiffEvent::BranchFrom(branch.clone()))
                    })),
                )
                .child(
                    button("cherry", "Cherry-pick", Kind::Secondary, idle, &theme).on_click(
                        cx.listener(move |v, _, _, cx| {
                            let hash = pick.clone();
                            v.repo.update(cx, |r, cx| {
                                r.run(
                                    "Aplicando commit…",
                                    move |git| ops::cherry_pick(git, &hash),
                                    |r, _, cx| r.notice("Commit aplicado a la rama actual", cx),
                                    cx,
                                )
                            });
                        }),
                    ),
                )
                .child(
                    button("revert", "Revertir", Kind::Secondary, idle, &theme).on_click(
                        cx.listener(move |v, _, window, cx| v.confirm_revert(&revert, window, cx)),
                    ),
                ),
        )
    }

    fn confirm_revert(&mut self, hash: &str, window: &mut Window, cx: &mut Context<Self>) {
        let hash = hash.to_string();
        let answer = window.prompt(
            PromptLevel::Info,
            "¿Revertir este commit?",
            Some("Se crea un commit nuevo que deshace sus cambios. El original se conserva."),
            &["Revertir", "Cancelar"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if let Ok(0) = answer.await {
                let _ = this.update(cx, |v, cx| {
                    v.repo.update(cx, |r, cx| {
                        r.run(
                            "Revirtiendo…",
                            move |git| ops::revert(git, &hash),
                            |r, _, cx| r.notice("Commit revertido", cx),
                            cx,
                        )
                    })
                });
            }
        })
        .detach();
    }
}

impl Render for DiffView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let empty = if let Some(e) = &self.error {
            Some((e.clone(), theme.critical))
        } else if !self.loaded {
            Some(("Leyendo diferencias…".into(), theme.faint))
        } else if self.rows.is_empty() {
            Some(("No quedan diferencias aquí.".into(), theme.faint))
        } else {
            None
        };
        // Los errores de una operación por bloque se ven aunque el panel esté cerrado.
        let failure = self.repo.read(cx).error.as_ref().map(|e| e.message.clone());
        let body: AnyElement = match empty {
            Some((text, color)) => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.))
                .text_color(hex(color))
                .child(text)
                .into_any_element(),
            None => with_scrollbar(
                uniform_list("diff", self.rows.len(), cx.processor(Self::rows))
                    .track_scroll(self.scroll.clone())
                    .flex_1()
                    .min_h_0(),
                "diff-bar",
                &self.scroll,
            )
            .into_any_element(),
        };
        div()
            .key_context("Diff")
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
            .on_key_down(cx.listener(Self::on_key))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .child(self.header(cx))
            .children(self.commit_bar(cx))
            .children(failure.map(|m| {
                div()
                    .flex_none()
                    .px(px(14.))
                    .py(px(6.))
                    .bg(alpha(theme.critical, 0.12))
                    .text_size(px(12.))
                    .text_color(hex(theme.critical))
                    .child(m)
            }))
            .child(body)
            .when(self.truncated, |d| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(14.))
                        .py(px(6.))
                        .text_size(px(12.))
                        .text_color(hex(theme.warning))
                        .child("El diff es muy largo: se muestra solo el principio."),
                )
            })
    }
}

/// `+12 −3`, omitiendo los ceros.
pub fn counts(added: u32, removed: u32, theme: &Theme) -> impl IntoElement + use<> {
    div()
        .flex()
        .flex_none()
        .gap(px(6.))
        .text_size(px(11.))
        .when(added > 0, |d| {
            d.child(div().text_color(hex(theme.good)).child(format!("+{added}")))
        })
        .when(removed > 0, |d| {
            d.child(
                div()
                    .text_color(hex(theme.critical))
                    .child(format!("−{removed}")),
            )
        })
}

/// Tabuladores como espacios, sin caracteres de control y con largo acotado.
fn printable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, c) in text.chars().enumerate() {
        if i >= MAX_CHARS {
            out.push('…');
            break;
        }
        match c {
            '\t' => out.push_str("    "),
            c if c.is_control() => out.push('�'),
            c => out.push(c),
        }
    }
    out
}

/// Antigüedad legible de un instante en segundos.
pub fn when(time: i64) -> String {
    let now = chrono::Utc::now().timestamp();
    let d = (now - time).max(0);
    match d {
        0..=59 => "hace un momento".into(),
        60..=3_599 => format!("hace {} min", d / 60),
        3_600..=86_399 => format!("hace {} h", d / 3_600),
        86_400..=2_591_999 => format!("hace {} d", d / 86_400),
        _ => chrono::DateTime::from_timestamp(time, 0)
            .map(|t| {
                let t = t.with_timezone(&chrono::Local);
                let year = t.format("%Y");
                format!(
                    "{} {year}",
                    crate::usage::report::short_date(t.date_naive())
                )
            })
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printable_text() {
        assert_eq!(printable("a\tb\u{1b}[0m"), "a    b�[0m");
        assert_eq!(
            printable(&"x".repeat(MAX_CHARS + 5)).chars().count(),
            MAX_CHARS + 1
        );
    }

    #[test]
    fn ages() {
        let now = chrono::Utc::now().timestamp();
        assert_eq!(when(now - 120), "hace 2 min");
        assert_eq!(when(now - 7_200), "hace 2 h");
        assert_eq!(when(now - 86_400 * 3), "hace 3 d");
        assert!(when(0).ends_with("19") || when(0).contains("19"));
    }
}
