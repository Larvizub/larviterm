//! Campo de texto de una línea con soporte de acentos e IME.

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, EventEmitter,
    FocusHandle, Focusable, KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point, ShapedLine,
    SharedString, TextRun, UTF16Selection, UnderlineStyle, Window, canvas, div, fill, point,
    prelude::*, px, size,
};

use super::blink::Blink;
use super::edit::EditBuffer;
use crate::actions::text;
use crate::theme::{ActiveTheme, alpha, hex};

#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    Changed,
    Submit { shift: bool },
    Cancel,
    Up,
    Down,
}

pub struct TextInput {
    focus: FocusHandle,
    buffer: EditBuffer,
    placeholder: SharedString,
    layout: Option<ShapedLine>,
    bounds: Option<Bounds<Pixels>>,
    blink: Blink,
}

impl EventEmitter<InputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextInput {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            buffer: EditBuffer::default(),
            placeholder: placeholder.into(),
            layout: None,
            bounds: None,
            blink: Blink::default(),
        }
    }

    pub fn text(&self) -> &str {
        self.buffer.text()
    }

    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.buffer.set(text);
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let m = event.keystroke.modifiers;
        self.blink.reset();
        let b = &mut self.buffer;
        let cursor = b.cursor();
        let len = b.text().len();
        let mut changed = false;
        match event.keystroke.key.as_str() {
            "enter" => cx.emit(InputEvent::Submit { shift: m.shift }),
            "escape" => cx.emit(InputEvent::Cancel),
            "up" => cx.emit(InputEvent::Up),
            "down" => cx.emit(InputEvent::Down),
            "p" if text::emacs(&m) => cx.emit(InputEvent::Up),
            "n" if text::emacs(&m) => cx.emit(InputEvent::Down),
            "left" => {
                let to = if text::line(&m) {
                    0
                } else if text::word(&m) {
                    b.word_left(cursor)
                } else {
                    b.left(m.shift)
                };
                b.move_to(to, m.shift);
            }
            "right" => {
                let to = if text::line(&m) {
                    len
                } else if text::word(&m) {
                    b.word_right(cursor)
                } else {
                    b.right(m.shift)
                };
                b.move_to(to, m.shift);
            }
            "home" => b.move_to(0, m.shift),
            "end" => b.move_to(len, m.shift),
            "a" if text::emacs(&m) => b.move_to(0, false),
            "e" if text::emacs(&m) => b.move_to(len, false),
            "backspace" => {
                let to = if text::line(&m) {
                    0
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
                    if event.keystroke.key == "x" {
                        b.insert("");
                        changed = true;
                    }
                }
            }
            "v" if text::command(&m) => {
                if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    b.insert(&text.replace(['\n', '\r'], " "));
                    changed = true;
                }
            }
            // El resto (texto, acentos, IME) llega por el sistema de entrada.
            _ => return,
        }
        if changed {
            cx.emit(InputEvent::Changed);
        }
        cx.notify();
        cx.stop_propagation();
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus);
        self.blink.reset();
        if let (Some(layout), Some(bounds)) = (&self.layout, self.bounds) {
            let i = layout.closest_index_for_x(event.position.x - bounds.left());
            let i = i.min(self.buffer.text().len());
            match event.click_count {
                1 => self.buffer.move_to(i, event.modifiers.shift),
                2 => {
                    let end = self.buffer.word_right(i);
                    self.buffer.move_to(self.buffer.word_left(end), false);
                    self.buffer.move_to(end, true);
                }
                _ => self.buffer.select_all(),
            }
        }
        cx.notify();
        cx.stop_propagation();
    }
}

impl EntityInputHandler for TextInput {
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
        cx.emit(InputEvent::Changed);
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
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout.as_ref()?;
        let r = self.buffer.range_from_utf16(&range);
        Some(Bounds::from_corners(
            point(bounds.left() + layout.x_for_index(r.start), bounds.top()),
            point(bounds.left() + layout.x_for_index(r.end), bounds.bottom()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let bounds = self.bounds?;
        let i = self.layout.as_ref()?.index_for_x(p.x - bounds.left())?;
        Some(self.buffer.to_utf16(i.min(self.buffer.text().len())))
    }
}

impl Render for TextInput {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let painted = entity.clone();
        div()
            .key_context("Input")
            .track_focus(&self.focus)
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .cursor_text()
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let theme = cx.theme().clone();
                        let style = window.text_style();
                        let visible = entity.update(cx, |i, cx| {
                            let focused = i.focus.is_focused(window);
                            let mut blink = std::mem::take(&mut i.blink);
                            let on = blink.visible(focused, |i| &mut i.blink, window, cx);
                            i.blink = blink;
                            on
                        });
                        let this = entity.read(cx);
                        let b = &this.buffer;
                        let empty = b.is_empty();
                        let shown: SharedString = if empty {
                            this.placeholder.clone()
                        } else {
                            b.text().to_string().into()
                        };
                        let run = |len: usize, marked: bool| TextRun {
                            len,
                            font: style.font(),
                            color: if empty { hex(theme.faint) } else { style.color },
                            background_color: None,
                            underline: marked.then_some(UnderlineStyle {
                                thickness: px(1.),
                                color: None,
                                wavy: false,
                            }),
                            strikethrough: None,
                        };
                        let runs: Vec<TextRun> = match (&b.marked, empty) {
                            (Some(m), false) => vec![
                                run(m.start, false),
                                run(m.end - m.start, true),
                                run(shown.len() - m.end, false),
                            ],
                            _ => vec![run(shown.len(), false)],
                        }
                        .into_iter()
                        .filter(|r| r.len > 0)
                        .collect();
                        let font_size = style.font_size.to_pixels(window.rem_size());
                        let line = window
                            .text_system()
                            .shape_line(shown, font_size, &runs, None);
                        let sel = b.selection.clone();
                        let cursor = if empty { 0 } else { b.cursor() };
                        let x = |i: usize| bounds.left() + line.x_for_index(i);
                        let quads = if sel.is_empty() || empty {
                            fill(
                                Bounds::new(
                                    point(x(cursor), bounds.top() + px(1.)),
                                    size(px(1.5), bounds.size.height - px(2.)),
                                ),
                                hex(theme.accent),
                            )
                        } else {
                            fill(
                                Bounds::from_corners(
                                    point(x(sel.start), bounds.top()),
                                    point(x(sel.end), bounds.bottom()),
                                ),
                                alpha(theme.accent, 0.28),
                            )
                        };
                        (line, quads, sel.is_empty() || empty, visible)
                    },
                    move |bounds, (line, quad, is_cursor, visible), window, cx| {
                        let focus = painted.read(cx).focus.clone();
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, painted.clone()),
                            cx,
                        );
                        let focused = focus.is_focused(window);
                        if !is_cursor && focused {
                            window.paint_quad(quad.clone());
                        }
                        let _ = line.paint(bounds.origin, bounds.size.height, window, cx);
                        if is_cursor && focused && visible {
                            window.paint_quad(quad);
                        }
                        painted.update(cx, |this, _| {
                            this.layout = Some(line);
                            this.bounds = Some(bounds);
                        });
                    },
                )
                .w_full()
                .h(px(18.)),
            )
    }
}
