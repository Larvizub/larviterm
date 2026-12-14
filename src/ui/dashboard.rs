//! Panel de estadísticas de los agentes de IA.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, Hsla, ScrollHandle, SharedString, Window,
    div, prelude::*, px, relative,
};

use super::components::{
    Ellipsis, agent_badge, dot, format_cost, format_span, format_tokens, group, icon, icon_button,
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

    fn header(&self, report: Option<&Report>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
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
        let metrics = [(Metric::Cost, "Costo"), (Metric::Tokens, "Tokens")].map(|(m, text)| {
            segment(("metric", m as usize), text, m == self.metric, &theme).on_click(cx.listener(
                move |d, _, _, cx| {
                    d.metric = m;
                    cx.notify();
                },
            ))
        });

        let mut subtitle = report.map(period).unwrap_or_default();
        if let Some(p) = progress {
            let pct = p * 100.0;
            subtitle = if subtitle.is_empty() {
                format!("Indexando registros… {pct:.0}%")
            } else {
                format!("{subtitle} · indexando registros… {pct:.0}%")
            };
        }
        let has_subtitle = !subtitle.is_empty();
        // Todos los filtros juntos y fuera del desplazamiento: siempre a mano.
        let filters = report.map(|r| self.agent_filters(r, cx));

        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child("Uso de agentes"),
                            )
                            .when(has_subtitle, |d| {
                                d.child(
                                    div()
                                        .ellipsis()
                                        .text_size(px(12.))
                                        .text_color(hex(theme.muted))
                                        .child(label(subtitle)),
                                )
                            }),
                    )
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
                    ),
            )
            .children(filters)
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
            let hover = hex(theme.hover);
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
                .when(selected, |d| d.bg(hex(theme.raised)))
                .hover(move |s| s.bg(hover))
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
        let (cost_note, cost_footer) = if t.unpriced_tokens > 0 {
            let unpriced = format_tokens(t.unpriced_tokens);
            (
                format!(
                    "Estimado a precio de API. {unpriced} tokens sin precio no se incluyen: añádelo en Configuración → Agentes."
                ),
                format!("Sin contar {unpriced} tokens sin precio"),
            )
        } else {
            (
                "Estimado a precio de API; con un plan de suscripción no es lo que pagas.".into(),
                "Estimado a precio de API".into(),
            )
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
                footnote(cost_footer, theme),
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
                footnote(
                    format!(
                        "{} de salida · {} de entrada",
                        format_tokens(t.output),
                        format_tokens(t.input)
                    ),
                    theme,
                ),
                theme,
            ))
            .child(kpi(
                "Sesiones",
                group(t.sessions),
                delta(t, prev, |t| t.sessions as f64),
                "Conversaciones distintas con un agente en este periodo.".into(),
                footnote(
                    format!("{} respuestas de modelos", group(t.responses)),
                    theme,
                ),
                theme,
            ))
            .child(kpi(
                "Aciertos de caché",
                hit.map_or("—".into(), |h| format!("{:.0}%", h * 100.0)),
                None,
                "Parte del prompt leída de caché, mucho más barata que la entrada nueva.".into(),
                bar(hit.unwrap_or(0.0) as f32, hex(theme.accent), theme).into_any_element(),
                theme,
            ))
    }

    fn chart(&self, r: &Report, theme: &Theme) -> impl IntoElement + use<> {
        const HEIGHT: f32 = 180.0;
        let total = |b: &Bucket| -> f64 { b.by_agent.values().map(|v| self.value(v.0, v.1)).sum() };
        let totals: Vec<f64> = r.buckets.iter().map(total).collect();
        let max = totals.iter().copied().fold(0.0, f64::max);
        let peak = if max > 0.0 {
            totals.iter().position(|v| *v == max)
        } else {
            None
        };
        let (top, step) = nice_scale(max);
        let steps = ((top / step).round() as usize).max(1);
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

        let weekly = r
            .buckets
            .first()
            .is_some_and(|b| b.long_label.starts_with("Semana"));
        let (title, unit) = match r.filter.range {
            Range::Today => ("Consumo por hora", "por hora"),
            _ if weekly => ("Consumo por semana", "por semana"),
            _ => ("Consumo por día", "por día"),
        };
        let summary = peak.map(|i| {
            // En mitad de la frase: «(09:00–10:00)», «(semana del 3 nov 2026)».
            let long = &r.buckets[i].long_label;
            let long = long.strip_prefix("Hoy, ").unwrap_or(long);
            let when = long
                .strip_prefix("Semana")
                .map_or(long.to_string(), |rest| format!("semana{rest}"));
            if r.filter.range == Range::Today {
                format!("Máximo {} ({when})", self.format(max))
            } else {
                let average = totals.iter().sum::<f64>() / n.max(1) as f64;
                format!(
                    "Promedio {} {unit} · máximo {} ({when})",
                    self.format(average),
                    self.format(max)
                )
            }
        });

        let columns = r.buckets.iter().enumerate().map(|(i, b)| {
            let mut segments: Vec<(AgentKind, f64)> = agents
                .iter()
                .filter_map(|a| {
                    let v = b.by_agent.get(a.id())?;
                    Some((*a, self.value(v.0, v.1)))
                })
                .filter(|s| s.1 > 0.0)
                .collect();
            let mut lines = vec![(None, b.long_label.clone(), self.format(totals[i]))];
            for (a, v) in &segments {
                lines.push((Some(*a), a.label().to_string(), self.format(*v)));
            }
            segments.reverse();
            // Solo el máximo lleva su valor encima: el resto, en la pista.
            let cap = (Some(i) == peak).then(|| self.format(max));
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
                .children(cap.map(|v| {
                    div()
                        .pb(px(4.))
                        .whitespace_nowrap()
                        .text_size(px(10.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(hex(theme.muted))
                        .child(v)
                }))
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
                                .when(k == 0, |d| d.rounded_t(px(4.)))
                        })),
                )
        });

        let y = |k: usize| HEIGHT * (1.0 - k as f32 / steps as f32);
        let grid = (0..=steps).map(|k| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(y(k)))
                .h(px(1.))
                .bg(theme.wash(if k == 0 { 0.16 } else { 0.06 }))
        });
        let axis = (0..=steps).map(|k| {
            div()
                .absolute()
                .right_0()
                .top(px(y(k) - 7.))
                .whitespace_nowrap()
                .text_size(px(10.))
                .text_color(hex(theme.faint))
                .child(axis_label(k as f64 * step, step, top, self.metric))
        });

        card(theme)
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(card_title(Icon::Chart, title, theme))
                            .children(summary.map(|s| subtle(s, theme))),
                    )
                    .when(agents.len() > 1, |d| {
                        d.child(
                            div()
                                .flex()
                                .gap(px(14.))
                                .pt(px(2.))
                                .children(agents.iter().map(|a| {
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
                                })),
                        )
                    }),
            )
            .child(if max > 0.0 {
                div()
                    .flex()
                    .gap(px(8.))
                    // Sitio para la etiqueta del máximo.
                    .pt(px(12.))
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
                            .gap(px(8.))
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

    /// Reparto en barras horizontales. `ident` da el nombre y una marca opcional.
    fn breakdown(
        &self,
        glyph: Icon,
        title: &'static str,
        slices: &[Slice],
        theme: &Theme,
        ident: impl Fn(&str) -> (String, Option<AnyElement>),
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
        let sum: f64 = rows.iter().map(|s| self.value(s.cost, s.tokens)).sum();
        let body: AnyElement = if rows.is_empty() {
            empty("Sin actividad en este periodo.", theme)
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .children(rows.into_iter().enumerate().map(|(i, s)| {
                    let v = self.value(s.cost, s.tokens);
                    let share = if max > 0.0 { (v / max) as f32 } else { 0.0 };
                    let unpriced = self.metric == Metric::Cost && !s.priced;
                    let shown = if unpriced {
                        "sin precio".to_string()
                    } else {
                        self.format(v)
                    };
                    let part = if sum > 0.0 && !unpriced {
                        format!(" · {:.0}% del total", v / sum * 100.0)
                    } else {
                        String::new()
                    };
                    let detail = format!(
                        "{}{part} · {} tokens · {} respuestas",
                        s.key,
                        format_tokens(s.tokens),
                        group(s.responses)
                    );
                    let (name, mark) = ident(&s.key);
                    div()
                        .id((title, i))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .tooltip(move |_, cx| tip(detail.clone().into(), cx))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(12.))
                                .children(mark)
                                .child(div().flex_1().ellipsis().child(label(name)))
                                .child(div().flex_none().text_color(hex(theme.muted)).child(shown)),
                        )
                        .child(bar(share, color(&s.key), theme))
                }))
                .into_any_element()
        };
        card(theme)
            .flex_1()
            .min_w_0()
            .child(card_title(glyph, title, theme))
            .child(body)
    }

    fn heatmap(&self, r: &Report, theme: &Theme) -> Div {
        const DAYS: [&str; 7] = ["Lun", "Mar", "Mié", "Jue", "Vie", "Sáb", "Dom"];
        let max = r.heat.iter().flatten().copied().max().unwrap_or(0);
        let blank = track(theme);
        let level = |v: u32| -> Hsla {
            if v == 0 || max == 0 {
                return blank;
            }
            // Escala de raíz: un pico no debe borrar el resto de la semana.
            let f = (v as f32 / max as f32).sqrt();
            hex(theme.heat[1 + ((f * 4.0).ceil() as usize - 1).min(3)])
        };
        let peak = (max > 0)
            .then(|| {
                r.heat
                    .iter()
                    .enumerate()
                    .find_map(|(d, hours)| hours.iter().position(|v| *v == max).map(|h| (d, h)))
            })
            .flatten();
        let rows = r.heat.iter().enumerate().map(|(d, hours)| {
            div()
                .flex()
                .items_center()
                .gap(px(3.))
                .child(
                    div()
                        .w(px(30.))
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
                        .min_w_0()
                        .h(px(18.))
                        .rounded(px(3.))
                        .bg(level(*v))
                        .tooltip(move |_, cx| tip(text.clone(), cx))
                }))
        });
        let hours = div()
            .flex()
            .gap(px(3.))
            .text_size(px(10.))
            .text_color(hex(theme.faint))
            .child(div().w(px(30.)).flex_none())
            .children((0..24).map(|h| {
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_nowrap()
                    .when(h % 6 == 0, |d| d.child(format!("{h:02}:00")))
            }));
        let legend = div()
            .flex()
            .items_center()
            .gap(px(3.))
            .text_size(px(10.))
            .text_color(hex(theme.faint))
            .child(div().pr(px(3.)).child("Menos"))
            .children(
                [blank]
                    .into_iter()
                    .chain(theme.heat[1..].iter().map(|c| hex(*c)))
                    .map(|c| div().size(px(10.)).rounded(px(2.)).bg(c)),
            )
            .child(div().pl(px(3.)).child("Más"));
        card(theme)
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(card_title(Icon::Grid, "Cuándo trabajan", theme))
                            .children(peak.map(|(d, h)| {
                                subtle(
                                    format!(
                                        "Hora pico: {} {h:02}:00 · {} respuestas",
                                        DAYS[d].to_lowercase(),
                                        group(max as u64)
                                    ),
                                    theme,
                                )
                            })),
                    )
                    .child(legend),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .children(rows)
                    .child(hours),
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
                .gap(px(9.))
                .children(r.tools.iter().enumerate().map(|(i, (name, n))| {
                    let text: SharedString = format!(
                        "{name} · {} {}",
                        group(*n),
                        if *n == 1 { "llamada" } else { "llamadas" }
                    )
                    .into();
                    div()
                        .id(("tool", i))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .text_size(px(12.))
                        .tooltip(move |_, cx| tip(text.clone(), cx))
                        .child(
                            div()
                                .w(relative(0.4))
                                .flex_none()
                                .ellipsis()
                                .child(label(tool_name(name))),
                        )
                        .child(div().flex_1().child(bar(
                            *n as f32 / max as f32,
                            hex(theme.heat[3]),
                            theme,
                        )))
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
            .child(card_title(Icon::Terminal, "Herramientas más usadas", theme))
            .child(body)
    }

    fn sessions(&self, r: &Report, theme: &Theme) -> Div {
        let now = chrono::Utc::now().timestamp_millis();
        let hover = hex(theme.hover);
        let line = theme.wash(0.06);
        let rows = r.sessions.iter().enumerate().map(|(i, s)| {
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
                .id(("session", i))
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(34.))
                .px(px(8.))
                .border_t_1()
                .border_color(line)
                .text_size(px(12.))
                .hover(move |s| s.bg(hover))
                .child(
                    div()
                        .w(px(20.))
                        .flex_none()
                        .children(kind.map(|k| agent_badge(k, px(20.), theme))),
                )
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
                        .px(px(8.))
                        .text_size(px(10.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(hex(theme.faint))
                        .child(div().w(px(20.)).flex_none())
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
            .child(card_title(Icon::History, "Sesiones recientes", theme))
            .child(body)
    }

    /// Tiempo de los agentes abiertos en paneles: va dentro de «Por agente».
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
                .gap(px(12.))
                .children(r.runs.iter().enumerate().map(|(i, (agent, open, busy))| {
                    let kind = AgentKind::from_id(agent);
                    let share = if *open > 0 {
                        *busy as f32 / *open as f32
                    } else {
                        0.0
                    };
                    let text: SharedString = format!(
                        "Trabajó {} de {} abierto ({:.0}%)",
                        format_span(*busy),
                        format_span(*open),
                        share * 100.0
                    )
                    .into();
                    div()
                        .id(("run", i))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .tooltip(move |_, cx| tip(text.clone(), cx))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(12.))
                                .children(kind.map(|k| agent_badge(k, px(18.), theme)))
                                .child(div().flex_1().min_w_0().ellipsis().child(label(
                                    kind.map_or(agent.clone(), |k| k.label().to_string()),
                                )))
                                .child(div().flex_none().text_color(hex(theme.muted)).child(
                                    format!("{} de {}", format_span(*busy), format_span(*open)),
                                )),
                        )
                        .child(bar(
                            share,
                            kind.map_or(hex(theme.faint), |k| theme.series_color(k)),
                            theme,
                        ))
                }))
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .mt(px(4.))
            .pt(px(16.))
            .border_t_1()
            .border_color(theme.wash(0.06))
            .child(card_title(Icon::Clock, "Tiempo en Larviterm", theme))
            .child(body)
    }

    fn body(&self, r: &Report, theme: &Theme) -> AnyElement {
        let accent = hex(theme.heat[3]);
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.kpis(r, theme))
            .child(self.chart(r, theme))
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(
                        self.breakdown(
                            Icon::Agent,
                            "Por agente",
                            &r.agents,
                            theme,
                            |k| match AgentKind::from_id(k) {
                                Some(a) => (
                                    a.label().to_string(),
                                    Some(agent_badge(a, px(18.), theme).into_any_element()),
                                ),
                                None => (k.to_string(), None),
                            },
                            |k| {
                                AgentKind::from_id(k)
                                    .map_or(hex(theme.faint), |a| theme.series_color(a))
                            },
                        )
                        .child(self.runs(r, theme)),
                    )
                    .child(self.breakdown(
                        Icon::Layers,
                        "Por modelo",
                        &r.models,
                        theme,
                        |k| (k.to_string(), None),
                        |_| accent,
                    ))
                    .child(self.breakdown(
                        Icon::Folder,
                        "Por proyecto",
                        &r.projects,
                        theme,
                        |k| (short_path(k), None),
                        |_| accent,
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(self.heatmap(r, theme))
                    .child(self.tools(r, theme)),
            )
            .child(self.sessions(r, theme))
            .into_any_element()
    }
}

impl Render for Dashboard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (report, error, enabled) = {
            let usage = self.usage.read(cx);
            (usage.report.clone(), usage.error.clone(), usage.enabled())
        };
        let header = self.header(report.as_deref(), cx);
        let body: AnyElement = match (report, error) {
            _ if !enabled => placeholder(
                "Las estadísticas están desactivadas. Actívalas en Configuración → Agentes.".into(),
                &theme,
            ),
            (_, Some(e)) => placeholder(format!("No se pudo leer el uso: {e}"), &theme),
            (None, None) => placeholder("Leyendo los registros de tus agentes…".into(), &theme),
            (Some(r), None) => self.body(&r, &theme),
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
                    .pt(px(16.))
                    .pb(px(14.))
                    .border_b_1()
                    .border_color(hex(theme.border))
                    .child(header),
            )
            .child(
                div()
                    .id("stats-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(px(20.))
                    .py(px(16.))
                    .child(body)
                    .child(scrollbar("stats-bar", &self.scroll)),
            )
    }
}

