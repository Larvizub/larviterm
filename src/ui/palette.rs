//! Paleta de comandos e historial.

use std::path::PathBuf;

use gpui::{
    Action, App, Context, Entity, EventEmitter, FocusHandle, Focusable, ScrollHandle, SharedString,
    Subscription, Window, div, prelude::*, px,
};

use super::components::{Ellipsis, icon};
use super::input::{InputEvent, TextInput};
use super::label::label;
use super::scrollbar::scrollbar;
use crate::agents::AgentKind;
use crate::assets::Icon;
use crate::config::Settings;
use crate::git::ops::Branch;
use crate::layout::PaneId;
use crate::theme::{ActiveTheme, hex};

const MAX_RESULTS: usize = 60;

pub enum Command {
    Action(Box<dyn Action>),
    /// Ir a Raíz.
    Root,
    Pane(PaneId),
    Insert(String),
    LaunchAgent(AgentKind),
    Branch(Branch),
    CreateBranch(String),
    Font(String),
    /// Abrir una terminal en la carpeta de un proyecto.
    Project(PathBuf),
    /// Un comando de la biblioteca.
    Saved(crate::commands::Command),
}

impl Clone for Command {
    fn clone(&self) -> Self {
        match self {
            Command::Action(a) => Command::Action(a.boxed_clone()),
            Command::Root => Command::Root,
            Command::Pane(p) => Command::Pane(*p),
            Command::Insert(s) => Command::Insert(s.clone()),
            Command::LaunchAgent(k) => Command::LaunchAgent(*k),
            Command::Branch(b) => Command::Branch(b.clone()),
            Command::CreateBranch(n) => Command::CreateBranch(n.clone()),
            Command::Font(f) => Command::Font(f.clone()),
            Command::Project(p) => Command::Project(p.clone()),
            Command::Saved(c) => Command::Saved(c.clone()),
        }
    }
}

#[derive(Clone)]
pub struct Entry {
    pub icon: Icon,
    pub label: SharedString,
    pub detail: SharedString,
    pub command: Command,
    pub mono: bool,
}

pub enum PaletteEvent {
    Run(Command),
    Dismiss,
}

pub struct Palette {
    input: Entity<TextInput>,
    entries: Vec<Entry>,
    /// Cuántas entradas son fijas; la siguiente, si existe, sale de lo escrito.
    fixed: usize,
    create: Option<fn(&str) -> Option<Entry>>,
    results: Vec<usize>,
    selected: usize,
    scroll: ScrollHandle,
    _subscription: Subscription,
}

impl EventEmitter<PaletteEvent> for Palette {}

impl Focusable for Palette {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl Palette {
    pub fn new(
        placeholder: &'static str,
        entries: Vec<Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| TextInput::new(placeholder, cx));
        let subscription = cx.subscribe_in(&input, window, |p, _, event, _, cx| match event {
            InputEvent::Changed => p.filter(cx),
            InputEvent::Submit { .. } => p.run(p.selected, cx),
            InputEvent::Cancel => cx.emit(PaletteEvent::Dismiss),
            InputEvent::Up => p.step(-1, cx),
            InputEvent::Down => p.step(1, cx),
        });
        let mut palette = Self {
            input,
            fixed: entries.len(),
            create: None,
            entries,
            results: Vec::new(),
            selected: 0,
            scroll: ScrollHandle::new(),
            _subscription: subscription,
        };
        palette.filter(cx);
        palette
    }

    /// Ofrece además una entrada construida con el texto escrito.
    pub fn with_create(mut self, create: fn(&str) -> Option<Entry>) -> Self {
        self.create = Some(create);
        self
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).text().to_string();
        let query = typed.to_lowercase();
        self.entries.truncate(self.fixed);
        let mut scored: Vec<(i32, usize)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| {
                let label = e.label.to_lowercase();
                let found = score(&query, &label)
                    .or_else(|| contains_all(&query, &format!("{label} {}", e.detail)));
                Some((found?, i))
            })
            .collect();
        scored.sort_by_key(|(s, i)| (-s, *i));
        self.results = scored.into_iter().take(MAX_RESULTS).map(|r| r.1).collect();
        if let Some(entry) = self.create.and_then(|f| f(&typed)) {
            self.results.push(self.entries.len());
            self.entries.push(entry);
        }
        self.selected = 0;
        self.scroll.scroll_to_item(0);
        cx.notify();
    }

    fn step(&mut self, delta: i32, cx: &mut Context<Self>) {
        let n = self.results.len() as i32;
        if n > 0 {
            self.selected = (self.selected as i32 + delta).rem_euclid(n) as usize;
            self.scroll.scroll_to_item(self.selected);
            cx.notify();
        }
    }

    fn run(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(i) = self.results.get(index) {
            let command = self.entries[*i].command.clone();
            cx.emit(PaletteEvent::Run(command));
        }
    }
}

