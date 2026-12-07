//! Panel de estadísticas de los agentes de IA.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, Hsla, ScrollHandle, SharedString, Window,
    div, prelude::*, px, relative,
};

use super::components::{
    Ellipsis, agent_badge, dot, format_cost, format_span, format_tokens, group, icon_button,
    short_path, tip,
};
use super::controls::{segment, segmented};
use super::label::label;
use super::scrollbar::scrollbar;
use crate::agents::AgentKind;
use crate::assets::Icon;
use crate::theme::{ActiveTheme, Theme, hex};
use crate::usage::report::{Bucket, Slice, Totals};
use crate::usage::{Filter, Range, Report, Request, Service, Update};

/// Modelo compartido: el último informe y el canal hacia el hilo indexador.
pub struct UsageModel {
    service: Option<Service>,
    pub report: Option<Arc<Report>>,
    pub progress: Option<f32>,
    pub error: Option<SharedString>,
    pub filter: Filter,
}

pub enum UsageEvent {
    Live(std::collections::HashMap<crate::layout::PaneId, crate::usage::SessionUsage>),
}

impl EventEmitter<UsageEvent> for UsageModel {}

impl UsageModel {
    pub fn new(
        service: Option<(Service, async_channel::Receiver<Update>)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let service = service.map(|(service, updates)| {
            cx.spawn(async move |this, cx| {
                while let Ok(update) = updates.recv().await {
                    let done = this.update(cx, |m: &mut UsageModel, cx| m.apply(update, cx));
                    if done.is_err() {
                        break;
                    }
                }
            })
            .detach();
            service
        });
        Self {
            service,
            report: None,
            progress: None,
            error: None,
            filter: Filter::default(),
        }
    }

    pub fn enabled(&self) -> bool {
        self.service.is_some()
    }

    pub fn send(&self, request: Request) {
        if let Some(s) = &self.service {
            s.send(request);
        }
    }

