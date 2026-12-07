//! Comandos guardados: menú de la terminal, formularios y página de ajustes.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClickEvent, ClipboardItem, Context, Div, ElementId, Entity, EventEmitter,
    FocusHandle, Focusable, FontWeight, KeyDownEvent, Pixels, Point, SharedString, Stateful,
    Subscription, Window, deferred, div, prelude::*, px,
};

use super::components::{Ellipsis, icon, icon_button, tip};
use super::controls::{
    Kind, button, field, menu_item, menu_panel, menu_row, menu_separator, toggle,
};
use super::input::{InputEvent, TextInput};
use super::label::label;
use super::palette::{self, Palette};
use super::scrollbar::scrollbar;
use super::settings::Section;
use super::text_area::{AreaEvent, TextArea};
use super::workspace::Root;
use crate::assets::Icon;
use crate::commands::{self, Command, Field, Library, OWN, Saved, builtin};
use crate::config::Settings;
use crate::layout::PaneId;
use crate::terminal::view::Used;
use crate::theme::{ActiveTheme, Theme, alpha, hex};

const MENU_WIDTH: f32 = 236.0;
const LIST_WIDTH: f32 = 400.0;
const ITEM: f32 = 28.0;
const SEPARATOR: f32 = 11.0;
const COMMAND_ROW: f32 = 42.0;
const MARGIN: f32 = 8.0;
/// Pausa antes de cambiar de categoría: al ir en diagonal hacia la lista se
/// pasa por encima de otras.
const HOVER: Duration = Duration::from_millis(110);

// --- Modelo ---------------------------------------------------------------------------

/// La biblioteca, compartida por la ventana y los ajustes.
pub struct CommandsModel {
    pub library: Library,
    /// Programas instalados; hasta saberlo se muestra todo.
    installed: Option<HashSet<&'static str>>,
}

impl CommandsModel {
    pub fn new(cx: &mut Context<Self>) -> (Self, Option<String>) {
        let (library, notice) = Library::load(commands::path());
        cx.spawn(async move |this, cx| {
            let installed = cx
                .background_executor()
                .spawn(async { commands::installed(crate::git::env::user_path()) })
                .await;
            let _ = this.update(cx, |m, cx| {
                m.installed = Some(installed);
                cx.notify();
            });
        })
        .detach();
        (
            Self {
                library,
                installed: None,
            },
            notice,
        )
    }

    /// Si la categoría sirve de algo en esta Mac.
    fn is_usable(&self, category: &str) -> bool {
        let needs = builtin::category(category).and_then(|c| c.needs);
        match (&self.installed, needs) {
            (Some(found), Some(program)) => {
                found.contains(program)
                    // Con comandos propios se muestra siempre.
                    || self.library.own().iter().any(|s| s.category() == category)
            }
            _ => true,
        }
    }

    fn usable(&self) -> Vec<Command> {
        self.library
            .all()
            .into_iter()
            .filter(|c| c.own.is_some() || self.is_usable(&c.category))
            .collect()
    }
}

fn category_icon(name: &str) -> Icon {
    builtin::category(name).map_or(Icon::User, |c| c.icon)
}

fn mono(cx: &App) -> SharedString {
    Settings::get(cx).font_family.clone().into()
}

// --- Formulario -----------------------------------------------------------------------

pub enum FormEvent {
    Save(Saved),
    Cancel,
}

/// Crear o editar un comando.
pub struct CommandForm {
    title: &'static str,
    name: Entity<TextInput>,
    command: Entity<TextArea>,
    category: Entity<TextInput>,
    run: bool,
    categories: Vec<String>,
    error: Option<SharedString>,
}

impl EventEmitter<FormEvent> for CommandForm {}

impl CommandForm {
    pub fn new(
        title: &'static str,
        saved: &Saved,
        categories: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = |hint: &'static str, value: &str, cx: &mut Context<Self>| {
            let value = value.to_string();
            cx.new(|cx| {
                let mut i = TextInput::new(hint, cx);
                if !value.is_empty() {
                    i.set_text(value, cx);
                }
                i
            })
        };
        let name = text("Nombre", &saved.name, cx);
        let category = text(OWN, &saved.category, cx);
        let command = cx.new(|cx| {
            let mut a = TextArea::new("Comando. Usa {{nombre}} para lo que cambia", 36., 130., cx);
            a.set_text(saved.command.clone(), cx);
            a
        });
        for input in [&name, &category] {
            cx.subscribe_in(input, window, |f, _, event, _, cx| match event {
                InputEvent::Submit { .. } => f.save(cx),
                InputEvent::Cancel => cx.emit(FormEvent::Cancel),
                _ => cx.notify(),
            })
            .detach();
        }
        cx.subscribe_in(&command, window, |f, _, event, _, cx| match event {
            AreaEvent::Submit => f.save(cx),
            AreaEvent::Cancel => cx.emit(FormEvent::Cancel),
            AreaEvent::Changed => cx.notify(),
        })
        .detach();
        window.focus(&name.focus_handle(cx));
        Self {
            title,
            name,
            command,
            category,
            run: saved.run,
            categories,
            error: None,
        }
    }

    pub fn fail(&mut self, error: String, cx: &mut Context<Self>) {
        self.error = Some(error.into());
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let saved = Saved {
            name: self.name.read(cx).text().to_string(),
            command: self.command.read(cx).text().to_string(),
            category: self.category.read(cx).text().to_string(),
            run: self.run,
        };
        self.error = None;
        cx.emit(FormEvent::Save(saved));
        cx.notify();
    }

    /// Tabulador: nombre → comando → categoría.
    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key != "tab" {
            return;
        }
        let order = [
            self.name.focus_handle(cx),
            self.command.focus_handle(cx),
            self.category.focus_handle(cx),
        ];
        step_focus(&order, event.keystroke.modifiers.shift, window);
        cx.stop_propagation();
    }
}

