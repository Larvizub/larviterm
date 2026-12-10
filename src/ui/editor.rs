//! Editor de un archivo dentro de un panel.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, Div, ElementInputHandler,
    Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, FontWeight, Hitbox,
    HitboxBehavior, Hsla, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PaintQuad, Pixels, Point, ScrollWheelEvent, ShapedLine, SharedString, Stateful, Subscription,
    Task, TextRun, UTF16Selection, UnderlineStyle, Window, canvas, div, fill, point, prelude::*,
    px, size,
};

use super::blink::Blink;
use super::components::{Ellipsis, icon, icon_button, tip};
use super::controls::{Kind, button, field};
use super::input::{InputEvent, TextInput};
use super::label::label;
use super::picture::{PictureEvent, PictureView};
use super::scrollbar::{offset_at, thumb_span};
use crate::actions::{
    Copy, DecreaseFont, Find, IncreaseFont, Paste, ResetFont, SaveFile, SelectAll, text,
};
use crate::assets::Icon;
use crate::config::Settings;
use crate::editor::buffer::{Buffer, Indent, Pos, char_width, pos, to_utf16, visual_col};
use crate::editor::changes::{self, Hunk, Kind as ChangeKind, Layout, Row as Slot, Tracked, Watch};
use crate::editor::document::{self, Document, Encoding, Eol, LoadError, Stamp};
use crate::editor::highlight::{Highlighter, Token};
use crate::editor::picture::{self, Picture};
use crate::editor::{language, search};
use crate::terminal::element::terminal_font;
use crate::theme::{ActiveTheme, Theme, alpha, hex};

/// Cada cuánto se mira si otro programa cambió el archivo.
const DISK_CHECK: Duration = Duration::from_millis(1_200);
/// Tiempo por cuadro para el resaltado.
const HIGHLIGHT_BUDGET: Duration = Duration::from_millis(5);
/// Lo que se dibuja de una línea desmesurada.
const MAX_SHOWN: usize = 6_000;
/// Mapa del código: ancho, alto de cada línea, ancho de cada columna y margen
/// a su izquierda. Cabe `MAP_COLUMNS` columnas.
const MAP_WIDTH: f32 = 92.0;
const MAP_LINE: f32 = 2.0;
const MAP_COLUMN: f32 = 1.0;
const MAP_PAD: f32 = 8.0;
const MAP_COLUMNS: usize = 80;
/// Sin este ancho no hay mapa: le quitaría demasiado sitio al texto.
const MAP_MIN_EDITOR: f32 = 440.0;
/// Hueco a la derecha para la barra vertical, que solo sale sin el mapa.
const BAR_GUTTER: f32 = 12.0;
const STATUS_HEIGHT: f32 = 24.0;
/// Lo que cambió desde el último commit: el signo (+ o −) o, con el diff oculto,
/// una barra, a esta distancia del texto (entre los números y el texto).
const MARK_X: f32 = 13.0;
const MARK_WIDTH: f32 = 3.0;
/// Con menos líneas distintas que esto, los cambios se calculan al momento.
const SYNC_DIFF: usize = 800;

pub enum EditorEvent {
    Focused,
    /// Cambió el nombre, o si tiene algo sin guardar.
    Changed,
    Saved,
    Notice(SharedString),
    OpenExternal(PathBuf),
    /// Ver u ocultar en el archivo lo que cambió desde el último commit.
    ToggleDiff,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Conflict {
    /// Otro programa lo cambió mientras había ediciones sin guardar.
    Changed,
    Deleted,
}

struct Open {
    buffer: Buffer,
    highlighter: Highlighter,
    eol: Eol,
    encoding: Encoding,
    writable: bool,
}

enum Content {
    Loading,
    Failed(LoadError),
    Open(Box<Open>),
    Picture {
        view: Entity<PictureView>,
        _subscription: Subscription,
    },
}

/// Lo que se leyó del disco: texto para editar o una imagen para verla.
enum Loaded {
    Text(Result<Document, LoadError>),
    Picture(Result<Picture, LoadError>),
}

/// Cómo crece la selección al arrastrar.
#[derive(Clone, Copy)]
enum Drag {
    Char,
    Word(Pos, Pos),
    Line(usize),
    Scrollbar(f32),
    /// Barra horizontal, agarrada a esa distancia de su borde izquierdo.
    HScrollbar(f32),
    /// Zona visible del mapa, agarrada a esa distancia de su borde de arriba.
    Minimap(f32),
}

struct FindBar {
    input: Entity<TextInput>,
    replace: Entity<TextInput>,
    replacing: bool,
    found: Vec<(Pos, Pos)>,
    current: Option<usize>,
    revision: u64,
    _subscriptions: Vec<Subscription>,
}

/// Lo que cambió desde el último commit: las líneas quitadas se dibujan en rojo
/// entre las del texto y las nuevas, en verde.
#[derive(Default)]
struct Vcs {
    /// El archivo en su repositorio; `None` si no está en ninguno (o aún no se sabe).
    tracked: Option<Tracked>,
    /// Huella de git cuando se leyó `base`.
    watch: Option<Watch>,
    /// Las líneas del último commit; vacío si el archivo es nuevo.
    base: Option<Arc<Vec<String>>>,
    /// Aumenta con cada `base` distinta.
    generation: u64,
    reading: bool,
    hunks: Vec<Hunk>,
    /// El último commit con que se calcularon `hunks` (su texto y su resaltado).
    old: Option<OldText>,
    /// Generación y revisión del texto con que se calcularon `hunks`.
    done: Option<(u64, u64)>,
    computing: bool,
    /// Bloque bajo el ratón, por su primera línea: ofrece restaurarlo.
    hover: Option<usize>,
}

struct OldText {
    lines: Arc<Vec<String>>,
    highlighter: Highlighter,
}

impl Vcs {
    /// Olvida el repositorio y los bloques. La generación sigue avanzando: un
    /// cálculo que aún esté en curso no se tomará por bueno.
    fn clear(&mut self) {
        *self = Vcs {
            generation: self.generation + 1,
            ..Vcs::default()
        };
    }

    fn find(&self, anchor: usize) -> Option<(usize, &Hunk)> {
        self.hunks
            .iter()
            .enumerate()
            .find(|(_, h)| h.lines.start == anchor)
    }

    /// El bloque con líneas nuevas que contiene `line`.
    fn containing(&self, line: usize) -> Option<&Hunk> {
        let k = self.hunks.partition_point(|h| h.lines.end <= line);
        self.hunks.get(k).filter(|h| h.lines.start <= line)
    }