fn card(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .p(px(16.))
        .rounded(px(10.))
        .bg(hex(theme.raised))
}

fn card_title(glyph: Icon, text: &'static str, theme: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(7.))
        .text_size(px(13.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(hex(theme.text))
        .child(icon(glyph, 14., hex(theme.muted)))
        .child(text)
}

/// Resumen de una línea bajo el título de una tarjeta.
fn subtle(text: String, theme: &Theme) -> Div {
    div()
        .text_size(px(11.))
        .text_color(hex(theme.faint))
        .child(text)
}

/// Pista de las barras y medidores, y celdas vacías del mapa de calor.
fn track(theme: &Theme) -> Hsla {
    theme.wash(0.07)
}

/// Barra fina de 0 a 1 sobre su pista.
fn bar(fraction: f32, color: Hsla, theme: &Theme) -> Div {
    div()
        .w_full()
        .h(px(6.))
        .rounded_full()
        .bg(track(theme))
        .when(fraction > 0.0, |d| {
            d.child(
                div()
                    .h_full()
                    .w(relative(fraction.clamp(0.01, 1.0)))
                    .rounded_full()
                    .bg(color),
            )
        })
}

fn empty(text: &'static str, theme: &Theme) -> AnyElement {
    div()
        .py(px(10.))
        .text_size(px(12.))
        .text_color(hex(theme.faint))
        .child(text)
        .into_any_element()
}

/// Mensaje que ocupa el panel entero cuando aún no hay informe.
fn placeholder(text: String, theme: &Theme) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(12.))
        .py(px(96.))
        .text_size(px(13.))
        .text_color(hex(theme.muted))
        .child(icon(Icon::Chart, 28., hex(theme.faint)))
        .child(text)
        .into_any_element()
}