pub(super) fn step_focus(order: &[FocusHandle], back: bool, window: &mut Window) {
    let n = order.len();
    let at = order.iter().position(|f| f.is_focused(window)).unwrap_or(0);
    let next = if back { at + n - 1 } else { at + 1 } % n;
    window.focus(&order[next]);
}

impl Render for CommandForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let fields = commands::fields(self.command.read(cx).text());
        let current = self.category.read(cx).text().trim().to_string();
        let caption = |text: &'static str| {
            div()
                .text_size(px(11.))
                .text_color(hex(theme.faint))
                .child(text)
        };
        let chips = self.categories.iter().enumerate().map(|(i, name)| {
            let selected = if name == OWN {
                current.is_empty() || current == OWN
            } else {
                *name == current
            };
            let picked = name.clone();
            chip(("form-category", i), name.clone(), selected, &theme).on_click(cx.listener(
                move |f, _, _, cx| {
                    let text = if picked == OWN {
                        String::new()
                    } else {
                        picked.clone()
                    };
                    f.category.update(cx, |c, cx| c.set_text(text, cx));
                    cx.notify();
                },
            ))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .on_key_down(cx.listener(Self::on_key))
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.title),
            )
            .child(caption("Nombre"))
            .child(field(&theme).child(self.name.clone()))
            .child(caption("Comando"))
            .child(
                field(&theme)
                    .font_family(mono(cx))
                    .child(self.command.clone()),
            )
            .when(!fields.is_empty(), |d| {
                let names: Vec<_> = fields.iter().map(|f| f.name.as_str()).collect();
                d.child(
                    div()
                        .text_size(px(11.))
                        .text_color(hex(theme.accent))
                        .child(format!("Al usarlo se preguntará: {}", names.join(", "))),
                )
            })
            .child(caption("Categoría (elige una o escribe otra)"))
            .child(field(&theme).child(self.category.clone()))
            .child(div().flex().flex_wrap().gap(px(5.)).children(chips))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .pt(px(4.))
                    .child(toggle("form-run", self.run, &theme).on_click(cx.listener(
                        |f, _, _, cx| {
                            f.run = !f.run;
                            cx.notify();
                        },
                    )))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(hex(theme.muted))
                            .child("Ejecutarlo al elegirlo, sin esperar a Enter"),
                    ),
            )
            .children(self.error.clone().map(|e| {
                div()
                    .text_size(px(12.))
                    .text_color(hex(theme.critical))
                    .child(e)
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .pt(px(4.))
                    .child(
                        button("form-cancel", "Cancelar", Kind::Secondary, true, &theme)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(FormEvent::Cancel))),
                    )
                    .child(
                        button("form-save", "Guardar", Kind::Primary, true, &theme)
                            .on_click(cx.listener(|f, _, _, cx| f.save(cx))),
                    ),
            )
    }
}

fn chip(id: impl Into<ElementId>, text: String, selected: bool, theme: &Theme) -> Stateful<Div> {
    let hover = theme.wash(0.14);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .h(px(24.))
        .px(px(9.))
        .rounded_full()
        .cursor_pointer()
        .text_size(px(11.))
        .map(|d| {
            if selected {
                d.bg(hex(theme.accent)).text_color(hex(theme.on_accent))
            } else {
                d.bg(theme.wash(0.07))
                    .text_color(hex(theme.muted))
                    .hover(move |s| s.bg(hover))
            }
        })
        .child(text)
}

// --- Rellenar huecos --------------------------------------------------------------------

pub enum FillEvent {
    Use { text: String, run: bool },
    Cancel,
}

/// Pide los datos de un comando antes de usarlo.
pub struct FillForm {
    command: Command,
    inputs: Vec<(Field, Entity<TextInput>)>,
}

impl EventEmitter<FillEvent> for FillForm {}