    /// La línea `index` de lo que quitó un bloque.
    fn old_line(&self, h: &Hunk, index: usize) -> Option<&str> {
        let old = self.old.as_ref()?;
        old.lines.get(h.old.start + index).map(String::as_str)
    }
}

/// Línea visible ya preparada, para situar el ratón y el cursor.
struct Row {
    line: usize,
    top: Pixels,
    text: ShapedLine,
    shown: Shown,
}

#[derive(Default)]
struct Geometry {
    bounds: Bounds<Pixels>,
    /// Borde izquierdo del texto.
    left: Pixels,
    line_height: Pixels,
    advance: Pixels,
    rows: Vec<Row>,
    /// Hasta dónde llega el texto: después vienen el mapa y la barra.
    text_right: Pixels,
    map: Option<Bounds<Pixels>>,
    /// Qué línea (o qué línea quitada) va en cada fila.
    layout: Layout,
    /// El diff se ve dentro del archivo (y no solo en el margen).
    diff: bool,
    /// Revisión del texto en el último cuadro: si cambió, es que se escribió.
    revision: u64,
}

pub struct EditorView {
    pub focus: FocusHandle,
    path: PathBuf,
    content: Content,
    /// Se sustituye al abrir otro archivo, mientras no se edite.
    pub preview: bool,
    /// Una SVG se ve como imagen salvo que se pida su código.
    as_code: bool,
    stamp: Option<Stamp>,
    conflict: Option<Conflict>,
    scroll: Point<Pixels>,
    geometry: Geometry,
    /// Columnas de la línea más ancha, y la revisión del texto en que se midió.
    widest: Option<(u64, usize)>,
    /// El ratón está sobre el mapa: su zona visible se aviva.
    map_hover: bool,
    drag: Option<Drag>,
    find: Option<FindBar>,
    goto: Option<(Entity<TextInput>, Subscription)>,
    /// En el próximo cuadro hay que llevar el cursor a la vista.
    reveal: bool,
    was_dirty: bool,
    highlighting: bool,
    blink: Blink,
    vcs: Vcs,
    _tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EditorEvent> for EditorView {}

impl Focusable for EditorView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EditorView {
    pub fn new(path: PathBuf, preview: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let subscriptions = vec![cx.on_focus(&focus, window, |_, _, cx| {
            cx.emit(EditorEvent::Focused);
        })];
        let mut view = Self {
            focus,
            path,
            content: Content::Loading,
            preview,
            as_code: false,
            stamp: None,
            conflict: None,
            scroll: Point::default(),
            geometry: Geometry::default(),
            widest: None,
            map_hover: false,
            drag: None,
            find: None,
            goto: None,
            reveal: false,
            was_dirty: false,
            highlighting: false,
            blink: Blink::default(),
            vcs: Vcs::default(),
            _tasks: Vec::new(),
            _subscriptions: subscriptions,
        };
        view.load(cx);
        view._tasks.push(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(DISK_CHECK).await;
                let Ok((path, tracked)) =
                    this.read_with(cx, |v, _| (v.path.clone(), v.vcs.tracked.clone()))
                else {
                    break;
                };
                let (stamp, watch) = cx
                    .background_executor()
                    .spawn(async move { (Stamp::of(&path), tracked.map(|t| t.watch())) })
                    .await;
                let checked = this.update(cx, |v, cx| {
                    v.on_disk(stamp, cx);
                    v.on_git(watch, cx);
                });
                if checked.is_err() {
                    break;
                }
            }
        }));
        view
    }

    // --- Archivo ----------------------------------------------------------------------

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    pub fn is_dirty(&self) -> bool {
        self.open().is_some_and(|o| o.buffer.is_dirty())
    }

    fn open(&self) -> Option<&Open> {
        match &self.content {
            Content::Open(o) => Some(o),
            _ => None,
        }
    }

    fn open_mut(&mut self) -> Option<&mut Open> {
        match &mut self.content {
            Content::Open(o) => Some(o),
            _ => None,
        }
    }

    fn picture(&self) -> Option<&Entity<PictureView>> {
        match &self.content {
            Content::Picture { view: p, .. } => Some(p),
            _ => None,
        }
    }

    /// El archivo cambió de nombre o de carpeta.
    pub fn set_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.path = path;
        self.stamp = Stamp::of(&self.path);
        let language = language::detect(&self.path, self.open().map_or("", |o| o.buffer.line(0)));
        if let Some(o) = self.open_mut()
            && !std::ptr::eq(o.buffer.language, language)
        {
            o.buffer.language = language;
            o.highlighter = Highlighter::new(language, o.buffer.len());
        }
        self.vcs.clear();
        if self.open().is_some() {
            self.read_base(cx);
        }
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let path = self.path.clone();
        let as_code = self.as_code;
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn({
                    let path = path.clone();
                    async move { read(&path, as_code) }
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                if v.path != path || v.as_code != as_code {
                    return;
                }
                match found {
                    Loaded::Text(found) => v.loaded(found, cx),
                    Loaded::Picture(found) => v.pictured(found, cx),
                }
            });
        })
        .detach();
    }

    fn pictured(&mut self, found: Result<Picture, LoadError>, cx: &mut Context<Self>) {
        match found {
            Ok(p) => {
                self.stamp = p.stamp;
                self.conflict = None;
                if let Some(view) = self.picture() {
                    view.update(cx, |v, cx| v.replace(p, cx));
                } else {
                    let svg = picture::is_svg(&self.path);
                    let view = cx.new(|cx| PictureView::new(p, svg, cx));
                    let subscription = cx.subscribe(&view, |v, _, event, cx| match event {
                        PictureEvent::ShowCode => v.show_code(true, cx),
                        PictureEvent::OpenExternal => {
                            cx.emit(EditorEvent::OpenExternal(v.path.clone()))
                        }
                    });
                    self.content = Content::Picture {
                        view,
                        _subscription: subscription,
                    };
                }
            }
            // A medio escribir puede no leerse: se queda la anterior hasta el próximo cambio.
            Err(e) if self.picture().is_some() && e != LoadError::Missing => {}
            Err(e) => {
                self.stamp = Stamp::of(&self.path);
                self.content = Content::Failed(e);
            }
        }
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    /// Una SVG: su código para editarlo, o la imagen.
    fn show_code(&mut self, code: bool, cx: &mut Context<Self>) {
        if code == self.as_code {
            return;
        }
        if self.is_dirty() {
            cx.emit(EditorEvent::Notice(
                "Guarda los cambios para ver la imagen".into(),
            ));
            return;
        }
        self.as_code = code;
        self.find = None;
        self.goto = None;
        self.content = Content::Loading;
        self.load(cx);
        cx.notify();
    }

    fn loaded(&mut self, found: Result<Document, LoadError>, cx: &mut Context<Self>) {
        match found {
            Ok(d) => {
                self.stamp = d.stamp;
                self.conflict = None;
                if let Some(o) = self.open_mut() {
                    o.buffer.set_text(&d.text);
                    o.buffer.mark_saved();
                    (o.eol, o.encoding, o.writable) = (d.eol, d.encoding, d.writable);
                    self.after_edit(cx);
                } else {
                    let first = d.text.split('\n').next().unwrap_or_default();
                    let language = language::detect(&self.path, first);
                    let buffer = Buffer::new(&d.text, language);
                    self.widest = None;
                    self.content = Content::Open(Box::new(Open {
                        highlighter: Highlighter::new(language, buffer.len()),
                        buffer,
                        eol: d.eol,
                        encoding: d.encoding,
                        writable: d.writable,
                    }));
                    // Un búfer nuevo vuelve a contar sus revisiones desde cero.
                    self.vcs.done = None;
                    self.read_base(cx);
                }
            }
            Err(e) => {
                if self.open().is_none() {
                    self.content = Content::Failed(e);
                }
            }
        }
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    /// Otro programa (un agente, git…) pudo tocar el archivo.
    fn on_disk(&mut self, stamp: Option<Stamp>, cx: &mut Context<Self>) {
        if self.picture().is_some() {
            if stamp != self.stamp {
                self.stamp = stamp;
                if stamp.is_none() {
                    self.content = Content::Failed(LoadError::Missing);
                    cx.notify();
                } else {
                    self.load(cx);
                }
            }
            return;
        }
        if self.open().is_none() {
            let retry = match &self.content {
                // Apareció después de abrir el panel.
                Content::Failed(LoadError::Missing) => stamp.is_some(),
                // Una imagen a medio escribir: se vuelve a probar cuando cambie.
                Content::Failed(LoadError::Picture(_)) => stamp.is_some() && stamp != self.stamp,
                _ => false,
            };
            if retry {
                self.content = Content::Loading;
                self.load(cx);
            }
            return;
        }
        if stamp == self.stamp {
            if self.conflict == Some(Conflict::Deleted) && stamp.is_some() {
                self.conflict = None;
                cx.notify();
            }
            return;
        }
        if stamp.is_none() {
            if self.conflict != Some(Conflict::Deleted) {
                self.conflict = Some(Conflict::Deleted);
                cx.notify();
            }
            return;
        }
        if !self.is_dirty() {
            return self.load(cx);
        }
        // Con ediciones sin guardar solo hay conflicto si el texto difiere.
        let path = self.path.clone();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { document::load(&path) })
                .await;
            let _ = this.update(cx, |v, cx| {
                let Ok(d) = found else { return };
                let same = v.open().is_some_and(|o| o.buffer.text() == d.text);
                if same {
                    v.loaded(Ok(d), cx);
                } else if v.stamp != d.stamp && v.conflict != Some(Conflict::Changed) {
                    v.conflict = Some(Conflict::Changed);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Guarda en el disco. `false` si no se pudo (se avisa del motivo).
    pub fn save(&mut self, cx: &mut Context<Self>) -> bool {
        self.write(false, cx)
    }

    fn write(&mut self, force: bool, cx: &mut Context<Self>) -> bool {
        let now = Stamp::of(&self.path);
        let (path, stamp, deleted) = (
            self.path.clone(),
            self.stamp,
            self.conflict == Some(Conflict::Deleted),
        );
        let Some(o) = self.open_mut() else {
            return true;
        };
        if !o.buffer.is_dirty() && !force && now.is_some() {
            return true;
        }
        // Alguien lo cambió desde que se leyó: que decida la persona.
        if !force && now.is_some() && now != stamp && !deleted {
            self.conflict = Some(Conflict::Changed);
            cx.emit(EditorEvent::Notice(
                format!("«{}» cambió en el disco y no se guardó", self.name()).into(),
            ));
            cx.notify();
            return false;
        }
        let text = o.buffer.text();
        let mut notice = None;
        let bytes = document::encode(&text, o.eol, o.encoding).unwrap_or_else(|why| {
            notice = Some(format!("{why}: se guardó en UTF-8"));
            o.encoding = Encoding::Utf8;
            document::encode(&text, o.eol, Encoding::Utf8).unwrap_or_default()
        });
        match document::save(&path, &bytes) {
            Ok(stamp) => {
                o.buffer.mark_saved();
                self.stamp = stamp;
                self.conflict = None;
                self.preview = false;
                if let Some(text) = notice {
                    cx.emit(EditorEvent::Notice(text.into()));
                }
                self.was_dirty = false;
                cx.emit(EditorEvent::Saved);
                cx.emit(EditorEvent::Changed);
                cx.notify();
                true
            }
            Err(e) => {
                cx.emit(EditorEvent::Notice(
                    format!("No se pudo guardar «{}»: {e}", self.name()).into(),
                ));
                false
            }
        }
    }

    /// ⌘+, ⌘− y ⌘0 amplían la imagen; con texto siguen cambiando la letra.
    fn zoom(&mut self, bigger: Option<bool>, cx: &mut Context<Self>) {
        let Some(view) = self.picture().cloned() else {
            cx.propagate();
            return;
        };
        view.update(cx, |v, cx| match bigger {
            Some(bigger) => v.step(bigger, cx),
            None => v.fit_to_panel(cx),
        });
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.conflict = None;
        self.load(cx);
    }

    // --- Cambios desde el último commit ---------------------------------------------------

    /// Busca el repositorio del archivo (si aún no se sabe) y lee su versión
    /// del último commit.
    fn read_base(&mut self, cx: &mut Context<Self>) {
        let path = self.path.clone();
        let tracked = self.vcs.tracked.clone();
        self.vcs.reading = true;
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn({
                    let path = path.clone();
                    async move {
                        let tracked = tracked.or_else(|| Tracked::locate(&path))?;
                        // La huella antes que el texto: un commit entremedias se
                        // notará en la próxima vuelta.
                        let watch = tracked.watch();
                        let base = tracked.base();
                        Some((tracked, watch, base))
                    }
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                if v.path == path {
                    v.got_base(found, cx);
                }
            });
        })
        .detach();
    }

    fn got_base(
        &mut self,
        found: Option<(Tracked, Watch, Option<Vec<String>>)>,
        cx: &mut Context<Self>,
    ) {
        self.vcs.reading = false;
        let Some((tracked, watch, base)) = found else {
            self.vcs.clear();
            return cx.notify();
        };
        self.vcs.tracked = Some(tracked);
        self.vcs.watch = Some(watch);
        if self.vcs.base.as_deref() != base.as_ref() {
            self.vcs.base = base.map(Arc::new);
            self.vcs.generation += 1;
            if self.vcs.base.is_none() {
                self.vcs.hunks.clear();
                self.vcs.old = None;
                self.vcs.hover = None;
            }
            cx.notify();
        }
    }

    /// Un commit, un cambio de rama o preparar algo: hay que volver a leer.
    fn on_git(&mut self, watch: Option<Watch>, cx: &mut Context<Self>) {
        if self.vcs.reading || self.open().is_none() {
            return;
        }
        if watch.is_some() && watch != self.vcs.watch {
            self.read_base(cx);
        }
    }

    /// Recalcula los bloques si cambió el texto o el último commit. Si son
    /// pocas líneas distintas, al momento; si no, en segundo plano.
    fn update_hunks(&mut self, cx: &mut Context<Self>) {
        let Some(base) = self.vcs.base.clone() else {
            return;
        };
        let Some(o) = self.open() else { return };
        let key = (self.vcs.generation, o.buffer.revision);
        if self.vcs.done == Some(key) || self.vcs.computing {
            return;
        }
        let now = o.buffer.lines();
        let (start, end) = changes::trim(&base, now);
        let (a, b) = (&base[start..base.len() - end], &now[start..now.len() - end]);
        if base.is_empty() || a.len() + b.len() <= SYNC_DIFF {
            let hunks = changes::hunks(&base, now);
            self.set_hunks(hunks, base, key);
            return;
        }
        // Del commit basta el tramo; el texto actual sigue cambiando: se copia.
        let (old, b) = (start..base.len() - end, b.to_vec());
        self.vcs.computing = true;
        cx.spawn(async move |this, cx| {
            let (hunks, base) = cx
                .background_executor()
                .spawn(async move { (changes::between(&base[old], &b, start), base) })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.vcs.computing = false;
                // Si el texto cambió mientras tanto, el próximo cuadro repite.
                if v.vcs.generation == key.0 {
                    v.set_hunks(hunks, base, key);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_hunks(&mut self, hunks: Vec<Hunk>, base: Arc<Vec<String>>, key: (u64, u64)) {
        self.vcs.done = Some(key);
        let same_base = self
            .vcs
            .old
            .as_ref()
            .is_some_and(|o| Arc::ptr_eq(&o.lines, &base));
        if !same_base && let Some(o) = self.open() {
            let highlighter = Highlighter::new(o.buffer.language, base.len());
            self.vcs.old = Some(OldText {
                lines: base,
                highlighter,
            });
        }
        if self.vcs.hunks == hunks {
            return;
        }
        self.vcs.hunks = hunks;
        if self.vcs.hover.is_some_and(|a| self.vcs.find(a).is_none()) {
            self.vcs.hover = None;
        }
    }

    /// Lleva el cursor al cambio siguiente (o al anterior), dando la vuelta.
    fn step_change(&mut self, back: bool, cx: &mut Context<Self>) {
        let Some(head) = self.open().map(|o| o.buffer.head().line) else {
            return;
        };
        let starts: Vec<usize> = self.vcs.hunks.iter().map(|h| h.lines.start).collect();
        let next = if back {
            starts.iter().rev().find(|s| **s < head).or(starts.last())
        } else {
            starts.iter().find(|s| **s > head).or(starts.first())
        };
        let Some(&line) = next else {
            cx.emit(EditorEvent::Notice(
                "No hay cambios desde el último commit".into(),
            ));
            return;
        };
        self.go_to(line + 1, cx);
    }

    /// El bloque que se dibuja en ese punto, si el diff se ve en el archivo.
    fn hunk_at(&self, at: Point<Pixels>) -> Option<usize> {
        let g = &self.geometry;
        let inside = at.x >= g.bounds.left()
            && at.x < g.text_right
            && at.y >= g.bounds.top()
            && at.y < g.bounds.bottom();
        if !inside || !g.diff || g.line_height <= px(0.) {
            return None;
        }
        let row = ((at.y - g.bounds.top() + self.scroll.y) / g.line_height) as usize;
        match g.layout.at(row) {
            Slot::Old { hunk, .. } => self.vcs.hunks.get(hunk),
            Slot::Line(line) => self.vcs.containing(line),
        }
        .map(|h| h.lines.start)
    }

    /// Deja un bloque como estaba en el último commit.
    fn restore_hunk(&mut self, anchor: usize, cx: &mut Context<Self>) {
        let Some((_, h)) = self.vcs.find(anchor) else {
            return;
        };
        let Some(base) = self.vcs.old.as_ref().map(|o| &o.lines) else {
            return;
        };
        let (lines, old) = (h.lines.clone(), base[h.old.clone()].to_vec());
        self.vcs.hover = None;
        self.edit(cx, |b| changes::restore(b, lines, &old));
    }

    // --- Tras cada cambio ----------------------------------------------------------------

    fn after_edit(&mut self, cx: &mut Context<Self>) {
        if let Some(o) = self.open_mut() {
            for c in o.buffer.take_changes() {
                o.highlighter.change(c);
            }
        }
        let dirty = self.is_dirty();
        if dirty {
            self.preview = false;
        }
        if dirty != self.was_dirty {
            self.was_dirty = dirty;
            cx.emit(EditorEvent::Changed);
        }
        self.refresh_find();
        cx.notify();
    }

    fn edit(&mut self, cx: &mut Context<Self>, action: impl FnOnce(&mut Buffer)) {
        let Some(o) = self.open_mut() else { return };
        if !o.writable {
            cx.emit(EditorEvent::Notice(
                "Este archivo es de solo lectura".into(),
            ));
            return;
        }
        action(&mut o.buffer);
        self.reveal = true;
        self.after_edit(cx);
    }

    fn movement(&mut self, cx: &mut Context<Self>, action: impl FnOnce(&mut Buffer)) {
        if let Some(o) = self.open_mut() {
            action(&mut o.buffer);
            self.reveal = true;
            cx.notify();
        }
    }

    pub fn go_to(&mut self, line: usize, cx: &mut Context<Self>) {
        self.movement(cx, |b| {
            let line = line.saturating_sub(1).min(b.len() - 1);
            let col = crate::editor::buffer::indentation(b.line(line)).len();
            b.move_to(pos(line, col), false);
        });
    }

    fn page(&self) -> isize {
        let lh = self.geometry.line_height;
        if lh <= px(0.) {
            return 20;
        }
        ((self.geometry.bounds.size.height / lh) as isize - 2).max(1)
    }

    // --- Teclado ---------------------------------------------------------------------------

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // En plena composición de un acento manda el sistema de entrada.
        if self.open().is_none_or(|o| o.buffer.marked.is_some()) {
            return;
        }
        let m = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        // ⌘ en macOS, Ctrl en Windows; las palabras van con ⌥ o con Ctrl.
        let (cmd, alt, shift, ctrl) = (text::command(&m), m.alt, m.shift, m.control);
        let (line, word, emacs) = (text::line(&m), text::word(&m), text::emacs(&m));
        let page = self.page();
        match key {
            "left" if line => self.movement(cx, |b| b.home(shift)),
            "left" if word => self.movement(cx, |b| b.move_to(b.word_left(b.head()), shift)),
            "left" => self.movement(cx, |b| b.left(shift)),
            "right" if line => self.movement(cx, |b| b.end_of_line(shift)),
            "right" if word => self.movement(cx, |b| b.move_to(b.word_right(b.head()), shift)),
            "right" => self.movement(cx, |b| b.right(shift)),
            "up" if line => self.movement(cx, |b| b.move_to(Pos::default(), shift)),
            "down" if line => self.movement(cx, |b| b.move_to(b.end(), shift)),
            "up" if alt && shift => self.edit(cx, Buffer::duplicate_lines),
            "down" if alt && shift => self.edit(cx, Buffer::duplicate_lines),
            "up" if alt => self.edit(cx, |b| b.move_lines(false)),
            "down" if alt => self.edit(cx, |b| b.move_lines(true)),
            "up" => self.movement(cx, |b| b.vertical(-1, shift)),
            "down" => self.movement(cx, |b| b.vertical(1, shift)),
            "pageup" => self.movement(cx, |b| b.vertical(-page, shift)),
            "pagedown" => self.movement(cx, |b| b.vertical(page, shift)),
            "home" if cmd => self.movement(cx, |b| b.move_to(Pos::default(), shift)),
            "end" if cmd => self.movement(cx, |b| b.move_to(b.end(), shift)),
            "home" => self.movement(cx, |b| b.home(shift)),
            "end" => self.movement(cx, |b| b.end_of_line(shift)),
            // Los de Emacs que macOS ofrece en todos los campos.
            "a" if emacs => self.movement(cx, |b| b.home(false)),
            "e" if emacs => self.movement(cx, |b| b.end_of_line(false)),
            "n" if emacs => self.movement(cx, |b| b.vertical(1, false)),
            "p" if emacs => self.movement(cx, |b| b.vertical(-1, false)),
            "k" if emacs => self.edit(cx, Buffer::delete_to_line_end),
            "d" if emacs => self.edit(cx, Buffer::delete_forward),
            // Ir a una línea: ⌃G en macOS y Ctrl+G en Windows, como en VS Code.
            "g" if ctrl && !shift => self.open_goto(window, cx),
            // En Windows, F3 busca el siguiente y Ctrl+Y rehace.
            "f3" if !cfg!(target_os = "macos") => self.step_find(shift, cx),
            "y" if !cfg!(target_os = "macos") && ctrl => self.edit(cx, |b| {
                b.redo();
            }),
            "enter" if cmd => self.edit(cx, |b| {
                b.end_of_line(false);
                b.newline();
            }),
            "enter" => self.edit(cx, Buffer::newline),
            "tab" if shift => self.edit(cx, Buffer::outdent_lines),
            "tab" if !ctrl && !cmd => self.edit(cx, Buffer::tab),
            "backspace" if line => self.edit(cx, Buffer::delete_to_line_start),
            "backspace" if word => self.edit(cx, Buffer::delete_word_left),
            "backspace" => self.edit(cx, Buffer::backspace),
            "delete" if word => self.edit(cx, Buffer::delete_word_right),
            "delete" => self.edit(cx, Buffer::delete_forward),
            "z" if cmd && shift => self.edit(cx, |b| {
                b.redo();
            }),
            "z" if cmd => self.edit(cx, |b| {
                b.undo();
            }),
            "x" if cmd => {
                let mut text = None;
                self.edit(cx, |b| text = Some(b.cut()));
                if let Some(text) = text {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            "k" if cmd && shift => self.edit(cx, Buffer::delete_lines),
            "/" if cmd => self.edit(cx, Buffer::toggle_comment),
            "l" if cmd => self.movement(cx, |b| {
                let line = b.head().line;
                let end = b.clamp(pos(line + 1, 0));
                let end = if line + 1 < b.len() { end } else { b.end() };
                b.select(pos(line, 0), end);
            }),
            "g" if cmd => self.step_find(shift, cx),
            // Cambio siguiente o anterior desde el último commit, como en VS Code.
            "f5" if alt => self.step_change(shift, cx),
            "escape" if self.find.is_some() => self.close_find(window, cx),
            "escape" => self.movement(cx, |b| b.move_to(b.head(), false)),
            // El resto (texto, acentos, IME) llega por el sistema de entrada.
            _ => return,
        }
        cx.stop_propagation();
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(o) = self.open() {
            cx.write_to_clipboard(ClipboardItem::new_string(o.buffer.copy()));
        } else if let Some(view) = self.picture() {
            let image = view.read(cx).picture().image.clone();
            let path = self.path.clone();
            cx.spawn(async move |this, cx| {
                let found = cx
                    .background_executor()
                    .spawn(async move { picture::for_clipboard(&path, &image) })
                    .await;
                let _ = this.update(cx, |_, cx| {
                    let notice = match found {
                        Some(image) => {
                            cx.write_to_clipboard(ClipboardItem::new_image(&image));
                            "Imagen copiada"
                        }
                        None => "No se pudo copiar la imagen",
                    };
                    cx.emit(EditorEvent::Notice(notice.into()));
                });
            })
            .detach();
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
            self.edit(cx, |b| b.paste(&text));
        }
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(o) = self.open_mut() {
            o.buffer.select_all();
            cx.notify();
        }
    }

    // --- Ratón --------------------------------------------------------------------------------

    fn position_at(&self, at: Point<Pixels>) -> Option<Pos> {
        let o = self.open()?;
        let g = &self.geometry;
        if g.line_height <= px(0.) {
            return None;
        }
        let y = at.y - g.bounds.top() + self.scroll.y;
        let row = (y / g.line_height).max(0.0) as usize;
        // En una línea quitada vale la de debajo.
        let line = match g.layout.at(row) {
            Slot::Line(line) => line,
            Slot::Old { hunk, .. } => self.vcs.hunks.get(hunk).map_or(0, |h| h.lines.start),
        };
        let line = line.min(o.buffer.len() - 1);
        let x = at.x - g.left + self.scroll.x;
        let col = match g.rows.iter().find(|r| r.line == line) {
            Some(r) => r.shown.to_source(r.text.closest_index_for_x(x.max(px(0.)))),
            None => o
                .buffer
                .col_at_visual(line, (x / g.advance).max(0.0).round() as usize),
        };
        Some(o.buffer.clamp(pos(line, col)))
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus);
        cx.stop_propagation();
        if self.open().is_none() {
            return;
        }
        if let Some(thumb) = self.thumb()
            && event.position.x >= thumb.left() - px(4.)
        {
            let offset = if thumb.contains(&event.position) {
                f32::from(event.position.y - thumb.top())
            } else {
                f32::from(thumb.size.height) / 2.0
            };
            self.drag = Some(Drag::Scrollbar(offset));
            self.drag_to(event.position, cx);
            return;
        }
        let at = event.position;
        if self.geometry.map.is_some_and(|m| m.contains(&at)) {
            // Fuera de la zona visible, salta para centrarla donde se pulsó.
            let inside = self.map_slider().filter(|s| s.contains(&at));
            if inside.is_none() {
                self.map_jump(at.y);
            }
            let grab = self.map_slider().map_or(px(0.), |s| at.y - s.top());
            self.drag = Some(Drag::Minimap(grab.into()));
            return cx.notify();
        }
        if let Some((track, thumb)) = self.hbar()
            && at.y >= track.top() - px(4.)
            && at.x >= track.left()
        {
            let grab = if thumb.contains(&at) {
                at.x - thumb.left()
            } else {
                thumb.size.width / 2.
            };
            self.drag = Some(Drag::HScrollbar(grab.into()));
            self.drag_to(at, cx);
            return;
        }
        let Some(p) = self.position_at(event.position) else {
            return;
        };
        let in_gutter = event.position.x < self.geometry.left - px(6.);
        let shift = event.modifiers.shift;
        let Some(o) = self.open_mut() else { return };
        let b = &mut o.buffer;
        let drag = if in_gutter || event.click_count >= 3 {
            let anchor = if shift { b.sel.anchor.line } else { p.line };
            select_lines(b, anchor, p.line);
            Drag::Line(anchor)
        } else if event.click_count == 2 {
            let (from, to) = b.word_at(p);
            b.select(from, to);
            Drag::Word(from, to)
        } else {
            b.move_to(p, shift);
            Drag::Char
        };
        self.drag = Some(drag);
        self.blink.reset();
        cx.notify();
    }

    fn drag_to(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else { return };
        match drag {
            Drag::Scrollbar(offset) => {
                let (view, total) = self.heights();
                let bounds = self.geometry.bounds;
                if let Some(thumb) = self.thumb() {
                    let room = f32::from(view - thumb.size.height).max(1.0);
                    let y = f32::from(at.y - bounds.top()) - offset;
                    self.scroll.y = (total - view) * (y / room).clamp(0.0, 1.0);
                    self.clamp_scroll();
                }
                return cx.notify();
            }
            Drag::HScrollbar(grab) => {
                if let Some((track, thumb)) = self.hbar() {
                    let (room, widest) = self.widths();
                    let x = f32::from(at.x - track.left()) - grab;
                    let (track, len) = (track.size.width.into(), thumb.size.width.into());
                    self.scroll.x = px(offset_at(track, len, (widest - room).into(), x));
                    self.clamp_scroll();
                }
                return cx.notify();
            }
            Drag::Minimap(grab) => {
                if let Some(map) = self.geometry.map {
                    self.scroll.y = self.map_scroll_for(at.y - map.top() - px(grab));
                    self.clamp_scroll();
                }
                return cx.notify();
            }
            _ => {}
        }
        let Some(p) = self.position_at(at) else {
            return;
        };
        let Some(o) = self.open_mut() else { return };
        let b = &mut o.buffer;
        match drag {
            Drag::Char => b.move_to(p, true),
            Drag::Word(from, to) => {
                let (a, z) = b.word_at(p);
                if p < from {
                    b.select(to, a);
                } else {
                    b.select(from, z.max(to));
                }
            }
            Drag::Line(anchor) => select_lines(b, anchor, p.line),
            Drag::Scrollbar(_) | Drag::HScrollbar(_) | Drag::Minimap(_) => {}
        }
        // Arrastrar fuera desplaza.
        self.reveal = true;
        cx.notify();
    }

    fn on_scroll(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(self.geometry.line_height);
        // Al desplazarse en vertical, un temblor horizontal no cuenta.
        if delta.x.abs() > delta.y.abs() || event.modifiers.shift {
            let d = if event.modifiers.shift && delta.x == px(0.) {
                delta.y
            } else {
                delta.x
            };
            self.scroll.x -= d;
        } else {
            self.scroll.y -= delta.y;
        }
        self.clamp_scroll();
        cx.notify();
        cx.stop_propagation();
    }

    /// Alto visible y alto total, con margen para no acabar pegado al borde.
    fn heights(&self) -> (Pixels, Pixels) {
        let g = &self.geometry;
        let lines = self.open().map_or(0, |o| o.buffer.len());
        let view = g.bounds.size.height;
        let text = g.line_height * g.layout.rows(lines) as f32;
        let total = if text > view {
            text + g.line_height * 4.0
        } else {
            text
        };
        (view, total)
    }

    fn clamp_scroll(&mut self) {
        let (view, total) = self.heights();
        let (room, widest) = self.widths();
        self.scroll.y = self.scroll.y.min(total - view).max(px(0.));
        self.scroll.x = self.scroll.x.min(widest - room).max(px(0.));
    }

    /// Ancho visible del texto y ancho de la línea más larga del archivo.
    fn widths(&self) -> (Pixels, Pixels) {
        let g = &self.geometry;
        let room = g.text_right - g.left - px(24.);
        let shaped = g
            .rows
            .iter()
            .map(|r| r.text.width)
            .fold(px(0.), Pixels::max);
        let measured = g.advance * self.widest.map_or(0, |w| w.1) as f32;
        (room, shaped.max(measured))
    }

    /// Carril y barra horizontales, si alguna línea no cabe.
    fn hbar(&self) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
        let g = &self.geometry;
        let (room, widest) = self.widths();
        if room <= px(0.) {
            return None;
        }
        let track = Bounds::from_corners(
            point(g.left, g.bounds.bottom() - px(9.)),
            point(g.text_right - px(4.), g.bounds.bottom() - px(3.)),
        );
        let (start, len) = thumb_span(
            track.size.width.into(),
            room.into(),
            (widest - room).into(),
            self.scroll.x.into(),
        )?;
        let thumb = Bounds::new(
            point(track.left() + px(start), track.top()),
            size(px(len), track.size.height),
        );
        Some((track, thumb))
    }

    /// El mapa, su escala (alto en el mapa por cada píxel del texto) y cuánto
    /// se ha desplazado él mismo: si el archivo no cabe, avanza con el texto.
    fn map_scale(&self) -> Option<(Bounds<Pixels>, f32, Pixels)> {
        let map = self.geometry.map?;
        let line_height = self.geometry.line_height;
        if line_height <= px(0.) {
            return None;
        }
        let scale = MAP_LINE / f32::from(line_height);
        let (view, total) = self.heights();
        let max = total - view;
        let content = total * scale;
        let moved = if content > map.size.height && max > px(0.) {
            (content - map.size.height) * (self.scroll.y / max).clamp(0.0, 1.0)
        } else {
            px(0.)
        };
        Some((map, scale, moved))
    }

    /// La zona del mapa que se ve en el editor.
    fn map_slider(&self) -> Option<Bounds<Pixels>> {
        let (map, scale, moved) = self.map_scale()?;
        let (view, _) = self.heights();
        Some(Bounds::new(
            point(map.left(), map.top() + self.scroll.y * scale - moved),
            size(map.size.width, view * scale),
        ))
    }

    /// El desplazamiento que deja la zona visible del mapa a `top` de su borde.
    fn map_scroll_for(&self, top: Pixels) -> Pixels {
        let Some((map, scale, _)) = self.map_scale() else {
            return self.scroll.y;
        };
        let (view, total) = self.heights();
        let max = (total - view).max(px(0.));
        let room = map.size.height - view * scale;
        if total * scale > map.size.height && room > px(0.) {
            // El mapa también se mueve: la zona recorre todo su alto.
            max * (top / room).clamp(0.0, 1.0)
        } else {
            (top / scale).clamp(px(0.), max)
        }
    }

    /// Lleva la zona visible del mapa a la altura `y`, centrada: queda bajo el
    /// puntero, lista para seguir arrastrándola.
    fn map_jump(&mut self, y: Pixels) {
        let Some(map) = self.geometry.map else { return };
        let Some(slider) = self.map_slider() else {
            return;
        };
        self.scroll.y = self.map_scroll_for(y - map.top() - slider.size.height / 2.);
        self.clamp_scroll();
    }

    /// Barra vertical: solo cuando no se ve el mapa.
    fn thumb(&self) -> Option<Bounds<Pixels>> {
        let (view, total) = self.heights();
        if self.geometry.map.is_some() || total <= view || view <= px(0.) {
            return None;
        }
        let b = self.geometry.bounds;
        let height = (view * (view / total)).max(px(28.));
        let top = (view - height) * (self.scroll.y / (total - view));
        Some(Bounds::new(
            point(b.right() - px(9.), b.top() + top),
            size(px(6.), height),
        ))
    }

    // --- Buscar -----------------------------------------------------------------------------------

    fn open_find(&mut self, replacing: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.open().is_none() {
            return;
        }
        self.goto = None;
        let picked = self
            .open()
            .map(|o| o.buffer.selected())
            .filter(|s| !s.is_empty() && !s.contains('\n'));
        if self.find.is_none() {
            let input = cx.new(|cx| TextInput::new("Buscar", cx));
            let replace = cx.new(|cx| TextInput::new("Reemplazar por", cx));
            let subscriptions = vec![
                cx.subscribe_in(&input, window, |v, _, event, window, cx| match event {
                    InputEvent::Changed => v.run_find(true, cx),
                    InputEvent::Submit { shift } => v.step_find(*shift, cx),
                    InputEvent::Up => v.step_find(true, cx),
                    InputEvent::Down => v.step_find(false, cx),
                    InputEvent::Cancel => v.close_find(window, cx),
                }),
                cx.subscribe_in(&replace, window, |v, _, event, window, cx| match event {
                    InputEvent::Submit { .. } => v.replace_current(cx),
                    InputEvent::Cancel => v.close_find(window, cx),
                    _ => {}
                }),
            ];
            self.find = Some(FindBar {
                input,
                replace,
                replacing,
                found: Vec::new(),
                current: None,
                revision: u64::MAX,
                _subscriptions: subscriptions,
            });
        }
        let Some(bar) = &mut self.find else { return };
        bar.replacing |= replacing;
        let input = bar.input.clone();
        if let Some(text) = picked {
            input.update(cx, |i, cx| i.set_text(text, cx));
        } else {
            let text = input.read(cx).text().to_string();
            input.update(cx, |i, cx| i.set_text(text, cx));
        }
        window.focus(&input.focus_handle(cx));
        self.run_find(false, cx);
    }

    fn find_query(&self, cx: &App) -> String {
        self.find
            .as_ref()
            .map(|f| f.input.read(cx).text().to_string())
            .unwrap_or_default()
    }

    fn run_find(&mut self, jump: bool, cx: &mut Context<Self>) {
        let query = self.find_query(cx);
        let Some(o) = self.open() else { return };
        let found = search::find_all(o.buffer.lines(), &query);
        let (revision, from) = (o.buffer.revision, o.buffer.sel.start());
        let current = search::nearest(&found, from, false);
        if let Some(bar) = &mut self.find {
            (bar.found, bar.current, bar.revision) = (found, current, revision);
        }
        if jump {
            self.show_match(cx);
        }
        cx.notify();
    }

    /// Las posiciones encontradas dejan de valer al editar.
    fn refresh_find(&mut self) {
        let Some(o) = self.open() else { return };
        let revision = o.buffer.revision;
        if let Some(bar) = &mut self.find
            && bar.revision != revision
        {
            bar.found.clear();
            bar.current = None;
        }
    }

    fn ensure_find(&mut self, cx: &mut Context<Self>) {
        let stale = match (&self.find, self.open()) {
            (Some(f), Some(o)) => f.revision != o.buffer.revision,
            _ => false,
        };
        if stale {
            self.run_find(false, cx);
        }
    }

    fn show_match(&mut self, cx: &mut Context<Self>) {
        let at = self
            .find
            .as_ref()
            .and_then(|f| f.found.get(f.current?).copied());
        if let (Some((a, b)), Some(o)) = (at, self.open_mut()) {
            o.buffer.select(a, b);
            self.reveal = true;
            cx.notify();
        }
    }

    fn step_find(&mut self, back: bool, cx: &mut Context<Self>) {
        self.ensure_find(cx);
        let Some(o) = self.open() else { return };
        let from = if back {
            o.buffer.sel.start()
        } else {
            o.buffer.sel.end()
        };
        if let Some(bar) = &mut self.find {
            bar.current = search::nearest(&bar.found, from, back);
        }
        self.show_match(cx);
    }

    fn replace_current(&mut self, cx: &mut Context<Self>) {
        self.ensure_find(cx);
        let Some(bar) = &self.find else { return };
        let text = bar.replace.read(cx).text().to_string();
        let at = bar.current.and_then(|i| bar.found.get(i).copied());
        let selected = self
            .open()
            .map(|o| (o.buffer.sel.start(), o.buffer.sel.end()));
        match at {
            // Primero se enseña lo que se va a cambiar.
            Some(m) if selected == Some(m) => {
                self.edit(cx, |b| b.replace(m.0, m.1, &text));
                self.step_find(false, cx);
            }
            Some(_) => self.show_match(cx),
            None => {}
        }
    }

    fn replace_all(&mut self, cx: &mut Context<Self>) {
        self.ensure_find(cx);
        let Some(bar) = &self.find else { return };
        let text = bar.replace.read(cx).text().to_string();
        let found = bar.found.clone();
        if found.is_empty() {
            return;
        }
        let n = found.len();
        self.edit(cx, |b| b.replace_many(&found, &text));
        self.run_find(false, cx);
        cx.emit(EditorEvent::Notice(
            match n {
                1 => "1 reemplazo".to_string(),
                n => format!("{n} reemplazos"),
            }
            .into(),
        ));
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        window.focus(&self.focus);
        cx.notify();
    }

    fn open_goto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        let input = cx.new(|cx| TextInput::new("Ir a la línea…", cx));
        let subscription =
            cx.subscribe_in(&input, window, |v, input, event, window, cx| match event {
                InputEvent::Changed => {
                    if let Ok(n) = input.read(cx).text().trim().parse::<usize>() {
                        v.go_to(n, cx);
                    }
                }
                InputEvent::Submit { .. } | InputEvent::Cancel => {
                    v.goto = None;
                    window.focus(&v.focus);
                    cx.notify();
                }
                _ => {}
            });
        window.focus(&input.focus_handle(cx));
        self.goto = Some((input, subscription));
        cx.notify();
    }

    // --- Preparar un cuadro -------------------------------------------------------------------------

    fn frame(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Frame {
        let theme = cx.theme().clone();
        let settings = Settings::get(cx);
        let minimap = settings.config.editor.minimap;
        let inline = settings.config.editor.diff;
        let font = terminal_font(settings);
        let font_size = px(settings.font_size);
        let line_height = px((settings.font_size * settings.config.font.line_height).round());
        let font_id = window.text_system().resolve_font(&font);
        let advance = window
            .text_system()
            .advance(font_id, font_size, 'm')
            .map_or(font_size * 0.6, |s| s.width);
        let focused = self.focus.is_focused(window);
        let reveal = std::mem::take(&mut self.reveal);
        let mut blink = std::mem::take(&mut self.blink);
        if reveal {
            blink.reset();
        }
        let cursor_on = blink.visible(focused, |v: &mut Self| &mut v.blink, window, cx);
        self.blink = blink;
        let mut frame = Frame {
            line_height,
            ..Default::default()
        };
        if self.open().is_none() {
            return frame;
        }

        // El resaltado avanza un poco en cada cuadro, sin bloquear. También el
        // del último commit, si se ven sus líneas quitadas.
        let mut pending = self
            .open_mut()
            .is_some_and(|o| o.highlighter.advance(o.buffer.lines(), HIGHLIGHT_BUDGET));
        if inline && !self.vcs.hunks.is_empty() {
            pending |= self
                .vcs
                .old
                .as_mut()
                .is_some_and(|o| o.highlighter.advance(&o.lines, HIGHLIGHT_BUDGET));
        }
        if pending && !self.highlighting {
            self.highlighting = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(2))
                    .await;
                let _ = this.update(cx, |v, cx| {
                    v.highlighting = false;
                    cx.notify();
                });
            })
            .detach();
        }

        let count = self.open().map_or(1, |o| o.buffer.len());
        self.lay_out(inline, count, line_height);
        let digits = count.to_string().len().max(3) as f32;
        let gutter = advance * digits + px(30.);
        self.geometry.bounds = bounds;
        self.geometry.left = bounds.left() + gutter;
        self.geometry.line_height = line_height;
        self.geometry.advance = advance;
        // Con el mapa no hay barra vertical: ya dice dónde estás y se arrastra.
        self.geometry.map = (minimap && bounds.size.width >= px(MAP_MIN_EDITOR)).then(|| {
            Bounds::from_corners(
                point(bounds.right() - px(MAP_WIDTH), bounds.top()),
                bounds.bottom_right(),
            )
        });
        self.geometry.text_right = self.geometry.map.map_or(bounds.right(), |m| m.left());
        self.measure_widest();
        if reveal {
            self.scroll_to_cursor();
        }
        let (view, total) = self.heights();
        self.scroll.y = self.scroll.y.min(total - view).max(px(0.));

        let layout = &self.geometry.layout;
        let first = (self.scroll.y / line_height) as usize;
        let last = (first + (view / line_height) as usize + 2).min(layout.rows(count));
        let Some(o) = self.open() else { return frame };
        let b = &o.buffer;
        let tab = b.indent.width();
        let (sel, head) = (b.sel, b.head());
        let colors = Palette::new(&theme);
        let left = self.geometry.left;
        let text_right = self.geometry.text_right;
        let scroll_x = self.scroll.x;
        // El par de corchetes del cursor: sus corchetes y la guía de su bloque
        // llevan el color de su profundidad.
        let skip = |line: usize, col: usize| {
            o.highlighter
                .spans(line)
                .iter()
                .any(|(r, t)| matches!(t, Token::String | Token::Comment) && r.contains(&col))
        };
        let pair = focused
            .then(|| b.active_pair(&skip))
            .flatten()
            .map(|p| (p, pair_color(&theme, p.depth)));
        // La guía baja por la sangría menor de las dos líneas del par.
        let guide_x = pair
            .filter(|(p, _)| p.open.line != p.close.line)
            .map(|(p, _)| {
                let indent = |l: usize| {
                    use crate::editor::buffer::{indentation, visual_col};
                    visual_col(indentation(b.line(l)), tab)
                };
                left + advance * indent(p.open.line).min(indent(p.close.line)) as f32 - scroll_x
            });
        let found = self
            .find
            .as_ref()
            .filter(|f| f.revision == b.revision)
            .map(|f| (f.found.as_slice(), f.current));

        // Los signos del diff, entre los números y el texto.
        let sign = |text: &'static str, color: u32| {
            let run = TextRun {
                len: text.len(),
                font: font.clone(),
                color: hex(color),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window
                .text_system()
                .shape_line(text.into(), font_size * 0.92, &[run], None)
        };
        let (plus, minus) = (sign("+", theme.good), sign("−", theme.critical));
        let sign_at = |shaped: &ShapedLine, top: Pixels| {
            point(left - px(MARK_X) + px(1.5) - shaped.width / 2., top)
        };
        // Una franja de lado a lado, como en el diff.
        let band = |top: Pixels| {
            Bounds::from_corners(
                point(bounds.left(), top),
                point(text_right, top + line_height),
            )
        };
        let vcs = &self.vcs;

        let mut rows = Vec::with_capacity(last.saturating_sub(first));
        for row in first..last {
            let top = bounds.top() + line_height * row as f32 - self.scroll.y;
            let line = match layout.at(row) {
                Slot::Line(line) if line < count => line,
                Slot::Line(_) => continue,
                Slot::Old { hunk, index } => {
                    // Una línea quitada, con el resaltado que tenía.
                    let Some(h) = vcs.hunks.get(hunk) else {
                        continue;
                    };
                    let (Some(old), Some(text)) = (&vcs.old, vcs.old_line(h, index)) else {
                        continue;
                    };
                    let shown = Shown::new(text, tab);
                    let spans = old.highlighter.spans(h.old.start + index);
                    let runs = runs(&shown, spans, &colors, &font, None);
                    let shaped = window.text_system().shape_line(
                        shown.text.clone().into(),
                        font_size,
                        &runs,
                        None,
                    );
                    frame
                        .back
                        .push(fill(band(top), alpha(theme.critical, 0.13)));
                    if let Some((changed, _)) =
                        paired(h, index).and_then(|new| changes::emphasis(text, b.line(new)))
                        && !changed.is_empty()
                    {
                        let x =
                            |col: usize| left + shaped.x_for_index(shown.to_shown(col)) - scroll_x;
                        frame.marks.push(fill(
                            Bounds::from_corners(
                                point(x(changed.start), top),
                                point(x(changed.end), top + line_height),
                            ),
                            alpha(theme.critical, 0.3),
                        ));
                    }
                    let levels = visual_col(crate::editor::buffer::indentation(text), tab) / tab;
                    for level in 0..levels.min(24) {
                        let gx = left + advance * (level * tab) as f32 - scroll_x;
                        frame.guides.push(fill(
                            Bounds::new(point(gx, top), size(px(1.), line_height)),
                            theme.wash(0.08),
                        ));
                    }
                    // Dentro del bloque del par activo, su guía sigue por aquí.
                    let below = h.lines.start;
                    if let (Some((p, color)), Some(gx)) = (pair, guide_x)
                        && p.open.line < below
                        && below <= p.close.line
                    {
                        frame.guides.push(fill(
                            Bounds::new(point(gx, top), size(px(1.), line_height)),
                            alpha(color, 0.85),
                        ));
                    }
                    frame.numbers.push((sign_at(&minus, top), minus.clone()));
                    frame.phantoms.push((top, shaped));
                    continue;
                }
            };
            let source = b.line(line);
            let shown = Shown::new(source, tab);
            let runs = runs(&shown, o.highlighter.spans(line), &colors, &font, {
                b.marked
                    .filter(|(a, _)| a.line == line)
                    .map(|(a, z)| a.col..z.col)
            });
            let text =
                window
                    .text_system()
                    .shape_line(shown.text.clone().into(), font_size, &runs, None);
            let x = |col: usize| left + text.x_for_index(shown.to_shown(col)) - scroll_x;

            // Nueva o cambiada desde el último commit: en verde, y más fuerte lo
            // que cambió dentro de la línea.
            if let Some(h) = vcs.containing(line).filter(|_| inline) {
                frame.back.push(fill(band(top), alpha(theme.good, 0.12)));
                frame.numbers.push((sign_at(&plus, top), plus.clone()));
                let index = line - h.lines.start;
                let before = paired(h, index).and_then(|_| vcs.old_line(h, index));
                if let Some((_, changed)) = before.and_then(|old| changes::emphasis(old, source))
                    && !changed.is_empty()
                {
                    frame.marks.push(fill(
                        Bounds::from_corners(
                            point(x(changed.start), top),
                            point(x(changed.end), top + line_height),
                        ),
                        alpha(theme.good, 0.28),
                    ));
                }
            }
            if line == head.line && sel.is_empty() && focused {
                frame.back.push(fill(
                    Bounds::from_corners(
                        point(bounds.left(), top),
                        point(text_right, top + line_height),
                    ),
                    theme.wash(0.05),
                ));
            }
            // Guías de sangría.
            let levels = indent_level(b, line, tab);
            for level in 0..levels.min(24) {
                let gx = left + advance * (level * tab) as f32 - scroll_x;
                frame.guides.push(fill(
                    Bounds::new(point(gx, top), size(px(1.), line_height)),
                    theme.wash(0.08),
                ));
            }
            // Guía del par activo, por encima de las de sangría.
            if let Some((p, color)) = pair {
                let thin = px(1.);
                let bottom = top + line_height;
                let piece = match guide_x {
                    // Bajo la línea que abre, de la guía al corchete.
                    Some(gx) if line == p.open.line => Some(Bounds::from_corners(
                        point(gx, bottom - thin),
                        point(x(p.open.col).max(gx + thin), bottom),
                    )),
                    // Sobre la línea que cierra, de la guía al corchete.
                    Some(gx) if line == p.close.line => Some(Bounds::from_corners(
                        point(gx, top),
                        point(x(p.close.col).max(gx + thin), top + thin),
                    )),
                    Some(gx) if p.open.line < line && line < p.close.line => {
                        Some(Bounds::new(point(gx, top), size(thin, line_height)))
                    }
                    // En una sola línea, un subrayado de un corchete al otro.
                    None if line == p.open.line => Some(Bounds::from_corners(
                        point(x(p.open.col), bottom - thin),
                        point(x(p.close.col + 1), bottom),
                    )),
                    _ => None,
                };
                let strength = if guide_x.is_some() { 0.85 } else { 0.55 };
                if let Some(piece) = piece {
                    frame.guides.push(fill(piece, alpha(color, strength)));
                }
            }
            if let Some((found, current)) = found {
                let from = found.partition_point(|m| m.0.line < line);
                for (i, (a, z)) in found.iter().enumerate().skip(from) {
                    if a.line != line {
                        break;
                    }
                    let strong = current == Some(i);
                    frame.marks.push(fill(
                        Bounds::from_corners(
                            point(x(a.col), top),
                            point(x(z.col), top + line_height),
                        ),
                        alpha(theme.warning, if strong { 0.5 } else { 0.22 }),
                    ));
                }
            }
            if !sel.is_empty() {
                let (a, z) = (sel.start(), sel.end());
                if a.line <= line && line <= z.line {
                    let x0 = if a.line == line { x(a.col) } else { x(0) };
                    let x1 = if z.line == line {
                        x(z.col)
                    } else {
                        // El salto de línea también está elegido: que se note.
                        x(source.len()) + advance * 0.6
                    };
                    if x1 > x0 {
                        frame.marks.push(fill(
                            Bounds::from_corners(point(x0, top), point(x1, top + line_height)),
                            alpha(theme.accent, if focused { 0.26 } else { 0.14 }),
                        ));
                    }
                }
            }
            if let Some((p, color)) = pair {
                for at in [p.open, p.close] {
                    if at.line == line {
                        frame.marks.push(fill(
                            Bounds::from_corners(
                                point(x(at.col), top),
                                point(x(at.col + 1), top + line_height),
                            ),
                            alpha(color, if p.touching { 0.34 } else { 0.2 }),
                        ));
                    }
                }
            }
            if line == head.line && cursor_on {
                let cursor = Bounds::new(
                    point(x(head.col), top + px(1.)),
                    size(px(2.), line_height - px(2.)),
                );
                frame.cursor = Some((cursor, focused));
            }
            let number: SharedString = (line + 1).to_string().into();
            let run = TextRun {
                len: number.len(),
                font: font.clone(),
                color: hex(if line == head.line {
                    theme.muted
                } else {
                    theme.faint
                }),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let number = window
                .text_system()
                .shape_line(number, font_size * 0.92, &[run], None);
            frame
                .numbers
                .push((point(left - px(18.) - number.width, top), number));
            rows.push(Row {
                line,
                top,
                text,
                shown,
            });
        }
        // Con el diff oculto, una barra entre los números y el texto (verde lo
        // nuevo, azul lo cambiado) o una muesca roja donde se quitaron líneas.
        if !inline {
            let top_of = |line: usize| bounds.top() + line_height * line as f32 - self.scroll.y;
            let mark_x = left - px(MARK_X);
            let hunks = &vcs.hunks;
            let from = hunks.partition_point(|h| h.lines.end.max(h.lines.start + 1) <= first);
            for h in hunks[from..].iter().take_while(|h| h.lines.start <= last) {
                let bar = if h.kind == ChangeKind::Deleted {
                    // Entre dos líneas; la primera no deja que se corte por arriba.
                    let y = top_of(h.lines.start).max(top_of(0) + px(3.));
                    Bounds::new(
                        point(mark_x - px(2.), y - px(3.)),
                        size(px(MARK_WIDTH + 5.), px(6.)),
                    )
                } else {
                    let (a, z) = (
                        top_of(h.lines.start.max(first)),
                        top_of(h.lines.end.min(last)),
                    );
                    Bounds::from_corners(point(mark_x, a), point(mark_x + px(MARK_WIDTH), z))
                };
                let color = hex(change_color(&theme, h.kind));
                frame.gutter.push(fill(bar, color).corner_radii(px(1.5)));
            }
        }
        // El mapa: cada palabra, un bloque del color de su sintaxis.
        if let Some((map, _, moved)) = self.map_scale() {
            let first = (moved / px(MAP_LINE)) as usize;
            let shown = (map.size.height / px(MAP_LINE)) as usize + 2;
            let x0 = map.left() + px(MAP_PAD);
            for row in first..(first + shown).min(layout.rows(count)) {
                let y = map.top() + px(MAP_LINE) * row as f32 - moved;
                // Las líneas quitadas, en rojo.
                let (text, spans, removed) = match layout.at(row) {
                    Slot::Line(line) if line < count => {
                        (b.line(line), o.highlighter.spans(line), false)
                    }
                    Slot::Old { hunk, index } => {
                        let Some(h) = vcs.hunks.get(hunk) else {
                            continue;
                        };
                        (vcs.old_line(h, index).unwrap_or_default(), &[][..], true)
                    }
                    Slot::Line(_) => continue,
                };
                for (a, z, token) in map_runs(text, spans, tab, MAP_COLUMNS) {
                    let color = match token {
                        _ if removed => hex(theme.critical),
                        Some(t) => colors.color(t),
                        None => colors.text,
                    };
                    frame.map.push(fill(
                        Bounds::new(
                            point(x0 + px(MAP_COLUMN * a as f32), y),
                            size(px(MAP_COLUMN * (z - a) as f32), px(MAP_LINE * 0.75)),
                        ),
                        color.opacity(0.6),
                    ));
                }
            }
        }
        self.overview(&theme, inline, &mut frame);
        self.geometry.revision = b.revision;
        self.geometry.rows = rows;
        if reveal && self.reveal_column() {
            // La columna solo se sabe tras preparar la línea.
            cx.notify();
        }
        frame.thumb = self.thumb().map(|t| fill(t, theme.wash(0.22)));
        frame.hthumb = self.hbar().map(|(_, t)| fill(t, theme.wash(0.22)));
        let lively = self.map_hover || matches!(self.drag, Some(Drag::Minimap(_)));
        frame.slider = self
            .map_slider()
            .map(|s| fill(s, theme.wash(if lively { 0.12 } else { 0.06 })));
        // Sobre el mapa y las barras, la flecha en lugar del cursor de texto.
        let vbar = self.thumb().map(|_| {
            Bounds::from_corners(
                point(bounds.right() - px(BAR_GUTTER), bounds.top()),
                bounds.bottom_right(),
            )
        });
        let hbar = self.hbar().map(|(track, _)| {
            Bounds::from_corners(
                point(track.left(), track.top() - px(4.)),
                track.bottom_right(),
            )
        });
        frame.arrows = [self.geometry.map, vbar, hbar]
            .into_iter()
            .flatten()
            .map(|b| window.insert_hitbox(b, HitboxBehavior::Normal))
            .collect();
        frame.text_bounds = Bounds::from_corners(
            point(left - px(4.), bounds.top()),
            point(text_right, bounds.bottom()),
        );
        frame
    }

    /// Los cambios de todo el archivo, en el mapa o junto a la barra vertical.
    fn overview(&self, theme: &Theme, inline: bool, frame: &mut Frame) {
        let hunks = &self.vcs.hunks;
        if hunks.is_empty() {
            return;
        }
        // Dónde cae la fila 0, cuánto mide cada fila en esa escala y la franja.
        let (origin, step, x, width) = if let Some((map, _, moved)) = self.map_scale() {
            (map.top() - moved, px(MAP_LINE), map.left() + px(2.), px(3.))
        } else if self.thumb().is_some() {
            let g = &self.geometry;
            let (view, total) = self.heights();
            let step = view * (g.line_height / total);
            (g.bounds.top(), step, g.bounds.right() - px(9.), px(6.))
        } else {
            return;
        };
        let layout = &self.geometry.layout;
        let quad = |a: Pixels, z: Pixels, color: u32| {
            fill(
                Bounds::from_corners(point(x, a), point(x + width, z)),
                alpha(color, 0.85),
            )
        };
        let span = |from: usize, rows: usize, color: u32| {
            let a = origin + step * from as f32;
            quad(
                a,
                (origin + step * (from + rows) as f32).max(a + px(2.)),
                color,
            )
        };
        for h in hunks {
            let row = layout.row_of(h.lines.start);
            if inline {
                // Como se ve en el texto: lo quitado en rojo encima de lo nuevo.
                if !h.old.is_empty() {
                    frame
                        .overview
                        .push(span(row - h.old.len(), h.old.len(), theme.critical));
                }
                if !h.lines.is_empty() {
                    frame.overview.push(span(row, h.lines.len(), theme.good));
                }
            } else if h.kind == ChangeKind::Deleted {
                let a = origin + step * row as f32;
                frame
                    .overview
                    .push(quad(a - px(1.), a + px(1.), theme.critical));
            } else {
                let color = change_color(theme, h.kind);
                frame.overview.push(span(row, h.lines.len(), color));
            }
        }
    }

    /// Reparte las filas entre las líneas del texto y las quitadas. Si cambia el
    /// reparto al escribir, la línea del cursor no se mueve de sitio.
    fn lay_out(&mut self, inline: bool, count: usize, line_height: Pixels) {
        self.geometry.diff = inline;
        let layout = if inline {
            Layout::new(&self.vcs.hunks, count)
        } else {
            Layout::default()
        };
        let g = &self.geometry;
        if layout == g.layout {
            return;
        }
        let Some(o) = self.open() else { return };
        let (head, revision) = (o.buffer.head().line, o.buffer.revision);
        let typed = revision != g.revision;
        if typed && g.rows.iter().any(|r| r.line == head) {
            let moved = layout.row_of(head) as f32 - g.layout.row_of(head) as f32;
            let mut y = self.scroll.y + line_height * moved;
            // Sin pasar del principio del bloque: lo quitado debe verse.
            if let Some(h) = self.vcs.containing(head) {
                y = y.min((line_height * layout.first_row(h) as f32).max(self.scroll.y));
            }
            self.scroll.y = y.max(px(0.));
        }
        self.geometry.layout = layout;
    }

    /// Mide la línea más ancha cuando cambia el texto.
    fn measure_widest(&mut self) {
        let Some(o) = self.open() else { return };
        let revision = o.buffer.revision;
        if self.widest.is_some_and(|w| w.0 == revision) {
            return;
        }
        let tab = o.buffer.indent.width();
        let widest = o.buffer.lines().iter().map(|l| columns(l, tab)).max();
        self.widest = Some((revision, widest.unwrap_or(0)));
    }

    fn scroll_to_cursor(&mut self) {
        let Some(o) = self.open() else { return };
        let g = &self.geometry;
        let top = g.line_height * g.layout.row_of(o.buffer.head().line) as f32;
        let view = g.bounds.size.height;
        let margin = (g.line_height * 2.0).min(view * 0.2);
        let y = self.scroll.y;
        self.scroll.y = if top < y {
            // Un salto largo deja el cursor centrado.
            if y - top > view {
                top - view * 0.4
            } else {
                top - margin
            }
        } else if top + g.line_height + margin > y + view {
            if top - y > view * 2.0 {
                top - view * 0.4
            } else {
                top + g.line_height + margin - view
            }
        } else {
            y
        };
    }

    fn reveal_column(&mut self) -> bool {
        let Some(head) = self.open().map(|o| o.buffer.head()) else {
            return false;
        };
        let g = &self.geometry;
        let Some(row) = g.rows.iter().find(|r| r.line == head.line) else {
            return false;
        };
        let x = row.text.x_for_index(row.shown.to_shown(head.col));
        let room = g.text_right - g.left - px(28.);
        let before = self.scroll.x;
        let after = if x < before + px(16.) {
            (x - px(48.)).max(px(0.))
        } else if x > before + room {
            x - room + px(48.)
        } else {
            before
        };
        self.scroll.x = after;
        after != before
    }

    // --- Dibujo --------------------------------------------------------------------------------------

    fn render_find(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let bar = self.find.as_ref()?;
        let count = match (bar.current, bar.found.len()) {
            (_, 0) => "0".to_string(),
            (Some(i), n) => format!("{} de {n}", i + 1),
            (None, n) => n.to_string(),
        };
        let line = || div().flex().items_center().gap(px(4.));
        Some(
            div()
                .absolute()
                .top(px(8.))
                .right(px(18.))
                .w(px(360.))
                .max_w_full()
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(6.))
                .rounded(px(9.))
                .bg(hex(theme.raised))
                .border_1()
                .border_color(hex(theme.border_strong))
                .shadow_lg()
                .occlude()
                .child(
                    line()
                        .child(
                            icon_button(
                                "find-mode",
                                if bar.replacing {
                                    Icon::ChevronDown
                                } else {
                                    Icon::ChevronRight
                                },
                                "Reemplazar",
                                theme,
                            )
                            .on_click(cx.listener(|v, _, _, cx| {
                                if let Some(f) = &mut v.find {
                                    f.replacing = !f.replacing;
                                }
                                cx.notify();
                            })),
                        )
                        .child(
                            field(theme)
                                .flex_1()
                                .min_w_0()
                                .gap(px(8.))
                                .child(bar.input.clone())
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(px(11.))
                                        .text_color(hex(theme.faint))
                                        .child(count),
                                ),
                        )
                        .child(
                            icon_button(
                                "find-prev",
                                Icon::ChevronUp,
                                crate::actions::with_key("Anterior", "shift-enter"),
                                theme,
                            )
                            .on_click(cx.listener(|v, _, _, cx| v.step_find(true, cx))),
                        )
                        .child(
                            icon_button("find-next", Icon::ChevronDown, "Siguiente ↩", theme)
                                .on_click(cx.listener(|v, _, _, cx| v.step_find(false, cx))),
                        )
                        .child(
                            icon_button("find-close", Icon::Close, "Cerrar", theme)
                                .on_click(cx.listener(|v, _, w, cx| v.close_find(w, cx))),
                        ),
                )
                .when(bar.replacing, |d| {
                    d.child(
                        line()
                            .pl(px(28.))
                            .child(field(theme).flex_1().min_w_0().child(bar.replace.clone()))
                            .child(
                                button("replace-one", "Uno", Kind::Secondary, true, theme)
                                    .on_click(cx.listener(|v, _, _, cx| v.replace_current(cx))),
                            )
                            .child(
                                button("replace-all", "Todos", Kind::Secondary, true, theme)
                                    .on_click(cx.listener(|v, _, _, cx| v.replace_all(cx))),
                            ),
                    )
                }),
        )
    }

    fn render_goto(&self, theme: &Theme) -> Option<Div> {
        let (input, _) = self.goto.as_ref()?;
        Some(
            div()
                .absolute()
                .top(px(8.))
                .right(px(18.))
                .w(px(200.))
                .p(px(6.))
                .rounded(px(9.))
                .bg(hex(theme.raised))
                .border_1()
                .border_color(hex(theme.border_strong))
                .shadow_lg()
                .occlude()
                .child(field(theme).child(input.clone())),
        )
    }

    fn render_conflict(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let conflict = self.conflict?;
        let text = match conflict {
            Conflict::Changed => "El archivo cambió en el disco y tienes cambios sin guardar.",
            Conflict::Deleted => "El archivo ya no existe en el disco.",
        };
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .py(px(6.))
                .bg(alpha(theme.warning, 0.12))
                .text_size(px(12.))
                .child(icon(Icon::Bell, 13., hex(theme.warning)))
                .child(div().flex_1().min_w_0().child(text))
                .when(conflict == Conflict::Changed, |d| {
                    d.child(
                        button("reload", "Usar el del disco", Kind::Secondary, true, theme)
                            .on_click(cx.listener(|v, _, w, cx| {
                                v.reload(cx);
                                w.focus(&v.focus);
                            })),
                    )
                })
                .child(
                    button(
                        "overwrite",
                        match conflict {
                            Conflict::Changed => "Guardar el mío",
                            Conflict::Deleted => "Volver a crearlo",
                        },
                        Kind::Secondary,
                        true,
                        theme,
                    )
                    .on_click(cx.listener(|v, _, w, cx| {
                        v.write(true, cx);
                        w.focus(&v.focus);
                    })),
                ),
        )
    }

    fn render_status(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let o = self.open()?;
        let b = &o.buffer;
        let head = b.head();
        let picked = if b.sel.is_empty() {
            String::new()
        } else {
            let lines = b.sel.end().line - b.sel.start().line;
            if lines > 0 {
                format!(" ({} líneas)", lines + 1)
            } else {
                format!(" ({} elegidos)", b.selected().chars().count())
            }
        };
        let place = format!("Ln {}, Col {}{picked}", head.line + 1, b.visual(head) + 1);
        let indent = match b.indent {
            Indent::Tabs => "Tabuladores".to_string(),
            Indent::Spaces(n) => format!("{n} espacios"),
        };
        let mut facts = vec![indent, o.encoding.label().to_string()];
        if o.eol == Eol::Crlf {
            facts.push("CRLF".into());
        }
        facts.push(b.language.name.to_string());
        let dirty = b.is_dirty();
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(14.))
                .h(px(STATUS_HEIGHT))
                .px(px(12.))
                .border_t_1()
                .border_color(hex(theme.border))
                .text_size(px(11.))
                .text_color(hex(theme.muted))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.))
                        .map(|d| match (o.writable, dirty) {
                            (false, _) => d
                                .child(icon(Icon::Lock, 11., hex(theme.warning)))
                                .child("Solo lectura"),
                            (_, true) => d
                                .child(
                                    div()
                                        .size(px(6.))
                                        .flex_none()
                                        .rounded_full()
                                        .bg(hex(theme.accent)),
                                )
                                .child(
                                    div()
                                        .id("save-now")
                                        .cursor_pointer()
                                        .hover(|s| s.text_color(hex(theme.text)))
                                        .child(format!(
                                            "Sin guardar · {}",
                                            crate::actions::label_in("cmd-s", Some("Editor"))
                                        ))
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.save(cx);
                                        })),
                                ),
                            _ => d
                                .child(icon(Icon::Check, 11., hex(theme.good)))
                                .child("Guardado"),
                        }),
                )
                .child(div().flex_1().min_w_0())
                .children(self.render_summary(theme, cx))
                .when(picture::is_svg(&self.path), |d| {
                    d.child(
                        div()
                            .id("show-picture")
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(5.))
                            .cursor_pointer()
                            .hover(|s| s.text_color(hex(theme.text)))
                            .child(icon(Icon::Image, 11., hex(theme.muted)))
                            .child("Ver la imagen")
                            .on_click(cx.listener(|v, _, _, cx| v.show_code(false, cx))),
                    )
                })
                .child(
                    div()
                        .id("goto-line")
                        .flex_none()
                        .cursor_pointer()
                        .hover(|s| s.text_color(hex(theme.text)))
                        .child(place)
                        .on_click(cx.listener(|v, _, w, cx| v.open_goto(w, cx))),
                )
                .child(div().ellipsis().child(label(facts.join(" · ")))),
        )
    }

    /// Cuánto cambió desde el último commit; un clic lleva al cambio siguiente.
    fn render_summary(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if self.vcs.hunks.is_empty() {
            return None;
        }
        let (added, removed) = changes::totals(&self.vcs.hunks);
        let shown = Settings::get(cx).config.editor.diff;
        let hint: SharedString = format!(
            "Cambios desde el último commit. Clic para {} en el archivo · {} va al siguiente",
            if shown { "ocultarlos" } else { "verlos" },
            super::palette::pretty_keys("alt-f5")
        )
        .into();
        Some(
            div()
                .id("next-change")
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.))
                .cursor_pointer()
                .tooltip(move |_, cx| tip(hint.clone(), cx))
                .child(icon(Icon::Branch, 11., hex(theme.muted)))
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
                .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::ToggleDiff))),
        )
    }

    /// Sobre el bloque bajo el ratón, a la derecha: dejarlo como en el último commit.
    fn render_restore(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let anchor = self.vcs.hover?;
        let (_, h) = self.vcs.find(anchor)?;
        let g = &self.geometry;
        if g.line_height <= px(0.) {
            return None;
        }
        let top = g.line_height * g.layout.first_row(h) as f32 - self.scroll.y;
        let hint: SharedString = format!(
            "Dejar estas líneas como en el último commit. Se deshace con {}",
            crate::actions::label_in("cmd-z", Some("Editor"))
        )
        .into();
        Some(
            div()
                .absolute()
                .top(top)
                .right(g.bounds.right() - g.text_right + px(8.))
                .h(g.line_height)
                .flex()
                .items_center()
                // No mueve el cursor del editor.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .id("restore-hunk")
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .h(px(18.).min(g.line_height))
                        .px(px(6.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(hex(theme.border_strong))
                        .bg(hex(theme.raised))
                        .text_size(px(11.))
                        .text_color(hex(theme.muted))
                        .cursor_pointer()
                        .hover(|s| s.text_color(hex(theme.text)))
                        .tooltip(move |_, cx| tip(hint.clone(), cx))
                        .child(icon(Icon::Undo, 11., hex(theme.muted)))
                        .child("Restaurar")
                        .on_click(cx.listener(move |v, _, _, cx| v.restore_hunk(anchor, cx))),
                ),
        )
    }

    fn render_failed(&self, e: &LoadError, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let external = !matches!(e, LoadError::Missing);
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .text_size(px(12.))
            .text_color(hex(theme.muted))
            .child(e.message())
            .when(external, |d| {
                d.child(
                    button(
                        "open-external",
                        "Abrir con su aplicación",
                        Kind::Secondary,
                        true,
                        theme,
                    )
                    .on_click(
                        cx.listener(|v, _, _, cx| {
                            cx.emit(EditorEvent::OpenExternal(v.path.clone()))
                        }),
                    ),
                )
            })
    }
}

