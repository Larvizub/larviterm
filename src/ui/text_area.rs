//! Área de texto de varias líneas con ajuste automático.

use std::ops::Range;

use gpui::{
    App, AvailableSpace, Bounds, ClipboardItem, Context, Element, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId,
    InspectorElementId, IntoElement, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, ScrollHandle, SharedString, Style, TextAlign, TextRun,
    TextStyle, UTF16Selection, UnderlineStyle, Window, WrappedLine, div, fill, point, prelude::*,
    px, relative, size,
};

use super::blink::Blink;
use super::edit::EditBuffer;
use super::scrollbar::scrollbar;
use crate::actions::text;
use crate::theme::{ActiveTheme, alpha, hex};

#[derive(Clone, Debug, PartialEq)]
pub enum AreaEvent {
    Changed,
    /// ⌘↩
    Submit,
    Cancel,
}

/// Párrafo (separado por saltos) ya ajustado al ancho.
struct Paragraph {
    start: usize,
    top: Pixels,
    line: WrappedLine,
}

pub struct TextArea {
    focus: FocusHandle,
    buffer: EditBuffer,
    placeholder: SharedString,
    paragraphs: Vec<Paragraph>,
    bounds: Bounds<Pixels>,
    line_height: Pixels,
    /// Columna que se intenta conservar al subir y bajar.
    goal_x: Option<Pixels>,
    scroll: ScrollHandle,
    min_height: f32,
    max_height: f32,
    selecting: bool,
    blink: Blink,
    /// ↩ envía y ⇧↩ salta de línea, como en un chat.
    enter_submits: bool,
}

impl EventEmitter<AreaEvent> for TextArea {}

impl Focusable for TextArea {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextArea {
    pub fn new(
        placeholder: impl Into<SharedString>,
        min_height: f32,
        max_height: f32,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus: cx.focus_handle(),
            buffer: EditBuffer::default(),
            placeholder: placeholder.into(),
            paragraphs: Vec::new(),
            bounds: Bounds::default(),
            line_height: px(18.),
            goal_x: None,
            scroll: ScrollHandle::new(),
            min_height,
            max_height,
            selecting: false,
            blink: Blink::default(),
            enter_submits: false,
        }
    }

    /// ↩ envía (⇧↩ salta de línea) en lugar de necesitar ⌘↩.
    pub fn submit_on_enter(mut self) -> Self {
        self.enter_submits = true;
        self
    }

    pub fn text(&self) -> &str {
        self.buffer.text()
    }

