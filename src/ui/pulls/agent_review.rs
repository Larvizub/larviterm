//! Revisión de un pull request por un agente, desde el panel: corre aislado y
//! en segundo plano (sin terminal ni sesión), su resultado se ve en el detalle
//! y la respuesta para GitHub sale ya redactada, para confirmarla.

use super::*;

/// Revisión de un agente, aislado: no se ve como una sesión.
pub(super) enum AgentReview {
    Running {
        agent: AgentKind,
        cancel: Arc<AtomicBool>,
        started: Instant,
    },
    Failed {
        agent: AgentKind,
        error: GitError,
    },
    Done {
        agent: AgentKind,
        review: Review,
        /// Problemas que no se incluyen al contestar.
        left_out: HashSet<usize>,
        /// Ya se contestó con ella en GitHub.
        published: bool,
    },
}

impl AgentReview {
    fn agent(&self) -> AgentKind {
        match self {
            AgentReview::Running { agent, .. }
            | AgentReview::Failed { agent, .. }
            | AgentReview::Done { agent, .. } => *agent,
        }
    }

    pub(super) fn stop(&self) {
        if let AgentReview::Running { cancel, .. } = self {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl PullsPanel {
    /// «Revisar»: con el agente de la sesión o, si hay varios, el que se elija.
    fn ask_review(&mut self, number: u64, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = None;
        match self.reviewer() {
            Choice::Use(agent) => self.start_review(number, agent, cx),
            Choice::Ask => self.choose_reviewer(number, position, cx),
            Choice::Nobody => {}
        }
    }

    fn choose_reviewer(&mut self, number: u64, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = None;
        self.agent_menu = Some(Menu { number, position });
        cx.notify();
    }

    /// El agente corre aislado y en segundo plano: no abre terminal ni sesión.
    fn start_review(&mut self, number: u64, agent: AgentKind, cx: &mut Context<Self>) {
        self.menu = None;
        self.agent_menu = None;
        self.last_reviewer = Some(agent);
        let git = self.repo.read(cx).git.clone();
        let (Some(git), Some(pr)) = (git, self.summary(number).cloned()) else {
            return;
        };
        if let Some(old) = self.agent_reviews.remove(&number) {
            old.stop();
        }
        // Una respuesta con las sugerencias de la revisión anterior ya no vale.
        if self
            .composer
            .as_ref()
            .is_some_and(|c| c.number == number && c.suggestions)
        {
            self.composer = None;
        }
        let ticking = self.reviewing();
        let cancel = Arc::new(AtomicBool::new(false));
        self.agent_reviews.insert(
            number,
            AgentReview::Running {
                agent,
                cancel: cancel.clone(),
                started: Instant::now(),
            },
        );
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn({
                    let cancel = cancel.clone();
                    async move { review::run(&git, agent, &pr, &crate::config::data_dir(), &cancel) }
                })
                .await;
            let _ = this.update(cx, |p, cx| {
                // Cancelada, o sustituida por otra.
                let current = matches!(
                    p.agent_reviews.get(&number),
                    Some(AgentReview::Running { cancel: c, .. }) if Arc::ptr_eq(c, &cancel)
                );
                if p.generation != generation || !current {
                    return;
                }
                let state = match result {
                    Ok(review) => {
                        p.announce(number, agent, &review, cx);
                        AgentReview::Done {
                            agent,
                            review,
                            left_out: HashSet::new(),
                            published: false,
                        }
                    }
                    Err(error) => AgentReview::Failed { agent, error },
                };
                p.agent_reviews.insert(number, state);
                cx.notify();
            });
        })
        .detach();
        if !ticking {
            self.tick(cx);
        }
        cx.notify();
    }

    fn reviewing(&self) -> bool {
        self.agent_reviews
            .values()
            .any(|r| matches!(r, AgentReview::Running { .. }))
    }

    /// Mientras alguno revisa, se ve el tiempo que lleva.
    fn tick(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let going = this.update(cx, |p, cx| {
                    if p.active {
                        cx.notify();
                    }
                    p.reviewing()
                });
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Avisa al terminar si no se está mirando.
    fn announce(&self, number: u64, agent: AgentKind, review: &Review, cx: &mut Context<Self>) {
        if self.active && self.expanded == Some(number) {
            return;
        }
        let base = self.summary(number).map_or("", |p| p.base.as_str());
        let (text, _) = verdict(review, base);
        cx.emit(PullsEvent::Notice(
            format!(
                "{} revisó #{number}: {}",
                agent.label(),
                lowercase_first(&text)
            )
            .into(),
        ));
    }

    /// Cancela la que esté en marcha o descarta el resultado.
    fn dismiss_review(&mut self, number: u64, cx: &mut Context<Self>) {
        if let Some(r) = self.agent_reviews.remove(&number) {
            r.stop();
        }
        cx.notify();
    }

    fn toggle_finding(&mut self, number: u64, index: usize, cx: &mut Context<Self>) {
        if let Some(AgentReview::Done { left_out, .. }) = self.agent_reviews.get_mut(&number)
            && !left_out.remove(&index)
        {
            left_out.insert(index);
        }
        cx.notify();
    }

    /// Abre la respuesta ya redactada con la revisión: el texto general y las
    /// sugerencias elegidas, que irán cada una en su línea.
    fn reply_with_review(&mut self, number: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(AgentReview::Done {
            review, left_out, ..
        }) = self.agent_reviews.get(&number)
        else {
            return;
        };
        let Some(pr) = self.summary(number) else {
            return;
        };
        let chosen = chosen(review, left_out);
        let reply = reply_for(review, &chosen, pr.author == self.login());
        let body = review.draft(&chosen);
        self.open_composer(number, reply, window, cx);
        if let Some(c) = &mut self.composer {
            c.suggestions = true;
            c.text.update(cx, |t, cx| t.set_text(body, cx));
        }
        cx.notify();
    }

    /// «Revisar», con el agente que lo hará, y la flecha para elegir otro.
    pub(super) fn review_buttons(
        &self,
        n: u64,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let choice = self.reviewer();
        let (enabled, hint): (bool, SharedString) = match choice {
            Choice::Use(a) => (
                true,
                format!(
                    "{} revisa el diff aquí, sin abrir una sesión, y te propone qué contestar",
                    a.label()
                )
                .into(),
            ),
            Choice::Ask => (
                true,
                "Hay varios agentes en la sesión: elige con cuál revisar".into(),
            ),
            Choice::Nobody => (
                false,
                "Para revisar con un agente hace falta Claude Code, Codex u OpenCode".into(),
            ),
        };
        let mark = match choice {
            Choice::Use(a) => agent_badge(a, px(16.), theme).into_any_element(),
            _ => icon(Icon::Agent, 13., hex(theme.accent)).into_any_element(),
        };
        let mut out = vec![
            button(("ask-review", n), "", Kind::Secondary, enabled, theme)
                .pl(px(6.))
                .child(mark)
                .child("Revisar")
                .tooltip(move |_, cx| tip(hint.clone(), cx))
                .when(enabled, |b| {
                    b.on_click(cx.listener(move |p, e: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        p.ask_review(n, e.position(), cx)
                    }))
                })
                .into_any_element(),
        ];
        if self.reviewers.len() > 1 {
            out.push(
                icon_button(
                    ("pick-reviewer", n),
                    Icon::ChevronDown,
                    "Elegir con qué agente revisar",
                    theme,
                )
                .size(px(28.))
                .on_click(cx.listener(move |p, e: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    p.choose_reviewer(n, e.position(), cx)
                }))
                .into_any_element(),
            );
        }
        out
    }

