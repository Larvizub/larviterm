//! Elemento de GPUI que dibuja la rejilla del terminal.

use std::ops::Range;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point as GridPoint};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{TermMode, point_to_viewport};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};
use gpui::{
    App, Bounds, Context, CursorStyle, Element, ElementId, Entity, Font, FontFallbacks,
    FontFeatures, FontStyle, FontWeight, GlobalElementId, Hitbox, HitboxBehavior, Hsla,
    InputHandler, InspectorElementId, IntoElement, LayoutId, MouseMoveEvent, MouseUpEvent,
    PaintQuad, Pixels, Point, ShapedLine, SharedString, Size, StrikethroughStyle, Style, TextRun,
    UTF16Selection, UnderlineStyle, Window, fill, point, px, quad, relative, size,
};

use super::blocks::{self, BlockState, format_duration};
use super::view::TerminalView;
use super::{TermSize, boxdraw};
use crate::config::Settings;
use crate::theme::{ActiveTheme, Theme, alpha, hex, to_hsla};

const PAD_LEFT: f32 = 14.0;
const PAD_RIGHT: f32 = 10.0;
const PAD_TOP: f32 = 6.0;
const PAD_BOTTOM: f32 = 6.0;

/// Tramo visible de un bloque, en filas de la ventana.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockSpan {
    pub id: u64,
    pub rows: Range<usize>,
    /// `false` si la cabecera quedó por encima de la zona visible.
    pub head_visible: bool,
    /// Línea de la cabecera en coordenadas de la rejilla.
    pub head: Line,
}

/// Geometría del último cuadro, para traducir posiciones del ratón.
#[derive(Clone, Debug, Default)]
pub struct Geometry {
    pub bounds: Bounds<Pixels>,
    pub origin: Point<Pixels>,
    pub cell: Size<Pixels>,
    pub columns: usize,
    pub lines: usize,
    pub display_offset: usize,
    pub alt_screen: bool,
    pub spans: Vec<BlockSpan>,
}

impl Geometry {
    /// Fila y columna bajo un punto, y si cae en la mitad derecha de la celda.
    pub fn cell_at(&self, p: Point<Pixels>) -> (usize, usize, bool) {
        let x = ((p.x - self.origin.x) / self.cell.width).max(0.0);
        let y = ((p.y - self.origin.y) / self.cell.height).max(0.0);
        let col = (x as usize).min(self.columns.saturating_sub(1));
        let row = (y as usize).min(self.lines.saturating_sub(1));
        (row, col, x - col as f32 > 0.5)
    }

    pub fn row_y(&self, row: usize) -> Pixels {
        self.origin.y + self.cell.height * row as f32
    }
}

pub struct TerminalElement {
    view: Entity<TerminalView>,
}

impl TerminalElement {
    pub fn new(view: Entity<TerminalView>) -> Self {
        Self { view }
    }
}

#[derive(Default)]
pub struct Frame {
    underlay: Vec<PaintQuad>,
    selection: Vec<PaintQuad>,
    glyphs: Vec<(char, Bounds<Pixels>, Hsla)>,
    text: Vec<(Point<Pixels>, ShapedLine)>,
    overlay: Vec<PaintQuad>,
    labels: Vec<(Point<Pixels>, ShapedLine, Pixels)>,
    cursor_bounds: Option<Bounds<Pixels>>,
    cell_height: Pixels,
    link_cursor: bool,
    hitbox: Option<Hitbox>,
}

#[derive(Clone, PartialEq)]
struct RunStyle {
    fg: Hsla,
    bold: bool,
    italic: bool,
    underline: Option<(bool, Hsla)>,
    strike: bool,
}

struct PendingRun {
    row: usize,
    col: usize,
    next_col: usize,
    text: String,
    style: RunStyle,
}