    pub fn set_placeholder(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.placeholder = text.into();
        cx.notify();
    }

    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.buffer.set(text);
        let end = self.buffer.text().len();
        self.buffer.move_to(end, false);
        cx.notify();
    }

    fn cursor_point(&self) -> Option<Point<Pixels>> {
        let cursor = self.buffer.cursor();
        let p = self.paragraphs.iter().rev().find(|p| p.start <= cursor)?;
        let at = p
            .line
            .position_for_index(cursor - p.start, self.line_height)?;
        Some(point(at.x, at.y + p.top))
    }

    fn index_at(&self, at: Point<Pixels>) -> usize {
        let Some(p) = self
            .paragraphs
            .iter()
            .rev()
            .find(|p| p.top <= at.y)
            .or(self.paragraphs.first())
        else {
            return 0;
        };
        let height = p.line.size(self.line_height).height;
        let local = point(
            at.x.max(px(0.)),
            (at.y - p.top).clamp(px(0.), (height - px(1.)).max(px(0.))),
        );
        let i = match p.line.closest_index_for_position(local, self.line_height) {
            Ok(i) | Err(i) => i,
        };
        (p.start + i).min(self.buffer.text().len())
    }

    fn vertical(&mut self, down: bool, extend: bool) {
        let Some(at) = self.cursor_point() else {
            return;
        };
        let x = *self.goal_x.get_or_insert(at.x);
        let y = if down {
            at.y + self.line_height * 1.5
        } else {
            at.y - self.line_height * 0.5
        };
        let bottom = self
            .paragraphs
            .last()
            .map(|p| p.top + p.line.size(self.line_height).height)
            .unwrap_or_default();
        let to = if y < px(0.) {
            0
        } else if y >= bottom {
            self.buffer.text().len()
        } else {
            self.index_at(point(x, y))
        };
        self.buffer.move_to(to, extend);
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.blink.reset();
        let m = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if !matches!(key, "up" | "down") {
            self.goal_x = None;
        }
        let cursor = self.buffer.cursor();
        let len = self.buffer.text().len();
        let mut changed = false;
        let b = &mut self.buffer;
        match key {
            "enter" if text::command(&m) || (self.enter_submits && !m.shift) => {
                cx.emit(AreaEvent::Submit)
            }
            "enter" => {
                b.insert("\n");
                changed = true;
            }
            "escape" => cx.emit(AreaEvent::Cancel),
            "up" if text::line(&m) => b.move_to(0, m.shift),
            "down" if text::line(&m) => b.move_to(len, m.shift),
            "up" => self.vertical(false, m.shift),
            "down" => self.vertical(true, m.shift),
            "left" => {
                let to = if text::line(&m) {
                    b.line_start(cursor)
                } else if text::word(&m) {
                    b.word_left(cursor)
                } else {
                    b.left(m.shift)
                };
                b.move_to(to, m.shift);
            }
            "right" => {
                let to = if text::line(&m) {
                    b.line_end(cursor)
                } else if text::word(&m) {
                    b.word_right(cursor)
                } else {
                    b.right(m.shift)
                };
                b.move_to(to, m.shift);
            }
            "home" if text::document(&m) => b.move_to(0, m.shift),
            "end" if text::document(&m) => b.move_to(len, m.shift),
            "home" => b.move_to(b.line_start(cursor), m.shift),
            "end" => b.move_to(b.line_end(cursor), m.shift),
            "a" if text::emacs(&m) => b.move_to(b.line_start(cursor), false),
            "e" if text::emacs(&m) => b.move_to(b.line_end(cursor), false),
            "backspace" => {
                let to = if text::line(&m) {
                    b.line_start(cursor)
                } else if text::word(&m) {
                    b.word_left(cursor)
                } else {
                    b.prev(cursor)
                };
                b.delete_to(to);
                changed = true;
            }
            "delete" => {
                b.delete_to(b.next(cursor));
                changed = true;
            }
            "a" if text::command(&m) => b.select_all(),
            "c" | "x" if text::command(&m) => {
                if !b.selection.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(b.selected().to_string()));
                    if key == "x" {
                        b.insert("");
                        changed = true;
                    }
                }
            }
            "v" if text::command(&m) => {
                if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    b.insert(&text.replace("\r\n", "\n").replace('\r', "\n"));
                    changed = true;
                }
            }
            _ => return,
        }
        if changed {
            cx.emit(AreaEvent::Changed);
        }
        cx.notify();
        cx.stop_propagation();
    }

    fn local(&self, position: Point<Pixels>) -> Point<Pixels> {
        position - self.bounds.origin
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus);
        self.blink.reset();
        self.goal_x = None;
        let i = self.index_at(self.local(event.position));
        match event.click_count {
            1 => {
                self.buffer.move_to(i, event.modifiers.shift);
                self.selecting = true;
            }
            2 => {
                let end = self.buffer.word_right(i);
                self.buffer.move_to(self.buffer.word_left(end), false);
                self.buffer.move_to(end, true);
            }
            _ => {
                self.buffer.move_to(self.buffer.line_start(i), false);
                self.buffer.move_to(self.buffer.line_end(i), true);
            }
        }
        cx.notify();
        cx.stop_propagation();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.selecting = false;
            return;
        }
        let i = self.index_at(self.local(event.position));
        self.buffer.move_to(i, true);
        cx.notify();
    }
}

