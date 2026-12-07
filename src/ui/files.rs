//! Panel de archivos: árbol del proyecto, búsqueda y operaciones.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, ClickEvent, ClipboardItem, Context, Div, Entity, EventEmitter, Focusable,
    FontWeight, MouseButton, MouseDownEvent, Pixels, Point, PromptLevel, ScrollStrategy,
    SharedString, Subscription, Task, UniformListScrollHandle, Window, anchored, deferred, div,
    prelude::*, px, uniform_list,
};

use super::components::{Ellipsis, icon, icon_button, short_path};
use super::controls::{field, menu_item, menu_panel, menu_separator};
use super::input::{InputEvent, TextInput};
use super::label::label;
use super::scrollbar::with_scrollbar;
use crate::assets::Icon;
use crate::files::kind::{self, Tint};
use crate::files::marks::{Mark, Marks};
use crate::files::tree::{self, Listing, Row};
use crate::files::{marks, ops, search};
use crate::platform;
use crate::theme::{ActiveTheme, Theme, hex};

const ROW: f32 = 26.0;
const REFRESH: Duration = Duration::from_millis(1_500);
/// Cada cuántos repasos se consulta a git.
const MARKS_EVERY: usize = 2;
/// La lista para buscar se rehace si tiene más tiempo.
const INDEX_AGE: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenHow {
    /// Vista previa: el siguiente archivo la sustituye si no se edita.
    Preview,
    Pinned,
    Right,
    /// En Neovim, dentro de una terminal.
    Neovim,
}

pub enum FilesEvent {
    Close,
    /// Devolver el teclado a lo que se estaba haciendo.
    Blur,
    Open(PathBuf, OpenHow),
    OpenTerminal(PathBuf),
    Renamed(PathBuf, PathBuf),
    Notice(SharedString),
}

enum Editing {
    New { parent: PathBuf, dir: bool },
    Rename(PathBuf),
}

struct EditRow {
    what: Editing,
    input: Entity<TextInput>,
    _subscriptions: Vec<Subscription>,
}

struct Menu {
    /// Vacío: la propia raíz.
    target: Option<(PathBuf, bool)>,
    position: Point<Pixels>,
}

enum Line {
    Row(Row),
    Found(PathBuf),
    Edit(usize),
}

pub struct FilesPanel {
    search: Entity<TextInput>,
    active: bool,
    /// Con la ventana en segundo plano no se consulta nada.
    pub window_active: bool,
    root: Option<PathBuf>,
    /// Carpetas desplegadas de cada proyecto.
    expanded: HashMap<PathBuf, HashSet<PathBuf>>,
    listing: Listing,
    marks: Marks,
    /// Todos los archivos del proyecto, para buscar.
    index: Option<Arc<Vec<String>>>,
    indexed: Option<Instant>,
    found: Vec<PathBuf>,
    lines: Vec<Line>,
    /// Archivo del editor activo.
    current: Option<PathBuf>,
    /// Archivos con cambios sin guardar.
    unsaved: HashSet<PathBuf>,
    selected: Option<PathBuf>,
    edit: Option<EditRow>,
    menu: Option<Menu>,
    neovim: bool,
    scroll: UniformListScrollHandle,
    scanning: bool,
    again: bool,
    _tasks: Vec<Task<()>>,
}

impl EventEmitter<FilesEvent> for FilesPanel {}