impl FillForm {
    pub fn new(command: Command, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let inputs: Vec<(Field, Entity<TextInput>)> = commands::fields(&command.command)
            .into_iter()
            .map(|f| {
                let (hint, default) = (f.name.clone(), f.default.clone());
                let input = cx.new(|cx| {
                    let mut i = TextInput::new(hint, cx);
                    if !default.is_empty() {
                        i.set_text(default, cx);
                    }
                    i
                });
                (f, input)
            })
            .collect();
        for (i, (_, input)) in inputs.iter().enumerate() {
            cx.subscribe_in(input, window, move |f, _, event, window, cx| match event {
                InputEvent::Submit { .. } => f.advance(i, window, cx),
                InputEvent::Cancel => cx.emit(FillEvent::Cancel),
                _ => cx.notify(),
            })
            .detach();
        }
        if let Some((_, first)) = inputs.first() {
            window.focus(&first.focus_handle(cx));
        }
        Self { command, inputs }
    }

    fn text(&self, cx: &App) -> String {
        let values: HashMap<String, String> = self
            .inputs
            .iter()
            .map(|(f, i)| (f.name.clone(), i.read(cx).text().to_string()))
            .collect();
        commands::fill(&self.command.command, &values)
    }

    /// Enter: al siguiente campo, y en el último se usa.
    fn advance(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        match self.inputs.get(i + 1) {
            Some((_, next)) => window.focus(&next.focus_handle(cx)),
            None => self.finish(self.command.run, cx),
        }
    }

    fn finish(&mut self, run: bool, cx: &mut Context<Self>) {
        let text = self.text(cx);
        cx.emit(FillEvent::Use { text, run });
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = event.keystroke.modifiers;
        match event.keystroke.key.as_str() {
            "tab" => {
                let order: Vec<FocusHandle> = self
                    .inputs
                    .iter()
                    .map(|(_, i)| i.focus_handle(cx))
                    .collect();
                step_focus(&order, m.shift, window);
            }
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Render for FillForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let preview = self.text(cx);
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .on_key_down(cx.listener(Self::on_key))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon(
                        category_icon(&self.command.category),
                        15.,
                        hex(theme.accent),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .ellipsis()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label(self.command.name.clone())),
                    ),
            )
            .children(self.inputs.iter().map(|(f, input)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .w(px(120.))
                            .flex_none()
                            .ellipsis()
                            .text_size(px(12.))
                            .text_color(hex(theme.muted))
                            .child(label(f.name.clone())),
                    )
                    .child(field(&theme).flex_1().min_w_0().child(input.clone()))
            }))
            .child(
                div()
                    .mt(px(4.))
                    .p(px(9.))
                    .rounded(px(7.))
                    .bg(theme.wash(0.05))
                    .font_family(mono(cx))
                    .text_size(px(12.))
                    .text_color(hex(theme.text))
                    .child(preview),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .pt(px(4.))
                    .child(
                        button("fill-cancel", "Cancelar", Kind::Secondary, true, &theme)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(FillEvent::Cancel))),
                    )
                    .child(
                        button("fill-run", "Ejecutar", Kind::Secondary, true, &theme)
                            .on_click(cx.listener(|f, _, _, cx| f.finish(true, cx))),
                    )
                    .child(
                        button("fill-write", "Escribir", Kind::Primary, true, &theme)
                            .on_click(cx.listener(|f, _, _, cx| f.finish(false, cx))),
                    ),
            )
    }
}

// --- Cuadros de diálogo y menú -------------------------------------------------------------

/// Cuadro abierto sobre la ventana.
#[derive(Clone)]
pub enum Dialog {
    Form(Entity<CommandForm>),
    Fill(Entity<FillForm>),
}

/// Menú del clic derecho en una terminal.
pub struct TerminalMenu {
    pub pane: PaneId,
    pub position: Point<Pixels>,
    pub selection: Option<String>,
    /// Comando del bloque bajo el ratón, o el último.
    pub command: Option<String>,
    pub link: Option<String>,
    category: Option<String>,
    /// Altura a la que se abrió la categoría.
    at: Pixels,
    pending: usize,
}

impl TerminalMenu {
    pub fn new(
        pane: PaneId,
        position: Point<Pixels>,
        selection: Option<String>,
        command: Option<String>,
        link: Option<String>,
    ) -> Self {
        Self {
            pane,
            position,
            selection,
            command,
            link,
            category: None,
            at: px(0.),
            pending: 0,
        }
    }
}

