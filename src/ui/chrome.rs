//! Dibujo de la ventana principal: barra lateral, pestañas y paneles.

use gpui::{
    AnyElement, Context, CursorStyle, Div, FontWeight, Hsla, MouseButton, MouseMoveEvent,
    MouseUpEvent, Render, SharedString, Window, canvas, div, prelude::*, px, relative,
};

use super::components::{
    Ellipsis, agent_badge, dot, format_bytes, format_cost, format_span, format_tokens, icon,
    icon_button, short_path, state_color, state_label, tip,
};
use super::controls::{menu_panel, menu_row, menu_separator};
use super::dashboard::sparkline;
use super::editor::EditorView;
use super::label::label;
use super::limits::{
    context_text, level, meter, now_ms, percent, session_note, stale_note, tooltip_lines, week_note,
};
use super::scrollbar::scrollbar;
use super::settings::Section;
use super::updates::Phase;
use super::workspace::{GAP, Overlay, ROOT_NAME, Root, Side};
use crate::agents::{AgentKind, AgentState, LiveAgent};
use crate::assets::Icon;
use crate::config::Settings;
use crate::layout::{Axis, Divider, PaneId, Rect};
use crate::limits::{ContextUse, Limits, Window as LimitWindow};
#[cfg(target_os = "macos")]
use crate::platform;
use crate::terminal::view::TerminalView;
use crate::theme::{ActiveTheme, Theme, alpha, hex};
use crate::usage::SessionUsage;

const SIDEBAR_WIDTH: f32 = 248.0;
const TOPBAR_HEIGHT: f32 = 42.0;
const PANE_HEADER: f32 = 30.0;
/// Espacio para los botones de ventana de macOS.
const TRAFFIC_LIGHTS: f32 = 82.0;

/// Lo que se ve a la izquierda del nombre de una pestaña.
#[derive(Clone, Copy)]
enum Mark {
    Dot(Hsla),
    Icon(Icon, f32, Hsla),
}

impl Mark {
    fn render(self) -> AnyElement {
        match self {
            Mark::Dot(color) => dot(color, 7.).into_any_element(),
            Mark::Icon(image, size, color) => icon(image, size, color).into_any_element(),
        }
    }
}

/// Pestaña que se está arrastrando para cambiarla de sitio.
#[derive(Clone)]
struct DraggedTab {
    id: u64,
    name: SharedString,
    mark: Mark,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        div()
            .flex()
            .items_center()
            .gap(px(7.))
            .h(px(28.))
            .min_w(px(90.))
            .max_w(px(220.))
            .px(px(10.))
            .rounded(px(8.))
            .bg(hex(t.raised))
            .border_1()
            .border_color(hex(t.border_strong))
            .shadow_lg()
            .text_size(px(12.))
            .text_color(hex(t.text))
            .child(self.mark.render())
            .child(div().min_w_0().ellipsis().child(label(self.name.clone())))
    }
}

/// Cómo se nombra un panel fuera de él.
struct PaneLabel {
    title: String,
    detail: String,
}

fn pane_label(v: &TerminalView) -> PaneLabel {
    let cwd = v
        .cwd()
        .map(|p| short_path(&p.to_string_lossy()))
        .unwrap_or_else(|| "terminal".into());
    if let Some(a) = &v.process.agent {
        // Los agentes anuncian su tarea en el título, precedida de un adorno.
        let task = v
            .title_since(a.started_ms)
            .map(|t| t.trim_start_matches(|c: char| !c.is_alphanumeric()).trim())
            .filter(|t| !t.is_empty() && !t.eq_ignore_ascii_case(a.kind.label()))
            .unwrap_or_default()
            .to_string();
        return PaneLabel {
            title: if task.is_empty() {
                a.kind.label().into()
            } else {
                task
            },
            detail: cwd,
        };
    }
    match v.running_command() {
        Some(cmd) => PaneLabel {
            title: cmd.lines().next().unwrap_or_default().to_string(),
            detail: cwd,
        },
        None => PaneLabel {
            title: cwd,
            detail: String::new(),
        },
    }
}

impl Root {
    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let agents = self.live_agents(cx);
        let agent_rows: Vec<AnyElement> = agents
            .iter()
            .filter_map(|id| self.render_agent_row(*id, &theme, cx))
            .collect();