    pub fn set_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        if filter != self.filter {
            self.filter = filter.clone();
            self.send(Request::SetFilter(filter));
            cx.notify();
        }
    }

    fn apply(&mut self, update: Update, cx: &mut Context<Self>) {
        match update {
            Update::Report(r) => {
                self.report = Some(Arc::from(r));
                self.progress = None;
            }
            Update::Progress(p) => self.progress = (p < 1.0).then_some(p),
            Update::Failed(e) => self.error = Some(e.into()),
            Update::Live(live) => cx.emit(UsageEvent::Live(live)),
        }
        cx.notify();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Metric {
    Cost,
    Tokens,
}

pub enum DashboardEvent {
    Close,
}

pub struct Dashboard {
    usage: Entity<UsageModel>,
    metric: Metric,
    /// Agentes instalados: tienen su filtro aunque aún no haya datos.
    installed: Vec<AgentKind>,
    scroll: ScrollHandle,
}

impl EventEmitter<DashboardEvent> for Dashboard {}

impl Dashboard {
    pub fn new(
        usage: Entity<UsageModel>,
        installed: Vec<AgentKind>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&usage, |_, _, cx| cx.notify()).detach();
        Self {
            usage,
            metric: Metric::Cost,
            installed,
            scroll: ScrollHandle::new(),
        }
    }

    fn value(&self, cost: f64, tokens: u64) -> f64 {
        match self.metric {
            Metric::Cost => cost,
            Metric::Tokens => tokens as f64,
        }
    }

    fn format(&self, value: f64) -> String {
        match self.metric {
            Metric::Cost => format_cost(value),
            Metric::Tokens => format_tokens(value as u64),
        }
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let filter = self.usage.read(cx).filter.clone();
        let progress = self.usage.read(cx).progress;

        let ranges = Range::ALL.map(|r| {
            let usage = self.usage.clone();
            let filter = filter.clone();
            segment(("range", r as usize), r.label(), r == filter.range, &theme).on_click(
                move |_, _, cx| {
                    let next = Filter {
                        range: r,
                        agent: filter.agent.clone(),
                    };
                    usage.update(cx, |m, cx| m.set_filter(next, cx));
                },
            )
        });
        let metrics = [(Metric::Cost, "Costo"), (Metric::Tokens, "Tokens")].map(|(m, label)| {
            segment(("metric", m as usize), label, m == self.metric, &theme).on_click(cx.listener(
                move |d, _, _, cx| {
                    d.metric = m;
                    cx.notify();
                },
            ))
        });

        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Uso de agentes"),
            )
            .children(progress.map(|p| {
                div()
                    .text_size(px(12.))
                    .text_color(hex(theme.muted))
                    .child(format!("Indexando registros… {:.0}%", p * 100.0))
            }))
            .child(div().flex_1())
            .child(segmented(&theme).children(metrics))
            .child(segmented(&theme).children(ranges))
            .child(
                icon_button(
                    "stats-close",
                    Icon::Close,
                    "Volver a las terminales",
                    &theme,
                )
                .on_click(cx.listener(|_, _, _, cx| cx.emit(DashboardEvent::Close))),
            )
    }

    fn agent_filters(&self, report: &Report, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let filter = self.usage.read(cx).filter.clone();
        // Los chips no dependen del filtro activo: si no, al elegir uno
        // desaparecerían los demás. Los menos comunes, solo si están instalados.
        let main = [AgentKind::Claude, AgentKind::Codex, AgentKind::OpenCode];
        let mut ids: Vec<String> = AgentKind::ALL
            .into_iter()
            .filter(|a| a.has_usage() && (main.contains(a) || self.installed.contains(a)))
            .map(|a| a.id().to_string())
            .collect();
        for s in &report.agents {
            if !ids.contains(&s.key) {
                ids.push(s.key.clone());
            }
        }
        let chip = |id: usize, agent: Option<AgentKind>, name: &str, value: Option<String>| {
            let selected = filter.agent == value;
            let usage = self.usage.clone();
            let range = filter.range;
            div()
                .id(("agent-filter", id))
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(26.))
                .px(px(10.))
                .rounded_full()
                .border_1()
                .cursor_pointer()
                .text_size(px(12.))
                .border_color(hex(if selected {
                    theme.accent
                } else {
                    theme.border_strong
                }))
                .text_color(hex(if selected { theme.text } else { theme.muted }))
                .hover(|s| s.bg(hex(theme.hover)))
                .children(agent.map(|a| dot(theme.series_color(a), 7.)))
                .child(name.to_string())
                .on_click(move |_, _, cx| {
                    let next = Filter {
                        range,
                        agent: value.clone(),
                    };
                    usage.update(cx, |m, cx| m.set_filter(next, cx));
                })
        };
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .gap(px(6.))
            .child(chip(0, None, "Todos", None))
            .children(ids.into_iter().enumerate().map(|(i, id)| {
                let kind = AgentKind::from_id(&id);
                let label = kind.map_or(id.clone(), |k| k.label().to_string());
                chip(i + 1, kind, &label, Some(id))
            }))
    }

    fn kpis(&self, r: &Report, theme: &Theme) -> impl IntoElement + use<> {
        let t = &r.totals;
        let prev = r.previous.as_ref();
        let cost_note = if t.unpriced_tokens > 0 {
            format!(
                "Estimado a precio de API. {} tokens sin precio no se incluyen: añádelo en Configuración → Agentes.",
                format_tokens(t.unpriced_tokens)
            )
        } else {
            "Estimado a precio de API; con un plan de suscripción no es lo que pagas.".into()
        };
        let hit = t.cache_hit();
        div()
            .flex()
            .flex_none()
            .gap(px(12.))
            .child(kpi(
                "Costo estimado",
                format_cost(t.cost),
                delta(t, prev, |t| t.cost),
                cost_note,
                theme,
            ))
            .child(kpi(
                "Tokens",
                format_tokens(t.tokens()),
                delta(t, prev, |t| t.tokens() as f64),
                format!(
                    "Entrada {} · salida {} · caché leída {} · caché escrita {}",
                    format_tokens(t.input),
                    format_tokens(t.output),
                    format_tokens(t.cache_read),
                    format_tokens(t.cache_write)
                ),
                theme,
            ))
            .child(kpi(
                "Sesiones",
                group(t.sessions),
                delta(t, prev, |t| t.sessions as f64),
                format!("{} respuestas de modelos", group(t.responses)),
                theme,
            ))
            .child(kpi(
                "Aciertos de caché",
                hit.map_or("—".into(), |h| format!("{:.0}%", h * 100.0)),
                None,
                "Parte del prompt leída de caché, mucho más barata que la entrada nueva.".into(),
                theme,
            ))
    }

    fn chart(&self, r: &Report, theme: &Theme) -> impl IntoElement + use<> {
        const HEIGHT: f32 = 168.0;
        let total = |b: &Bucket| -> f64 { b.by_agent.values().map(|v| self.value(v.0, v.1)).sum() };
        let max = r.buckets.iter().map(total).fold(0.0, f64::max);
        let top = nice_ceiling(max);
        let n = r.buckets.len();
        // Agentes en orden fijo de paleta: el color sigue a la entidad.
        let agents: Vec<AgentKind> = AgentKind::ALL
            .into_iter()
            .filter(|a| r.agents.iter().any(|s| s.key == a.id()))
            .collect();
        let gap = if n > 60 {
            1.
        } else if n > 20 {
            2.
        } else {
            6.
        };
        let label_every = n.div_ceil(12).max(1);

        let columns = r.buckets.iter().enumerate().map(|(i, b)| {
            let mut segments: Vec<(AgentKind, f64)> = agents
                .iter()
                .filter_map(|a| {
                    let v = b.by_agent.get(a.id())?;
                    Some((*a, self.value(v.0, v.1)))
                })
                .filter(|s| s.1 > 0.0)
                .collect();
            let mut lines = vec![(None, b.long_label.clone(), self.format(total(b)))];
            for (a, v) in &segments {
                lines.push((Some(*a), a.label().to_string(), self.format(*v)));
            }
            segments.reverse();
            let count = segments.len();
            div()
                .id(("bar", i))
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .justify_end()
                .items_center()
                .rounded(px(4.))
                .hover(|s| s.bg(hex(theme.hover)))
                .tooltip(move |_, cx| chart_tip(lines.clone(), cx))
                .child(
                    div()
                        .w_full()
                        .max_w(px(24.))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .children(segments.into_iter().enumerate().map(|(k, (a, v))| {
                            let h = (v / top * HEIGHT as f64) as f32;
                            div()
                                .w_full()
                                .h(px(h.max(1.5)))
                                .bg(theme.series_color(a))
                                // Solo el extremo del dato se redondea.
                                .when(k == 0 || count == 1, |d| d.rounded_t(px(3.)))
                        })),
                )
        });

        let grid = [1.0, 0.5, 0.0].map(|f| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(HEIGHT * (1.0 - f as f32)))
                .h(px(1.))
                .bg(hex(theme.border))
        });
        let axis = [1.0, 0.5, 0.0].map(|f| {
            div()
                .absolute()
                .right_0()
                .top(px(HEIGHT * (1.0 - f as f32) - 7.))
                .text_size(px(10.))
                .text_color(hex(theme.faint))
                .child(if f == 0.0 {
                    "0".to_string()
                } else {
                    self.format(top * f)
                })
        });

        let title = match r.filter.range {
            Range::Today => "Consumo por hora",
            _ if r
                .buckets
                .first()
                .is_some_and(|b| b.long_label.starts_with("Semana")) =>
            {
                "Consumo por semana"
            }
            _ => "Consumo por día",
        };
        card(theme)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(card_title(title, theme))
                    .when(agents.len() > 1, |d| {
                        d.child(div().flex().gap(px(14.)).children(agents.iter().map(|a| {
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_size(px(11.))
                                .text_color(hex(theme.muted))
                                .child(
                                    div()
                                        .size(px(8.))
                                        .rounded(px(2.))
                                        .bg(theme.series_color(*a)),
                                )
                                .child(a.label())
                        })))
                    }),
            )
            .child(if max > 0.0 {
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .w(px(44.))
                            .h(px(HEIGHT))
                            .children(axis),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                div().relative().h(px(HEIGHT)).children(grid).child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .flex()
                                        .gap(px(gap))
                                        .children(columns),
                                ),
                            )
                            .child(div().flex().gap(px(gap)).children(
                                r.buckets.iter().enumerate().map(|(i, b)| {
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .h(px(14.))
                                        .flex()
                                        .justify_center()
                                        .whitespace_nowrap()
                                        .text_size(px(10.))
                                        .text_color(hex(theme.faint))
                                        .when(i % label_every == 0, |d| d.child(b.label.clone()))
                                }),
                            )),
                    )
                    .into_any_element()
            } else {
                empty(
                    match self.metric {
                        Metric::Cost => "Sin costo registrado en este periodo.",
                        Metric::Tokens => "Sin actividad en este periodo.",
                    },
                    theme,
                )
            })
    }

    fn breakdown(
        &self,
        id: &'static str,
        title: &'static str,
        slices: &[Slice],
        theme: &Theme,
        name: impl Fn(&str) -> String,
        color: impl Fn(&str) -> Hsla,
    ) -> Div {
        let mut rows: Vec<&Slice> = slices.iter().collect();
        let is_other = |s: &Slice| s.key.starts_with("Otros (");
        rows.sort_by(|a, b| {
            is_other(a)
                .cmp(&is_other(b))
                .then(
                    self.value(b.cost, b.tokens)
                        .total_cmp(&self.value(a.cost, a.tokens)),
                )
                .then(b.tokens.cmp(&a.tokens))
        });
        let max = rows
            .iter()
            .map(|s| self.value(s.cost, s.tokens))
            .fold(0.0, f64::max);
        let body: AnyElement = if rows.is_empty() {
            empty("Sin actividad en este periodo.", theme)
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .children(rows.into_iter().enumerate().map(|(i, s)| {
                    let v = self.value(s.cost, s.tokens);
                    let share = if max > 0.0 { (v / max) as f32 } else { 0.0 };
                    let shown = if self.metric == Metric::Cost && !s.priced {
                        "sin precio".to_string()
                    } else {
                        self.format(v)
                    };
                    let detail = format!(
                        "{} · {} tokens · {} respuestas",
                        s.key,
                        format_tokens(s.tokens),
                        group(s.responses)
                    );
                    div()
                        .id((id, i))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .tooltip(move |_, cx| tip(detail.clone().into(), cx))
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .gap(px(10.))
                                .text_size(px(12.))
                                .child(div().ellipsis().child(label(name(&s.key))))
                                .child(div().flex_none().text_color(hex(theme.muted)).child(shown)),
                        )
                        .child(
                            div()
                                .h(px(5.))
                                .w_full()
                                .rounded(px(2.5))
                                .bg(hex(theme.border))
                                .when(share > 0.0, |d| {
                                    d.child(
                                        div()
                                            .h_full()
                                            .w(relative(share.max(0.01)))
                                            .rounded(px(2.5))
                                            .bg(color(&s.key)),
                                    )
                                }),
                        )
                }))
                .into_any_element()
        };
        card(theme)
            .flex_1()
            .min_w_0()
            .child(card_title(title, theme))
            .child(body)
    }

    fn heatmap(&self, r: &Report, theme: &Theme) -> Div {
        const DAYS: [&str; 7] = ["Lun", "Mar", "Mié", "Jue", "Vie", "Sáb", "Dom"];
        let max = r.heat.iter().flatten().copied().max().unwrap_or(0);
        let level = |v: u32| -> Hsla {
            if v == 0 || max == 0 {
                return hex(theme.heat[0]);
            }
            // Escala de raíz: un pico no debe borrar el resto de la semana.
            let f = (v as f32 / max as f32).sqrt();
            hex(theme.heat[1 + ((f * 4.0).ceil() as usize - 1).min(3)])
        };
        let rows = r.heat.iter().enumerate().map(|(d, hours)| {
            div()
                .flex()
                .items_center()
                .gap(px(3.))
                .child(
                    div()
                        .w(px(28.))
                        .flex_none()
                        .text_size(px(10.))
                        .text_color(hex(theme.faint))
                        .child(DAYS[d]),
                )
                .children(hours.iter().enumerate().map(|(h, v)| {
                    let text: SharedString = format!(
                        "{} {h:02}:00 · {} {}",
                        DAYS[d],
                        group(*v as u64),
                        if *v == 1 { "respuesta" } else { "respuestas" }
                    )
                    .into();
                    div()
                        .id(("heat", d * 24 + h))
                        .flex_1()
                        .h(px(15.))
                        .rounded(px(3.))
                        .bg(level(*v))
                        .tooltip(move |_, cx| tip(text.clone(), cx))
                }))
        });
        card(theme)
            .flex_1()
            .min_w_0()
            .child(card_title("Cuándo trabajan", theme))
            .child(
                div().flex().flex_col().gap(px(3.)).children(rows).child(
                    div()
                        .flex()
                        .pl(px(31.))
                        .text_size(px(10.))
                        .text_color(hex(theme.faint))
                        .children(
                            [0, 6, 12, 18].map(|h| div().flex_1().child(format!("{h:02}:00"))),
                        ),
                ),
            )
    }

    fn tools(&self, r: &Report, theme: &Theme) -> Div {
        let max = r.tools.first().map_or(1, |t| t.1.max(1));
        let body: AnyElement = if r.tools.is_empty() {
            empty("Ninguna herramienta invocada.", theme)
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(7.))
                .children(r.tools.iter().map(|(name, n)| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .text_size(px(12.))
                        .child(
                            div()
                                .w(px(140.))
                                .flex_none()
                                .ellipsis()
                                .child(label(tool_name(name))),
                        )
                        .child(
                            div().flex_1().h(px(5.)).child(
                                div()
                                    .h_full()
                                    .w(relative((*n as f32 / max as f32).max(0.01)))
                                    .rounded(px(2.5))
                                    .bg(hex(theme.heat[3])),
                            ),
                        )
                        .child(
                            div()
                                .w(px(52.))
                                .flex_none()
                                .text_right()
                                .text_color(hex(theme.muted))
                                .child(group(*n)),
                        )
                }))
                .into_any_element()
        };
        card(theme)
            .flex_1()
            .min_w_0()
            .child(card_title("Herramientas más usadas", theme))
            .child(body)
    }

    fn sessions(&self, r: &Report, theme: &Theme) -> Div {
        let now = chrono::Utc::now().timestamp_millis();
        let rows = r.sessions.iter().map(|s| {
            let kind = AgentKind::from_id(&s.agent);
            let cell = |w: f32, text: String| {
                div()
                    .w(px(w))
                    .flex_none()
                    .text_right()
                    .text_color(hex(theme.muted))
                    .child(text)
            };
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(30.))
                .border_t_1()
                .border_color(hex(theme.border))
                .text_size(px(12.))
                .children(kind.map(|k| agent_badge(k, px(18.), theme)))
                .child(
                    div()
                        .w(px(180.))
                        .flex_none()
                        .ellipsis()
                        .child(label(short_path(&s.project))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .ellipsis()
                        .text_color(hex(theme.faint))
                        .child(label(s.model.clone())),
                )
                .child(cell(80., format_tokens(s.tokens)))
                .child(cell(
                    70.,
                    if s.priced {
                        format_cost(s.cost)
                    } else {
                        "—".into()
                    },
                ))
                .child(cell(70., format_span(s.duration_ms)))
                .child(cell(90., format!("hace {}", format_span(now - s.last_ms))))
        });
        let header = |w: f32, t: &'static str| div().w(px(w)).flex_none().text_right().child(t);
        let body: AnyElement = if r.sessions.is_empty() {
            empty("Sin sesiones en este periodo.", theme)
        } else {
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .h(px(24.))
                        .text_size(px(10.))
                        .text_color(hex(theme.faint))
                        .child(div().w(px(18.)).flex_none())
                        .child(div().w(px(180.)).flex_none().child("Proyecto"))
                        .child(div().flex_1().child("Modelo"))
                        .child(header(80., "Tokens"))
                        .child(header(70., "Costo"))
                        .child(header(70., "Duración"))
                        .child(header(90., "Última vez")),
                )
                .children(rows)
                .into_any_element()
        };
        card(theme)
            .child(card_title("Sesiones recientes", theme))
            .child(body)
    }

    fn runs(&self, r: &Report, theme: &Theme) -> Div {
        let body: AnyElement = if r.runs.is_empty() {
            empty(
                "Cuando abras un agente en un panel, aquí verás cuánto tiempo estuvo abierto y cuánto trabajó.",
                theme,
            )
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .children(r.runs.iter().map(|(agent, open, busy)| {
                    let kind = AgentKind::from_id(agent);
                    let pct = if *open > 0 {
                        *busy as f64 * 100.0 / *open as f64
                    } else {
                        0.0
                    };
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .children(kind.map(|k| agent_badge(k, px(18.), theme)))
                        .child(
                            div().flex_1().min_w_0().ellipsis().child(label(
                                kind.map_or(agent.clone(), |k| k.label().to_string()),
                            )),
                        )
                        .child(div().text_color(hex(theme.muted)).child(format!(
                            "{} activo de {} ({pct:.0}%)",
                            format_span(*busy),
                            format_span(*open)
                        )))
                }))
                .into_any_element()
        };
        card(theme)
            .flex_1()
            .min_w_0()
            .child(card_title("Tiempo en Larviterm", theme))
            .child(body)
    }
}