/// Puntuación difusa: todas las palabras deben aparecer; premia prefijos y
/// coincidencias contiguas. Las tildes no importan.
fn score(query: &str, label: &str) -> Option<i32> {
    let label = fold(label);
    let mut total = 0;
    for word in fold(query).split_whitespace() {
        total += word_score(word, &label)?;
    }
    Some(total)
}

/// Coincidencia en el detalle: literal, porque una ruta larga contiene casi
/// cualquier subsecuencia.
fn contains_all(query: &str, text: &str) -> Option<i32> {
    let text = fold(&text.to_lowercase());
    fold(query)
        .split_whitespace()
        .all(|w| text.contains(w))
        .then_some(10)
}

fn fold(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            'á' => 'a',
            'é' => 'e',
            'í' => 'i',
            'ó' => 'o',
            'ú' | 'ü' => 'u',
            'ñ' => 'n',
            c => c,
        })
        .collect()
}

fn word_score(word: &str, label: &str) -> Option<i32> {
    if let Some(pos) = label.find(word) {
        let boundary = pos == 0 || label[..pos].ends_with(|c: char| !c.is_alphanumeric());
        return Some(100 + if boundary { 50 } else { 0 } - (pos as i32).min(40));
    }
    // Subsecuencia: «dvd» encuentra «dividir a la derecha».
    let mut chars = label.chars();
    let mut gaps = 0;
    for w in word.chars() {
        loop {
            match chars.next() {
                Some(c) if c == w => break,
                Some(_) => gaps += 1,
                None => return None,
            }
        }
    }
    Some(40 - gaps.min(39))
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let mono = Settings::get(cx).font_family.clone();
        let list = self
            .results
            .iter()
            .enumerate()
            .map(|(row, i)| {
                let entry = &self.entries[*i];
                let selected = row == self.selected;
                let shortcut = match &entry.command {
                    Command::Action(a) => window
                        .highest_precedence_binding_for_action(a.as_ref())
                        .map(|b| {
                            b.keystrokes()
                                .iter()
                                .map(|k| pretty_keys(&k.inner().unparse()))
                                .collect::<String>()
                        }),
                    _ => None,
                };
                div()
                    .id(("result", row))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(34.))
                    .px(px(10.))
                    .mx(px(6.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(hex(theme.hover)))
                    .hover(|s| s.bg(hex(theme.hover)))
                    .child(icon(
                        entry.icon,
                        14.,
                        hex(if selected { theme.accent } else { theme.muted }),
                    ))
                    .child(
                        div()
                            .ellipsis()
                            .when(entry.mono, |d| {
                                d.font_family(mono.clone()).text_size(px(12.))
                            })
                            .child(label(entry.label.clone())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .ellipsis()
                            .text_size(px(11.))
                            .text_color(hex(theme.faint))
                            .child(label(entry.detail.clone())),
                    )
                    .children(shortcut.map(|s| {
                        div()
                            .flex_none()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(hex(theme.border_strong))
                            .text_size(px(11.))
                            .text_color(hex(theme.muted))
                            .child(s)
                    }))
                    .on_click(cx.listener(move |p, _, _, cx| p.run(row, cx)))
            })
            .collect::<Vec<_>>();
        let empty = list.is_empty();

        div()
            .key_context("Palette")
            .w(px(620.))
            .max_h(px(460.))
            .flex()
            .flex_col()
            .rounded(px(12.))
            .bg(hex(theme.raised))
            .border_1()
            .border_color(hex(theme.border_strong))
            .shadow_2xl()
            .overflow_hidden()
            .occlude()
            .text_size(px(13.))
            .text_color(hex(theme.text))
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(PaletteEvent::Dismiss)))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.))
                    .h(px(46.))
                    .px(px(16.))
                    .border_b_1()
                    .border_color(hex(theme.border))
                    .child(icon(Icon::Search, 15., hex(theme.faint)))
                    .child(self.input.clone()),
            )
            .child(
                div()
                    .id("results")
                    .flex_1()
                    .min_h_0()
                    .py(px(6.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(list)
                    .child(scrollbar("results-bar", &self.scroll))
                    .when(empty, |d| {
                        d.child(
                            div()
                                .px(px(16.))
                                .py(px(14.))
                                .text_color(hex(theme.muted))
                                .child(if self.entries.is_empty() {
                                    "Todavía no hay comandos."
                                } else {
                                    "Nada coincide. Prueba con otra palabra."
                                }),
                        )
                    }),
            )
    }
}