/// En segundo plano: si el archivo se edita como texto o se mira como imagen.
fn read(path: &Path, as_code: bool) -> Loaded {
    if !as_code && picture::is_picture(path) {
        return Loaded::Picture(picture::load(path));
    }
    match document::load(path) {
        Err(LoadError::Binary) if picture::looks_like_picture(path) => {
            Loaded::Picture(picture::load(path))
        }
        found => Loaded::Text(found),
    }
}

fn select_lines(b: &mut Buffer, anchor: usize, line: usize) {
    let after = |l: usize, b: &Buffer| {
        if l + 1 < b.len() {
            pos(l + 1, 0)
        } else {
            b.end()
        }
    };
    if line >= anchor {
        let end = after(line, b);
        b.select(pos(anchor, 0), end);
    } else {
        let end = after(anchor, b);
        b.select(end, pos(line, 0));
    }
}

/// Niveles de sangría; una línea vacía toma los de las que la rodean.
fn indent_level(b: &Buffer, line: usize, tab: usize) -> usize {
    const REACH: usize = 40;
    let level = |i: usize| {
        let text = b.line(i);
        let indent = crate::editor::buffer::indentation(text);
        (indent.len() < text.len()).then(|| crate::editor::buffer::visual_col(indent, tab) / tab)
    };
    if let Some(n) = level(line) {
        return n;
    }
    let before = (line.saturating_sub(REACH)..line).rev().find_map(level);
    let after = (line + 1..b.len().min(line + REACH)).find_map(level);
    match (before, after) {
        (Some(a), Some(z)) => a.min(z),
        _ => 0,
    }
}