impl Root {
    pub(super) fn close_terminal_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminal_menu.take().is_some() {
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    /// Escribe (o ejecuta) un comando guardado, pidiendo antes lo que le falte.
    pub(super) fn use_saved(
        &mut self,
        pane: PaneId,
        command: &Command,
        run: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.terminal_menu = None;
        let mut command = command.clone();
        command.run |= run;
        if commands::fields(&command.command).is_empty() {
            let (text, run) = (command.command, command.run);
            return self.write_command(pane, &text, run, window, cx);
        }
        let form = cx.new(|cx| FillForm::new(command, window, cx));
        let subscription = cx.subscribe_in(&form, window, move |root, _, event, window, cx| {
            root.dialog = None;
            match event {
                FillEvent::Use { text, run } => root.write_command(pane, text, *run, window, cx),
                FillEvent::Cancel => root.focus_active(window, cx),
            }
            cx.notify();
        });
        self.dialog = Some((Dialog::Fill(form), subscription));
        cx.notify();
    }

    fn write_command(
        &mut self,
        pane: PaneId,
        text: &str,
        run: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.pane(pane).cloned() else {
            return self.show_toast("Abre una terminal para usar el comando", cx);
        };
        self.reveal(pane, window, cx);
        if view.update(cx, |v, cx| v.use_command(text, run, cx)) == Used::Busy {
            self.show_toast("Hay un programa en marcha: se escribió sin ejecutarlo", cx);
        }
    }

    /// Guarda un comando nuevo a partir de un texto.
    pub(super) fn save_as_command(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.terminal_menu = None;
        let text = text.trim().to_string();
        let saved = Saved {
            name: commands::suggest_name(&text),
            command: text,
            ..Default::default()
        };
        let categories = form_categories(&self.commands.read(cx).library);
        let form = cx.new(|cx| CommandForm::new("Guardar comando", &saved, categories, window, cx));
        let subscription =
            cx.subscribe_in(&form, window, |root, form, event, window, cx| match event {
                FormEvent::Cancel => {
                    root.dialog = None;
                    root.focus_active(window, cx);
                    cx.notify();
                }
                FormEvent::Save(saved) => {
                    let result = root.commands.update(cx, |m, cx| {
                        cx.notify();
                        m.library.add(saved)
                    });
                    match result {
                        Ok(()) => {
                            root.dialog = None;
                            root.focus_active(window, cx);
                            root.show_toast(format!("Guardado en «{}»", saved.category()), cx);
                        }
                        Err(e) => form.update(cx, |f, cx| f.fail(e, cx)),
                    }
                }
            });
        self.dialog = Some((Dialog::Form(form), subscription));
        cx.notify();
    }

    /// Paleta con todos los comandos (⌥⌘P).
    pub(super) fn pick_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entries = self
            .commands
            .read(cx)
            .usable()
            .into_iter()
            .map(|c| palette::Entry {
                icon: category_icon(&c.category),
                label: format!("{} · {}", c.category, c.name).into(),
                detail: c.command.replace('\n', " ↩ ").into(),
                command: palette::Command::Saved(c),
                mono: false,
            })
            .collect();
        let palette = cx.new(|cx| Palette::new("Buscar un comando…", entries, window, cx));
        self.show_palette(palette, window, cx);
    }