        div()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(TOPBAR_HEIGHT))
                    .flex_none()
                    .flex()
                    .items_center()
                    .pr(px(10.))
                    .child(div().flex_1().h_full().titlebar_area())
                    .child(
                        icon_button("hide-sidebar", Icon::Sidebar, crate::actions::with_key("Ocultar barra lateral", "cmd-b"), &theme)
                            .on_click(cx.listener(|r, _, _, cx| {
                                r.sidebar = false;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(8.))
                    .child(self.render_root_row(&theme, cx)),
            )
            .child(div().h(px(8.)).flex_none())
            .child(
                section("Proyectos", &theme).child(
                    icon_button("add-project", Icon::Plus, "Añadir carpeta", &theme)
                        .on_click(cx.listener(|r, _, _, cx| r.choose_project_folder(cx))),
                ),
            )
            .child(self.render_projects(&theme, cx))
            .child(div().h(px(8.)).flex_none())
            .child(
                section("Agentes", &theme).when(!agents.is_empty(), |d| {
                    d.child(
                        div()
                            .px(px(6.))
                            .rounded_full()
                            .bg(theme.wash(0.1))
                            .text_size(px(10.))
                            .text_color(hex(theme.muted))
                            .child(agents.len().to_string()),
                    )
                }),
            )
            .child(
                div()
                    .id("agents")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .px(px(8.))
                    .overflow_y_scroll()
                    .track_scroll(&self.agents_scroll)
                    .children(agent_rows)
                    .when(agents.is_empty(), |d| {
                        d.child(
                            div()
                                .px(px(8.))
                                .py(px(4.))
                                .text_size(px(12.))
                                .text_color(hex(theme.faint))
                                .child("Abre Claude, Codex u otro agente en un panel y aparecerá aquí."),
                        )
                    })
                    .child(scrollbar("agents-bar", &self.agents_scroll)),
            )
            .children(self.render_update(&theme, cx))
            .child(self.render_usage(&theme, cx))
    }

    /// Aviso de una versión nueva: lleva a Configuración → Acerca de.
    fn render_update(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let updater = self.updater.read(cx);
        let text = match &updater.phase {
            Phase::Available(r) | Phase::Manual(r, _) => {
                format!("Larviterm {} disponible", r.version)
            }
            Phase::Downloading(r, f) => format!("Descargando {} · {:.0} %", r.version, f * 100.0),
            Phase::Ready(_) if updater.waiting => "Reinicio al acabar los agentes".into(),
            Phase::Ready(r) => format!("Reinicia para usar la {}", r.version),
            _ => return None,
        };
        Some(
            div()
                .id("update-card")
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .mx(px(8.))
                .mt(px(6.))
                .px(px(10.))
                .py(px(7.))
                .rounded(px(8.))
                .bg(alpha(theme.accent, 0.12))
                .cursor_pointer()
                .hover(|s| s.bg(alpha(theme.accent, 0.2)))
                .text_size(px(12.))
                .text_color(hex(theme.text))
                .child(icon(Icon::Download, 13., hex(theme.accent)))
                .child(div().flex_1().min_w_0().ellipsis().child(text))
                .on_click(cx.listener(|root, _, window, cx| {
                    root.open_settings(Some(Section::About), window, cx)
                }))
                .into_any_element(),
        )
    }

    /// Fila de Raíz: la terminal de siempre, fuera de los proyectos.
    fn render_root_row(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let space = self.space_of(None);
        let open = space.is_some();
        let active = space == Some(self.active) && self.overlay.is_none();
        let ws = space.map(|i| &self.workspaces[i]);
        let mut kinds = Vec::new();
        let mut attention = false;
        for id in ws.map(|w| w.panes()).unwrap_or_default() {
            attention |= self.manual_waits(id, cx);
            let Some(view) = self.pane(id).map(|v| v.read(cx)) else {
                continue;
            };
            attention |= view.attention;
            if let Some(a) = &view.process.agent
                && !kinds.contains(&a.kind)
            {
                kinds.push(a.kind);
            }
        }
        let mut detail = ws
            .and_then(|w| self.label_of(w.tab().active, cx))
            .map(|l| {
                if l.detail.is_empty() {
                    l.title
                } else {
                    l.detail
                }
            })
            .unwrap_or_else(|| "~".into());
        let tabs = ws.map_or(0, |w| w.tabs.len());
        if tabs > 1 {
            detail = format!("{tabs} pestañas · {detail}");
        }

        div()
            .id("root-space")
            .group("root-space")
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(9.))
            .h(px(40.))
            .px(px(8.))
            .rounded(px(8.))
            .cursor_pointer()
            .when(active, |d| d.bg(theme.wash(0.14)))
            .hover(|s| s.bg(theme.wash(0.1)))
            .when(active, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(-4.))
                        .top(px(11.))
                        .w(px(3.))
                        .h(px(18.))
                        .rounded_full()
                        .bg(hex(theme.accent)),
                )
            })
            .child(icon(
                Icon::Terminal,
                15.,
                hex(if open { theme.accent } else { theme.faint }),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(if active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(hex(if open { theme.text } else { theme.muted }))
                            .child(ROOT_NAME),
                    )
                    .child(
                        div()
                            .ellipsis()
                            .text_size(px(11.))
                            .text_color(hex(theme.faint))
                            .child(label(detail)),
                    ),
            )
            .when(attention, |d| {
                d.child(icon(Icon::Bell, 12., hex(theme.warning)))
            })
            .children(
                kinds
                    .into_iter()
                    .take(3)
                    .map(|k| agent_badge(k, px(18.), theme)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .invisible()
                    .absolute()
                    .right(px(6.))
                    .rounded(px(6.))
                    .bg(hex(theme.raised))
                    .group_hover("root-space", |s| s.visible())
                    .child(
                        icon_button(
                            "root-tab",
                            Icon::Plus,
                            crate::actions::with_key("Nueva terminal en Raíz", "cmd-n"),
                            theme,
                        )
                        .on_click(cx.listener(|r, _, w, cx| {
                            cx.stop_propagation();
                            r.open_root(w, cx);
                        })),
                    )
                    .children(space.map(|i| {
                        icon_button("root-close", Icon::Close, "Cerrar sus pestañas", theme)
                            .on_click(cx.listener(move |r, _, w, cx| {
                                cx.stop_propagation();
                                r.close_workspace(i, w, cx);
                            }))
                    })),
            )
            .on_click(cx.listener(|r, e: &gpui::ClickEvent, w, cx| {
                if r.rename.is_none() && !e.is_right_click() {
                    r.visit_root(w, cx);
                }
            }))
            .into_any_element()
    }

    fn render_agent_row(
        &self,
        id: PaneId,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let view = self.pane(id)?.read(cx);
        let a = view.process.agent.clone()?;
        let usage = view.usage.clone();
        let attention = view.attention;
        let names = pane_label(view);
        let has_plan = self.limits.of(a.kind).is_some();
        let context = self.context_of(&a);
        let detail = self.agent_tooltip(&a, usage.as_ref());
        Some(
            div()
                .id(("agent", id))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(9.))
                .h(px(42.))
                .px(px(8.))
                .rounded(px(8.))
                .cursor_pointer()
                .hover(|s| s.bg(theme.wash(0.1)))
                .tooltip(move |_, cx| tip(detail.clone().into(), cx))
                .child(agent_badge(a.kind, px(24.), theme))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .child(
                            div()
                                .ellipsis()
                                .text_size(px(12.))
                                .text_color(hex(theme.text))
                                .child(label(if names.title == a.kind.label() {
                                    format!("{} · {}", names.title, names.detail)
                                } else {
                                    names.title
                                })),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(state_label(a.state, self.tick, theme))
                                .children(context.map(|c| {
                                    div()
                                        .ellipsis()
                                        .text_size(px(11.))
                                        .text_color(hex(theme.faint))
                                        .child(label(format!("ctx {}", percent(c.used))))
                                })),
                        ),
                )
                .when(attention && a.state != AgentState::NeedsInput, |d| {
                    d.child(icon(Icon::Check, 12., hex(theme.good)))
                })
                // El uso del plan ya está en la tarjeta inferior; aquí solo va el de
                // los agentes que no lo publican.
                .children(usage.filter(|_| !has_plan).map(|u| {
                    div()
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(hex(theme.faint))
                        .child(format!("{} tokens", format_tokens(u.tokens)))
                }))
                .on_click(cx.listener(move |r, _, w, cx| r.reveal(id, w, cx)))
                .into_any_element(),
        )
    }

    /// Título y detalle de un panel, sea terminal o editor.
    fn label_of(&self, id: PaneId, cx: &gpui::App) -> Option<PaneLabel> {
        if let Some(v) = self.pane(id) {
            return Some(pane_label(v.read(cx)));
        }
        if let Some(m) = self.manual(id) {
            let m = m.read(cx);
            return Some(PaneLabel {
                title: "Modo Manual".into(),
                detail: short_path(&m.cwd().to_string_lossy()),
            });
        }
        let e = self.editor(id)?.read(cx);
        let folder = e.path().parent().unwrap_or(e.path());
        let root = self
            .projects
            .owner(folder)
            .map(|p| p.path.clone())
            .or_else(|| crate::projects::repository(folder));
        // Relativa al proyecto, que ya se sabe cuál es.
        let detail = match root.and_then(|r| folder.strip_prefix(r).ok().map(|p| p.to_path_buf())) {
            Some(rest) if rest.as_os_str().is_empty() => String::new(),
            Some(rest) => rest.display().to_string(),
            None => short_path(&folder.to_string_lossy()),
        };
        Some(PaneLabel {
            title: e.name(),
            detail,
        })
    }

    /// Contexto ocupado por la conversación de un agente.
    fn context_of(&self, a: &LiveAgent) -> Option<ContextUse> {
        self.limits.contexts.get(a.session_id.as_ref()?).copied()
    }

    fn agent_tooltip(&self, a: &LiveAgent, usage: Option<&SessionUsage>) -> String {
        let now = now_ms();
        let mut lines = vec![format!(
            "{} · abierto hace {}",
            a.kind.label(),
            format_span(now - a.started_ms)
        )];
        match (self.context_of(a), usage) {
            (Some(c), _) => lines.push(context_text(&c)),
            (None, Some(u)) => lines.push(format!("Contexto: {} tokens", format_tokens(u.context))),
            (None, None) => {}
        }
        if let Some(l) = self.limits.of(a.kind) {
            lines.extend(tooltip_lines(&l, now));
        }
        if let Some(u) = usage {
            lines.push(format!(
                "{} · {} tokens en {} respuestas{}",
                u.model,
                format_tokens(u.tokens),
                u.responses,
                if a.session_id.is_none() {
                    " (aproximado por carpeta)"
                } else {
                    ""
                }
            ));
        }
        lines.push(format!(
            "CPU {:.0}% · {}",
            a.cpu_percent,
            format_bytes(a.memory)
        ));
        lines.join("\n")
    }

    /// El agente del panel activo, con el consumo de su conversación.
    fn focused_agent(&self, cx: &gpui::App) -> Option<(LiveAgent, Option<SessionUsage>)> {
        if self.workspaces.is_empty() {
            return None;
        }
        let view = self.pane(self.active_pane())?.read(cx);
        Some((view.process.agent.clone()?, view.usage.clone()))
    }

    /// Tarjeta inferior. Con un agente en el panel activo, lo suyo: el uso del
    /// plan si lo publica, su conversación y lo de hoy. Sin él, lo de todos.
    fn render_usage(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let usage = self.usage.read(cx);
        let report = usage.report.clone();
        let progress = usage.progress;
        let tracking = usage.enabled();
        let open = self.stats_open();
        let now = now_ms();
        let focus = self.focused_agent(cx);
        let kind = focus.as_ref().map(|(a, _)| a.kind);
        let conversation = focus.and_then(|(_, u)| u);
        let plans: Vec<(AgentKind, Limits)> = match kind {
            Some(k) => self.limits.of(k).map(|l| vec![(k, l)]).unwrap_or_default(),
            None => [AgentKind::Claude, AgentKind::Codex]
                .into_iter()
                .filter_map(|k| Some((k, self.limits.of(k)?)))
                .collect(),
        };
        let several = plans.len() > 1;
        // Hay un Claude abierto que todavía no ha publicado nada.
        let waiting = plans.is_empty()
            && Settings::get(cx).config.agents.plan_limits
            && match kind {
                Some(k) => k == AgentKind::Claude,
                None => self.live_agents(cx).into_iter().any(|id| {
                    self.pane(id).is_some_and(|v| {
                        let agent = &v.read(cx).process.agent;
                        agent.as_ref().is_some_and(|a| a.kind == AgentKind::Claude)
                    })
                }),
            };
        // De los agentes que no sabemos leer no hay nada que contar.
        let readable = kind.is_none_or(AgentKind::has_usage);
        let today: Option<(u64, [u64; 24])> = report.as_ref().map(|r| match kind {
            Some(k) => r
                .today_by_agent
                .get(k.id())
                .map_or((0, [0; 24]), |t| (t.tokens, t.hours)),
            None => (r.today_tokens, r.today_hours),
        });

        let gauge = |title: String, w: &LimitWindow, note: String| {
            let used = w.used_now(now);
            div()
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .justify_between()
                        .text_size(px(12.))
                        .child(div().text_color(hex(theme.text)).child(title))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if used >= 75.0 {
                                    level(used, theme)
                                } else {
                                    hex(theme.text)
                                })
                                .child(percent(used)),
                        ),
                )
                .child(meter(used, theme))
                .child(
                    div()
                        .ellipsis()
                        .text_size(px(11.))
                        .text_color(hex(theme.muted))
                        .child(label(note)),
                )
        };
        let small =
            |text: String, color: u32| div().text_size(px(11.)).text_color(hex(color)).child(text);
        let line = |text: String, color: u32| {
            div()
                .ellipsis()
                .text_size(px(11.))
                .text_color(hex(color))
                .child(label(text))
        };
        let big = |value: String, caption: &str| {
            div()
                .flex()
                .items_baseline()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(18.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(hex(theme.text))
                        .child(value),
                )
                .child(small(caption.into(), theme.muted))
        };
        let body: Vec<AnyElement> = match (progress, today) {
            (Some(p), _) => vec![
                small(
                    format!("Indexando registros… {:.0}%", p * 100.0),
                    theme.muted,
                )
                .into_any_element(),
            ],
            _ if !readable => vec![
                small(
                    format!(
                        "Larviterm no sabe leer el consumo de {}.",
                        kind.map_or("este agente", AgentKind::label)
                    ),
                    theme.faint,
                )
                .into_any_element(),
            ],
            (None, Some((tokens, _))) => {
                let today = format!("{} tokens hoy", format_tokens(tokens));
                match (&conversation, plans.is_empty()) {
                    (Some(u), true) => vec![
                        big(format_tokens(u.tokens), "tokens en esta sesión").into_any_element(),
                        line(conversation_note(u), theme.muted).into_any_element(),
                        line(today, theme.muted).into_any_element(),
                    ],
                    (Some(u), false) => vec![
                        line(conversation_line(u), theme.muted).into_any_element(),
                        line(today, theme.muted).into_any_element(),
                    ],
                    (None, true) => {
                        vec![big(format_tokens(tokens), "tokens hoy").into_any_element()]
                    }
                    (None, false) => vec![line(today, theme.muted).into_any_element()],
                }
            }
            (None, None) if tracking => {
                vec![small("Leyendo registros…".into(), theme.muted).into_any_element()]
            }
            (None, None) => {
                vec![small("Estadísticas desactivadas".into(), theme.muted).into_any_element()]
            }
        };

        div()
            .id("usage-card")
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(9.))
            .m(px(8.))
            .p(px(10.))
            .rounded(px(10.))
            .bg(theme.wash(0.08))
            .border_1()
            .border_color(if open {
                alpha(theme.accent, 0.7)
            } else {
                theme.wash(0.12)
            })
            .cursor_pointer()
            .hover(|s| s.bg(theme.wash(0.08)))
            .tooltip(|_, cx| {
                tip(
                    crate::actions::with_key("Estadísticas de agentes", "cmd-u").into(),
                    cx,
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(11.))
                    .text_color(hex(theme.muted))
                    .child(match (kind, plans.as_slice()) {
                        (Some(k), _) | (None, &[(k, _)]) => format!("Uso de {}", k.label()),
                        _ => "Uso de agentes".into(),
                    })
                    .child(icon(Icon::Chart, 13., hex(theme.muted))),
            )
            .children(plans.iter().map(|(kind, l)| {
                let name = |text: &str| {
                    if several {
                        format!("{text} · {}", kind.label())
                    } else {
                        text.to_string()
                    }
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .children(
                        l.session
                            .as_ref()
                            .map(|w| gauge(name("Sesión"), w, session_note(w, now))),
                    )
                    .children(
                        l.week
                            .as_ref()
                            .map(|w| gauge(name("Semana"), w, week_note(w, now))),
                    )
                    .children(stale_note(l, now).map(|t| small(t, theme.faint)))
            }))
            .when(waiting, |d| {
                d.child(small(
                    "Tu límite aparece tras la próxima respuesta de un Claude que abras aquí."
                        .into(),
                    theme.faint,
                ))
            })
            .children(body)
            .children(
                today
                    .filter(|_| readable)
                    .map(|(_, hours)| sparkline(&hours, theme)),
            )
            .on_click(cx.listener(|r, _, w, cx| r.toggle_stats(w, cx)))
    }

    fn render_topbar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let ws = self.workspace();
        // Hueco para los semáforos de macOS cuando no hay barra lateral.
        let inset = cfg!(target_os = "macos") && !self.sidebar && !window.is_fullscreen();
        let many = ws.tabs.len() > 1;
        let tabs: Vec<AnyElement> = ws
            .tabs
            .iter()
            .enumerate()
            .map(|(i, tab)| {
                let selected = i == ws.active && self.overlay.is_none();
                let name = self
                    .label_of(tab.active, cx)
                    .map(|l| l.title)
                    .unwrap_or_default();
                let editor = self.editor(tab.active).map(|e| e.read(cx));
                let file = editor.map(file_glyph);
                let preview = editor.is_some_and(|e| e.preview);
                let unsaved = tab
                    .root
                    .panes()
                    .into_iter()
                    .any(|p| self.editor(p).is_some_and(|e| e.read(cx).is_dirty()));
                let rank = |s: AgentState| match s {
                    AgentState::NeedsInput => 2,
                    AgentState::Working => 1,
                    AgentState::Idle => 0,
                };
                let agent = tab
                    .root
                    .panes()
                    .into_iter()
                    .filter_map(|p| self.pane(p)?.read(cx).process.agent.clone())
                    .max_by_key(|a| rank(a.state));
                let manual = tab
                    .root
                    .panes()
                    .into_iter()
                    .filter_map(|p| self.manual(p)?.read(cx).state())
                    .max_by_key(|s| rank(*s));
                let is_manual = self.manual(tab.active).is_some();
                let attention = tab
                    .root
                    .panes()
                    .iter()
                    .any(|p| self.pane(*p).is_some_and(|v| v.read(cx).attention))
                    || (!selected && manual == Some(AgentState::NeedsInput));
                let mark = match (agent.as_ref().map(|a| a.state).or(manual), is_manual) {
                    (Some(state), _) => Mark::Dot(if attention {
                        hex(theme.warning)
                    } else {
                        state_color(state, &theme)
                    }),
                    (None, true) => Mark::Icon(Icon::Review, 13., hex(theme.faint)),
                    (None, false) => match file {
                        Some((image, tint)) => Mark::Icon(image, 14., tint.color(&theme)),
                        None => Mark::Icon(Icon::Terminal, 13., hex(theme.faint)),
                    },
                };
                let id = tab.id;
                let group = format!("tab-{id}");
                let drag = DraggedTab {
                    id,
                    name: name.clone().into(),
                    mark,
                };
                let drop_tint = alpha(theme.accent, 0.14);
                div()
                    .id(("tab", id))
                    .group(group.clone())
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .h(px(28.))
                    .min_w(px(90.))
                    .max_w(px(220.))
                    .pl(px(10.))
                    .pr(px(4.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .text_color(hex(if selected { theme.text } else { theme.muted }))
                    .when(selected, |d| d.bg(theme.wash(0.14)))
                    .hover(|s| s.bg(theme.wash(0.1)))
                    .child(mark.render())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .ellipsis()
                            // En cursiva: la sustituirá el próximo archivo.
                            .when(preview, |d| d.italic())
                            .child(label(name)),
                    )
                    .when(unsaved, |d| d.child(dot(hex(theme.accent), 6.)))
                    .child(
                        icon_button(
                            ("close-tab", id),
                            Icon::Close,
                            crate::actions::with_key("Cerrar pestaña", "cmd-shift-w"),
                            &theme,
                        )
                        .size(px(20.))
                        .when(!many, |d| d.invisible())
                        .when(many, |d| d.invisible().group_hover(group, |s| s.visible()))
                        .on_click(cx.listener(move |r, _, w, cx| {
                            cx.stop_propagation();
                            r.close_tab(id, w, cx);
                        })),
                    )
                    // Arrastrada sobre otra, ocupa su sitio.
                    .when(many, |d| {
                        d.on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
                            .drag_over::<DraggedTab>(move |s, _, _, _| s.bg(drop_tint))
                            .on_drop(cx.listener(move |r, d: &DraggedTab, w, cx| {
                                r.move_tab(d.id, id, w, cx)
                            }))
                    })
                    .on_click(cx.listener(move |r, _, w, cx| r.select_tab(i, w, cx)))
                    .into_any_element()
            })
            .collect();

        div()
            .h(px(TOPBAR_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .pl(px(if inset { 0. } else { GAP }))
            // En Windows los botones de la ventana llegan hasta el borde.
            .pr(px(if cfg!(windows) { 0. } else { GAP + 2. }))
            // Alrededor de los semáforos también se mueve la ventana (el ancho
            // descuenta el `gap`).
            .when(inset, |d| {
                d.child(
                    div()
                        .flex_none()
                        .w(px(TRAFFIC_LIGHTS - 4.))
                        .h_full()
                        .titlebar_area(),
                )
            })
            .when(!self.sidebar, |d| {
                d.child(
                    icon_button(
                        "show-sidebar",
                        Icon::Sidebar,
                        crate::actions::with_key("Mostrar barra lateral", "cmd-b"),
                        &theme,
                    )
                    .on_click(cx.listener(|r, _, _, cx| {
                        r.sidebar = true;
                        cx.notify();
                    })),
                )
            })
            .child(
                div()
                    .id("tabs")
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .min_w_0()
                    .overflow_x_scroll()
                    .children(tabs),
            )
            .child(
                icon_button("new-tab", Icon::Plus, "Nueva pestaña…", &theme)
                    .when(self.new_tab_menu.is_some(), |d| d.bg(theme.wash(0.12)))
                    .on_click(cx.listener(|r, e: &gpui::ClickEvent, _, cx| {
                        // Justo debajo de la barra, alineado con el botón.
                        let at = e.position();
                        r.new_tab_menu = Some(gpui::point(at.x - px(14.), px(TOPBAR_HEIGHT - 4.)));
                        cx.notify();
                    })),
            )
            .child(div().flex_1().h_full().titlebar_area())
            .child(
                div()
                    .id("open-palette")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .h(px(26.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.wash(0.1))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .text_color(hex(theme.muted))
                    .hover(|s| s.bg(theme.wash(0.1)))
                    .child(icon(Icon::Search, 13., hex(theme.faint)))
                    .child("Comandos")
                    .child(
                        div()
                            .text_color(hex(theme.faint))
                            .child(crate::actions::label("cmd-p")),
                    )
                    .on_click(|_, w, cx| {
                        w.dispatch_action(Box::new(crate::actions::TogglePalette), cx)
                    }),
            )
            .child(
                icon_button(
                    "top-split-r",
                    Icon::SplitRight,
                    crate::actions::with_key("Dividir a la derecha", "cmd-d"),
                    &theme,
                )
                .on_click(cx.listener(|r, _, w, cx| {
                    r.split(r.active_pane(), Axis::Horizontal, w, cx);
                })),
            )
            .child(
                icon_button(
                    "top-split-d",
                    Icon::SplitDown,
                    crate::actions::with_key("Dividir hacia abajo", "cmd-shift-d"),
                    &theme,
                )
                .on_click(cx.listener(|r, _, w, cx| {
                    r.split(r.active_pane(), Axis::Vertical, w, cx);
                })),
            )
            .child(
                icon_button(
                    "top-stats",
                    Icon::Chart,
                    crate::actions::with_key("Estadísticas de agentes", "cmd-u"),
                    &theme,
                )
                .when(self.stats_open(), |d| d.bg(theme.wash(0.12)))
                .on_click(cx.listener(|r, _, w, cx| r.toggle_stats(w, cx))),
            )
            .child(
                icon_button(
                    "top-files",
                    Icon::Files,
                    crate::actions::with_key("Archivos", "cmd-shift-e"),
                    &theme,
                )
                .when(self.side == Some(Side::Files), |d| d.bg(theme.wash(0.12)))
                .on_click(cx.listener(|r, _, w, cx| r.toggle_side(Side::Files, w, cx))),
            )
            .child(
                icon_button(
                    "top-sessions",
                    Icon::History,
                    crate::actions::with_key("Historial de sesiones", "cmd-shift-h"),
                    &theme,
                )
                .when(self.side == Some(Side::Sessions), |d| {
                    d.bg(theme.wash(0.12))
                })
                .on_click(cx.listener(|r, _, w, cx| r.toggle_side(Side::Sessions, w, cx))),
            )
            .child(
                icon_button(
                    "top-changes",
                    Icon::Branch,
                    crate::actions::with_key("Cambios", "cmd-shift-g"),
                    &theme,
                )
                .when(self.side == Some(Side::Changes), |d| d.bg(theme.wash(0.12)))
                .on_click(cx.listener(|r, _, w, cx| r.toggle_side(Side::Changes, w, cx))),
            )
            .child(
                icon_button(
                    "top-pulls",
                    Icon::PullRequest,
                    crate::actions::with_key("Pull requests", "cmd-alt-g"),
                    &theme,
                )
                .when(self.side == Some(Side::PullRequests), |d| {
                    d.bg(theme.wash(0.12))
                })
                .on_click(cx.listener(|r, _, w, cx| r.toggle_side(Side::PullRequests, w, cx))),
            )
            .child(
                icon_button(
                    "top-settings",
                    Icon::Settings,
                    crate::actions::with_key("Configuración", "cmd-,"),
                    &theme,
                )
                .when(self.settings_open(), |d| d.bg(theme.wash(0.12)))
                .on_click(cx.listener(|r, _, w, cx| r.open_settings(None, w, cx))),
            )
            .when(cfg!(windows), |d| d.child(window_controls(window, &theme)))
    }

    /// Panel derecho, con su borde para redimensionarlo.
    fn render_side(&self, side: Side, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let dragging = self.resizing_side;
        div()
            .relative()
            .flex_none()
            .w(px(self.side_width))
            .h_full()
            .pl(px(GAP))
            .child(match side {
                Side::Files => self.files.clone().into_any_element(),
                Side::Changes => self.changes.clone().into_any_element(),
                Side::Sessions => self.sessions.clone().into_any_element(),
                Side::PullRequests => self.pulls.clone().into_any_element(),
            })
            .child(
                div()
                    .id("side-edge")
                    .group("side-edge")
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(GAP))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorStyle::ResizeLeftRight)
                    .child(
                        div()
                            .w(px(2.))
                            .h(px(36.))
                            .rounded_full()
                            .bg(hex(if dragging {
                                theme.accent
                            } else {
                                theme.border_strong
                            }))
                            .when(!dragging, |d| {
                                d.invisible().group_hover("side-edge", |s| s.visible())
                            }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|r, _, _, cx| {
                            cx.stop_propagation();
                            r.resizing_side = true;
                            cx.notify();
                        }),
                    ),
            )
    }

    fn render_panes(&self, cx: &mut Context<Self>) -> Div {
        let tab = self.workspace().tab();
        let area = self.area_rect();
        let base = div().relative().size_full();
        if area.w <= 1.0 || area.h <= 1.0 {
            return base;
        }
        if tab.zoomed {
            return base.children(self.render_pane(tab.active, area, true, true, cx));
        }
        let layout = tab.root.layout(area, GAP);
        let many = layout.panes.len() > 1;
        let panes: Vec<AnyElement> = layout
            .panes
            .iter()
            .filter_map(|(id, rect)| self.render_pane(*id, *rect, many, false, cx))
            .collect();
        let dividers: Vec<AnyElement> = layout
            .dividers
            .into_iter()
            .enumerate()
            .map(|(i, d)| self.render_divider(i, d, cx))
            .collect();
        base.children(panes).children(dividers)
    }

    fn render_divider(&self, i: usize, divider: Divider, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let r = divider.rect;
        let horizontal = divider.axis == Axis::Horizontal;
        let dragging = self
            .drag
            .as_ref()
            .is_some_and(|d| d.divider.path == divider.path && d.divider.index == divider.index);
        let path = (divider.path.clone(), divider.index);
        div()
            .id(("divider", i))
            .group(format!("div-{i}"))
            .absolute()
            .left(px(r.x))
            .top(px(r.y))
            .w(px(r.w))
            .h(px(r.h))
            .flex()
            .items_center()
            .justify_center()
            .cursor(if horizontal {
                CursorStyle::ResizeLeftRight
            } else {
                CursorStyle::ResizeUpDown
            })
            .child(
                div()
                    .rounded_full()
                    .bg(hex(if dragging {
                        theme.accent
                    } else {
                        theme.border_strong
                    }))
                    .when(horizontal, |d| d.w(px(2.)).h(px(36.)))
                    .when(!horizontal, |d| d.h(px(2.)).w(px(36.)))
                    .when(!dragging, |d| {
                        d.invisible()
                            .group_hover(format!("div-{i}"), |s| s.visible())
                    }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |root, e: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    // Doble clic: reparte el espacio por igual.
                    if e.click_count == 2 {
                        root.equalize_split(&path.0, cx);
                    } else {
                        root.begin_drag(divider.clone(), e.position);
                        cx.notify();
                    }
                }),
            )
            .into_any_element()
    }

    fn render_pane(
        &self,
        id: PaneId,
        rect: Rect,
        many: bool,
        zoomed: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        let active = id == self.active_pane();
        let (content, attention) = match (self.pane(id), self.editor(id), self.manual(id)) {
            (Some(v), _, _) => (v.clone().into_any_element(), v.read(cx).attention),
            (None, Some(e), _) => (e.clone().into_any_element(), false),
            (None, None, Some(m)) => (
                m.clone().into_any_element(),
                m.read(cx).state() == Some(AgentState::NeedsInput),
            ),
            (None, None, None) => return None,
        };
        let border = if attention && !active {
            alpha(theme.warning, 0.8)
        } else if active && many {
            alpha(theme.accent, 0.55)
        } else {
            hex(theme.border)
        };
        Some(
            div()
                .absolute()
                .left(px(rect.x))
                .top(px(rect.y))
                .w(px(rect.w))
                .h(px(rect.h))
                .flex()
                .flex_col()
                .rounded(px(10.))
                .bg(hex(theme.surface))
                .border_1()
                .border_color(border)
                .overflow_hidden()
                .child(self.render_pane_header(id, rect.w, active, many, zoomed, cx)?)
                .child(div().flex_1().min_h_0().child(content))
                // Los paneles sin foco se atenúan ligeramente.
                .when(many && !active, |d| {
                    d.child(div().absolute().inset_0().bg(alpha(
                        theme.backdrop,
                        if theme.is_dark { 0.22 } else { 0.12 },
                    )))
                })
                .into_any_element(),
        )
    }

    fn render_pane_header(
        &self,
        id: PaneId,
        width: f32,
        active: bool,
        many: bool,
        zoomed: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        let names = self.label_of(id, cx)?;
        let (agent, usage) = match self.pane(id) {
            Some(v) => {
                let v = v.read(cx);
                (v.process.agent.clone(), v.usage.clone())
            }
            None => (None, None),
        };
        let file = self.editor(id).map(|e| file_glyph(e.read(cx)));
        let manual = self.manual(id).map(|m| m.read(cx).state());
        let group = format!("pane-{id}");
        let roomy = width > 420.0;
        let manual_status = manual.flatten().map(|state| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .child(state_label(state, self.tick, &theme))
        });

        let status = agent.as_ref().map(|a| {
            let detail = self.agent_tooltip(a, usage.as_ref());
            let now = now_ms();
            let session = self.limits.of(a.kind).and_then(|l| l.session);
            let context = match (self.context_of(a), &usage) {
                (Some(c), _) => Some(format!("ctx {}", percent(c.used))),
                (None, Some(u)) => Some(format!("{} ctx", format_tokens(u.context))),
                (None, None) => None,
            };
            let spent = usage
                .as_ref()
                .map(|u| format!("{} tokens", format_tokens(u.tokens)));
            div()
                .id(("agent-status", id))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(10.))
                .tooltip(move |_, cx| tip(detail.clone().into(), cx))
                .child(state_label(a.state, self.tick, &theme))
                .when(roomy, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .text_size(px(11.))
                            .text_color(hex(theme.muted))
                            .children(context)
                            .map(|d| match session {
                                Some(w) => {
                                    let used = w.used_now(now);
                                    d.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .child("Sesión")
                                            .child(div().w(px(34.)).child(meter(used, &theme)))
                                            .child(
                                                div()
                                                    .text_color(level(used, &theme))
                                                    .child(percent(used)),
                                            ),
                                    )
                                    .child(
                                        match w.left_ms(now) {
                                            Some(ms) => format!("quedan {}", format_span(ms)),
                                            None => "reiniciada".into(),
                                        },
                                    )
                                }
                                None => d.children(spent),
                            }),
                    )
                })
        });

        Some(
            div()
                .id(("pane-header", id))
                .group(group.clone())
                .relative()
                .h(px(PANE_HEADER))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .pl(px(10.))
                .pr(px(4.))
                .border_b_1()
                .border_color(hex(theme.border))
                .text_size(px(12.))
                .text_color(hex(if active { theme.text } else { theme.muted }))
                .child(match (&agent, file, manual) {
                    (Some(a), _, _) => agent_badge(a.kind, px(18.), &theme).into_any_element(),
                    (None, Some((image, tint)), _) => {
                        icon(image, 15., tint.color(&theme)).into_any_element()
                    }
                    (None, None, Some(_)) => {
                        icon(Icon::Review, 14., hex(theme.accent)).into_any_element()
                    }
                    (None, None, None) => {
                        icon(Icon::Terminal, 13., hex(theme.faint)).into_any_element()
                    }
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().ellipsis().child(label(names.title)))
                        .when(roomy && !names.detail.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .max_w(px(160.))
                                    .ellipsis()
                                    .text_size(px(11.))
                                    .text_color(hex(theme.faint))
                                    .child(label(names.detail)),
                            )
                        }),
                )
                .children(status.map(|s| s.pr(px(8.))))
                .children(manual_status.map(|s| s.pr(px(8.))))
                .child(
                    // Los botones aparecen encima del estado al pasar el ratón.
                    div()
                        .absolute()
                        .right(px(4.))
                        .flex()
                        .flex_none()
                        .pl(px(6.))
                        .bg(hex(theme.surface))
                        .when(!zoomed, |d| {
                            d.invisible().group_hover(group, |s| s.visible())
                        })
                        .child(
                            icon_button(
                                ("split-r", id),
                                Icon::SplitRight,
                                "Dividir a la derecha",
                                &theme,
                            )
                            .on_click(cx.listener(
                                move |r, _, w, cx| {
                                    r.split(id, Axis::Horizontal, w, cx);
                                },
                            )),
                        )
                        .child(
                            icon_button(
                                ("split-d", id),
                                Icon::SplitDown,
                                "Dividir hacia abajo",
                                &theme,
                            )
                            .on_click(cx.listener(
                                move |r, _, w, cx| {
                                    r.split(id, Axis::Vertical, w, cx);
                                },
                            )),
                        )
                        .when(many, |d| {
                            d.child(
                                icon_button(
                                    ("zoom", id),
                                    if zoomed {
                                        Icon::Minimize
                                    } else {
                                        Icon::Maximize
                                    },
                                    if zoomed {
                                        crate::actions::with_key("Restaurar", "cmd-shift-enter")
                                    } else {
                                        crate::actions::with_key("Ampliar", "cmd-shift-enter")
                                    },
                                    &theme,
                                )
                                .on_click(cx.listener(
                                    move |r, _, w, cx| {
                                        r.toggle_zoom(id, w, cx);
                                    },
                                )),
                            )
                        })
                        .child(
                            icon_button(
                                ("close-pane", id),
                                Icon::Close,
                                crate::actions::with_key("Cerrar panel", "cmd-w"),
                                &theme,
                            )
                            .on_click(cx.listener(move |r, _, w, cx| r.close_pane(id, w, cx))),
                        ),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |r, e: &gpui::MouseDownEvent, w, cx| {
                        if e.click_count == 2 {
                            r.toggle_zoom(id, w, cx);
                        } else {
                            r.reveal(id, w, cx);
                        }
                    }),
                )
                .into_any_element(),
        )
    }
}