impl FilesPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new("Buscar archivo…", cx));
        cx.subscribe(&search, |p, input, event, cx| match event {
            InputEvent::Changed => p.run_search(cx),
            InputEvent::Submit { shift } => p.submit(*shift, cx),
            InputEvent::Up => p.step(-1, cx),
            InputEvent::Down => p.step(1, cx),
            InputEvent::Cancel if input.read(cx).text().is_empty() => cx.emit(FilesEvent::Blur),
            InputEvent::Cancel => {
                input.update(cx, |i, cx| i.set_text("", cx));
                p.run_search(cx);
            }
        })
        .detach();
        let poll = cx.spawn(async move |this, cx| {
            let mut round = 0;
            loop {
                cx.background_executor().timer(REFRESH).await;
                round += 1;
                let alive = this.update(cx, |p, cx| {
                    if p.active && p.window_active {
                        p.refresh(round % MARKS_EVERY == 0, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        let neovim = if cfg!(windows) {
            crate::git::env::find("nvim").is_some()
        } else {
            [
                "/opt/homebrew/bin/nvim",
                "/usr/local/bin/nvim",
                "/usr/bin/nvim",
            ]
            .iter()
            .any(|p| Path::new(p).exists())
        };
        Self {
            search,
            active: false,
            window_active: true,
            root: None,
            expanded: HashMap::new(),
            listing: Listing::new(),
            marks: Marks::default(),
            index: None,
            indexed: None,
            found: Vec::new(),
            lines: Vec::new(),
            current: None,
            unsaved: HashSet::new(),
            selected: None,
            edit: None,
            menu: None,
            neovim,
            scroll: UniformListScrollHandle::new(),
            scanning: false,
            again: false,
            _tasks: vec![poll],
        }
    }

    // --- Estado -----------------------------------------------------------------------

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active != active {
            self.active = active;
            self.menu = None;
            self.edit = None;
            if active {
                // Al volver se ve el árbol, no la búsqueda anterior.
                self.search.update(cx, |s, cx| s.set_text("", cx));
                self.found.clear();
                self.rebuild();
                self.refresh(true, cx);
            }
            cx.notify();
        }
    }

    pub fn set_root(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.root == root {
            return;
        }
        self.root = root;
        self.listing.clear();
        self.marks = Marks::default();
        self.index = None;
        self.indexed = None;
        self.selected = None;
        self.edit = None;
        self.menu = None;
        self.search.update(cx, |s, cx| s.set_text("", cx));
        self.found.clear();
        if self.active {
            self.refresh(true, cx);
        }
        self.rebuild();
        cx.notify();
    }

    /// Señala el archivo que se está editando y lo muestra en el árbol.
    pub fn set_current(
        &mut self,
        current: Option<PathBuf>,
        unsaved: HashSet<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        if self.unsaved != unsaved {
            self.unsaved = unsaved;
            cx.notify();
        }
        if self.current == current {
            return;
        }
        self.current = current.clone();
        if let (Some(root), Some(path)) = (self.root.clone(), current)
            && path.starts_with(&root)
        {
            let open = self.expanded.entry(root.clone()).or_default();
            let before = open.len();
            open.extend(tree::ancestors(&root, &path));
            if open.len() != before {
                self.refresh(false, cx);
            }
            self.selected = Some(path);
            self.rebuild();
            self.show_selected();
        }
        cx.notify();
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.search.read(cx).focus_handle(cx);
        window.focus(&focus);
    }

    fn query(&self, cx: &gpui::App) -> String {
        self.search.read(cx).text().trim().to_string()
    }

    fn open_dirs(&self) -> HashSet<PathBuf> {
        self.root
            .as_ref()
            .and_then(|r| self.expanded.get(r))
            .cloned()
            .unwrap_or_default()
    }

    /// Relee en segundo plano lo que está a la vista.
    pub fn refresh(&mut self, with_marks: bool, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        if self.scanning {
            self.again = true;
            return;
        }
        self.scanning = true;
        let expanded = self.open_dirs();
        cx.spawn(async move |this, cx| {
            let (listing, found) = cx
                .background_executor()
                .spawn({
                    let root = root.clone();
                    async move {
                        let listing = tree::scan(&root, &expanded);
                        (listing, with_marks.then(|| marks::read(&root)))
                    }
                })
                .await;
            let _ = this.update(cx, |p, cx| {
                p.scanning = false;
                let again = std::mem::take(&mut p.again);
                if p.root.as_ref() == Some(&root) {
                    let new_marks = found.filter(|m| *m != p.marks);
                    if listing != p.listing || new_marks.is_some() {
                        p.listing = listing;
                        if let Some(m) = new_marks {
                            p.marks = m;
                        }
                        p.rebuild();
                        cx.notify();
                    }
                }
                if again {
                    p.refresh(true, cx);
                }
            });
        })
        .detach();
    }

    fn rebuild(&mut self) {
        self.lines.clear();
        let Some(root) = self.root.clone() else {
            return;
        };
        if !self.found.is_empty() {
            self.lines
                .extend(self.found.iter().map(|p| Line::Found(root.join(p))));
            return;
        }
        let expanded = self.open_dirs();
        let rows = tree::rows(&root, &self.listing, &expanded);
        // La fila para escribir un nombre va al principio de su carpeta.
        let parent = match &self.edit {
            Some(EditRow {
                what: Editing::New { parent, .. },
                ..
            }) => Some(parent.clone()),
            _ => None,
        };
        if parent.as_ref() == Some(&root) {
            self.lines.push(Line::Edit(0));
        }
        for row in rows {
            let here = parent.as_ref() == Some(&row.entry.path);
            let depth = row.depth;
            self.lines.push(Line::Row(row));
            if here {
                self.lines.push(Line::Edit(depth + 1));
            }
        }
    }

    fn line_path(&self, i: usize) -> Option<(&Path, bool)> {
        match self.lines.get(i)? {
            Line::Row(r) => Some((&r.entry.path, r.entry.dir)),
            Line::Found(p) => Some((p, false)),
            Line::Edit(_) => None,
        }
    }

    fn selected_index(&self) -> Option<usize> {
        let selected = self.selected.as_deref()?;
        (0..self.lines.len()).find(|i| self.line_path(*i).is_some_and(|l| l.0 == selected))
    }

    fn show_selected(&self) {
        if let Some(i) = self.selected_index() {
            self.scroll.scroll_to_item(i, ScrollStrategy::Center);
        }
    }

    // --- Buscar -------------------------------------------------------------------------

    fn run_search(&mut self, cx: &mut Context<Self>) {
        let query = self.query(cx);
        if query.is_empty() {
            self.found.clear();
            self.rebuild();
            self.show_selected();
            return cx.notify();
        }
        let fresh = self.indexed.is_some_and(|t| t.elapsed() < INDEX_AGE);
        let Some(root) = self.root.clone() else {
            return;
        };
        let known = self.index.clone().filter(|_| fresh);
        cx.spawn(async move |this, cx| {
            let (index, found, rebuilt) = cx
                .background_executor()
                .spawn({
                    let (root, query) = (root.clone(), query.clone());
                    async move {
                        let rebuilt = known.is_none();
                        let index = known.unwrap_or_else(|| Arc::new(search::index(&root)));
                        let found = search::search(&index, &query);
                        (index, found, rebuilt)
                    }
                })
                .await;
            let _ = this.update(cx, |p, cx| {
                if p.root.as_ref() != Some(&root) {
                    return;
                }
                if rebuilt {
                    p.indexed = Some(Instant::now());
                    p.index = Some(index);
                }
                // Mientras tanto se siguió escribiendo.
                if p.query(cx) != query {
                    return;
                }
                p.selected = found.first().map(|f| root.join(f));
                p.found = found;
                p.rebuild();
                p.scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            });
        })
        .detach();
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.lines.is_empty() {
            return;
        }
        let last = self.lines.len() as isize - 1;
        let next = match self.selected_index() {
            Some(i) => (i as isize + delta).clamp(0, last),
            None if delta > 0 => 0,
            None => last,
        } as usize;
        self.selected = self.line_path(next).map(|l| l.0.to_path_buf());
        self.scroll.scroll_to_item(next, ScrollStrategy::Center);
        cx.notify();
    }

    /// Enter: abre lo elegido (⇧: a la derecha) o despliega la carpeta.
    fn submit(&mut self, shift: bool, cx: &mut Context<Self>) {
        let Some((path, dir)) = self
            .selected_index()
            .and_then(|i| self.line_path(i))
            .map(|(p, d)| (p.to_path_buf(), d))
        else {
            return;
        };
        if dir {
            return self.toggle(path, cx);
        }
        let how = if shift {
            OpenHow::Right
        } else {
            OpenHow::Pinned
        };
        if !self.found.is_empty() {
            // El árbol vuelve, con el archivo señalado.
            self.search.update(cx, |s, cx| s.set_text("", cx));
            self.found.clear();
            self.selected = Some(path.clone());
            self.rebuild();
        }
        cx.emit(FilesEvent::Open(path, how));
    }

    // --- Árbol --------------------------------------------------------------------------

    fn toggle(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let open = self.expanded.entry(root).or_default();
        if !open.remove(&path) {
            open.insert(path.clone());
        }
        self.selected = Some(path);
        self.rebuild();
        self.refresh(false, cx);
        cx.notify();
    }

    fn collapse_all(&mut self, cx: &mut Context<Self>) {
        if let Some(root) = &self.root {
            self.expanded.remove(root);
        }
        self.rebuild();
        self.refresh(false, cx);
        cx.notify();
    }

    /// Carpeta donde crear: la elegida o la que contiene al archivo elegido.
    fn target_dir(&self) -> Option<PathBuf> {
        let root = self.root.clone()?;
        let Some(i) = self.selected_index() else {
            return Some(root);
        };
        let (path, dir) = self.line_path(i)?;
        Some(if dir {
            path.to_path_buf()
        } else {
            path.parent().map_or(root, Path::to_path_buf)
        })
    }

    fn begin_new(
        &mut self,
        parent: Option<PathBuf>,
        dir: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(root), Some(parent)) = (self.root.clone(), parent) else {
            return;
        };
        self.search.update(cx, |s, cx| s.set_text("", cx));
        self.found.clear();
        if parent != root {
            let open = self.expanded.entry(root.clone()).or_default();
            open.insert(parent.clone());
            open.extend(tree::ancestors(&root, &parent));
        }
        self.begin_edit(Editing::New { parent, dir }, String::new(), window, cx);
        self.refresh(false, cx);
    }

    fn begin_edit(
        &mut self,
        what: Editing,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        let hint = match &what {
            Editing::New { dir: true, .. } => "Nombre de la carpeta",
            Editing::New { .. } => "Nombre del archivo",
            Editing::Rename(_) => "Nombre nuevo",
        };
        let input = cx.new(|cx| {
            let mut i = TextInput::new(hint, cx);
            i.set_text(text, cx);
            i
        });
        let focus = input.focus_handle(cx);
        window.focus(&focus);
        let subscriptions = vec![
            cx.subscribe_in(&input, window, |p, _, event, window, cx| match event {
                InputEvent::Submit { .. } => p.finish_edit(true, window, cx),
                InputEvent::Cancel => p.finish_edit(false, window, cx),
                _ => {}
            }),
            cx.on_blur(&focus, window, |p, window, cx| {
                // Salir sin haber escrito nada es cancelar.
                p.finish_edit(true, window, cx)
            }),
        ];
        self.edit = Some(EditRow {
            what,
            input,
            _subscriptions: subscriptions,
        });
        self.rebuild();
        if let Some(i) = self.lines.iter().position(|l| matches!(l, Line::Edit(_))) {
            self.scroll.scroll_to_item(i, ScrollStrategy::Center);
        }
        cx.notify();
    }

    fn finish_edit(&mut self, accept: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.edit.take() else { return };
        let name = edit.input.read(cx).text().trim().to_string();
        let was_focused = edit.input.read(cx).focus_handle(cx).is_focused(window);
        if accept && !name.is_empty() {
            match edit.what {
                Editing::New { parent, dir } => match ops::create(&parent, &name, dir) {
                    Ok(path) => {
                        self.selected = Some(path.clone());
                        if let Some(root) = self.root.clone() {
                            let open = self.expanded.entry(root.clone()).or_default();
                            open.extend(tree::ancestors(&root, &path));
                        }
                        if !dir {
                            cx.emit(FilesEvent::Open(path, OpenHow::Pinned));
                        }
                    }
                    Err(e) => cx.emit(FilesEvent::Notice(e.into())),
                },
                Editing::Rename(path) => match ops::rename(&path, &name) {
                    Ok(new) => {
                        if new != path {
                            self.selected = Some(new.clone());
                            cx.emit(FilesEvent::Renamed(path, new));
                        }
                    }
                    Err(e) => cx.emit(FilesEvent::Notice(e.into())),
                },
            }
            self.indexed = None;
        }
        if was_focused {
            self.focus_search(window, cx);
        }
        self.rebuild();
        self.refresh(true, cx);
        cx.notify();
    }

    fn trash(&mut self, path: PathBuf, dir: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let name = short_path(&path.to_string_lossy());
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("¿Mover «{name}» a la papelera?"),
            Some(if dir {
                "Se moverá con todo su contenido. Podrás recuperarla desde la papelera."
            } else {
                "Podrás recuperarlo desde la papelera."
            }),
            &["Mover a la papelera", "Cancelar"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if !matches!(answer.await, Ok(0)) {
                return;
            }
            let moved = cx
                .background_executor()
                .spawn(async move { platform::trash(&path) })
                .await;
            let _ = this.update(cx, |p, cx| {
                if let Err(e) = moved {
                    cx.emit(FilesEvent::Notice(e.into()));
                }
                p.indexed = None;
                p.refresh(true, cx);
            });
        })
        .detach();
    }

    fn copy(&mut self, text: String, notice: &'static str, cx: &mut Context<Self>) {
        self.menu = None;
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        cx.emit(FilesEvent::Notice(notice.into()));
        cx.notify();
    }

    // --- Dibujo -------------------------------------------------------------------------

    fn header(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let name = self
            .root
            .as_ref()
            .map(|r| short_path(&r.to_string_lossy()))
            .unwrap_or_default();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .h(px(40.))
            .pl(px(12.))
            .pr(px(8.))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(8.))
                    .child(icon(Icon::Files, 14., hex(theme.accent)))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .child("Archivos"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .ellipsis()
                            .text_size(px(11.))
                            .text_color(hex(theme.faint))
                            .child(label(name)),
                    ),
            )
            .child(
                icon_button("new-file", Icon::FilePlus, "Nuevo archivo", theme).on_click(
                    cx.listener(|p, _, w, cx| {
                        let dir = p.target_dir();
                        p.begin_new(dir, false, w, cx);
                    }),
                ),
            )
            .child(
                icon_button("new-folder", Icon::FolderPlus, "Nueva carpeta", theme).on_click(
                    cx.listener(|p, _, w, cx| {
                        let dir = p.target_dir();
                        p.begin_new(dir, true, w, cx);
                    }),
                ),
            )
            .child(
                icon_button("collapse-all", Icon::Collapse, "Plegar carpetas", theme)
                    .on_click(cx.listener(|p, _, _, cx| p.collapse_all(cx))),
            )
            .child(
                icon_button(
                    "files-close",
                    Icon::Close,
                    crate::actions::with_key("Cerrar", "cmd-shift-e"),
                    theme,
                )
                .on_click(cx.listener(|_, _, _, cx| cx.emit(FilesEvent::Close))),
            )
    }

    fn render_lines(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        range
            .map(|i| match self.lines.get(i) {
                Some(Line::Row(row)) => {
                    let renaming = self
                        .edit
                        .as_ref()
                        .filter(|e| matches!(&e.what, Editing::Rename(p) if *p == row.entry.path));
                    match renaming {
                        Some(e) => {
                            let glyph = glyph(&row.entry.name, row.entry.dir, row.expanded);
                            edit_row(row.depth, glyph, e.input.clone(), &theme)
                        }
                        None => self.render_row(i, row, &theme, cx),
                    }
                }
                Some(Line::Found(path)) => self.render_found(i, path, &theme, cx),
                Some(Line::Edit(depth)) => match &self.edit {
                    Some(e) => {
                        let dir = matches!(e.what, Editing::New { dir: true, .. });
                        let name = e.input.read(cx).text().to_string();
                        edit_row(*depth, glyph(&name, dir, false), e.input.clone(), &theme)
                    }
                    None => div().into_any_element(),
                },
                None => div().into_any_element(),
            })
            .collect()
    }

    fn render_row(&self, i: usize, row: &Row, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (path, dir) = (row.entry.path.clone(), row.entry.dir);
        let (image, tint) = glyph(&row.entry.name, dir, row.expanded);
        let ignored = self.marks.is_ignored(&path);
        let mark = self.marks.of(&path, dir).filter(|_| !ignored);
        self.base_row(i, &path, dir, theme, cx)
            .pl(px(8. + row.depth as f32 * 12.))
            .when(ignored, |d| d.opacity(0.5))
            .child(div().w(px(12.)).flex_none().when(dir, |d| {
                d.child(icon(
                    if row.expanded {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    },
                    11.,
                    hex(theme.faint),
                ))
            }))
            .child(icon(image, 15., tint.color(theme)))
            .child(
                div()
                    .flex_1()
                    .ellipsis()
                    .text_color(hex(match mark {
                        Some(m) => mark_color(m, theme),
                        None => theme.text,
                    }))
                    .child(label(row.entry.name.clone())),
            )
            .children(self.render_mark(&path, dir, mark, theme))
            .into_any_element()
    }

    fn render_found(
        &self,
        i: usize,
        path: &Path,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = short_path(&path.to_string_lossy());
        let place = self
            .root
            .as_ref()
            .and_then(|r| path.strip_prefix(r).ok())
            .and_then(Path::parent)
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let (image, tint) = glyph(&name, false, false);
        let mark = self.marks.of(path, false);
        self.base_row(i, path, false, theme, cx)
            .pl(px(10.))
            .child(icon(image, 15., tint.color(theme)))
            .child(
                div()
                    .flex_none()
                    .max_w(px(220.))
                    .ellipsis()
                    .text_color(hex(match mark {
                        Some(m) => mark_color(m, theme),
                        None => theme.text,
                    }))
                    .child(label(name)),
            )
            .child(
                div()
                    .flex_1()
                    .ellipsis()
                    .text_size(px(11.))
                    .text_color(hex(theme.faint))
                    .child(label(place)),
            )
            .children(self.render_mark(path, false, mark, theme))
            .into_any_element()
    }

    /// Letra de git o punto de «sin guardar»: nunca solo el color.
    fn render_mark(
        &self,
        path: &Path,
        dir: bool,
        mark: Option<Mark>,
        theme: &Theme,
    ) -> Option<AnyElement> {
        let dot = |color: u32| {
            div()
                .size(px(6.))
                .flex_none()
                .rounded_full()
                .bg(hex(color))
                .into_any_element()
        };
        if self.unsaved.contains(path) {
            return Some(dot(theme.accent));
        }
        let mark = mark?;
        if dir {
            return Some(dot(mark_color(mark, theme)));
        }
        let letter = match mark {
            Mark::New => "N",
            Mark::Changed => "M",
            Mark::Conflict => "!",
        };
        Some(
            div()
                .flex_none()
                .text_size(px(11.))
                .text_color(hex(mark_color(mark, theme)))
                .child(letter)
                .into_any_element(),
        )
    }

    fn base_row(
        &self,
        i: usize,
        path: &Path,
        dir: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let path = path.to_path_buf();
        let current = self.current.as_ref() == Some(&path);
        let selected = self.selected.as_ref() == Some(&path);
        let menu = self
            .menu
            .as_ref()
            .is_some_and(|m| m.target.as_ref().is_some_and(|t| t.0 == path));
        let (p_menu, p_click) = (path.clone(), path);
        div()
            .id(("file", i))
            .w_full()
            .h(px(ROW))
            .flex()
            .items_center()
            .gap(px(6.))
            .pr(px(12.))
            .cursor_pointer()
            .text_size(px(13.))
            .when(current, |d| d.bg(theme.wash(0.13)))
            .when((selected || menu) && !current, |d| d.bg(theme.wash(0.07)))
            .hover(|s| s.bg(theme.wash(0.1)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |p, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    p.menu = Some(Menu {
                        target: Some((p_menu.clone(), dir)),
                        position: e.position,
                    });
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |p, e: &ClickEvent, _, cx| {
                if e.is_right_click() {
                    return;
                }
                p.selected = Some(p_click.clone());
                if dir {
                    // El segundo clic de un doble clic no lo vuelve a plegar.
                    if e.click_count() == 1 {
                        p.toggle(p_click.clone(), cx);
                    }
                } else {
                    let how = if e.modifiers().secondary() {
                        OpenHow::Right
                    } else if e.click_count() >= 2 {
                        OpenHow::Pinned
                    } else {
                        OpenHow::Preview
                    };
                    cx.emit(FilesEvent::Open(p_click.clone(), how));
                }
                cx.notify();
            }))
    }

    fn render_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let menu = self.menu.as_ref()?;
        let root = self.root.clone()?;
        let (path, dir) = menu.target.clone().unwrap_or((root.clone(), true));
        let is_root = menu.target.is_none();
        let mut panel = menu_panel(theme);
        let open = |id: &'static str, text: &'static str, how: OpenHow, cx: &mut Context<Self>| {
            let path = path.clone();
            menu_item(id, text, true, theme).on_click(cx.listener(move |p, _, _, cx| {
                p.menu = None;
                cx.emit(FilesEvent::Open(path.clone(), how));
                cx.notify();
            }))
        };
        if !dir {
            panel = panel
                .child(open("f-open", "Abrir", OpenHow::Pinned, cx))
                .child(open("f-right", "Abrir a la derecha", OpenHow::Right, cx));
            if self.neovim {
                panel = panel.child(open(
                    "f-nvim",
                    "Abrir con Neovim en una terminal",
                    OpenHow::Neovim,
                    cx,
                ));
            }
            panel = panel.child(menu_separator(theme));
        }
        let parent = if dir {
            path.clone()
        } else {
            path.parent().unwrap_or(&root).to_path_buf()
        };
        for (id, text, folder) in [
            ("f-new", "Nuevo archivo…", false),
            ("f-newdir", "Nueva carpeta…", true),
        ] {
            let parent = parent.clone();
            panel = panel.child(menu_item(id, text, true, theme).on_click(
                cx.listener(move |p, _, w, cx| p.begin_new(Some(parent.clone()), folder, w, cx)),
            ));
        }
        if !is_root {
            let (p_rename, p_trash) = (path.clone(), path.clone());
            panel = panel
                .child(
                    menu_item("f-rename", "Cambiar nombre…", true, theme).on_click(cx.listener(
                        move |p, _, w, cx| {
                            let name = short_path(&p_rename.to_string_lossy());
                            p.begin_edit(Editing::Rename(p_rename.clone()), name, w, cx);
                        },
                    )),
                )
                .child(
                    menu_item("f-trash", "Mover a la papelera…", true, theme).on_click(
                        cx.listener(move |p, _, w, cx| p.trash(p_trash.clone(), dir, w, cx)),
                    ),
                );
        }
        let relative = path
            .strip_prefix(&root)
            .map(|r| r.display().to_string())
            .unwrap_or_default();
        let (p_term, p_finder, full) = (parent, path.clone(), path.display().to_string());
        panel =
            panel
                .child(menu_separator(theme))
                .child(
                    menu_item("f-term", "Abrir terminal aquí", true, theme).on_click(cx.listener(
                        move |p, _, _, cx| {
                            p.menu = None;
                            cx.emit(FilesEvent::OpenTerminal(p_term.clone()));
                            cx.notify();
                        },
                    )),
                )
                .child(
                    menu_item(
                        "f-finder",
                        format!("Mostrar en {}", crate::platform::FILE_MANAGER),
                        true,
                        theme,
                    )
                    .on_click(cx.listener(move |p, _, _, cx| {
                        p.menu = None;
                        cx.reveal_path(&p_finder);
                        cx.notify();
                    })),
                )
                .child(menu_item("f-copy", "Copiar ruta", true, theme).on_click(
                    cx.listener(move |p, _, _, cx| p.copy(full.clone(), "Ruta copiada", cx)),
                ))
                .when(!is_root, |d| {
                    d.child(
                        menu_item("f-copyrel", "Copiar ruta relativa", true, theme).on_click(
                            cx.listener(move |p, _, _, cx| {
                                p.copy(relative.clone(), "Ruta copiada", cx)
                            }),
                        ),
                    )
                })
                .on_mouse_down_out(cx.listener(|p, _, _, cx| {
                    p.menu = None;
                    cx.notify();
                }));
        Some(deferred(
            anchored()
                .position(menu.position)
                .snap_to_window_with_margin(px(8.))
                .child(panel),
        ))
    }
}