    /// Abre una categoría al posarse en ella, con una pequeña espera.
    fn hover_category(
        &mut self,
        category: Option<String>,
        at: Pixels,
        now: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = &mut self.terminal_menu else {
            return;
        };
        menu.pending += 1;
        let pending = menu.pending;
        if menu.category.is_none() || now {
            if menu.category != category {
                self.category_scroll.set_offset(Default::default());
            }
            menu.category = category;
            menu.at = at;
            return cx.notify();
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOVER).await;
            let _ = this.update(cx, |r, cx| {
                if let Some(menu) = &mut r.terminal_menu
                    && menu.pending == pending
                {
                    if menu.category != category {
                        r.category_scroll.set_offset(Default::default());
                    }
                    menu.category = category;
                    menu.at = at;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Sigue sobre la lista: no se cambia de categoría.
    fn keep_category(&mut self) {
        if let Some(menu) = &mut self.terminal_menu {
            menu.pending += 1;
        }
    }

    pub(super) fn render_terminal_menu(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let menu = self.terminal_menu.as_ref()?;
        let theme = cx.theme().clone();
        let pane = menu.pane;
        let model = self.commands.read(cx);
        let all = model.usable();
        let categories: Vec<String> = model
            .library
            .categories()
            .into_iter()
            .filter(|c| all.iter().any(|x| x.category == *c))
            .collect();

        // --- Panel principal
        let mut height = 12.0;
        let mut items: Vec<AnyElement> = Vec::new();
        let mut add = |el: AnyElement, h: f32| {
            height += h;
            items.push(el);
        };
        // Pasar por las órdenes de arriba cierra la categoría abierta.
        let plain = |id: &'static str, text: String, enabled: bool, cx: &mut Context<Self>| {
            menu_item(id, text, enabled, &theme).on_hover(cx.listener(
                move |r, hovered: &bool, w, cx| {
                    if *hovered {
                        let y = w.mouse_position().y;
                        r.hover_category(None, y, false, cx);
                    }
                },
            ))
        };
        if let Some(url) = menu.link.clone() {
            add(
                plain("t-link", "Abrir enlace".into(), true, cx)
                    .on_click(cx.listener(move |r, _, w, cx| {
                        cx.open_url(&url);
                        r.close_terminal_menu(w, cx);
                    }))
                    .into_any_element(),
                ITEM,
            );
        }
        if let Some(text) = menu.selection.clone() {
            add(
                plain("t-copy", "Copiar".into(), true, cx)
                    .on_click(cx.listener(move |r, _, w, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        r.close_terminal_menu(w, cx);
                    }))
                    .into_any_element(),
                ITEM,
            );
        }
        add(
            plain("t-paste", "Pegar".into(), true, cx)
                .on_click(cx.listener(move |r, _, w, cx| {
                    r.close_terminal_menu(w, cx);
                    if let Some(v) = r.pane(pane).cloned() {
                        v.update(cx, |v, cx| v.paste_clipboard(cx));
                    }
                }))
                .into_any_element(),
            ITEM,
        );
        add(menu_separator(&theme).into_any_element(), SEPARATOR);
        for (i, name) in categories.iter().enumerate() {
            let open = menu.category.as_ref() == Some(name);
            let (hovered, clicked) = (name.clone(), name.clone());
            add(
                menu_row(("t-category", i), true, &theme)
                    .gap(px(9.))
                    .when(open, |d| d.bg(hex(theme.hover)))
                    .child(icon(
                        category_icon(name),
                        14.,
                        hex(if open { theme.accent } else { theme.muted }),
                    ))
                    .child(div().flex_1().ellipsis().child(label(name.clone())))
                    .child(icon(Icon::ChevronRight, 11., hex(theme.faint)))
                    .on_hover(cx.listener(move |r, on: &bool, w, cx| {
                        if *on {
                            let y = w.mouse_position().y;
                            r.hover_category(Some(hovered.clone()), y, false, cx);
                        }
                    }))
                    .on_click(cx.listener(move |r, _, w, cx| {
                        let y = w.mouse_position().y;
                        r.hover_category(Some(clicked.clone()), y, true, cx);
                    }))
                    .into_any_element(),
                ITEM,
            );
        }
        add(menu_separator(&theme).into_any_element(), SEPARATOR);
        let (text, source) = match (&menu.selection, &menu.command) {
            (Some(s), _) => ("Guardar la selección como comando…", Some(s.clone())),
            (None, Some(c)) => ("Guardar este comando…", Some(c.clone())),
            (None, None) => ("Nuevo comando…", Some(String::new())),
        };
        add(
            plain("t-save", text.into(), true, cx)
                .on_click(cx.listener(move |r, _, w, cx| {
                    r.save_as_command(source.clone().unwrap_or_default(), w, cx)
                }))
                .into_any_element(),
            ITEM,
        );
        add(
            plain(
                "t-find",
                crate::actions::with_key("Buscar un comando…", "cmd-alt-p"),
                true,
                cx,
            )
            .on_click(cx.listener(|r, _, w, cx| {
                r.terminal_menu = None;
                r.pick_command(w, cx);
            }))
            .into_any_element(),
            ITEM,
        );
        add(
            plain("t-manage", "Administrar comandos…".into(), true, cx)
                .on_click(cx.listener(|r, _, w, cx| {
                    r.terminal_menu = None;
                    r.open_settings(Some(Section::Commands), w, cx);
                }))
                .into_any_element(),
            ITEM,
        );

        let view = window.viewport_size();
        let (vw, vh) = (f32::from(view.width), f32::from(view.height));
        let shown = height.min(vh - 2.0 * MARGIN);
        let x = f32::from(menu.position.x)
            .min(vw - MENU_WIDTH - MARGIN)
            .max(MARGIN);
        let y = f32::from(menu.position.y)
            .min(vh - shown - MARGIN)
            .max(MARGIN);
        let panel = menu_panel(&theme)
            .id("terminal-menu")
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(MENU_WIDTH))
            .max_h(px(shown))
            .overflow_y_scroll()
            .track_scroll(&self.menu_scroll)
            .children(items)
            .child(scrollbar("terminal-menu-bar", &self.menu_scroll));

        // --- Comandos de la categoría
        let list = menu.category.as_ref().map(|category| {
            let commands: Vec<Command> = all
                .into_iter()
                .filter(|c| c.category == *category)
                .collect();
            let full = commands.len() as f32 * COMMAND_ROW + 12.0 + 26.0;
            let h = full.min(vh - 2.0 * MARGIN);
            let room_right = vw - (x + MENU_WIDTH) - MARGIN;
            let width = LIST_WIDTH.min(vw - 2.0 * MARGIN);
            let lx = if room_right >= width + 4.0 {
                x + MENU_WIDTH + 4.0
            } else if x - MARGIN >= width + 4.0 {
                x - width - 4.0
            } else {
                (vw - width - MARGIN).max(MARGIN)
            };
            let ly = (f32::from(menu.at) - 20.0).min(vh - h - MARGIN).max(MARGIN);
            let rows: Vec<AnyElement> = commands
                .into_iter()
                .enumerate()
                .map(|(i, c)| self.command_row(i, pane, c, &theme, cx))
                .collect();
            menu_panel(&theme)
                .absolute()
                .left(px(lx))
                .top(px(ly))
                .w(px(width))
                .max_h(px(h))
                .child(
                    div()
                        .id(SharedString::from(format!("list-{category}")))
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.category_scroll)
                        .children(rows)
                        .child(scrollbar("category-bar", &self.category_scroll))
                        .on_hover(cx.listener(|r, on: &bool, _, _| {
                            if *on {
                                r.keep_category();
                            }
                        })),
                )
                .child(
                    div()
                        .flex_none()
                        .h(px(26.))
                        .flex()
                        .items_center()
                        .px(px(14.))
                        .text_size(px(11.))
                        .text_color(hex(theme.faint))
                        .child(if cfg!(target_os = "macos") {
                            "Clic: lo escribe · ⌘ clic: lo ejecuta"
                        } else {
                            "Clic: lo escribe · Ctrl+clic: lo ejecuta"
                        }),
                )
        });
        Some(deferred(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_any_mouse_down(cx.listener(|r, _, w, cx| {
                    cx.stop_propagation();
                    r.close_terminal_menu(w, cx);
                }))
                // Dentro de los paneles no se cierra.
                .child(panel.on_any_mouse_down(|_, _, cx| cx.stop_propagation()))
                .children(list.map(|l| l.on_any_mouse_down(|_, _, cx| cx.stop_propagation()))),
        ))
    }