pub fn terminal_font(settings: &Settings) -> Font {
    Font {
        family: settings.font_family.clone().into(),
        features: if settings.config.font.ligatures {
            FontFeatures::default()
        } else {
            FontFeatures::disable_ligatures()
        },
        fallbacks: Some(FontFallbacks::from_fonts(vec![
            "Symbols Nerd Font Mono".into(),
            "MesloLGS Nerd Font Mono".into(),
            "MesloLGLDZ Nerd Font Mono".into(),
            "Menlo".into(),
            "Apple Symbols".into(),
            "Apple Color Emoji".into(),
        ])),
        weight: FontWeight::NORMAL,
        style: FontStyle::Normal,
    }
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = Frame;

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
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Frame {
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let mut frame = self
            .view
            .update(cx, |view, cx| build_frame(view, bounds, window, cx));
        frame.hitbox = Some(hitbox);
        frame
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        frame: &mut Frame,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            for q in frame.underlay.drain(..) {
                window.paint_quad(q);
            }
            for q in frame.selection.drain(..) {
                window.paint_quad(q);
            }
            for (c, cell, color) in frame.glyphs.drain(..) {
                boxdraw::paint(c, cell, color, window);
            }
            for (origin, line) in frame.text.drain(..) {
                let _ = line.paint(origin, frame.cell_height, window, cx);
            }
            for q in frame.overlay.drain(..) {
                window.paint_quad(q);
            }
            for (origin, line, height) in frame.labels.drain(..) {
                let _ = line.paint(origin, height, window, cx);
            }
        });

        if let Some(hitbox) = &frame.hitbox {
            let style = if frame.link_cursor {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            };
            window.set_cursor_style(style, hitbox);
        }

        let focus = self.view.read(cx).focus.clone();
        window.handle_input(
            &focus,
            TerminalInput {
                view: self.view.clone(),
                cursor: frame.cursor_bounds,
            },
            cx,
        );

        // El arrastre debe seguir funcionando fuera de los límites del panel.
        let view = self.view.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
            if phase.bubble() && view.read(cx).is_dragging() {
                view.update(cx, |v, cx| v.drag(e, cx));
            }
        });
        let view = self.view.clone();
        window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
            if phase.bubble() && view.read(cx).is_dragging() {
                view.update(cx, |v, cx| v.end_drag(e, cx));
            }
        });
    }
}