/// Qué abarca el informe y con qué se comparan las variaciones.
fn period(r: &Report) -> String {
    match (r.filter.range, r.buckets.first(), r.buckets.last()) {
        (Range::Today, ..) => "Hoy, frente a ayer a la misma hora".into(),
        (Range::All, Some(first), _) => format!(
            "Todo el historial, desde el {}",
            first
                .long_label
                .strip_prefix("Semana del ")
                .unwrap_or(&first.label)
        ),
        (Range::All, None, _) => "Todo el historial".into(),
        (range, Some(first), Some(last)) => format!(
            "Del {} al {}, frente a los {} anteriores",
            first.label,
            last.label,
            range.label()
        ),
        _ => String::new(),
    }
}

/// Variación respecto al mismo tramo del periodo anterior, en %.
fn delta(now: &Totals, prev: Option<&Totals>, f: impl Fn(&Totals) -> f64) -> Option<f64> {
    let before = f(prev?);
    (before > 0.0).then(|| (f(now) - before) / before * 100.0)
}

fn kpi(
    title: &'static str,
    value: String,
    delta: Option<f64>,
    detail: String,
    footer: AnyElement,
    theme: &Theme,
) -> impl IntoElement + use<> {
    let detail: SharedString = detail.into();
    card(theme)
        .id(title)
        .flex_1()
        .min_w_0()
        .gap(px(8.))
        .tooltip(move |_, cx| tip(detail.clone(), cx))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .h(px(20.))
                .child(
                    div()
                        .ellipsis()
                        .text_size(px(12.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(hex(theme.muted))
                        .child(label(title)),
                )
                .children(delta.map(|d| delta_pill(d, theme))),
        )
        .child(
            div()
                .text_size(px(28.))
                .line_height(px(34.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(value),
        )
        .child(div().flex().items_center().h(px(16.)).child(footer))
}

fn delta_pill(d: f64, theme: &Theme) -> Div {
    // Más o menos uso no es «bueno» ni «malo»: tono neutro.
    let arrow = if d >= 0.0 { "↑" } else { "↓" };
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(20.))
        .px(px(7.))
        .rounded_full()
        .bg(theme.wash(0.07))
        .text_size(px(11.))
        .text_color(hex(theme.muted))
        .child(if d.abs() >= 1000.0 {
            format!("{arrow} ×{:.0}", d / 100.0 + 1.0)
        } else {
            format!("{arrow} {:.0}%", d.abs())
        })
}

fn footnote(text: String, theme: &Theme) -> AnyElement {
    div()
        .flex_1()
        .ellipsis()
        .text_size(px(11.))
        .text_color(hex(theme.faint))
        .child(label(text))
        .into_any_element()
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

/// Escala «redonda» del eje: (tope, paso), con unas cuatro divisiones.
fn nice_scale(max: f64) -> (f64, f64) {
    if max <= 0.0 || !max.is_finite() {
        return (1.0, 0.5);
    }
    let rough = max / 4.0;
    let base = 10f64.powf(rough.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0]
        .into_iter()
        .map(|m| m * base)
        .find(|s| *s >= rough * (1.0 - 1e-9))
        .unwrap_or(10.0 * base);
    let top = (max / step - 1e-9).ceil().max(1.0) * step;
    (top, step)
}

/// Decimales que necesita `x` para escribirse exacto (hasta 4).
fn decimals(x: f64) -> usize {
    (0..4)
        .find(|d| {
            let s = x * 10f64.powi(*d as i32);
            (s - s.round()).abs() < 1e-6 * s.abs().max(1.0)
        })
        .unwrap_or(4)
}

/// Marca del eje vertical: sin decimales de más («$150», no «$150.00»).
fn axis_label(v: f64, step: f64, top: f64, metric: Metric) -> String {
    if v == 0.0 {
        return "0".into();
    }
    match metric {
        Metric::Cost => match decimals(step) {
            0 => format!("${}", group(v.round() as u64)),
            d => {
                let d = d.max(2);
                format!("${v:.d$}")
            }
        },
        Metric::Tokens => {
            let (unit, suffix) = if top >= 1e6 {
                (1e6, "M")
            } else if top >= 1e3 {
                (1e3, "K")
            } else {
                (1.0, "")
            };
            let x = v / unit;
            match decimals(step / unit) {
                0 => format!("{}{suffix}", group(x.round() as u64)),
                d => format!("{x:.d$}{suffix}"),
            }
        }
    }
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
    fn axis_scale() {
        assert_eq!(nice_scale(0.0), (1.0, 0.5));
        assert_eq!(nice_scale(142.1), (150.0, 50.0));
        assert_eq!(nice_scale(100.0), (100.0, 25.0));
        assert_eq!(nice_scale(7.0), (8.0, 2.0));
        let (top, step) = nice_scale(1_064_000_000.0);
        assert!(top >= 1_064_000_000.0 && (top / step) <= 5.0);
    }

    #[test]
    fn axis_labels() {
        assert_eq!(axis_label(0.0, 50.0, 150.0, Metric::Cost), "0");
        assert_eq!(axis_label(150.0, 50.0, 150.0, Metric::Cost), "$150");
        assert_eq!(axis_label(5.0, 2.5, 10.0, Metric::Cost), "$5.00");
        assert_eq!(axis_label(0.5, 0.25, 1.0, Metric::Cost), "$0.50");
        assert_eq!(axis_label(1e9, 5e8, 1.5e9, Metric::Tokens), "1,000M");
        assert_eq!(axis_label(1.5e6, 5e5, 2e6, Metric::Tokens), "1.5M");
        assert_eq!(axis_label(2e4, 1e4, 4e4, Metric::Tokens), "20K");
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