/// Color de un par de corchetes según cuántos lo rodean; se repite en ciclo.
/// Columnas que ocupa una línea al dibujarla (como mucho, lo que se dibuja).
fn columns(line: &str, tab: usize) -> usize {
    let mut end = line.len().min(MAX_SHOWN);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    let line = &line[..end];
    if line.is_ascii() && !line.contains('\t') {
        line.len()
    } else {
        visual_col(line, tab)
    }
}

/// Tramos de una línea en el mapa: columnas `[desde, hasta)` con texto y su
/// clase de sintaxis. Los espacios separan tramos; no pasa de `limit` columnas.
fn map_runs(
    line: &str,
    spans: &[(Range<usize>, Token)],
    tab: usize,
    limit: usize,
) -> Vec<(usize, usize, Option<Token>)> {
    let mut out: Vec<(usize, usize, Option<Token>)> = Vec::new();
    let (mut col, mut k) = (0, 0);
    for (i, c) in line.char_indices() {
        if col >= limit {
            break;
        }
        while k < spans.len() && spans[k].0.end <= i {
            k += 1;
        }
        let token = spans.get(k).filter(|(r, _)| r.start <= i).map(|(_, t)| *t);
        let width = char_width(c, col, tab);
        if !c.is_whitespace() && width > 0 {
            let end = (col + width).min(limit);
            match out.last_mut() {
                Some(last) if last.1 == col && last.2 == token => last.1 = end,
                _ => out.push((col, end, token)),
            }
        }
        col += width;
    }
    out
}