impl IntoElement for TerminalElement {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

fn build_frame(
    view: &mut TerminalView,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut Context<TerminalView>,
) -> Frame {
    let settings = Settings::get(cx);
    let theme = cx.theme().clone();
    let scale = window.scale_factor();
    let font_size = px(settings.font_size);
    let base_font = terminal_font(settings);
    let line_height = settings.config.font.line_height;
    let ui_font = window.text_style().font();
    let text_system = window.text_system().clone();
    let font_id = text_system.resolve_font(&base_font);
    let cell_w = text_system
        .advance(font_id, font_size, 'm')
        .map(|s| s.width)
        .unwrap_or(font_size * 0.6);
    let cell_h = px((f32::from(font_size) * line_height * scale).round() / scale);
    let cell = size(cell_w, cell_h);
    let snap = |v: Pixels| px((f32::from(v) * scale).round() / scale);
    let origin = point(
        snap(bounds.left() + px(PAD_LEFT)),
        snap(bounds.top() + px(PAD_TOP)),
    );
    let avail_w = f32::from(bounds.size.width) - PAD_LEFT - PAD_RIGHT;
    let avail_h = f32::from(bounds.size.height) - PAD_TOP - PAD_BOTTOM;
    let columns = ((avail_w / f32::from(cell_w)) as usize).max(2);
    let lines = ((avail_h / f32::from(cell_h)) as usize).max(1);

    let mut frame = Frame {
        cell_height: cell_h,
        ..Default::default()
    };
    let focused = view.focused;
    let blink_on = view.blink_on;
    let marked = view.marked.clone();
    let hovered_block = view.hovered_block;
    let hovered_link = view.hovered_link.clone();
    let matches = view.search_matches();
    let Some(terminal) = view.terminal.as_ref() else {
        return frame;
    };
    // Un panel minúsculo (durante una animación o un arrastre) no debe
    // redimensionar el PTY a un tamaño inservible.
    if avail_w > 40.0 && avail_h > 20.0 {
        terminal.resize(TermSize {
            columns,
            lines,
            cell_width: cell_w.into(),
            cell_height: cell_h.into(),
        });
    }

    let term = terminal.term.lock();
    let content = term.renderable_content();
    let grid = term.grid();
    let columns = grid.columns();
    let lines = grid.screen_lines();
    let offset = content.display_offset;
    let mode = content.mode;
    let alt_screen = mode.contains(TermMode::ALT_SCREEN);
    let x_at = |col: usize| origin.x + cell_w * col as f32;
    let y_at = |row: usize| origin.y + cell_h * row as f32;
    let span_bounds = |row: usize, from: usize, to: usize| {
        Bounds::from_corners(
            point(snap(x_at(from)), y_at(row)),
            point(snap(x_at(to)), y_at(row + 1)),
        )
    };

    // --- Bloques -----------------------------------------------------------
    let mut spans: Vec<BlockSpan> = Vec::new();
    if !alt_screen {
        let heads: Vec<Option<u64>> = (0..lines)
            .map(|row| blocks::head_at(grid, Line(row as i32 - offset as i32)))
            .collect();
        if heads[0].is_none()
            && let Some((id, head)) = blocks::block_at(grid, Line(-(offset as i32)))
        {
            spans.push(BlockSpan {
                id,
                rows: 0..lines,
                head_visible: false,
                head,
            });
        }
        for row in 0..lines {
            let Some(id) = heads[row] else { continue };
            if row > 0 && heads[row - 1] == Some(id) {
                continue;
            }
            // Un prompt redibujado tras limpiar la pantalla sigue siendo el mismo.
            if let Some(last) = spans.last_mut() {
                if last.id == id {
                    continue;
                }
                last.rows.end = row;
            }
            let line = Line(row as i32 - offset as i32);
            let head = blocks::block_at(grid, line).map_or(line, |b| b.1);
            spans.push(BlockSpan {
                id,
                rows: row..lines,
                head_visible: true,
                head,
            });
        }
    }
    // El último bloque termina donde hay contenido o cursor, no al pie del panel.
    if let Some(last) = spans.last_mut() {
        let cursor_row = (grid.cursor.point.line.0 + offset as i32).max(0) as usize;
        let mut end = lines;
        while end > last.rows.start + 1
            && end > cursor_row + 1
            && row_is_empty(&grid[Line(end as i32 - 1 - offset as i32)], columns)
        {
            end -= 1;
        }
        last.rows.end = end;
    }

    {
        let list = terminal.blocks();
        for span in &spans {
            let Some(block) = list.get(span.id) else {
                continue;
            };
            let area = Bounds::from_corners(
                point(bounds.left(), y_at(span.rows.start)),
                point(bounds.right(), y_at(span.rows.end)),
            );
            let failed = matches!(block.state, BlockState::Finished(Some(c)) if c != 0);
            let executed = !block.command.is_empty();
            if failed {
                frame.underlay.push(fill(area, alpha(theme.critical, 0.06)));
            }
            if hovered_block == Some(span.id) && executed {
                frame.underlay.push(fill(area, alpha(theme.text, 0.025)));
            }
            if span.head_visible && span.rows.start > 0 {
                frame.underlay.push(fill(
                    Bounds::new(
                        point(bounds.left(), y_at(span.rows.start)),
                        size(bounds.size.width, px(1.)),
                    ),
                    hex(theme.border),
                ));
            }
            let bar = match block.state {
                BlockState::Finished(_) if failed => Some(hex(theme.critical)),
                BlockState::Running => Some(hex(theme.accent)),
                BlockState::Finished(_) if executed => Some(hex(theme.border_strong)),
                BlockState::Editing if focused => Some(alpha(theme.accent, 0.55)),
                _ => None,
            };
            if let Some(color) = bar {
                let inset = px(3.);
                frame.underlay.push(quad(
                    Bounds::from_corners(
                        point(bounds.left() + px(4.), area.top() + inset),
                        point(bounds.left() + px(6.5), area.bottom() - inset),
                    ),
                    px(1.5),
                    color,
                    px(0.),
                    gpui::transparent_black(),
                    Default::default(),
                ));
            }
            // Resultado y duración, solo si ese extremo de la fila está libre.
            if span.head_visible
                && let Some(text) = block_label(&block.state, block.elapsed())
            {
                let len = text.chars().count();
                let row = &grid[Line(span.rows.start as i32 - offset as i32)];
                let from = columns.saturating_sub(len + 3);
                let free = (from..columns).all(|c| row[Column(c)].c == ' ');
                if free {
                    let color = if failed { theme.critical } else { theme.faint };
                    let line = text_system.shape_line(
                        SharedString::from(text.clone()),
                        px(11.),
                        &[TextRun {
                            len: text.len(),
                            font: ui_font.clone(),
                            color: hex(color),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }],
                        None,
                    );
                    let x = bounds.right() - px(12.) - line.width;
                    frame
                        .labels
                        .push((point(x, y_at(span.rows.start)), line, cell_h));
                }
            }
        }
    }

    // --- Cursor --------------------------------------------------------------
    let cursor_vp = point_to_viewport(offset, content.cursor.point)
        .filter(|p| p.line < lines && p.column.0 < columns);
    let cursor_shape = content.cursor.shape;
    let show_cursor = cursor_shape != CursorShape::Hidden && marked.is_none();
    let blinking = term.cursor_style().blinking;
    let solid_block =
        show_cursor && focused && cursor_shape == CursorShape::Block && (blink_on || !blinking);

    // --- Celdas --------------------------------------------------------------
    let colors = content.colors;
    let selection = content.selection;
    let mut run: Option<PendingRun> = None;
    let mut background: Option<(usize, usize, usize, Hsla)> = None;
    let mut selected: Option<(usize, usize, usize)> = None;
    let selection_color = alpha(theme.accent, 0.24);
    let flush_selection = |sel: &mut Option<(usize, usize, usize)>, frame: &mut Frame| {
        if let Some((row, from, to)) = sel.take() {
            frame
                .selection
                .push(fill(span_bounds(row, from, to), selection_color));
        }
    };
    let flush_bg = |bg: &mut Option<(usize, usize, usize, Hsla)>, frame: &mut Frame| {
        if let Some((row, from, to, color)) = bg.take() {
            frame.underlay.push(fill(span_bounds(row, from, to), color));
        }
    };
    let flush_run = |run: &mut Option<PendingRun>, frame: &mut Frame| {
        let Some(r) = run.take() else { return };
        let trimmed = r.text.trim_end_matches(' ');
        let decorated = r.style.underline.is_some() || r.style.strike;
        let text = if decorated { r.text.as_str() } else { trimmed };
        if text.is_empty() {
            return;
        }
        let mut font = base_font.clone();
        if r.style.bold {
            font.weight = FontWeight::BOLD;
        }
        if r.style.italic {
            font.style = FontStyle::Italic;
        }
        let runs = [TextRun {
            len: text.len(),
            font,
            color: r.style.fg,
            background_color: None,
            underline: r.style.underline.map(|(wavy, color)| UnderlineStyle {
                thickness: px(1.),
                color: Some(color),
                wavy,
            }),
            strikethrough: r.style.strike.then_some(StrikethroughStyle {
                thickness: px(1.),
                color: Some(r.style.fg),
            }),
        }];
        let line = text_system.shape_line(
            SharedString::from(text.to_string()),
            font_size,
            &runs,
            Some(cell_w),
        );
        frame.text.push((point(x_at(r.col), y_at(r.row)), line));
    };

    for indexed in content.display_iter {
        let Some(vp) = point_to_viewport(offset, indexed.point) else {
            continue;
        };
        let (row, col) = (vp.line, vp.column.0);
        if row >= lines {
            continue;
        }
        let cell: &Cell = indexed.cell;
        let flags = cell.flags;
        if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        let width = if flags.contains(Flags::WIDE_CHAR) {
            2
        } else {
            1
        };

        let mut fg = to_hsla(theme.resolve(cell.fg, colors));
        let mut bg = match cell.bg {
            Color::Named(NamedColor::Background) if colors[NamedColor::Background].is_none() => {
                None
            }
            other => Some(to_hsla(theme.resolve(other, colors))),
        };
        if flags.contains(Flags::INVERSE) {
            let old_bg = bg.unwrap_or(hex(theme.surface));
            bg = Some(fg);
            fg = old_bg;
        }
        if flags.contains(Flags::DIM) {
            fg = fg.opacity(0.6);
        }
        if solid_block && cursor_vp.is_some_and(|c| c.line == row && c.column.0 == col) {
            bg = Some(hex(theme.cursor));
            fg = hex(theme.surface);
        }

        match (&mut background, bg) {
            (Some((r, _, to, color)), Some(new)) if *r == row && *to == col && *color == new => {
                *to = col + width;
            }
            (_, new) => {
                flush_bg(&mut background, &mut frame);
                background = new.map(|c| (row, col, col + width, c));
            }
        }

        if selection.is_some_and(|s| s.contains(indexed.point)) {
            match &mut selected {
                Some((r, _, to)) if *r == row && *to == col => *to = col + width,
                _ => {
                    flush_selection(&mut selected, &mut frame);
                    selected = Some((row, col, col + width));
                }
            }
        }

        let link = cell
            .hyperlink()
            .filter(|l| !blocks::is_internal_uri(l.uri()));
        let is_hovered_link = hovered_link.as_ref().is_some_and(|l| l.contains(row, col));
        let hidden = flags.contains(Flags::HIDDEN);
        let c = if hidden { ' ' } else { cell.c };

        if boxdraw::is_drawable(c) {
            flush_run(&mut run, &mut frame);
            frame.glyphs.push((c, span_bounds(row, col, col + 1), fg));
            continue;
        }

        let underline = if flags.intersects(Flags::ALL_UNDERLINES) || is_hovered_link {
            let color = cell
                .underline_color()
                .map(|c| to_hsla(theme.resolve(c, colors)))
                .unwrap_or(fg);
            Some((flags.contains(Flags::UNDERCURL), color))
        } else {
            link.map(|_| (false, fg.opacity(0.4)))
        };
        let style = RunStyle {
            fg,
            bold: flags.contains(Flags::BOLD),
            italic: flags.contains(Flags::ITALIC),
            underline,
            strike: flags.contains(Flags::STRIKEOUT),
        };
        let plain = width == 1 && cell.zerowidth().is_none();
        match &mut run {
            Some(r) if plain && r.row == row && r.next_col == col && r.style == style => {
                r.text.push(if c == '\t' { ' ' } else { c });
                r.next_col += 1;
            }
            _ => {
                flush_run(&mut run, &mut frame);
                if c != ' ' || style.underline.is_some() || style.strike {
                    let mut text = String::from(if c == '\t' { ' ' } else { c });
                    text.extend(cell.zerowidth().into_iter().flatten());
                    run = Some(PendingRun {
                        row,
                        col,
                        // Los caracteres anchos o compuestos van en su propio tramo.
                        next_col: if plain { col + 1 } else { usize::MAX },
                        text,
                        style,
                    });
                }
            }
        }
    }
    flush_run(&mut run, &mut frame);
    flush_bg(&mut background, &mut frame);
    flush_selection(&mut selected, &mut frame);

    // --- Coincidencias de búsqueda -----------------------------------------
    for (i, m) in matches.ranges.iter().enumerate() {
        let current = i == matches.current;
        let mut line = m.start().line;
        while line <= m.end().line {
            let row = line.0 + offset as i32;
            if (0..lines as i32).contains(&row) {
                let from = if line == m.start().line {
                    m.start().column.0
                } else {
                    0
                };
                let to = if line == m.end().line {
                    m.end().column.0 + 1
                } else {
                    columns
                };
                frame.selection.push(fill(
                    span_bounds(row as usize, from, to),
                    alpha(theme.warning, if current { 0.5 } else { 0.22 }),
                ));
            }
            line += 1i32;
        }
    }

    // --- Cursor y texto en composición --------------------------------------
    if let Some(c) = cursor_vp {
        let wide = grid[content.cursor.point].flags.contains(Flags::WIDE_CHAR);
        let area = span_bounds(c.line, c.column.0, c.column.0 + if wide { 2 } else { 1 });
        frame.cursor_bounds = Some(area);
        if show_cursor && !solid_block {
            paint_cursor(
                &mut frame.overlay,
                area,
                cursor_shape,
                focused,
                blink_on || !blinking,
                &theme,
            );
        }
        if let Some(text) = marked.filter(|t| !t.is_empty()) {
            let line = text_system.shape_line(
                SharedString::from(text.clone()),
                font_size,
                &[TextRun {
                    len: text.len(),
                    font: base_font.clone(),
                    color: hex(theme.text),
                    background_color: None,
                    underline: Some(UnderlineStyle {
                        thickness: px(1.),
                        color: Some(hex(theme.accent)),
                        wavy: false,
                    }),
                    strikethrough: None,
                }],
                None,
            );
            frame.underlay.push(fill(
                Bounds::new(area.origin, size(line.width, cell_h)),
                hex(theme.raised),
            ));
            frame.labels.push((area.origin, line, cell_h));
        }
    }

    // --- Barra de desplazamiento ---------------------------------------------
    let history = grid.history_size();
    if offset > 0 && history > 0 {
        let track = bounds.size.height - px(8.);
        let total = (history + lines) as f32;
        let thumb = (track * (lines as f32 / total)).max(px(24.));
        let progress = (history - offset) as f32 / history as f32;
        let top = bounds.top() + px(4.) + (track - thumb) * progress;
        frame.overlay.push(quad(
            Bounds::new(point(bounds.right() - px(7.), top), size(px(4.), thumb)),
            px(2.),
            alpha(theme.text, 0.28),
            px(0.),
            gpui::transparent_black(),
            Default::default(),
        ));
    }

    frame.link_cursor = hovered_link.is_some();
    drop(term);
    view.geometry = Geometry {
        bounds,
        origin,
        cell,
        columns,
        lines,
        display_offset: offset,
        alt_screen,
        spans,
    };
    frame
}

fn row_is_empty(row: &alacritty_terminal::grid::Row<Cell>, columns: usize) -> bool {
    (0..columns).all(|c| {
        let cell = &row[Column(c)];
        cell.c == ' ' && cell.bg == Color::Named(NamedColor::Background)
    })
}

fn block_label(state: &BlockState, elapsed: Option<std::time::Duration>) -> Option<String> {
    let BlockState::Finished(code) = state else {
        return None;
    };
    let elapsed = elapsed?;
    match code {
        Some(c) if *c != 0 => Some(format!("✗ {c} · {}", format_duration(elapsed))),
        _ if elapsed.as_millis() >= 500 => Some(format_duration(elapsed)),
        _ => None,
    }
}

fn paint_cursor(
    out: &mut Vec<PaintQuad>,
    area: Bounds<Pixels>,
    shape: CursorShape,
    focused: bool,
    visible: bool,
    theme: &Theme,
) {
    let color = hex(theme.cursor);
    if !focused {
        out.push(gpui::outline(
            area,
            alpha(theme.cursor, 0.45),
            Default::default(),
        ));
        return;
    }
    if !visible {
        return;
    }
    let rect = match shape {
        CursorShape::Beam => Bounds::new(area.origin, size(px(2.), area.size.height)),
        CursorShape::Underline => Bounds::new(
            point(area.left(), area.bottom() - px(2.)),
            size(area.size.width, px(2.)),
        ),
        CursorShape::HollowBlock => {
            out.push(gpui::outline(area, color, Default::default()));
            return;
        }
        _ => area,
    };
    out.push(fill(rect, color));
}

/// Puente con el sistema de entrada de macOS (acentos, dictado, IME).
struct TerminalInput {
    view: Entity<TerminalView>,
    cursor: Option<Bounds<Pixels>>,
}

impl InputHandler for TerminalInput {
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut App,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&mut self, _: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        let len = self.view.read(cx).marked.as_ref()?.encode_utf16().count();
        Some(0..len)
    }

    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<String> {
        None
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut App,
    ) {
        self.view.update(cx, |v, cx| v.commit_text(text, cx));
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut App,
    ) {
        self.view.update(cx, |v, cx| {
            v.marked = (!text.is_empty()).then(|| text.to_string());
            cx.notify();
        });
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut App) {
        self.view.update(cx, |v, cx| {
            if v.marked.take().is_some() {
                cx.notify();
            }
        });
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<Bounds<Pixels>> {
        self.cursor
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<usize> {
        None
    }

    /// Mantener pulsada una tecla debe repetirla, no abrir el menú de acentos.
    fn apple_press_and_hold_enabled(&mut self) -> bool {
        false
    }
}

/// Rangos resaltados por la búsqueda.
#[derive(Clone, Default)]
pub struct SearchMatches {
    pub ranges: Vec<std::ops::RangeInclusive<GridPoint>>,
    pub current: usize,
}