/// `cmd-shift-d` → `⇧⌘D` en macOS; `ctrl-shift-d` → `Ctrl+Mayús+D` en Windows.
pub fn pretty_keys(binding: &str) -> String {
    if cfg!(target_os = "macos") {
        mac_keys(binding)
    } else {
        windows_keys(binding)
    }
}

/// Como los muestra Windows en español.
fn windows_keys(binding: &str) -> String {
    let (mods, key) = match binding.rsplit_once('-') {
        Some((m, k)) if !k.is_empty() => (m, k),
        Some((m, _)) => (m.trim_end_matches('-'), "-"),
        None => ("", binding),
    };
    let mut out: Vec<String> = [
        ("ctrl", "Ctrl"),
        ("alt", "Alt"),
        ("shift", "Mayús"),
        ("cmd", "Win"),
    ]
    .into_iter()
    .filter(|(name, _)| mods.split('-').any(|m| m == *name))
    .map(|(_, label)| label.to_string())
    .collect();
    out.push(match key {
        "left" => "←".into(),
        "right" => "→".into(),
        "up" => "↑".into(),
        "down" => "↓".into(),
        "enter" => "Entrar".into(),
        "escape" => "Esc".into(),
        "pageup" => "RePág".into(),
        "pagedown" => "AvPág".into(),
        "home" => "Inicio".into(),
        "end" => "Fin".into(),
        "insert" => "Insert".into(),
        "delete" => "Supr".into(),
        "backspace" => "Retroceso".into(),
        "space" => "Espacio".into(),
        "tab" => "Tab".into(),
        k => k.to_uppercase(),
    });
    out.join("+")
}

fn mac_keys(binding: &str) -> String {
    let (mut mods, key) = match binding.rsplit_once('-') {
        Some((m, k)) if !k.is_empty() => (m, k),
        // «cmd--»: la tecla es el propio guion.
        Some((m, _)) => (m.trim_end_matches('-'), "-"),
        None => ("", binding),
    };
    let mut out = String::new();
    for (name, symbol) in [("ctrl", "⌃"), ("alt", "⌥"), ("shift", "⇧"), ("cmd", "⌘")] {
        if mods.split('-').any(|m| m == name) {
            out.push_str(symbol);
        }
    }
    mods = key;
    out.push_str(&match mods {
        "left" => "←".into(),
        "right" => "→".into(),
        "up" => "↑".into(),
        "down" => "↓".into(),
        "enter" => "↩".into(),
        "tab" => "⇥".into(),
        "escape" => "⎋".into(),
        k => k.to_uppercase(),
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_matching() {
        assert!(score("", "cualquiera").is_some());
        assert!(
            score("dividir", "dividir a la derecha").unwrap()
                > score("dvd", "dividir a la derecha").unwrap()
        );
        assert!(score("pestana", "nueva pestaña").is_some());
        assert!(score("derecha dividir", "dividir a la derecha").is_some());
        assert!(score("xyz", "dividir").is_none());
        assert!(score("pan", "panel nuevo").unwrap() > score("pan", "campana").unwrap());
    }

    #[test]
    fn details_match_literally() {
        assert!(contains_all("tien", "x /private/tmp/indices/ene").is_none());
        assert!(contains_all("desarrollo tienda", "Tienda ~/Documents/Desarrollo").is_some());
    }

    #[test]
    fn keys() {
        assert_eq!(mac_keys("cmd-shift-d"), "⇧⌘D");
        assert_eq!(mac_keys("cmd--"), "⌘-");
        assert_eq!(mac_keys("ctrl-alt-cmd-left"), "⌃⌥⌘←");
        assert_eq!(windows_keys("ctrl-shift-d"), "Ctrl+Mayús+D");
        assert_eq!(windows_keys("ctrl--"), "Ctrl+-");
        assert_eq!(windows_keys("alt-shift-pagedown"), "Alt+Mayús+AvPág");
        assert_eq!(windows_keys("f11"), "F11");
    }
}