/// En un bloque que cambia tantas líneas como quita, la línea nueva que
/// corresponde a la quitada `index`: entre las dos se resalta lo que cambió.
fn paired(h: &Hunk, index: usize) -> Option<usize> {
    (h.kind == ChangeKind::Modified && h.lines.len() == h.old.len()).then(|| h.lines.start + index)
}

/// Verde lo nuevo, azul lo cambiado y rojo lo quitado, como en el diff.
fn change_color(theme: &Theme, kind: ChangeKind) -> u32 {
    match kind {
        ChangeKind::Added => theme.good,
        ChangeKind::Modified => theme.ansi[4],
        ChangeKind::Deleted => theme.critical,
    }
}

fn pair_color(theme: &Theme, depth: usize) -> u32 {
    // Amarillo, magenta, azul y cian del tema.
    const CYCLE: [usize; 4] = [3, 5, 4, 6];
    theme.ansi[CYCLE[depth % CYCLE.len()]]
}

/// Lo que se pinta en un cuadro.
#[derive(Default)]
struct Frame {
    back: Vec<PaintQuad>,
    guides: Vec<PaintQuad>,
    marks: Vec<PaintQuad>,
    numbers: Vec<(Point<Pixels>, ShapedLine)>,
    /// Con el diff oculto, marcas de cambios junto a los números.
    gutter: Vec<PaintQuad>,
    /// Líneas quitadas desde el último commit, con su altura.
    phantoms: Vec<(Pixels, ShapedLine)>,
    /// Los mismos cambios en el mapa o junto a la barra.
    overview: Vec<PaintQuad>,
    cursor: Option<(Bounds<Pixels>, bool)>,
    thumb: Option<PaintQuad>,
    hthumb: Option<PaintQuad>,
    map: Vec<PaintQuad>,
    slider: Option<PaintQuad>,
    arrows: Vec<Hitbox>,
    text_bounds: Bounds<Pixels>,
    line_height: Pixels,
}