    fn command_row(
        &self,
        i: usize,
        pane: PaneId,
        command: Command,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group = SharedString::from(format!("command-{i}"));
        let hover = hex(theme.hover);
        let (write, run) = (command.clone(), command.clone());
        let hint = if command.run {
            "Se ejecuta al elegirlo"
        } else {
            "Ejecutar ahora"
        };
        div()
            .id(("command", i))
            .group(group.clone())
            .relative()
            .h(px(COMMAND_ROW))
            .mx(px(5.))
            .px(px(9.))
            .flex()
            .flex_col()
            .justify_center()
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .child(
                div()
                    .ellipsis()
                    .text_size(px(13.))
                    .text_color(hex(theme.text))
                    .child(label(command.name.clone())),
            )
            .child(
                div()
                    .ellipsis()
                    .font_family(mono(cx))
                    .text_size(px(11.))
                    .text_color(hex(theme.muted))
                    .child(label(command.command.replace('\n', " ↩ "))),
            )
            .child(
                div()
                    .absolute()
                    .right(px(6.))
                    .top(px(9.))
                    .rounded(px(6.))
                    .bg(hex(theme.raised))
                    .when(!command.run, |d| {
                        d.invisible().group_hover(group, |s| s.visible())
                    })
                    .child(
                        icon_button(("command-run", i), Icon::Play, hint, theme).on_click(
                            cx.listener(move |r, _, w, cx| {
                                cx.stop_propagation();
                                r.use_saved(pane, &run, true, w, cx);
                            }),
                        ),
                    ),
            )
            .on_click(cx.listener(move |r, e: &ClickEvent, w, cx| {
                r.use_saved(pane, &write, e.modifiers().secondary(), w, cx)
            }))
            .into_any_element()
    }

    pub(super) fn render_dialog(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (dialog, _) = self.dialog.as_ref()?;
        let theme = cx.theme().clone();
        let content = match dialog {
            Dialog::Form(f) => f.clone().into_any_element(),
            Dialog::Fill(f) => f.clone().into_any_element(),
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(100.))
                .bg(alpha(theme.backdrop, 0.45))
                .occlude()
                .child(
                    div()
                        .w(px(520.))
                        .p(px(18.))
                        .rounded(px(12.))
                        .bg(hex(theme.raised))
                        .border_1()
                        .border_color(hex(theme.border_strong))
                        .shadow_lg()
                        .text_color(hex(theme.text))
                        .child(content),
                ),
        )
    }
}

/// Categorías que se ofrecen al guardar.
fn form_categories(library: &Library) -> Vec<String> {
    let mut out = vec![OWN.to_string()];
    for c in library
        .categories()
        .into_iter()
        .chain(builtin::CATEGORIES.iter().map(|c| c.name.to_string()))
    {
        if !out.contains(&c) {
            out.push(c);
        }
    }
    out
}

// --- Página de ajustes ---------------------------------------------------------------------

pub enum PageEvent {
    Notice(SharedString),
    /// Abrir commands.toml en el editor de la app.
    EditFile(PathBuf),
}

enum Editing {
    New,
    Own(usize),
    /// Copia propia de uno de fábrica, que queda oculto.
    Builtin(String),
}

pub struct CommandsPage {
    model: Entity<CommandsModel>,
    search: Entity<TextInput>,
    category: Option<String>,
    editing: Option<(Editing, Entity<CommandForm>, Subscription)>,
}

