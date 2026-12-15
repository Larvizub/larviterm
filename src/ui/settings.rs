//! Pantalla de configuración.

use std::path::PathBuf;

use gpui::{
    AnyElement, App, ClipboardItem, Context, Div, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, KeyDownEvent, PromptLevel, ScrollHandle, SharedString, Stateful, Window, div,
    prelude::*, px,
};

use super::commands::{CommandsModel, CommandsPage, PageEvent};
use super::components::{agent_badge, icon, icon_button};
use super::controls::{Kind, button, field, picker, segment, segmented, toggle};
use super::github_model::{GithubModel, LoginState};
use super::input::{InputEvent, TextInput};
use super::prices::{PricesEvent, PricesPage};
use super::scrollbar::scrollbar;
use super::updates::{Phase, Updater};
use crate::agents::AgentKind;
use crate::assets::Icon;
use crate::config::{self, Config, CursorKind, Settings};
use crate::git::github::{self, Account, Auth};
use crate::git::ops::{self, Identity};
use crate::git::{env, message};
use crate::theme::{ActiveTheme, THEMES, Theme, alpha, hex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    General,
    Appearance,
    Terminal,
    Commands,
    Agents,
    Git,
    Github,
    Shortcuts,
    About,
}

impl Section {
    const ALL: [Section; 9] = [
        Section::General,
        Section::Appearance,
        Section::Terminal,
        Section::Commands,
        Section::Agents,
        Section::Git,
        Section::Github,
        Section::Shortcuts,
        Section::About,
    ];

    fn label(self) -> &'static str {
        match self {
            Section::General => "General",
            Section::Appearance => "Apariencia",
            Section::Terminal => "Terminal",
            Section::Commands => "Comandos",
            Section::Agents => "Agentes",
            Section::Git => "Git",
            Section::Github => "GitHub",
            Section::Shortcuts => "Atajos",
            Section::About => "Acerca de",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Section::General => Icon::Settings,
            Section::Appearance => Icon::Layers,
            Section::Terminal => Icon::Terminal,
            Section::Commands => Icon::Play,
            Section::Agents => Icon::Agent,
            Section::Git => Icon::Branch,
            Section::Github => Icon::User,
            Section::Shortcuts => Icon::Arrow,
            Section::About => Icon::Clock,
        }
    }
}

pub enum SettingsEvent {
    Close,
    /// Se guardó algo en config.toml.
    Changed,
    PickFont,
    /// Abrir config.toml o commands.toml en el editor de la app.
    EditFile(PathBuf),
    /// Mostrar una carpeta en el Finder o el Explorador.
    RevealFolder(PathBuf),
    /// Escribe un comando en el panel activo, sin ejecutarlo.
    Suggest(String),
    Notice(SharedString),
    /// Salir para instalar la actualización preparada.
    RestartToUpdate,
    /// Reinicia ya, sin esperar a que terminen los agentes.
    RestartNow,
    /// Deja de esperar a los agentes para reiniciar.
    CancelRestart,
}