/// Una línea tal como se dibuja: tabuladores extendidos y controles visibles.
#[derive(Clone, Debug, Default, PartialEq)]
struct Shown {
    text: String,
    /// Puntos (origen, dibujado) a partir de los cuales cambia la distancia.
    jumps: Vec<(usize, usize)>,
    /// Bytes del original que se dibujan.
    len: usize,
}

impl Shown {
    fn new(source: &str, tab: usize) -> Self {
        let mut end = source.len().min(MAX_SHOWN);
        while !source.is_char_boundary(end) {
            end -= 1;
        }
        let cut = &source[..end];
        if !cut.chars().any(char::is_control) {
            return Self {
                text: cut.to_string(),
                jumps: Vec::new(),
                len: end,
            };
        }
        let mut out = Self {
            len: end,
            ..Default::default()
        };
        let mut at = 0;
        for (i, c) in cut.char_indices() {
            let w = char_width(c, at, tab);
            match c {
                '\t' => {
                    out.text.extend(std::iter::repeat_n(' ', w));
                    out.jumps.push((i + 1, out.text.len()));
                }
                c if c.is_control() => {
                    out.text.push('·');
                    out.jumps.push((i + c.len_utf8(), out.text.len()));
                }
                c => out.text.push(c),
            }
            at += w;
        }
        out
    }