impl Render for Dashboard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let usage = self.usage.read(cx);
        let (report, error, enabled) = (usage.report.clone(), usage.error.clone(), usage.enabled());
        let body: AnyElement = match (report, error) {
            _ if !enabled => empty(
                "Las estadísticas están desactivadas. Actívalas en Configuración → Agentes.",
                &theme,
            ),
            (_, Some(e)) => empty_owned(format!("No se pudo leer el uso: {e}"), &theme),
            (None, None) => empty("Leyendo los registros de tus agentes…", &theme),
            (Some(r), None) => div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(self.agent_filters(&r, cx))
                .child(self.kpis(&r, &theme))
                .child(self.chart(&r, &theme))
                .child(
                    div()
                        .flex()
                        .gap(px(12.))
                        .child(self.breakdown(
                            "by-agent",
                            "Por agente",
                            &r.agents,
                            &theme,
                            |k| AgentKind::from_id(k).map_or(k.to_string(), |a| a.label().into()),
                            |k| {
                                AgentKind::from_id(k)
                                    .map_or(hex(theme.faint), |a| theme.series_color(a))
                            },
                        ))
                        .child(self.breakdown(
                            "by-model",
                            "Por modelo",
                            &r.models,
                            &theme,
                            |k| k.to_string(),
                            |_| hex(theme.heat[3]),
                        ))
                        .child(self.breakdown(
                            "by-project",
                            "Por proyecto",
                            &r.projects,
                            &theme,
                            short_path,
                            |_| hex(theme.heat[3]),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(12.))
                        .child(self.heatmap(&r, &theme))
                        .child(self.tools(&r, &theme))
                        .child(self.runs(&r, &theme)),
                )
                .child(self.sessions(&r, &theme))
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
            .text_size(px(13.))
            .text_color(hex(theme.text))
            .child(
                div()
                    .flex_none()
                    .px(px(20.))
                    .py(px(14.))
                    .child(self.header(cx)),
            )
            .child(
                div()
                    .id("stats-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(px(20.))
                    .pb(px(20.))
                    .child(body)
                    .child(scrollbar("stats-bar", &self.scroll)),
            )
    }
}

fn card(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .p(px(14.))
        .rounded(px(10.))
        .bg(hex(theme.raised))
}

fn card_title(text: &'static str, theme: &Theme) -> Div {
    div()
        .text_size(px(12.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(hex(theme.muted))
        .child(text)
}

fn empty(text: &'static str, theme: &Theme) -> AnyElement {
    empty_owned(text.to_string(), theme)
}

fn empty_owned(text: String, theme: &Theme) -> AnyElement {
    div()
        .py(px(10.))
        .text_size(px(12.))
        .text_color(hex(theme.faint))
        .child(text)
        .into_any_element()
}

/// Variación respecto al mismo tramo del periodo anterior, en %.
fn delta(now: &Totals, prev: Option<&Totals>, f: impl Fn(&Totals) -> f64) -> Option<f64> {
    let before = f(prev?);
    (before > 0.0).then(|| (f(now) - before) / before * 100.0)
}

fn kpi(
    label: &'static str,
    value: String,
    delta: Option<f64>,
    detail: String,
    theme: &Theme,
) -> impl IntoElement + use<> {
    let detail: SharedString = detail.into();
    card(theme)
        .id(label)
        .flex_1()
        .min_w_0()
        .gap(px(6.))
        .tooltip(move |_, cx| tip(detail.clone(), cx))
        .child(card_title(label, theme))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(26.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(value),
                )
                .children(delta.map(|d| {
                    // Más o menos uso no es «bueno» ni «malo»: tono neutro.
                    let arrow = if d >= 0.0 { "↑" } else { "↓" };
                    div().text_size(px(11.)).text_color(hex(theme.muted)).child(
                        if d.abs() >= 1000.0 {
                            format!("{arrow} ×{:.0}", d / 100.0 + 1.0)
                        } else {
                            format!("{arrow} {:.0}%", d.abs())
                        },
                    )
                })),
        )
}

struct ChartTip(Vec<(Option<AgentKind>, String, String)>);

impl Render for ChartTip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        div().pt(px(6.)).child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .px(px(10.))
                .py(px(8.))
                .rounded(px(8.))
                .bg(hex(t.surface))
                .border_1()
                .border_color(hex(t.border_strong))
                .shadow_lg()
                .text_size(px(11.))
                .children(self.0.iter().map(|(agent, label, value)| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .children(
                            agent.map(|a| div().size(px(8.)).rounded(px(2.)).bg(t.series_color(a))),
                        )
                        .child(
                            div()
                                .flex_1()
                                .pr(px(16.))
                                .text_color(hex(if agent.is_some() { t.muted } else { t.text }))
                                .child(label.clone()),
                        )
                        .child(div().text_color(hex(t.text)).child(value.clone()))
                })),
        )
    }
}