pub struct SettingsView {
    focus: FocusHandle,
    section: Section,
    github: Entity<GithubModel>,
    commands: Entity<CommandsPage>,
    prices: Entity<PricesPage>,
    shell: Entity<TextInput>,
    name: Entity<TextInput>,
    email: Entity<TextInput>,
    identity: Identity,
    installed: Vec<AgentKind>,
    updater: Entity<Updater>,
    error: Option<SharedString>,
    scroll: ScrollHandle,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SettingsView {
    pub fn new(
        section: Section,
        github: Entity<GithubModel>,
        installed: Vec<AgentKind>,
        commands: Entity<CommandsModel>,
        updater: Entity<Updater>,
        cx: &mut Context<Self>,
    ) -> Self {
        let commands = cx.new(|cx| CommandsPage::new(commands, cx));
        cx.observe(&updater, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&commands, |_, _, event, cx| match event {
            PageEvent::Notice(text) => cx.emit(SettingsEvent::Notice(text.clone())),
            PageEvent::EditFile(path) => cx.emit(SettingsEvent::EditFile(path.clone())),
        })
        .detach();
        let prices = cx.new(PricesPage::new);
        cx.subscribe(&prices, |_, _, event, cx| match event {
            PricesEvent::Changed => cx.emit(SettingsEvent::Changed),
            PricesEvent::Notice(text) => cx.emit(SettingsEvent::Notice(text.clone())),
        })
        .detach();
        cx.observe(&github, |_, _, cx| cx.notify()).detach();
        cx.observe_global::<Settings>(|_, cx| cx.notify()).detach();
        github.update(cx, |g, cx| g.refresh(cx));
        let current = Settings::get(cx).config.terminal.shell.clone();
        let shell = cx.new(|cx| {
            let mut i = TextInput::new("Tu shell por defecto", cx);
            i.set_text(current, cx);
            i
        });
        let name = cx.new(|cx| TextInput::new("Nombre", cx));
        let email = cx.new(|cx| TextInput::new("Correo", cx));
        for input in [&name, &email] {
            cx.observe(input, |_, _, cx| cx.notify()).detach();
        }
        cx.subscribe(&shell, |v, input, event, cx| {
            if let InputEvent::Submit { .. } = event {
                let text = input.read(cx).text().trim().to_string();
                v.save_shell(text, cx);
            }
        })
        .detach();
        cx.spawn({
            let (name, email) = (name.downgrade(), email.downgrade());
            async move |this, cx| {
                let identity = cx
                    .background_executor()
                    .spawn(async { ops::global_identity() })
                    .await;
                let _ = name.update(cx, |i, cx| i.set_text(identity.name.clone(), cx));
                let _ = email.update(cx, |i, cx| i.set_text(identity.email.clone(), cx));
                let _ = this.update(cx, |v: &mut Self, cx| {
                    v.identity = identity;
                    cx.notify();
                });
            }
        })
        .detach();
        Self {
            focus: cx.focus_handle(),
            section,
            github,
            commands,
            prices,
            shell,
            name,
            email,
            identity: Identity::default(),
            installed,
            updater,
            error: None,
            scroll: ScrollHandle::new(),
        }
    }

    pub fn show(&mut self, section: Section, cx: &mut Context<Self>) {
        if self.section != section {
            self.scroll.set_offset(Default::default());
        }
        self.section = section;
        cx.notify();
    }

    fn store(&mut self, key: &str, value: impl Into<toml_edit::Value>, cx: &mut Context<Self>) {
        match Config::store(key, value) {
            Ok(()) => {
                self.error = None;
                cx.emit(SettingsEvent::Changed);
            }
            Err(e) => self.error = Some(e.into()),
        }
        cx.notify();
    }

    fn save_shell(&mut self, text: String, cx: &mut Context<Self>) {
        if !text.is_empty() && !std::path::Path::new(&text).is_file() {
            self.error = Some(format!("No existe «{text}».").into());
            cx.notify();
            return;
        }
        self.store("terminal.shell", text, cx);
        cx.emit(SettingsEvent::Notice(
            "El shell se usará en los paneles nuevos".into(),
        ));
    }

    fn save_identity(&mut self, cx: &mut Context<Self>) {
        let next = Identity {
            name: self.name.read(cx).text().trim().to_string(),
            email: self.email.read(cx).text().trim().to_string(),
        };
        if next.name.is_empty() || !next.email.contains('@') {
            self.error = Some("Escribe un nombre y un correo válidos.".into());
            cx.notify();
            return;
        }
        let result = ops::set_global_identity("user.name", &next.name)
            .and_then(|_| ops::set_global_identity("user.email", &next.email));
        match result {
            Ok(()) => {
                self.identity = next;
                self.error = None;
                cx.emit(SettingsEvent::Notice("Identidad de git guardada".into()));
            }
            Err(e) => self.error = Some(e.message.into()),
        }
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            cx.emit(SettingsEvent::Close);
            cx.stop_propagation();
        }
    }

    // --- Secciones ----------------------------------------------------------------

    fn switch(
        &self,
        key: &'static str,
        on: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        toggle(key, on, theme).on_click(cx.listener(move |v, _, _, cx| v.store(key, !on, cx)))
    }