impl Root {
    /// Menú del botón +: una terminal, una con un agente o el Modo Manual.
    fn render_new_tab_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let position = self.new_tab_menu?;
        let theme = cx.theme().clone();
        let row = |id: gpui::ElementId, theme: &Theme| menu_row(id, true, theme).gap(px(9.));
        let mut panel = menu_panel(&theme).min_w(px(250.)).child(
            row("new-terminal".into(), &theme)
                .child(div().w(px(18.)).flex().justify_center().child(icon(
                    Icon::Terminal,
                    13.,
                    hex(theme.muted),
                )))
                .child(div().flex_1().child("Terminal"))
                .child(
                    div()
                        .text_color(hex(theme.faint))
                        .child(crate::actions::label("cmd-t")),
                )
                .on_click(cx.listener(|r, _, w, cx| r.new_tab(w, cx))),
        );
        let agents = self.installed_agents().to_vec();
        if !agents.is_empty() {
            panel = panel.child(menu_separator(&theme)).child(
                div()
                    .px(px(14.))
                    .pb(px(3.))
                    .text_size(px(11.))
                    .text_color(hex(theme.faint))
                    .child("Con un agente"),
            );
            for kind in agents {
                panel = panel.child(
                    row(("new-agent", kind as usize).into(), &theme)
                        .child(agent_badge(kind, px(18.), &theme))
                        .child(div().flex_1().child(kind.label()))
                        .on_click(cx.listener(move |r, _, w, cx| r.new_agent_tab(kind, w, cx))),
                );
            }
        }
        panel = panel.child(menu_separator(&theme)).child(
            row("new-manual".into(), &theme)
                .h(px(44.))
                .child(div().w(px(18.)).flex().justify_center().child(icon(
                    Icon::Review,
                    14.,
                    hex(theme.accent),
                )))
                .child(
                    div().flex_1().flex().flex_col().child("Modo Manual").child(
                        div()
                            .text_size(px(11.))
                            .text_color(hex(theme.faint))
                            .child("Apruebas cada cambio antes de que se escriba"),
                    ),
                )
                .on_click(cx.listener(|r, _, w, cx| r.new_manual_tab(w, cx))),
        );
        let panel = panel.on_mouse_down_out(cx.listener(|r, _, w, cx| {
            r.new_tab_menu = None;
            r.focus_active(w, cx);
        }));
        Some(gpui::deferred(
            gpui::anchored()
                .position(position)
                .snap_to_window_with_margin(px(8.))
                .child(panel),
        ))
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // El último panel se cerró y la app está saliendo.
        if self.workspaces.is_empty() {
            return div();
        }
        let theme = cx.theme().clone();
        let opacity = Settings::get(cx).config.window.opacity;
        let entity = cx.entity();