impl Render for FilesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let searching = !self.query(cx).is_empty();
        let empty = match (&self.root, self.lines.is_empty()) {
            (None, _) => Some("Abre una terminal en un proyecto para ver sus archivos."),
            (Some(_), true) if searching => Some("Ningún archivo coincide."),
            (Some(_), true) if self.listing.is_empty() => Some(""),
            (Some(_), true) => Some("Esta carpeta está vacía."),
            _ => None,
        };
        // Buscando sin resultados, el árbol no debe quedarse a la vista.
        let empty = if searching && self.found.is_empty() {
            Some("Ningún archivo coincide.")
        } else {
            empty
        };
        let body: AnyElement = match empty {
            Some(text) => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .px(px(28.))
                .text_center()
                .text_size(px(12.))
                .text_color(hex(theme.muted))
                .child(text)
                .into_any_element(),
            None => with_scrollbar(
                uniform_list(
                    "file-rows",
                    self.lines.len(),
                    cx.processor(Self::render_lines),
                )
                .track_scroll(self.scroll.clone())
                .flex_1()
                .min_h_0(),
                "file-rows-bar",
                &self.scroll,
            )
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
            .text_color(hex(theme.text))
            // Un clic en el panel deja listas la búsqueda y las flechas.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|p, _, w, cx| {
                    if p.edit.is_none() {
                        p.focus_search(w, cx);
                        w.prevent_default();
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|p, e: &MouseDownEvent, _, cx| {
                    p.menu = Some(Menu {
                        target: None,
                        position: e.position,
                    });
                    cx.notify();
                }),
            )
            .child(self.header(&theme, cx))
            .child(
                div().flex_none().px(px(10.)).pb(px(8.)).child(
                    field(&theme)
                        .gap(px(7.))
                        .child(icon(Icon::Search, 13., hex(theme.faint)))
                        .child(self.search.clone())
                        .when(searching, |d| {
                            d.child(
                                icon_button("files-clear", Icon::Close, "Borrar búsqueda", &theme)
                                    .size(px(18.))
                                    .on_click(cx.listener(|p, _, w, cx| {
                                        p.search.update(cx, |s, cx| s.set_text("", cx));
                                        p.run_search(cx);
                                        p.focus_search(w, cx);
                                    })),
                            )
                        }),
                ),
            )
            .child(body)
            .children(self.render_menu(&theme, cx))
    }
}

/// Icono de una entrada del árbol.
pub fn glyph(name: &str, dir: bool, open: bool) -> (Icon, Tint) {
    if dir {
        kind::folder(name, open)
    } else {
        kind::file(name)
    }
}

fn mark_color(mark: Mark, theme: &Theme) -> u32 {
    match mark {
        Mark::New => theme.good,
        Mark::Changed => theme.warning,
        Mark::Conflict => theme.critical,
    }
}

fn edit_row(
    depth: usize,
    (image, tint): (Icon, Tint),
    input: Entity<TextInput>,
    theme: &Theme,
) -> AnyElement {
    div()
        .w_full()
        .h(px(ROW))
        .flex()
        .items_center()
        .gap(px(6.))
        .pl(px(26. + depth as f32 * 12.))
        .pr(px(10.))
        .text_size(px(13.))
        .child(icon(image, 15., tint.color(theme)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .px(px(5.))
                .rounded(px(5.))
                .border_1()
                .border_color(hex(theme.accent))
                .bg(hex(theme.raised))
                .child(input),
        )
        .into_any_element()
}