    /// − valor +
    #[allow(clippy::too_many_arguments)]
    fn stepper(
        &self,
        key: &'static str,
        value: f64,
        step: f64,
        range: (f64, f64),
        shown: String,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let next = move |delta: f64| {
            // Redondea al paso para no acumular decimales binarios.
            let v = ((value + delta) / step).round() * step;
            (v.clamp(range.0, range.1) * 1000.0).round() / 1000.0
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .rounded(px(7.))
            .bg(hex(theme.hover))
            .child(
                icon_button((key, 0usize), Icon::Minus, "Menos", theme)
                    .on_click(cx.listener(move |v, _, _, cx| v.store(key, next(-step), cx))),
            )
            .child(
                div()
                    .w(px(56.))
                    .text_center()
                    .text_size(px(12.))
                    .child(shown),
            )
            .child(
                icon_button((key, 1usize), Icon::Plus, "Más", theme)
                    .on_click(cx.listener(move |v, _, _, cx| v.store(key, next(step), cx))),
            )
    }

    fn general(&self, c: &Config, theme: &Theme, cx: &mut Context<Self>) -> Div {
        page()
            .child(row(
                "Restaurar la sesión al abrir",
                "Recupera proyectos, pestañas, divisiones y carpetas.",
                self.switch(
                    "window.restore_session",
                    c.window.restore_session,
                    theme,
                    cx,
                ),
                theme,
            ))
            .child(row(
                "Archivo de configuración",
                "Todo lo de esta pantalla se guarda en config.toml. Si prefieres el texto, se abre en el editor de Larviterm y se aplica al guardarlo.",
                button("open-config", "Editar config.toml", Kind::Secondary, true, theme).on_click(cx.listener(
                    |v, _, _, cx| match Config::ensure_file() {
                        Ok(path) => cx.emit(SettingsEvent::EditFile(path)),
                        Err(e) => {
                            v.error = Some(e.to_string().into());
                            cx.notify();
                        }
                    },
                )),
                theme,
            ))
    }

    fn appearance(&self, c: &Config, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let cards = THEMES.iter().map(|t| {
            let selected = t.id == theme.id;
            let id = t.id;
            div()
                .id(id)
                .flex_1()
                .min_w(px(130.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(8.))
                .rounded(px(10.))
                .border_1()
                .border_color(hex(if selected {
                    theme.accent
                } else {
                    theme.border_strong
                }))
                .cursor_pointer()
                .hover(|s| s.bg(hex(theme.hover)))
                .child(
                    div()
                        .h(px(62.))
                        .rounded(px(7.))
                        .bg(hex(t.surface))
                        .border_1()
                        .border_color(hex(t.border))
                        .p(px(8.))
                        .flex()
                        .flex_col()
                        .gap(px(5.))
                        .child(
                            div()
                                .flex()
                                .gap(px(4.))
                                .child(div().w(px(26.)).h(px(6.)).rounded_full().bg(hex(t.accent)))
                                .child(
                                    div().w(px(44.)).h(px(6.)).rounded_full().bg(hex(t.term_fg)),
                                ),
                        )
                        .child(div().w(px(70.)).h(px(6.)).rounded_full().bg(hex(t.muted)))
                        .child(
                            div().flex().gap(px(4.)).children(
                                [1, 2, 3, 4, 5]
                                    .map(|i| div().size(px(8.)).rounded_full().bg(hex(t.ansi[i]))),
                            ),
                        ),
                )
                .child(div().text_size(px(12.)).child(t.name))
                .on_click(cx.listener(move |v, _, _, cx| v.store("theme", id, cx)))
        });
        let family = Settings::get(cx).font_family.clone();
        page()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(10.))
                    .pb(px(8.))
                    .children(cards),
            )
            .child(row(
                "Fuente",
                "Se recomienda una Nerd Font para ver los iconos del prompt.",
                picker("font", family, theme)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::PickFont))),
                theme,
            ))
            .child(row(
                "Tamaño de letra",
                if cfg!(target_os = "macos") {
                    "También con ⌘+ y ⌘−."
                } else {
                    "También con Ctrl++ y Ctrl+−."
                },
                self.stepper(
                    "font.size",
                    c.font.size as f64,
                    1.0,
                    (7.0, 48.0),
                    format!("{} px", c.font.size),
                    theme,
                    cx,
                ),
                theme,
            ))
            .child(row(
                "Interlineado",
                "",
                self.stepper(
                    "font.line_height",
                    c.font.line_height as f64,
                    0.05,
                    (1.0, 2.5),
                    format!("{:.2}", c.font.line_height),
                    theme,
                    cx,
                ),
                theme,
            ))
            .child(row(
                "Ligaduras",
                "Une símbolos como => o != si la fuente las tiene.",
                self.switch("font.ligatures", c.font.ligatures, theme, cx),
                theme,
            ))
            .child(row(
                "Mapa del código",
                "Una vista en miniatura del archivo junto al editor. Pulsa o arrastra en ella para moverte.",
                self.switch("editor.minimap", c.editor.minimap, theme, cx),
                theme,
            ))
            .child(row(
                "Cambios en el editor",
                "En un repositorio git, lo que cambió desde el último commit dentro del archivo: lo quitado en rojo y lo nuevo en verde. Sin esto, solo una marca en el margen.",
                self.switch("editor.diff", c.editor.diff, theme, cx),
                theme,
            ))
            .child(row(
                "Opacidad de la ventana",
                "",
                self.stepper(
                    "window.opacity",
                    c.window.opacity as f64,
                    0.05,
                    (0.3, 1.0),
                    format!("{:.0}%", c.window.opacity * 100.0),
                    theme,
                    cx,
                ),
                theme,
            ))
            .child(row(
                "Desenfocar el fondo",
                "Solo se nota si la ventana no es opaca.",
                self.switch("window.blur", c.window.blur, theme, cx),
                theme,
            ))
    }

    fn terminal(&self, c: &Config, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let t = &c.terminal;
        let cursors = [
            (CursorKind::Bar, "bar", "Barra"),
            (CursorKind::Block, "block", "Bloque"),
            (CursorKind::Underline, "underline", "Subrayado"),
        ]
        .map(|(kind, value, label)| {
            segment(("cursor", kind as usize), label, t.cursor == kind, theme)
                .on_click(cx.listener(move |v, _, _, cx| v.store("terminal.cursor", value, cx)))
        });
        let lines = [1_000i64, 10_000, 50_000, 100_000].map(|n| {
            segment(
                ("scrollback", n as usize),
                super::components::group(n as u64),
                t.scrollback == n as usize,
                theme,
            )
            .on_click(cx.listener(move |v, _, _, cx| v.store("terminal.scrollback", n, cx)))
        });
        page()
            .child(row(
                "Shell",
                "Ruta completa. Vacío = el de tu cuenta. Enter para guardar; vale para paneles nuevos.",
                field(theme).w(px(230.)).child(self.shell.clone()),
                theme,
            ))
            .child(row(
                "Integración con el shell",
                "Dibuja los bloques de comandos (zsh). Vale para paneles nuevos.",
                self.switch("terminal.shell_integration", t.shell_integration, theme, cx),
                theme,
            ))
            .child(row(
                "Líneas de historial",
                "Cuánto se puede desplazar hacia arriba en cada panel.",
                segmented(theme).children(lines),
                theme,
            ))
            .child(row("Cursor", "", segmented(theme).children(cursors), theme))
            .child(row(
                "Cursor parpadeante",
                "En la terminal, el editor y los campos de texto.",
                self.switch("terminal.cursor_blink", t.cursor_blink, theme, cx),
                theme,
            ))
            .child(row(
                "Copiar al seleccionar",
                "",
                self.switch("terminal.copy_on_select", t.copy_on_select, theme, cx),
                theme,
            ))
            .child(row(
                "Opción como Meta",
                "Impide escribir @, # o € en teclados en español.",
                self.switch("terminal.option_as_meta", t.option_as_meta, theme, cx),
                theme,
            ))
    }

    fn agents(&self, c: &Config, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let list =
            AgentKind::ALL.into_iter().map(|kind| {
                let found = self.installed.contains(&kind);
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(32.))
                    .text_size(px(12.))
                    .when(!found, |d| d.opacity(0.45))
                    .child(agent_badge(kind, px(20.), theme))
                    .child(div().flex_1().child(kind.label()))
                    .child(div().text_color(hex(theme.muted)).child(
                        match (found, kind.has_usage()) {
                            (false, _) => "no instalado",
                            (true, true) => "detección y consumo",
                            (true, false) => "detección",
                        },
                    ))
            });
        page()
            .child(row(
                "Leer el consumo de los agentes",
                "Usa sus registros locales; no sale nada de esta máquina. Se aplica al reiniciar.",
                self.switch("agents.track_usage", c.agents.track_usage, theme, cx),
                theme,
            ))
            .child(row(
                "Mostrar el uso de tu plan",
                "Añade una línea de estado a los claude que abras aquí para saber cuánto queda de la sesión y la semana. No toca tu configuración. Vale para paneles nuevos.",
                self.switch("agents.plan_limits", c.agents.plan_limits, theme, cx),
                theme,
            ))
            .child(row(
                "Indexar el historial de sesiones",
                "Guarda en esta Mac un índice privado de tus conversaciones para buscarlas. Al desactivarlo se borra.",
                self.switch("agents.index_sessions", c.agents.index_sessions, theme, cx),
                theme,
            ))
            .child(row(
                "Mantener el equipo despierto",
                if cfg!(target_os = "macos") {
                    "Mientras un agente trabaja, la Mac no entra en reposo por inactividad; la pantalla sí puede apagarse. Cerrar la tapa o elegir «Reposo» la duerme igual."
                } else {
                    "Mientras un agente trabaja, el equipo no se suspende por inactividad; la pantalla sí puede apagarse. Elegir «Suspender» o cerrar la tapa lo suspende igual."
                },
                self.switch("agents.keep_awake", c.agents.keep_awake, theme, cx),
                theme,
            ))
            .child(heading("Agentes reconocidos", theme))
            .children(list)
            .child(self.prices.clone())
    }

    fn git(&self, c: &Config, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let changed = self.name.read(cx).text().trim() != self.identity.name
            || self.email.read(cx).text().trim() != self.identity.email;
        page()
            .child(heading("Autoría de los commits", theme))
            .child(note(
                "Es la configuración global de git: vale también para la terminal.",
                theme,
            ))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .pb(px(10.))
                    .child(field(theme).flex_1().min_w_0().child(self.name.clone()))
                    .child(field(theme).flex_1().min_w_0().child(self.email.clone()))
                    .child(
                        button("save-identity", "Guardar", Kind::Primary, changed, theme).when(
                            changed,
                            |d| d.on_click(cx.listener(|v, _, _, cx| v.save_identity(cx))),
                        ),
                    ),
            )
            .child(row(
                "Consultar el remoto automáticamente",
                "Cada 5 minutos con el panel de cambios abierto, para saber si hay commits por traer.",
                self.switch("git.auto_fetch", c.git.auto_fetch, theme, cx),
                theme,
            ))
            .child(row(
                "Preguntar antes de subir a main o master",
                "",
                self.switch("git.confirm_main_push", c.git.confirm_main_push, theme, cx),
                theme,
            ))
            .child(row(
                "Redactar mensajes con tu agente",
                if message::is_available() {
                    "Al pulsar «Redactar», el diff se envía con tu cuenta al agente de la sesión. Si hay varios, eliges cuál."
                } else {
                    "Requiere tener instalado Claude Code, Codex, OpenCode o Kimi Code."
                },
                self.switch("git.ai_messages", c.git.ai_messages, theme, cx),
                theme,
            ))
    }

    fn github(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let g = self.github.read(cx);
        let error = g.error.clone();
        let busy = g.busy;
        let body: AnyElement = match (&g.login, &g.auth) {
            (LoginState::Starting, _) => note("Conectando con GitHub…", theme).into_any_element(),
            (LoginState::Waiting { code, url }, _) => {
                self.device_code(code.clone(), url.clone(), theme, cx)
            }
            (_, None) => note("Consultando tu sesión…", theme).into_any_element(),
            (_, Some(Auth::MissingCli)) => self.install_cli(theme, cx),
            (_, Some(Auth::SignedOut)) => self.sign_in(theme, cx),
            (_, Some(Auth::SignedIn(accounts))) => {
                let accounts = accounts.clone();
                self.accounts(accounts, busy, theme, cx)
            }
        };
        page()
            .children(error.map(|e| {
                div()
                    .p(px(10.))
                    .rounded(px(8.))
                    .bg(alpha(theme.critical, 0.12))
                    .text_size(px(12.))
                    .text_color(hex(theme.critical))
                    .child(e)
            }))
            .child(body)
    }

    fn sign_in(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        card(theme)
            .items_center()
            .py(px(28.))
            .child(
                div()
                    .size(px(52.))
                    .rounded_full()
                    .bg(hex(theme.hover))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(Icon::User, 24., hex(theme.accent))),
            )
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Conecta tu cuenta de GitHub"),
            )
            .child(
                div()
                    .max_w(px(400.))
                    .text_center()
                    .text_size(px(12.))
                    .text_color(hex(theme.muted))
                    .child(
                        "Para subir commits, publicar repositorios y crear pull requests desde el panel de cambios.",
                    ),
            )
            .child(
                button("login", "Iniciar sesión con GitHub", Kind::Primary, true, theme)
                    .h(px(34.))
                    .px(px(18.))
                    .text_size(px(13.))
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.github.update(cx, |g, cx| g.start_login(cx))
                    })),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(hex(theme.faint))
                    .child(format!("Permisos que se piden: {}", github::SCOPES)),
            )
            .into_any_element()
    }

    fn device_code(
        &self,
        code: SharedString,
        url: SharedString,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mono = Settings::get(cx).font_family.clone();
        let (copy, open) = (code.clone(), url.clone());
        card(theme)
            .items_center()
            .py(px(28.))
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .child("Escribe este código en GitHub"),
            )
            .child(
                div()
                    .px(px(24.))
                    .py(px(12.))
                    .rounded(px(10.))
                    .bg(hex(theme.surface))
                    .border_1()
                    .border_color(hex(theme.border_strong))
                    .font_family(mono)
                    .text_size(px(30.))
                    .text_color(hex(theme.accent))
                    .child(code),
            )
            .child(
                button(
                    "copy-open",
                    "Copiar código y abrir GitHub",
                    Kind::Primary,
                    true,
                    theme,
                )
                .h(px(34.))
                .px(px(18.))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()));
                    cx.open_url(&open);
                }),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(hex(theme.faint))
                    .child(url),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .text_size(px(12.))
                    .text_color(hex(theme.muted))
                    .child("Esperando a que lo confirmes en el navegador…")
                    .child(
                        button("cancel-login", "Cancelar", Kind::Secondary, true, theme).on_click(
                            cx.listener(|v, _, _, cx| {
                                v.github.update(cx, |g, cx| g.cancel_login(cx))
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn install_cli(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let brew = env::find("brew").is_some();
        card(theme)
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .child("Falta GitHub CLI"),
            )
            .child(note(
                "Larviterm usa la herramienta oficial de GitHub (gh) para iniciar sesión y guardar el token en el llavero de macOS.",
                theme,
            ))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .when(brew, |d| {
                        d.child(
                            button("install-gh", "Instalar con Homebrew", Kind::Primary, true, theme)
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.emit(SettingsEvent::Suggest("brew install gh".into()))
                                })),
                        )
                    })
                    .child(
                        button("gh-web", "Ver instrucciones", Kind::Secondary, true, theme)
                            .on_click(|_, _, cx| cx.open_url("https://cli.github.com")),
                    )
                    .child(
                        button("gh-retry", "Volver a comprobar", Kind::Secondary, true, theme)
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.github.update(cx, |g, cx| g.refresh(cx))
                            })),
                    ),
            )
            .into_any_element()
    }

    fn accounts(
        &self,
        accounts: Vec<Account>,
        busy: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cards = accounts.into_iter().enumerate().map(|(i, a)| {
            let initial: String = a.login.chars().take(1).collect::<String>().to_uppercase();
            let detail = if !a.valid {
                "GitHub no validó esta sesión. Si tienes conexión, ciérrala y vuelve a entrar."
                    .to_string()
            } else if a.is_from_environment() {
                format!("Viene de la variable {}", a.source)
            } else {
                "Token en el llavero de macOS".to_string()
            };
            let active = a.active && a.valid;
            let (switch_to, out) = (a.login.clone(), a.login.clone());
            let profile = format!("https://github.com/{}", a.login);
            card(theme)
                .flex_row()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .size(px(38.))
                        .flex_none()
                        .rounded_full()
                        .bg(alpha(theme.accent, 0.18))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(hex(theme.accent))
                        .child(initial),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(a.login.clone())
                                .when(active, |d| {
                                    d.child(
                                        div()
                                            .px(px(6.))
                                            .rounded(px(5.))
                                            .bg(alpha(theme.good, 0.16))
                                            .text_size(px(10.))
                                            .text_color(hex(theme.good))
                                            .child("en uso"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(hex(if a.valid { theme.muted } else { theme.critical }))
                                .child(detail),
                        )
                        .when(!a.scopes.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(hex(theme.faint))
                                    .child(format!("Permisos: {}", a.scopes.join(", "))),
                            )
                        }),
                )
                .child(
                    icon_button(("profile", i), Icon::External, "Ver perfil", theme)
                        .on_click(move |_, _, cx| cx.open_url(&profile)),
                )
                .when(!a.active && a.valid, |d| {
                    d.child(
                        button(("use", i), "Usar", Kind::Secondary, !busy, theme).on_click(
                            cx.listener(move |v, _, _, cx| {
                                let login = switch_to.clone();
                                v.github.update(cx, |g, cx| g.switch(login, cx))
                            }),
                        ),
                    )
                })
                .when(!a.is_from_environment(), |d| {
                    d.child(
                        button(("out", i), "Cerrar sesión", Kind::Danger, !busy, theme).on_click(
                            cx.listener(move |v, _, w, cx| v.confirm_logout(out.clone(), w, cx)),
                        ),
                    )
                })
        });
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .children(cards)
            .child(
                div().flex().child(
                    button("add-account", "Añadir otra cuenta", Kind::Secondary, !busy, theme)
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.github.update(cx, |g, cx| g.start_login(cx))
                        })),
                ),
            )
            .child(row(
                "Usar también en la terminal",
                "Configura git (~/.gitconfig) para que `git push` en cualquier panel use esta cuenta. El panel de cambios no lo necesita.",
                button("setup-git", "Configurar git", Kind::Secondary, !busy, theme).on_click(
                    cx.listener(|v, _, _, cx| v.github.update(cx, |g, cx| g.setup_git(cx))),
                ),
                theme,
            ))
            .into_any_element()
    }

    fn confirm_logout(&mut self, login: String, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("¿Cerrar la sesión de {login}?"),
            Some("Se borra su token del llavero. También dejará de valer para gh en la terminal."),
            &["Cerrar sesión", "Cancelar"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if let Ok(0) = answer.await {
                let _ = this.update(cx, |v, cx| v.github.update(cx, |g, cx| g.logout(login, cx)));
            }
        })
        .detach();
    }

    fn shortcuts(&self, theme: &Theme) -> Div {
        let groups: [(&str, &[(&str, &str)]); 5] = [
            (
                "Paneles y proyectos",
                &[
                    ("cmd-d", "Dividir a la derecha"),
                    ("cmd-shift-d", "Dividir hacia abajo"),
                    ("cmd-w", "Cerrar panel"),
                    ("cmd-shift-enter", "Ampliar o restaurar panel"),
                    ("cmd-alt-right", "Ir al panel de al lado"),
                    ("ctrl-cmd-right", "Redimensionar panel"),
                    ("cmd-t", "Nueva pestaña"),
                    ("cmd-n", "Nueva terminal en Raíz"),
                    ("cmd-1", "Ir a Raíz (1) o a un proyecto abierto (2–9)"),
                    ("cmd-o", "Buscar un proyecto"),
                    ("alt-cmd-1", "Ir a un proyecto (1–9)"),
                    ("cmd-b", "Barra lateral"),
                ],
            ),
            (
                "Terminal",
                &[
                    ("cmd-f", "Buscar en el panel"),
                    ("cmd-k", "Limpiar panel"),
                    ("cmd-up", "Bloque anterior"),
                    ("cmd-down", "Bloque siguiente"),
                    ("cmd-r", "Historial de comandos"),
                    ("cmd-p", "Paleta de comandos"),
                    ("alt-cmd-p", "Comandos guardados"),
                ],
            ),
            (
                "Archivos y editor",
                &[
                    ("cmd-shift-e", "Panel de archivos"),
                    ("shift-enter", "Abrir a la derecha (en la búsqueda)"),
                    // «E:», atajos del editor (en Windows, con Ctrl).
                    ("E:cmd-s", "Guardar"),
                    ("E:cmd-f", "Buscar y reemplazar"),
                    ("E:ctrl-g", "Ir a una línea"),
                    ("E:cmd-/", "Comentar o descomentar"),
                    ("E:alt-up", "Mover la línea (↑ ↓)"),
                    ("E:alt-shift-down", "Duplicar la línea"),
                    ("E:cmd-shift-k", "Borrar la línea"),
                    ("E:cmd-l", "Elegir la línea"),
                ],
            ),
            (
                "Cambios",
                &[
                    ("cmd-shift-g", "Panel de cambios"),
                    ("cmd-enter", "Commit (en el mensaje)"),
                    ("alt-cmd-g", "Pull requests"),
                    ("n", "Bloque siguiente (en el diff)"),
                    ("p", "Bloque anterior (en el diff)"),
                    ("escape", "Cerrar el diff"),
                ],
            ),
            (
                "Agentes y aplicación",
                &[
                    ("cmd-u", "Estadísticas"),
                    ("cmd-shift-h", "Historial de sesiones"),
                    ("shift-enter", "Reanudar dividiendo (en el historial)"),
                    ("cmd-j", "Ir al agente que te espera"),
                    ("cmd-,", "Configuración"),
                    ("cmd-shift-t", "Cambiar tema"),
                ],
            ),
        ];
        page().children(groups.map(|(title, keys)| {
            div()
                .flex()
                .flex_col()
                .child(heading(title, theme))
                .children(keys.iter().filter_map(|(k, text)| {
                    let label = match k.strip_prefix("E:") {
                        Some(k) => crate::actions::label_in(k, Some("Editor")),
                        None => crate::actions::label(k),
                    };
                    // Sin equivalente en esta plataforma.
                    if label.is_empty() {
                        return None;
                    }
                    Some(
                        div()
                            .flex()
                            .items_center()
                            .h(px(28.))
                            .text_size(px(12.))
                            .child(div().flex_1().child(*text))
                            .child(
                                div()
                                    .px(px(7.))
                                    .rounded(px(5.))
                                    .border_1()
                                    .border_color(hex(theme.border_strong))
                                    .text_color(hex(theme.muted))
                                    .child(label),
                            ),
                    )
                }))
        }))
    }

    fn about(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        page()
            .child(row(
                concat!("Larviterm ", env!("CARGO_PKG_VERSION")),
                "Terminal nativa para macOS y Windows.",
                button(
                    "data",
                    "Abrir carpeta de datos",
                    Kind::Secondary,
                    true,
                    theme,
                )
                .on_click(cx.listener(|_, _, _, cx| {
                    cx.emit(SettingsEvent::RevealFolder(config::data_dir()))
                })),
                theme,
            ))
            .child(self.updates(theme, cx))
    }

    /// Estado de la actualización, sus novedades y cuándo buscarlas.
    fn updates(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let updater = self.updater.read(cx);
        let phase = updater.phase.clone();
        let checked = updater.checked_ms.and_then(|ms| {
            let at = chrono::DateTime::from_timestamp_millis(ms)?.with_timezone(&chrono::Local);
            Some(format!("Comprobado a las {}.", at.format("%H:%M")))
        });
        let busy = updater.busy();
        let check = |label: &'static str, cx: &mut Context<Self>| {
            button("update-check", label, Kind::Secondary, !busy, theme).when(!busy, |b| {
                b.on_click(cx.listener(|v, _, _, cx| {
                    v.updater.update(cx, |u, cx| u.check(true, cx));
                }))
            })
        };
        let (title, detail, action): (SharedString, SharedString, AnyElement) = match &phase {
            Phase::Idle => (
                "Actualizaciones".into(),
                checked.unwrap_or_default().into(),
                check("Buscar ahora", cx).into_any_element(),
            ),
            Phase::Checking => (
                "Buscando versiones nuevas…".into(),
                "".into(),
                check("Buscar ahora", cx).into_any_element(),
            ),
            Phase::UpToDate => (
                "Estás al día".into(),
                checked.unwrap_or_default().into(),
                check("Buscar ahora", cx).into_any_element(),
            ),
            Phase::Available(r) => (
                format!("Larviterm {} disponible", r.version).into(),
                "Se descarga, se comprueba que la firmó Larviterm y se instala al reiniciar."
                    .into(),
                button("update-get", "Descargar", Kind::Primary, true, theme)
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.updater.update(cx, |u, cx| u.download(cx));
                    }))
                    .into_any_element(),
            ),
            Phase::Manual(r, why) => {
                let page = r.page.clone();
                (
                    format!("Larviterm {} disponible", r.version).into(),
                    why.clone(),
                    button(
                        "update-page",
                        "Abrir la página",
                        Kind::Secondary,
                        true,
                        theme,
                    )
                    .on_click(move |_, _, cx| cx.open_url(&page))
                    .into_any_element(),
                )
            }
            Phase::Downloading(r, f) => (
                format!("Descargando Larviterm {}…", r.version).into(),
                format!("{:.0} %", f * 100.0).into(),
                button("update-get", "Descargando…", Kind::Primary, false, theme)
                    .into_any_element(),
            ),
            Phase::Ready(r) if updater.waiting => (
                format!("Larviterm {} lista para instalar", r.version).into(),
                "Se reinicia en cuanto terminen los agentes que están trabajando. Al volver, \
                 cada uno retoma su conversación."
                    .into(),
                div()
                    .flex()
                    .gap(px(6.))
                    .child(
                        button(
                            "update-wait-cancel",
                            "No esperar",
                            Kind::Secondary,
                            true,
                            theme,
                        )
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::CancelRestart))),
                    )
                    .child(
                        button("update-now", "Reiniciar ahora", Kind::Primary, true, theme)
                            .on_click(
                                cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::RestartNow)),
                            ),
                    )
                    .into_any_element(),
            ),
            Phase::Ready(r) => (
                format!("Larviterm {} lista para instalar", r.version).into(),
                "Al reiniciar se instala y la app vuelve a abrirse.".into(),
                button(
                    "update-apply",
                    "Reiniciar y actualizar",
                    Kind::Primary,
                    true,
                    theme,
                )
                .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::RestartToUpdate)))
                .into_any_element(),
            ),
            Phase::Failed(e) => (
                "No se pudo actualizar".into(),
                e.clone(),
                check("Reintentar", cx).into_any_element(),
            ),
        };
        let config = &Settings::get(cx).config.updates;
        let betas = Updater::betas(cx);
        let notes = phase.release().map(|r| {
            let lines = crate::update::highlights(&r.notes)
                .into_iter()
                .map(|line| match line {
                    crate::update::Note::Heading(text) => div()
                        .pt(px(6.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(text)
                        .into_any_element(),
                    crate::update::Note::Item(text) => div()
                        .flex()
                        .gap(px(8.))
                        .py(px(2.))
                        .text_size(px(12.))
                        .text_color(hex(theme.muted))
                        .child(div().text_color(hex(theme.accent)).child("•"))
                        .child(div().flex_1().min_w_0().child(text))
                        .into_any_element(),
                    crate::update::Note::Text(text) => div()
                        .py(px(2.))
                        .text_size(px(12.))
                        .text_color(hex(theme.muted))
                        .child(text)
                        .into_any_element(),
                });
            let page = r.page.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .mt(px(10.))
                .p(px(12.))
                .rounded(px(10.))
                .bg(hex(theme.raised))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(12.))
                        .text_color(hex(theme.faint))
                        .child(format!("Novedades de la {}", r.version))
                        .child(
                            div()
                                .id("update-notes")
                                .cursor_pointer()
                                .text_color(hex(theme.accent))
                                .hover(|d| d.underline())
                                .child("Ver en GitHub")
                                .on_click(move |_, _, cx| cx.open_url(&page)),
                        ),
                )
                .children(lines)
        });
        div()
            .flex()
            .flex_col()
            .child(heading("Actualizaciones", theme))
            .child(row(title, detail, action, theme))
            .children(notes)
            .child(row(
                "Buscar actualizaciones automáticamente",
                "Al abrir la app y una vez al día. Solo se consulta GitHub; no se envía nada tuyo.",
                self.switch("updates.check", config.check, theme, cx),
                theme,
            ))
            .child(row(
                "Incluir betas",
                "Versiones de prueba, antes de que sean estables.",
                self.switch("updates.betas", betas, theme, cx),
                theme,
            ))
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let config = Settings::get(cx).config.clone();
        let content = match self.section {
            Section::General => self.general(&config, &theme, cx),
            Section::Appearance => self.appearance(&config, &theme, cx),
            Section::Terminal => self.terminal(&config, &theme, cx),
            Section::Commands => page().child(self.commands.clone()),
            Section::Agents => self.agents(&config, &theme, cx),
            Section::Git => self.git(&config, &theme, cx),
            Section::Github => self.github(&theme, cx),
            Section::Shortcuts => self.shortcuts(&theme),
            Section::About => self.about(&theme, cx),
        };
        let nav = Section::ALL.map(|s| {
            let selected = s == self.section;
            div()
                .id(("nav", s as usize))
                .flex()
                .items_center()
                .gap(px(9.))
                .h(px(32.))
                .px(px(10.))
                .rounded(px(7.))
                .cursor_pointer()
                .text_size(px(13.))
                .text_color(hex(if selected { theme.text } else { theme.muted }))
                .when(selected, |d| d.bg(hex(theme.hover)))
                .hover(|d| d.bg(hex(theme.hover)))
                .child(icon(
                    s.icon(),
                    14.,
                    hex(if selected { theme.accent } else { theme.faint }),
                ))
                .child(s.label())
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.error = None;
                    v.show(s, cx)
                }))
        });
        div()
            .key_context("Settings")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .rounded(px(10.))
            .bg(hex(theme.surface))
            .border_1()
            .border_color(hex(theme.border))
            .overflow_hidden()
            .text_color(hex(theme.text))
            .on_key_down(cx.listener(Self::on_key))
            .child(
                div()
                    .w(px(190.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .p(px(10.))
                    .border_r_1()
                    .border_color(hex(theme.border))
                    .child(
                        div()
                            .px(px(10.))
                            .pt(px(4.))
                            .pb(px(10.))
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Configuración"),
                    )
                    .children(nav),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .h(px(48.))
                            .pl(px(24.))
                            .pr(px(12.))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(17.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.section.label()),
                            )
                            .child(
                                icon_button("settings-close", Icon::Close, "Cerrar (esc)", &theme)
                                    .on_click(
                                        cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Close)),
                                    ),
                            ),
                    )
                    .children(self.error.clone().map(|e| {
                        div()
                            .flex_none()
                            .mx(px(24.))
                            .mb(px(8.))
                            .p(px(10.))
                            .rounded(px(8.))
                            .bg(alpha(theme.critical, 0.12))
                            .text_size(px(12.))
                            .text_color(hex(theme.critical))
                            .child(e)
                    }))
                    .child(
                        div()
                            .id(("settings-scroll", self.section as usize))
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .px(px(24.))
                            .pb(px(24.))
                            .child(div().max_w(px(720.)).child(content))
                            .child(scrollbar("settings-bar", &self.scroll)),
                    ),
            )
    }
}

fn page() -> Div {
    div().flex().flex_col().gap(px(2.))
}

fn card(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .p(px(16.))
        .rounded(px(12.))
        .bg(hex(theme.raised))
}

fn heading(text: &str, theme: &Theme) -> Div {
    div()
        .pt(px(16.))
        .pb(px(6.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(hex(theme.faint))
        .child(text.to_string())
}

fn note(text: &'static str, theme: &Theme) -> Div {
    div()
        .pb(px(8.))
        .text_size(px(12.))
        .text_color(hex(theme.muted))
        .child(text)
}

/// Fila de ajuste: título y explicación a la izquierda, control a la derecha.
fn row(
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    control: impl IntoElement,
    theme: &Theme,
) -> Div {
    let (title, detail) = (title.into(), detail.into());
    div()
        .flex()
        .items_center()
        .gap(px(20.))
        .py(px(10.))
        .border_b_1()
        .border_color(hex(theme.border))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(px(13.)).child(title))
                .when(!detail.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(12.))
                            .text_color(hex(theme.muted))
                            .child(detail),
                    )
                }),
        )
        .child(control)
}