        let content: AnyElement = match &self.overlay {
            Some((Overlay::Stats(v), _)) => v.clone().into_any_element(),
            Some((Overlay::Settings(v), _)) => v.clone().into_any_element(),
            Some((Overlay::Diff(v), _)) => v.clone().into_any_element(),
            None => self.render_panes(cx).into_any_element(),
        };
        let root = div()
            .key_context("Larviterm")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .bg(alpha(theme.backdrop, opacity))
            .font_family(".SystemUIFont")
            .text_color(hex(theme.text))
            .line_height(relative(1.35));
        self.with_actions(root, cx)
            .on_mouse_move(cx.listener(|r, e: &MouseMoveEvent, w, cx| r.on_drag(e, w, cx)))
            // Con el menú abierto, cualquier tecla lo cierra.
            .capture_key_down(cx.listener(|r, e: &gpui::KeyDownEvent, w, cx| {
                if r.new_tab_menu.is_some() && e.keystroke.key == "escape" {
                    r.new_tab_menu = None;
                    cx.stop_propagation();
                    r.focus_active(w, cx);
                }
                if r.terminal_menu.is_some() {
                    r.close_terminal_menu(w, cx);
                    if e.keystroke.key == "escape" {
                        cx.stop_propagation();
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|r, _: &MouseUpEvent, _, cx| r.end_drag(cx)),
            )
            .when(self.sidebar, |d| d.child(self.render_sidebar(cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.render_topbar(window, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .pb(px(GAP + 2.))
                            .pr(px(GAP + 2.))
                            .pl(px(if self.sidebar { 0. } else { GAP + 2. }))
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .child(
                                        canvas(
                                            move |bounds, window, cx| {
                                                let changed = entity.update(cx, |r, _| {
                                                    let changed = r.area != bounds;
                                                    r.set_area(bounds);
                                                    changed
                                                });
                                                // El reparto usa el área del cuadro anterior.
                                                if changed {
                                                    let entity = entity.clone();
                                                    window.on_next_frame(move |_, cx| {
                                                        entity.update(cx, |_, cx| cx.notify())
                                                    });
                                                }
                                            },
                                            |_, _, _, _| {},
                                        )
                                        .absolute()
                                        .size_full(),
                                    )
                                    .child(content),
                            )
                            .children(self.side.map(|side| self.render_side(side, cx))),
                    ),
            )
            .children(self.render_project_menu(cx))
            .children(self.render_new_tab_menu(cx))
            .children(self.render_terminal_menu(window, cx))
            .children(self.render_dialog(cx))
            .children(self.palette.as_ref().map(|(p, _)| {
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .justify_center()
                    .items_start()
                    .pt(px(90.))
                    .bg(alpha(theme.backdrop, 0.45))
                    .occlude()
                    .child(p.clone())
            }))
            .children(self.toast.clone().map(|t| {
                div()
                    .absolute()
                    .bottom(px(22.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px(px(14.))
                            .py(px(8.))
                            .rounded(px(9.))
                            .bg(hex(theme.raised))
                            .border_1()
                            .border_color(hex(theme.border_strong))
                            .shadow_lg()
                            .text_size(px(12.))
                            .child(t),
                    )
            }))
    }
}

fn section(title: &'static str, theme: &Theme) -> Div {
    div()
        .h(px(28.))
        .flex_none()
        .flex()
        .items_center()
        .justify_between()
        .pl(px(16.))
        .pr(px(10.))
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(hex(theme.faint))
        .child(title)
}

fn file_glyph(e: &EditorView) -> (Icon, crate::files::kind::Tint) {
    super::files::glyph(&e.name(), false, false)
}

/// Zona de la barra superior que se comporta como una barra de título: arrastra
/// la ventana, y con doble clic hace lo que el usuario tenga configurado en macOS.
trait TitlebarArea: Sized {
    fn titlebar_area(self) -> Self;
}

impl TitlebarArea for Div {
    #[cfg(target_os = "macos")]
    fn titlebar_area(self) -> Self {
        self.on_mouse_down(MouseButton::Left, |e, window, cx| {
            if e.click_count == 2 {
                window.titlebar_double_click();
            } else {
                platform::drag_window(window, cx);
            }
        })
    }

    /// Windows la trata como su barra de título: arrastrar, doble clic para
    /// maximizar y encajar en los bordes de la pantalla.
    #[cfg(not(target_os = "macos"))]
    fn titlebar_area(self) -> Self {
        // Tapa lo de detrás: si no, la raíz, que toma el foco con cada clic, lo
        // daría por atendido y GPUI no se lo pasaría a Windows (ni arrastre ni
        // doble clic). Lo mismo con los botones de `window_controls`.
        self.window_control_area(gpui::WindowControlArea::Drag)
            .occlude()
    }
}

/// Minimizar, maximizar y cerrar, dibujados como los de Windows 11.
fn window_controls(window: &Window, theme: &Theme) -> impl IntoElement + use<> {
    use std::sync::OnceLock;
    // Los iconos de Windows 11, o los de Windows 10 si no están.
    static FONT: OnceLock<&'static str> = OnceLock::new();
    let font = *FONT.get_or_init(|| {
        let names = window.text_system().all_font_names();
        if names.iter().any(|n| n == "Segoe Fluent Icons") {
            "Segoe Fluent Icons"
        } else {
            "Segoe MDL2 Assets"
        }
    });
    let button = |id: &'static str, glyph: &'static str, area, close: bool| {
        let theme = theme.clone();
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .w(px(46.))
            .h_full()
            .font_family(font)
            .text_size(px(10.))
            .text_color(hex(theme.muted))
            .hover(move |s| {
                if close {
                    s.bg(gpui::rgb(0xc42b1c)).text_color(gpui::white())
                } else {
                    s.bg(theme.wash(0.1)).text_color(hex(theme.text))
                }
            })
            .window_control_area(area)
            // Ver `titlebar_area`: el clic tiene que llegar a Windows.
            .occlude()
            .child(glyph)
    };
    use gpui::WindowControlArea::{Close, Max, Min};
    let restore = window.is_maximized();
    div()
        .flex()
        .flex_none()
        .h_full()
        .ml(px(6.))
        .child(button("win-min", "\u{E921}", Min, false))
        .child(button(
            "win-max",
            if restore { "\u{E923}" } else { "\u{E922}" },
            Max,
            false,
        ))
        .child(button("win-close", "\u{E8BB}", Close, true))
}

/// Modelo, respuestas y costo de una conversación.
fn conversation_note(u: &SessionUsage) -> String {
    let mut parts = Vec::new();
    if !u.model.is_empty() {
        parts.push(u.model.clone());
    }
    parts.push(responses(u.responses));
    if u.priced && u.cost > 0.0 {
        parts.push(format_cost(u.cost));
    }
    parts.join(" · ")
}

/// En una línea, cuando el plan ocupa la tarjeta: tokens y costo o, sin
/// precio, respuestas.
fn conversation_line(u: &SessionUsage) -> String {
    let extra = if u.priced && u.cost > 0.0 {
        format_cost(u.cost)
    } else {
        responses(u.responses)
    };
    format!("Esta sesión: {} tokens · {extra}", format_tokens(u.tokens))
}

fn responses(n: u64) -> String {
    format!("{n} {}", if n == 1 { "respuesta" } else { "respuestas" })
}