    /// La revisión del agente dentro del detalle: en marcha, fallida o hecha.
    pub(super) fn review_card(
        &self,
        pr: &Summary,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let n = pr.number;
        let state = self.agent_reviews.get(&n)?;
        let agent = state.agent();
        let open = pr.state == State::Open;
        let card = div()
            .flex()
            .flex_col()
            .gap(px(7.))
            .p(px(9.))
            .rounded(px(8.))
            .bg(theme.wash(0.04))
            .border_1()
            .border_color(hex(theme.border));
        let header = |text: String, color: u32| {
            div()
                .flex()
                .items_center()
                .gap(px(7.))
                .child(agent_badge(agent, px(16.), theme))
                .child(
                    div()
                        .flex_1()
                        .ellipsis()
                        .text_size(px(11.))
                        .text_color(hex(color))
                        .child(label(text)),
                )
        };
        let dismiss = |cx: &mut Context<Self>| {
            icon_button(("review-x", n), Icon::Close, "Descartar la revisión", theme)
                .size(px(18.))
                .on_click(cx.listener(move |p, _, _, cx| {
                    cx.stop_propagation();
                    p.dismiss_review(n, cx)
                }))
        };
        let small = |text: String, color: u32| {
            div()
                .text_size(px(11.))
                .text_color(hex(color))
                .child(label(text))
        };
        Some(match state {
            AgentReview::Running { started, .. } => card
                .child(
                    header(format!("{} revisa el diff…", agent.label()), theme.muted)
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(11.))
                                .text_color(hex(theme.faint))
                                .child(elapsed(started.elapsed())),
                        )
                        .child(
                            button(("review-stop", n), "Cancelar", Kind::Secondary, true, theme)
                                .h(px(22.))
                                .px(px(8.))
                                .text_size(px(11.))
                                .on_click(cx.listener(move |p, _, _, cx| {
                                    cx.stop_propagation();
                                    p.dismiss_review(n, cx)
                                })),
                        ),
                )
                .child(small(
                    "Puedes seguir con otra cosa: te avisará al terminar.".into(),
                    theme.faint,
                )),
            AgentReview::Failed { error, .. } => card
                .child(
                    header(
                        format!("{} no pudo revisarlo", agent.label()),
                        theme.critical,
                    )
                    .child(dismiss(cx)),
                )
                .child(small(error.message.clone(), theme.muted))
                .when(open, |d| {
                    d.child(
                        div().flex().child(
                            button(
                                ("review-retry", n),
                                "Reintentar",
                                Kind::Secondary,
                                true,
                                theme,
                            )
                            .on_click(cx.listener(
                                move |p, _, _, cx| {
                                    cx.stop_propagation();
                                    p.start_review(n, agent, cx)
                                },
                            )),
                        ),
                    )
                }),
            AgentReview::Done {
                review,
                left_out,
                published,
                ..
            } => {
                let stale = !review.head_oid.is_empty() && review.head_oid != pr.head_oid;
                let editable = open && !stale && !*published;
                let (text, tone) = verdict(review, &pr.base);
                let color = tone.color(theme);
                let chosen = chosen(review, left_out);
                let mine = pr.author == self.login();
                // En los tuyos solo se puede comentar, y no hay nada que decir.
                let can_reply = editable && !(mine && chosen.is_empty() && review.clean());
                let reply = reply_for(review, &chosen, mine);
                card.child(
                    header(format!("Revisión de {}", agent.label()), theme.muted)
                        .child(dismiss(cx)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(hex(color))
                        .child(dot(hex(color), 7.))
                        .child(div().ellipsis().child(label(text))),
                )
                .when(!review.summary.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(12.))
                            .text_color(hex(theme.text))
                            .child(review.summary.clone()),
                    )
                })
                .children(review.findings.iter().enumerate().map(|(i, f)| {
                    self.finding_row(n, i, f, !left_out.contains(&i), editable, theme, cx)
                }))
                .when(review.truncated, |d| {
                    d.child(small(
                        "El diff era muy grande: solo revisó una parte.".into(),
                        theme.faint,
                    ))
                })
                .when(stale && !*published, |d| {
                    d.child(small(
                        "El pull request cambió después de esta revisión.".into(),
                        theme.warning,
                    ))
                })
                .when(*published, |d| {
                    d.child(small(
                        "Ya contestaste con esta revisión en GitHub.".into(),
                        theme.good,
                    ))
                })
                .when(open, |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(6.))
                            .when(can_reply, |d| {
                                d.child(
                                    button(
                                        ("review-reply", n),
                                        reply_label(reply),
                                        Kind::Primary,
                                        true,
                                        theme,
                                    )
                                    .on_click(cx.listener(
                                        move |p, _, w, cx| {
                                            cx.stop_propagation();
                                            p.reply_with_review(n, w, cx)
                                        },
                                    )),
                                )
                            })
                            .child(
                                button(
                                    ("review-again", n),
                                    "Volver a revisar",
                                    // Lo principal solo si la revisión quedó atrás.
                                    if stale && !*published {
                                        Kind::Primary
                                    } else {
                                        Kind::Secondary
                                    },
                                    true,
                                    theme,
                                )
                                .on_click(cx.listener(
                                    move |p, _, _, cx| {
                                        cx.stop_propagation();
                                        p.start_review(n, agent, cx)
                                    },
                                )),
                            ),
                    )
                })
            }
        })
    }

    /// Un problema: dónde, qué pasa y cómo arreglarlo, con la casilla para
    /// incluirlo en la respuesta.
    #[allow(clippy::too_many_arguments)]
    fn finding_row(
        &self,
        n: u64,
        i: usize,
        f: &Finding,
        included: bool,
        editable: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let (severity, color) = match f.severity {
            Severity::High => ("grave", theme.critical),
            Severity::Medium => ("a corregir", theme.warning),
            Severity::Low => ("menor", theme.muted),
        };
        let font = crate::config::Settings::get(cx).font_family.clone();
        let id = n as usize * 1000 + i;
        let hint: SharedString = if included {
            "Se incluye en la respuesta".into()
        } else {
            "No se incluye en la respuesta".into()
        };
        div()
            .flex()
            .items_start()
            .gap(px(8.))
            .pt(px(6.))
            .border_t_1()
            .border_color(hex(theme.border))
            .when(editable, |d| {
                d.child(
                    check_box(("finding", id), included, theme)
                        .tooltip(move |_, cx| tip(hint.clone(), cx))
                        .on_click(cx.listener(move |p, _, _, cx| {
                            cx.stop_propagation();
                            p.toggle_finding(n, i, cx)
                        })),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .when(!included, |d| d.opacity(0.5))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(chip(severity, color))
                            .child(
                                div()
                                    .id(("finding-place", id))
                                    .ellipsis()
                                    .font_family(font.clone())
                                    .text_size(px(11.))
                                    .text_color(hex(theme.muted))
                                    .cursor_pointer()
                                    .hover(|s| s.text_color(hex(theme.text)))
                                    .tooltip(|_, cx| tip("Ver cambios".into(), cx))
                                    .on_click(cx.listener(move |p, _, _, cx| {
                                        cx.stop_propagation();
                                        p.open_diff(n, cx)
                                    }))
                                    .child(label(f.place())),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(hex(theme.text))
                            .child(f.problem.clone()),
                    )
                    .children(
                        f.suggestion
                            .as_deref()
                            .map(|code| code_block(code, font, theme)),
                    )
                    .when(editable && !f.anchored, |d| {
                        d.child(div().text_size(px(11.)).text_color(hex(theme.faint)).child(
                            "No cae en una línea del diff: irá en el texto de la respuesta.",
                        ))
                    }),
            )
    }

    /// En el menú contextual: revisar, volver a revisar o cancelar.
    pub(super) fn review_menu_item(
        &self,
        n: u64,
        position: Point<Pixels>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if matches!(
            self.agent_reviews.get(&n),
            Some(AgentReview::Running { .. })
        ) {
            return Some(
                menu_item("m-review", "Cancelar la revisión", true, theme).on_click(cx.listener(
                    move |p, _, _, cx| {
                        p.menu = None;
                        p.dismiss_review(n, cx)
                    },
                )),
            );
        }
        let verb = if self.agent_reviews.contains_key(&n) {
            "Volver a revisar"
        } else {
            "Revisar"
        };
        Some(match self.reviewer() {
            Choice::Use(a) => {
                menu_item("m-review", format!("{verb} con {}", a.label()), true, theme)
                    .on_click(cx.listener(move |p, _, _, cx| p.start_review(n, a, cx)))
            }
            Choice::Ask => menu_item("m-review", format!("{verb} con…"), true, theme)
                .on_click(cx.listener(move |p, _, _, cx| p.choose_reviewer(n, position, cx))),
            Choice::Nobody => return None,
        })
    }

    /// Con qué agente revisar: primero los de la sesión.
    pub(super) fn render_agent_menu(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let menu = self.agent_menu.as_ref()?;
        let n = menu.number;
        let current = match self.reviewer() {
            Choice::Use(a) => Some(a),
            _ => None,
        };
        let mut all = self.reviewers.clone();
        all.sort_by_key(|a| self.live.iter().position(|l| l == a).unwrap_or(usize::MAX));
        let rows: Vec<_> = all
            .into_iter()
            .map(|agent| {
                let live = self.live.contains(&agent);
                menu_row(("reviewer", agent as usize), true, theme)
                    .gap(px(8.))
                    .child(agent_badge(agent, px(16.), theme))
                    .child(
                        div()
                            .flex_1()
                            .child(format!("Revisar con {}", agent.label())),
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
                    .on_click(cx.listener(move |p, _, _, cx| p.start_review(n, agent, cx)))
            })
            .collect();
        let panel = menu_panel(theme)
            .w(px(270.))
            .children(rows)
            .on_mouse_down_out(cx.listener(|p, _, _, cx| {
                p.agent_menu = None;
                cx.notify();
            }));
        Some(deferred(
            anchored()
                .position(menu.position)
                .snap_to_window_with_margin(px(8.))
                .child(panel),
        ))
    }

    /// En la respuesta: de qué revisión sale y cuántos comentarios van en líneas.
    pub(super) fn composer_note(&self, n: u64, theme: &Theme) -> Option<Div> {
        let Some(AgentReview::Done {
            agent,
            review,
            left_out,
            ..
        }) = self.agent_reviews.get(&n)
        else {
            return None;
        };
        let inline = chosen(review, left_out)
            .into_iter()
            .filter(|i| review.findings[*i].anchored)
            .count();
        let text = match inline {
            0 => format!("Redactado por {}", agent.label()),
            k => format!(
                "Incluye {} en el código",
                plural(k, "comentario", "comentarios")
            ),
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(11.))
                .text_color(hex(theme.muted))
                .child(agent_badge(*agent, px(14.), theme))
                .child(div().ellipsis().child(label(text))),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tone {
    Good,
    Warning,
    Critical,
}

impl Tone {
    fn color(self, theme: &Theme) -> u32 {
        match self {
            Tone::Good => theme.good,
            Tone::Warning => theme.warning,
            Tone::Critical => theme.critical,
        }
    }
}

/// La conclusión de una revisión: el código y los conflictos según GitHub.
fn verdict(review: &Review, base: &str) -> (String, Tone) {
    let n = review.findings.len();
    let problems = plural(n, "problema", "problemas");
    let serious = review.findings.iter().any(|f| f.severity == Severity::High);
    match (review.merge, n) {
        (Merge::Conflicts, 0) => (format!("Tiene conflictos con «{base}»"), Tone::Critical),
        (Merge::Conflicts, _) => (
            format!("Tiene conflictos con «{base}» y {problems}"),
            Tone::Critical,
        ),
        (_, 1..) => (
            format!("{problems} que corregir antes de fusionar"),
            if serious {
                Tone::Critical
            } else {
                Tone::Warning
            },
        ),
        _ if !review.ready => ("No está listo para fusionar".into(), Tone::Warning),
        (Merge::Unstable, _) => (
            "El código está bien, pero falla alguna comprobación".into(),
            Tone::Warning,
        ),
        (Merge::Behind, _) => (
            format!("Listo para fusionar sin conflictos, aunque «{base}» avanzó"),
            Tone::Good,
        ),
        (Merge::Unknown, _) => (
            "El código está bien; GitHub aún calcula si hay conflictos".into(),
            Tone::Good,
        ),
        _ => ("Listo para fusionar, sin conflictos".into(), Tone::Good),
    }
}

/// La etiqueta de la fila, para verlo sin desplegarlo.
pub(super) fn review_chip(r: &AgentReview, pr: &Summary, theme: &Theme) -> Div {
    let (text, color) = match r {
        AgentReview::Running { .. } => ("revisando…".to_string(), theme.accent),
        AgentReview::Failed { .. } => ("revisión fallida".into(), theme.critical),
        AgentReview::Done {
            published: true, ..
        } => ("contestado".into(), theme.muted),
        AgentReview::Done { review, .. }
            if !review.head_oid.is_empty() && review.head_oid != pr.head_oid =>
        {
            ("revisión antigua".into(), theme.faint)
        }
        AgentReview::Done { review, .. } => {
            let (_, tone) = verdict(review, &pr.base);
            let text = match (review.merge, review.findings.len()) {
                (Merge::Conflicts, _) => "conflictos".into(),
                (_, n @ 1..) => plural(n, "problema", "problemas"),
                _ if !review.ready => "no está listo".into(),
                _ => "listo".into(),
            };
            (text, tone.color(theme))
        }
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(3.))
        .px(px(5.))
        .rounded(px(4.))
        .bg(alpha(color, 0.16))
        .text_size(px(10.))
        .text_color(hex(color))
        .child(icon(Icon::Agent, 9., hex(color)))
        .child(text)
}

/// Índices de los problemas que se incluyen al contestar.
fn chosen(review: &Review, left_out: &HashSet<usize>) -> Vec<usize> {
    (0..review.findings.len())
        .filter(|i| !left_out.contains(i))
        .collect()
}

/// Cómo contestar con la revisión. En los tuyos GitHub solo deja comentar.
fn reply_for(review: &Review, chosen: &[usize], mine: bool) -> Reply {
    if mine {
        Reply::Comment
    } else if chosen.is_empty() && review.clean() {
        Reply::Approve
    } else {
        Reply::RequestChanges
    }
}

fn reply_label(reply: Reply) -> &'static str {
    match reply {
        Reply::Approve => "Aprobar…",
        Reply::RequestChanges => "Pedir cambios…",
        Reply::Comment => "Comentar…",
    }
}

fn check_box(id: impl Into<gpui::ElementId>, on: bool, theme: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(15.))
        .mt(px(2.))
        .rounded(px(4.))
        .border_1()
        .cursor_pointer()
        .map(|d| {
            if on {
                d.bg(hex(theme.accent))
                    .border_color(hex(theme.accent))
                    .child(icon(Icon::Check, 11., hex(theme.on_accent)))
            } else {
                d.border_color(hex(theme.border_strong))
                    .hover(|s| s.bg(hex(theme.hover)))
            }
        })
}

/// La sugerencia de código, con sus primeras líneas.
fn code_block(code: &str, font: String, theme: &Theme) -> Div {
    const MAX_LINES: usize = 8;
    let lines: Vec<&str> = code.lines().collect();
    let mut text = lines[..lines.len().min(MAX_LINES)].join("\n");
    if lines.len() > MAX_LINES {
        text.push_str("\n…");
    }
    div()
        .px(px(7.))
        .py(px(5.))
        .rounded(px(5.))
        .bg(theme.wash(0.06))
        .font_family(font)
        .text_size(px(11.))
        .text_color(hex(theme.text))
        .overflow_hidden()
        .child(text)
}

/// «12 s», «1 min 5 s»
fn elapsed(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{s} s")
    } else {
        format!("{} min {} s", s / 60, s % 60)
    }
}

fn lowercase_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(c) => c.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}