fn chart_tip(lines: Vec<(Option<AgentKind>, String, String)>, cx: &mut App) -> gpui::AnyView {
    cx.new(|_| ChartTip(lines)).into()
}

/// Tope «redondo» para el eje.
fn nice_ceiling(max: f64) -> f64 {
    if max <= 0.0 {
        return 1.0;
    }
    let base = 10f64.powf(max.log10().floor());
    [1.0, 2.0, 2.5, 5.0, 10.0]
        .into_iter()
        .map(|m| m * base)
        .find(|v| *v >= max)
        .unwrap_or(max)
}

/// `mcp__servidor__herramienta` → `herramienta (servidor)`
fn tool_name(raw: &str) -> String {
    match raw.strip_prefix("mcp__").and_then(|r| r.split_once("__")) {
        Some((server, tool)) => format!("{tool} ({server})"),
        None => raw.to_string(),
    }
}

/// Mini-gráfica de las horas de hoy para la barra lateral.
pub fn sparkline(hours: &[u64; 24], theme: &Theme) -> impl IntoElement + use<> {
    let max = hours.iter().copied().max().unwrap_or(0).max(1) as f32;
    div()
        .flex()
        .items_end()
        .gap(px(2.))
        .h(px(22.))
        .children(hours.iter().map(|v| {
            let h = (*v as f32 / max * 22.0).max(2.0);
            div().flex_1().h(px(h)).rounded_t(px(1.5)).bg(if *v == 0 {
                theme.wash(0.14)
            } else {
                hex(theme.accent)
            })
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_ceiling() {
        assert_eq!(nice_ceiling(0.0), 1.0);
        assert_eq!(nice_ceiling(7.0), 10.0);
        assert_eq!(nice_ceiling(21.0), 25.0);
        assert_eq!(nice_ceiling(100.0), 100.0);
        assert!(nice_ceiling(1234.0) >= 1234.0);
    }

    #[test]
    fn deltas_and_tools() {
        let t = |cost| Totals {
            cost,
            ..Default::default()
        };
        assert_eq!(delta(&t(15.0), Some(&t(10.0)), |t| t.cost), Some(50.0));
        assert_eq!(delta(&t(15.0), Some(&t(0.0)), |t| t.cost), None);
        assert_eq!(tool_name("mcp__chrome__click"), "click (chrome)");
        assert_eq!(tool_name("Bash"), "Bash");
    }
}