    fn to_shown(&self, col: usize) -> usize {
        let col = col.min(self.len);
        let k = self.jumps.partition_point(|j| j.0 <= col);
        match k.checked_sub(1).map(|k| self.jumps[k]) {
            Some((source, shown)) => shown + col - source,
            None => col,
        }
        .min(self.text.len())
    }

    /// Dentro de un tabulador gana su extremo más cercano.
    fn to_source(&self, at: usize) -> usize {
        let k = self.jumps.partition_point(|j| j.1 <= at);
        let (source, shown) = k.checked_sub(1).map_or((0, 0), |k| self.jumps[k]);
        let col = source + at - shown;
        match self.jumps.get(k) {
            // `next.0 - 1` es el carácter ensanchado: sus columnas de más no
            // existen en el original.
            Some(next) if col >= next.0 - 1 => {
                let start = self.to_shown(next.0 - 1);
                if at - start > (next.1 - start) / 2 {
                    next.0
                } else {
                    next.0 - 1
                }
            }
            _ => col,
        }
        .min(self.len)
    }
}

/// Colores de la sintaxis, tomados del tema.
struct Palette {
    text: Hsla,
    theme: Theme,
}

impl Palette {
    fn new(theme: &Theme) -> Self {
        Self {
            text: hex(theme.term_fg),
            theme: theme.clone(),
        }
    }

    fn color(&self, token: Token) -> Hsla {
        let t = &self.theme;
        hex(match token {
            Token::Comment => t.faint,
            Token::Keyword => t.ansi[5],
            Token::String => t.ansi[2],
            Token::Escape | Token::Operator => t.ansi[6],
            Token::Number | Token::Constant => t.series[0],
            Token::Function => t.ansi[4],
            Token::Type => t.ansi[3],
            Token::Property => t.ansi[6],
            Token::Tag => t.ansi[1],
            Token::Attribute => t.ansi[3],
            Token::Parameter => t.ansi[9],
            Token::Heading => t.ansi[4],
            Token::Link => t.ansi[6],
            Token::Emphasis => t.ansi[3],
            Token::Inserted => t.good,
            Token::Deleted => t.critical,
        })
    }
}