impl EventEmitter<PageEvent> for CommandsPage {}

impl CommandsPage {
    pub fn new(model: Entity<CommandsModel>, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new("Buscar por nombre o comando…", cx));
        cx.subscribe(&search, |_, input, event, cx| {
            if *event == InputEvent::Cancel {
                input.update(cx, |i, cx| i.set_text("", cx));
            }
            cx.notify();
        })
        .detach();
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        // Lo que se haya editado a mano en el archivo.
        model.update(cx, |m, _| {
            m.library.reload();
        });
        Self {
            model,
            search,
            category: None,
            editing: None,
        }
    }

    fn edit(&mut self, what: Editing, window: &mut Window, cx: &mut Context<Self>) {
        let library = &self.model.read(cx).library;
        let categories = form_categories(library);
        let (title, saved) = match &what {
            Editing::New => (
                "Nuevo comando",
                Saved {
                    category: self
                        .category
                        .clone()
                        .filter(|c| c != OWN)
                        .unwrap_or_default(),
                    ..Default::default()
                },
            ),
            Editing::Own(i) => match library.own().get(*i) {
                Some(s) => ("Editar comando", s.clone()),
                None => return,
            },
            Editing::Builtin(command) => match builtin::all().find(|(_, b)| b.1 == command) {
                Some((c, b)) => (
                    "Personalizar comando",
                    Saved {
                        name: b.0.into(),
                        command: b.1.into(),
                        category: c.name.into(),
                        run: false,
                    },
                ),
                None => return,
            },
        };
        let form = cx.new(|cx| CommandForm::new(title, &saved, categories, window, cx));
        let subscription = cx.subscribe_in(&form, window, |p, form, event, _, cx| match event {
            FormEvent::Cancel => {
                p.editing = None;
                cx.notify();
            }
            FormEvent::Save(saved) => {
                let Some((what, _, _)) = &p.editing else {
                    return;
                };
                let result = p.model.update(cx, |m, cx| {
                    cx.notify();
                    match what {
                        Editing::New => m.library.add(saved),
                        Editing::Own(i) => m.library.update(*i, saved),
                        Editing::Builtin(c) => m.library.add(saved).and_then(|_| m.library.hide(c)),
                    }
                });
                match result {
                    Ok(()) => {
                        p.editing = None;
                        // Que se vea dónde quedó.
                        if p.category.is_some() {
                            p.category = Some(saved.category().to_string());
                        }
                        cx.emit(PageEvent::Notice(
                            format!("«{}» guardado", saved.name.trim()).into(),
                        ));
                        cx.notify();
                    }
                    Err(e) => form.update(cx, |f, cx| f.fail(e, cx)),
                }
            }
        });
        self.editing = Some((what, form, subscription));
        cx.notify();
    }

    fn change(
        &mut self,
        notice: &'static str,
        action: impl FnOnce(&mut Library) -> Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        let result = self.model.update(cx, |m, cx| {
            cx.notify();
            action(&mut m.library)
        });
        let text: SharedString = match result {
            Ok(()) => notice.into(),
            Err(e) => e.into(),
        };
        cx.emit(PageEvent::Notice(text));
        cx.notify();
    }

    fn render_row(
        &self,
        i: usize,
        c: Command,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let group = SharedString::from(format!("saved-{i}"));
        let actions = div()
            .flex()
            .flex_none()
            .invisible()
            .group_hover(group.clone(), |s| s.visible())
            .map(|d| match c.own {
                Some(own) => d
                    .child(
                        icon_button(("saved-edit", i), Icon::Settings, "Editar", theme).on_click(
                            cx.listener(move |p, _, w, cx| p.edit(Editing::Own(own), w, cx)),
                        ),
                    )
                    .child(
                        icon_button(("saved-remove", i), Icon::Trash, "Borrar", theme).on_click(
                            cx.listener(move |p, _, _, cx| {
                                p.change("Comando borrado", |l| l.remove(own), cx)
                            }),
                        ),
                    ),
                None => {
                    let (custom, hide) = (c.command.clone(), c.command.clone());
                    d.child(
                        icon_button(("saved-custom", i), Icon::Settings, "Personalizar", theme)
                            .on_click(cx.listener(move |p, _, w, cx| {
                                p.edit(Editing::Builtin(custom.clone()), w, cx)
                            })),
                    )
                    .child(
                        icon_button(("saved-hide", i), Icon::Minus, "Ocultar", theme).on_click(
                            cx.listener(move |p, _, _, cx| {
                                let hide = hide.clone();
                                p.change("Comando oculto", move |l| l.hide(&hide), cx)
                            }),
                        ),
                    )
                }
            });
        div()
            .id(("saved", i))
            .group(group)
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(10.))
            .py(px(7.))
            .rounded(px(8.))
            .hover(|s| s.bg(theme.wash(0.06)))
            .child(icon(
                category_icon(&c.category),
                14.,
                hex(if c.own.is_some() {
                    theme.accent
                } else {
                    theme.faint
                }),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .ellipsis()
                            .text_size(px(13.))
                            .child(label(c.name.clone())),
                    )
                    .child(
                        div()
                            .ellipsis()
                            .font_family(mono(cx))
                            .text_size(px(11.))
                            .text_color(hex(theme.muted))
                            .child(label(c.command.replace('\n', " ↩ "))),
                    ),
            )
            .when(c.run, |d| {
                d.child(
                    div()
                        .id(("saved-run", i))
                        .tooltip(|_, cx| tip("Se ejecuta al elegirlo".into(), cx))
                        .child(icon(Icon::Play, 12., hex(theme.accent))),
                )
            })
            .child(actions)
    }
}