impl EntityInputHandler for TextArea {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let r = self.buffer.range_from_utf16(&range);
        actual.replace(self.buffer.range_to_utf16(&r));
        Some(self.buffer.text()[r].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.buffer.range_to_utf16(&self.buffer.selection),
            reversed: self.buffer.reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let marked = self.buffer.marked.as_ref()?;
        Some(self.buffer.range_to_utf16(marked))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.buffer.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.blink.reset();
        self.buffer.ime_insert(range, text);
        self.goal_x = None;
        cx.emit(AreaEvent::Changed);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.buffer.ime_mark(range, text, selected);
        cx.emit(AreaEvent::Changed);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let at = self.cursor_point()?;
        Some(Bounds::new(
            bounds.origin + at,
            size(px(2.), self.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.buffer.to_utf16(self.index_at(self.local(p))))
    }
}

impl Render for TextArea {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("text-area")
            .key_context("Input")
            .track_focus(&self.focus)
            .w_full()
            .min_h(px(self.min_height))
            .max_h(px(self.max_height))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .cursor_text()
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .child(AreaElement { area: cx.entity() })
            .child(scrollbar("text-area-bar", &self.scroll))
    }
}

struct AreaElement {
    area: Entity<TextArea>,
}

fn runs(area: &TextArea, style: &TextStyle, faint: gpui::Hsla) -> (SharedString, Vec<TextRun>) {
    let b = &area.buffer;
    let empty = b.is_empty();
    let shown: SharedString = if empty {
        area.placeholder.clone()
    } else {
        b.text().to_string().into()
    };
    let run = |len: usize, marked: bool| TextRun {
        len,
        font: style.font(),
        color: if empty { faint } else { style.color },
        background_color: None,
        underline: marked.then_some(UnderlineStyle {
            thickness: px(1.),
            color: None,
            wavy: false,
        }),
        strikethrough: None,
    };
    let runs = match (&b.marked, empty) {
        (Some(m), false) => vec![
            run(m.start, false),
            run(m.end - m.start, true),
            run(shown.len() - m.end, false),
        ],
        _ => vec![run(shown.len(), false)],
    };
    (shown, runs.into_iter().filter(|r| r.len > 0).collect())
}

fn shape(
    text: SharedString,
    runs: &[TextRun],
    width: Pixels,
    font_size: Pixels,
    window: &Window,
) -> Vec<WrappedLine> {
    window
        .text_system()
        .shape_text(text, font_size, runs, Some(width), None)
        .map(|l| l.into_vec())
        .unwrap_or_default()
}

impl Element for AreaElement {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = window.text_style();
        let faint = hex(cx.theme().faint);
        let (text, text_runs) = runs(self.area.read(cx), &style, faint);
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = style.line_height_in_pixels(window.rem_size());
        let layout = Style {
            size: size(relative(1.).into(), gpui::Length::Auto),
            ..Default::default()
        };
        let id = window.request_measured_layout(layout, move |known, available, window, _| {
            let width = known.width.unwrap_or(match available.width {
                AvailableSpace::Definite(w) => w,
                _ => px(200.),
            });
            let height = shape(text.clone(), &text_runs, width, font_size, window)
                .iter()
                .map(|l| l.size(line_height).height)
                .fold(px(0.), |a, h| a + h);
            size(width, height.max(line_height))
        });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let theme = cx.theme().clone();
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = style.line_height_in_pixels(window.rem_size());
        let (text, text_runs) = runs(self.area.read(cx), &style, hex(theme.faint));
        let lines = shape(text, &text_runs, bounds.size.width, font_size, window);
        let focus = self.area.read(cx).focus.clone();
        let focused = focus.is_focused(window);
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.area.clone()),
            cx,
        );

        let mut top = px(0.);
        let mut start = 0;
        let mut paragraphs = Vec::with_capacity(lines.len());
        for line in lines {
            let height = line.size(line_height).height;
            let len = line.len();
            paragraphs.push(Paragraph { start, top, line });
            top += height;
            start += len + 1;
        }

        let (selection, empty) = {
            let b = &self.area.read(cx).buffer;
            (b.selection.clone(), b.is_empty())
        };
        if focused && !empty && !selection.is_empty() {
            for p in &paragraphs {
                let end = p.start + p.line.len();
                if selection.start > end || selection.end < p.start {
                    continue;
                }
                let at = |i: usize| {
                    p.line
                        .position_for_index(i.clamp(p.start, end) - p.start, line_height)
                        .unwrap_or_default()
                };
                let (from, mut to) = (at(selection.start), at(selection.end));
                if selection.end > end {
                    // El salto de línea también está seleccionado: que se note.
                    to.x += px(5.);
                }
                let mut y = from.y;
                while y <= to.y {
                    let x0 = if y == from.y { from.x } else { px(0.) };
                    let x1 = if y == to.y { to.x } else { bounds.size.width };
                    let origin = bounds.origin + point(x0, p.top + y);
                    window.paint_quad(fill(
                        Bounds::new(origin, size((x1 - x0).max(px(0.)), line_height)),
                        alpha(theme.accent, 0.28),
                    ));
                    y += line_height;
                }
            }
        }
        for p in &paragraphs {
            let origin = bounds.origin + point(px(0.), p.top);
            let _ = p
                .line
                .paint(origin, line_height, TextAlign::Left, None, window, cx);
        }
        let cursor = self.area.update(cx, |a, cx| {
            let mut blink = std::mem::take(&mut a.blink);
            let visible = blink.visible(focused, |a| &mut a.blink, window, cx);
            a.blink = blink;
            a.paragraphs = paragraphs;
            a.bounds = bounds;
            a.line_height = line_height;
            let at = if empty {
                Some(Point::default())
            } else {
                a.cursor_point()
            };
            at.filter(|_| visible)
        });
        if focused
            && selection.is_empty()
            && let Some(at) = cursor
        {
            window.paint_quad(fill(
                Bounds::new(
                    bounds.origin + point(at.x, at.y + px(1.)),
                    size(px(1.5), line_height - px(2.)),
                ),
                hex(theme.accent),
            ));
        }
    }
}

impl IntoElement for AreaElement {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}