fn runs(
    shown: &Shown,
    spans: &[(Range<usize>, Token)],
    colors: &Palette,
    font: &gpui::Font,
    marked: Option<Range<usize>>,
) -> Vec<TextRun> {
    let total = shown.text.len();
    let mut out: Vec<TextRun> = Vec::new();
    let mut at = 0;
    let mut push = |to: usize, token: Option<Token>| {
        let to = to.min(total);
        if to <= at {
            return;
        }
        let mut font = font.clone();
        if matches!(token, Some(Token::Heading | Token::Emphasis)) {
            font.weight = FontWeight::BOLD;
        }
        out.push(TextRun {
            len: to - at,
            font,
            color: token.map_or(colors.text, |t| colors.color(t)),
            background_color: None,
            underline: None,
            strikethrough: None,
        });
        at = to;
    };
    for (range, token) in spans {
        // Mientras se recalcula, un tramo puede ser de antes de la edición.
        let (a, z) = (shown.to_shown(range.start), shown.to_shown(range.end));
        if !shown.text.is_char_boundary(a) || !shown.text.is_char_boundary(z) {
            continue;
        }
        push(a, None);
        push(z, Some(*token));
    }
    push(total, None);
    if let Some(m) = marked {
        let (a, z) = (shown.to_shown(m.start), shown.to_shown(m.end));
        out = underline(out, a..z);
    }
    out
}

/// Subraya un tramo partiendo las secciones que haga falta.
fn underline(runs: Vec<TextRun>, range: Range<usize>) -> Vec<TextRun> {
    let mut out = Vec::new();
    let mut at = 0;
    for run in runs {
        let end = at + run.len;
        let cuts = [
            at,
            range.start.clamp(at, end),
            range.end.clamp(at, end),
            end,
        ];
        for (i, w) in cuts.windows(2).enumerate() {
            if w[1] > w[0] {
                out.push(TextRun {
                    len: w[1] - w[0],
                    underline: (i == 1).then_some(UnderlineStyle {
                        thickness: px(1.),
                        color: None,
                        wavy: false,
                    }),
                    ..run.clone()
                });
            }
        }
        at = end;
    }
    out
}

impl EntityInputHandler for EditorView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let line = self.open()?.buffer.ime_line();
        let at = |u| crate::editor::buffer::from_utf16(line, u);
        let (a, b) = (at(range.start), at(range.end));
        actual.replace(to_utf16(line, a)..to_utf16(line, b));
        Some(line[a..b].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let b = &self.open()?.buffer;
        let line = b.ime_line();
        let head = to_utf16(line, b.head().col);
        // Una selección de varias líneas se ve como un cursor.
        let anchor = if b.sel.anchor.line == b.head().line {
            to_utf16(line, b.sel.anchor.col)
        } else {
            head
        };
        Some(UTF16Selection {
            range: anchor.min(head)..anchor.max(head),
            reversed: head < anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let b = &self.open()?.buffer;
        let (a, z) = b.marked?;
        let line = b.line(a.line);
        Some(to_utf16(line, a.col)..to_utf16(line, z.col))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        if let Some(o) = self.open_mut() {
            o.buffer.marked = None;
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit(cx, |b| b.ime_insert(range.map(|r| (r.start, r.end)), text));
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit(cx, |b| {
            b.ime_mark(
                range.map(|r| (r.start, r.end)),
                text,
                selected.map(|r| (r.start, r.end)),
            )
        });
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let o = self.open()?;
        let line = o.buffer.head().line;
        let col = crate::editor::buffer::from_utf16(o.buffer.line(line), range.start);
        let row = self.geometry.rows.iter().find(|r| r.line == line)?;
        let x = row.text.x_for_index(row.shown.to_shown(col));
        Some(Bounds::new(
            point(self.geometry.left + x - self.scroll.x, row.top),
            size(px(2.), self.geometry.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        at: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let p = self.position_at(at)?;
        let b = &self.open()?.buffer;
        (p.line == b.head().line).then(|| to_utf16(b.line(p.line), p.col))
    }
}

impl Render for EditorView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Antes de dibujar nada: la barra de estado y el texto usan los mismos.
        self.update_hunks(cx);
        let theme = cx.theme().clone();
        let entity = cx.entity();
        let body = match &self.content {
            Content::Loading => div().flex_1(),
            Content::Failed(e) => {
                let e = e.clone();
                self.render_failed(&e, &theme, cx)
            }
            Content::Picture { view: p, .. } => {
                div().flex_1().min_h_0().flex().flex_col().child(p.clone())
            }
            Content::Open(_) => {
                let painted = entity.clone();
                div()
                    .flex_1()
                    .min_h_0()
                    .mt(px(4.))
                    .relative()
                    .overflow_hidden()
                    .child(
                        canvas(
                            move |bounds, window, cx| {
                                entity.update(cx, |v, cx| v.frame(bounds, window, cx))
                            },
                            move |bounds, frame, window, cx| {
                                paint(&painted, bounds, frame, window, cx)
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .children(self.render_restore(&theme, cx))
            }
        };
        let area = div()
            .key_context("Editor")
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when(self.open().is_some(), |d| d.cursor(CursorStyle::IBeam))
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(|v, _: &Find, w, cx| v.open_find(false, w, cx)))
            .on_action(cx.listener(|v, _: &IncreaseFont, _, cx| v.zoom(Some(true), cx)))
            .on_action(cx.listener(|v, _: &DecreaseFont, _, cx| v.zoom(Some(false), cx)))
            .on_action(cx.listener(|v, _: &ResetFont, _, cx| v.zoom(None, cx)))
            .on_action(cx.listener(|v, _: &SaveFile, _, cx| {
                v.save(cx);
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .child(body);
        // Las barras van fuera del área: sus campos tienen sus propios atajos.
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .on_action(cx.listener(|v, _: &SaveFile, _, cx| {
                v.save(cx);
            }))
            .children(self.render_conflict(&theme, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(area)
                    .children(self.render_find(&theme, cx))
                    .children(self.render_goto(&theme)),
            )
            .children(self.render_status(&theme, cx))
    }
}

fn paint(
    entity: &Entity<EditorView>,
    bounds: Bounds<Pixels>,
    frame: Frame,
    window: &mut Window,
    cx: &mut App,
) {
    let theme = cx.theme().clone();
    let focus = entity.read(cx).focus.clone();
    window.handle_input(&focus, ElementInputHandler::new(bounds, entity.clone()), cx);

    // Arrastrar sigue fuera del editor.
    let dragging = entity.clone();
    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
        if phase.bubble() {
            dragging.update(cx, |v, cx| {
                let over = v.geometry.map.is_some_and(|m| m.contains(&e.position));
                if over != v.map_hover {
                    v.map_hover = over;
                    cx.notify();
                }
                let hunk = if e.pressed_button.is_none() {
                    v.hunk_at(e.position)
                } else {
                    None
                };
                if hunk != v.vcs.hover {
                    v.vcs.hover = hunk;
                    cx.notify();
                }
                if v.drag.is_none() {
                    return;
                }
                if e.pressed_button == Some(MouseButton::Left) {
                    v.drag_to(e.position, cx);
                } else {
                    v.drag = None;
                }
            });
        }
    });
    let released = entity.clone();
    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
        if phase.bubble() {
            released.update(cx, |v, _| v.drag = None);
        }
    });

    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for q in frame.back {
            window.paint_quad(q);
        }
        for (at, number) in &frame.numbers {
            let _ = number.paint(*at, frame.line_height, window, cx);
        }
        for q in frame.gutter {
            window.paint_quad(q);
        }
        window.with_content_mask(
            Some(ContentMask {
                bounds: frame.text_bounds,
            }),
            |window| {
                for q in frame.guides.into_iter().chain(frame.marks) {
                    window.paint_quad(q);
                }
                let (lines, left) = entity.read_with(cx, |v, _| {
                    let lines: Vec<_> = v
                        .geometry
                        .rows
                        .iter()
                        .map(|r| (r.top, r.text.clone()))
                        .collect();
                    (lines, v.geometry.left - v.scroll.x)
                });
                for (top, text) in lines.into_iter().chain(frame.phantoms) {
                    let _ = text.paint(point(left, top), frame.line_height, window, cx);
                }
                if let Some((cursor, focused)) = frame.cursor {
                    window.paint_quad(fill(
                        cursor,
                        alpha(theme.cursor, if focused { 1.0 } else { 0.35 }),
                    ));
                }
            },
        );
        for q in frame.map.into_iter().chain(frame.overview) {
            window.paint_quad(q);
        }
        if let Some(slider) = frame.slider {
            window.paint_quad(slider);
        }
        for thumb in frame.thumb.into_iter().chain(frame.hthumb) {
            window.paint_quad(thumb.corner_radii(px(3.)));
        }
        for hitbox in &frame.arrows {
            window.set_cursor_style(CursorStyle::Arrow, hitbox);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_runs_split_words_and_follow_the_syntax() {
        let spans = [(0..2, Token::Keyword), (8..14, Token::String)];
        // «fn main "hola"»: la palabra clave, el nombre sin clase y la cadena.
        assert_eq!(
            map_runs("fn main \"hola\"", &spans, 4, 80),
            vec![
                (0, 2, Some(Token::Keyword)),
                (3, 7, None),
                (8, 14, Some(Token::String)),
            ]
        );
        // Dentro de una palabra, cada clase es un tramo.
        let spans = [(0..3, Token::Function)];
        assert_eq!(
            map_runs("abc()", &spans, 4, 80),
            vec![(0, 3, Some(Token::Function)), (3, 5, None)]
        );
        // Los tabuladores cuentan su ancho; los espacios no se dibujan.
        assert_eq!(
            map_runs("\tx  y", &[], 4, 80),
            vec![(4, 5, None), (7, 8, None)]
        );
        // No pasa del límite.
        assert_eq!(map_runs(&"a".repeat(200), &[], 4, 80), vec![(0, 80, None)]);
        assert!(map_runs("   ", &[], 4, 80).is_empty());
    }

    #[test]
    fn columns_count_tabs_and_wide_characters() {
        assert_eq!(columns("abc", 4), 3);
        assert_eq!(columns("\tab", 4), 6);
        assert_eq!(columns("año", 4), 3);
        assert_eq!(columns("日本", 4), 4);
        assert_eq!(columns(&"x".repeat(MAX_SHOWN * 2), 4), MAX_SHOWN);
    }

    #[test]
    fn tabs_expand_and_map_both_ways() {
        let s = Shown::new("\ta\tb", 4);
        assert_eq!(s.text, "    a   b");
        for (source, shown) in [(0, 0), (1, 4), (2, 5), (3, 8), (4, 9)] {
            assert_eq!(s.to_shown(source), shown);
            assert_eq!(s.to_source(shown), source, "{shown}");
        }
        assert_eq!((s.to_source(1), s.to_source(3)), (0, 1));
        assert_eq!((s.to_source(6), s.to_source(7)), (2, 3));
        let plain = Shown::new("ñandú", 4);
        assert_eq!((plain.to_shown(2), plain.to_source(2)), (2, 2));
        let odd = Shown::new("a\u{1b}b\r", 4);
        assert_eq!(odd.text, "a·b·");
        assert_eq!(odd.to_source(odd.to_shown(3)), 3);
    }

    #[test]
    fn huge_lines_are_cut_on_a_character() {
        let s = Shown::new(&"ñ".repeat(MAX_SHOWN), 4);
        assert!(s.text.len() <= MAX_SHOWN && s.text.chars().all(|c| c == 'ñ'));
        assert_eq!(s.to_shown(usize::MAX), s.text.len());
    }

    #[test]
    fn runs_cover_the_whole_line() {
        let theme = &crate::theme::THEMES[0];
        let colors = Palette::new(theme);
        let font = gpui::font("Menlo");
        let s = Shown::new("\tlet ñ = 1;", 4);
        // Un tramo viejo que ya no cae en el texto actual no rompe nada.
        let spans = vec![
            (1..4, Token::Keyword),
            (6..7, Token::Number),
            (9..400, Token::Comment),
        ];
        for marked in [None, Some(2..5), Some(0..s.len)] {
            let r = runs(&s, &spans, &colors, &font, marked);
            assert_eq!(r.iter().map(|x| x.len).sum::<usize>(), s.text.len());
        }
        assert!(runs(&Shown::new("", 4), &[], &colors, &font, None).is_empty());
    }
}