impl Render for CommandsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        if let Some((_, form, _)) = &self.editing {
            return div()
                .p(px(16.))
                .rounded(px(12.))
                .bg(hex(theme.raised))
                .child(form.clone());
        }
        let model = self.model.read(cx);
        let library = &model.library;
        let query = self.search.read(cx).text().trim().to_lowercase();
        let (categories, all) = (library.categories(), library.all());
        let (hidden, file) = (library.hidden(), library.file().to_path_buf());
        let usable: HashSet<String> = categories
            .iter()
            .filter(|c| model.is_usable(c))
            .cloned()
            .collect();
        let category = self
            .category
            .clone()
            .filter(|c| categories.contains(c))
            .or_else(|| categories.first().cloned());
        let shown: Vec<Command> = all
            .into_iter()
            .filter(|c| {
                if query.is_empty() {
                    return Some(&c.category) == category.as_ref();
                }
                let text = format!("{} {} {}", c.name, c.command, c.category).to_lowercase();
                query.split_whitespace().all(|w| text.contains(w))
            })
            .collect();
        let missing = query.is_empty() && category.as_ref().is_some_and(|c| !usable.contains(c));
        let none = shown.is_empty();

        let chips: Vec<_> = categories
            .into_iter()
            .enumerate()
            .map(|(i, name)| {
                let selected = query.is_empty() && Some(&name) == category.as_ref();
                let picked = name.clone();
                chip(("category", i), name.clone(), selected, &theme)
                    .when(!usable.contains(&name), |d| d.opacity(0.5))
                    .on_click(cx.listener(move |p, _, _, cx| {
                        p.category = Some(picked.clone());
                        p.search.update(cx, |s, cx| s.set_text("", cx));
                        cx.notify();
                    }))
            })
            .collect();
        let rows: Vec<_> = shown
            .into_iter()
            .take(120)
            .enumerate()
            .map(|(i, c)| self.render_row(i, c, &theme, cx).into_any_element())
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(hex(theme.muted))
                    .child(format!(
                        "Se usan con el clic derecho en la terminal o con {}. Lo que va entre \
                         llaves dobles, como {{{{rama}}}}, se pregunta al usarlo.",
                        crate::actions::label("cmd-alt-p")
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        field(&theme)
                            .flex_1()
                            .min_w_0()
                            .gap(px(7.))
                            .child(icon(Icon::Search, 13., hex(theme.faint)))
                            .child(self.search.clone()),
                    )
                    .child(
                        button("new-command", "Nuevo comando", Kind::Primary, true, &theme)
                            .on_click(cx.listener(|p, _, w, cx| p.edit(Editing::New, w, cx))),
                    ),
            )
            .child(div().flex().flex_wrap().gap(px(5.)).children(chips))
            .when(missing, |d| {
                d.child(
                    div().text_size(px(12.)).text_color(hex(theme.faint)).child(
                        "El programa de esta categoría no está instalado: no sale en el menú.",
                    ),
                )
            })
            .child(div().flex().flex_col().children(rows))
            .when(none, |d| {
                d.child(
                    div()
                        .py(px(20.))
                        .text_size(px(12.))
                        .text_color(hex(theme.faint))
                        .child("Ningún comando coincide."),
                )
            })
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .pt(px(6.))
                    .child(
                        button(
                            "open-file",
                            "Editar el archivo",
                            Kind::Secondary,
                            true,
                            &theme,
                        )
                        .on_click(cx.listener(move |p, _, _, cx| {
                            if !file.exists() {
                                // Con algo dentro que sirva de ejemplo.
                                let _ = p.model.update(cx, |m, _| m.library.show_all());
                            }
                            cx.emit(PageEvent::EditFile(file.clone()));
                        })),
                    )
                    .when(hidden > 0, |d| {
                        d.child(
                            button(
                                "show-hidden",
                                format!("Recuperar {hidden} ocultos"),
                                Kind::Secondary,
                                true,
                                &theme,
                            )
                            .on_click(cx.listener(|p, _, _, cx| {
                                p.change("Comandos recuperados", Library::show_all, cx)
                            })),
                        )
                    }),
            )
    }
}
