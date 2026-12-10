//! Controles de formulario: botones, interruptores, selectores.

use gpui::{Div, ElementId, SharedString, Stateful, div, prelude::*, px};

use super::components::icon;
use crate::assets::Icon;
use crate::theme::{Theme, alpha, hex};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Primary,
    Secondary,
    Danger,
}

pub fn button(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    kind: Kind,
    enabled: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let (bg, fg, hover) = match kind {
        Kind::Primary => (
            hex(theme.accent),
            hex(theme.on_accent),
            alpha(theme.accent, 0.85),
        ),
        Kind::Secondary => (hex(theme.hover), hex(theme.text), hex(theme.border_strong)),
        Kind::Danger => (
            alpha(theme.critical, 0.16),
            hex(theme.critical),
            alpha(theme.critical, 0.28),
        ),
    };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(28.))
        .px(px(12.))
        .rounded(px(7.))
        .text_size(px(12.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .whitespace_nowrap()
        .bg(bg)
        .text_color(fg)
        .map(|d| {
            if enabled {
                d.cursor_pointer().hover(move |s| s.bg(hover))
            } else {
                d.opacity(0.45)
            }
        })
        .child(text.into())
}

pub fn toggle(id: impl Into<ElementId>, on: bool, theme: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .w(px(36.))
        .h(px(20.))
        .p(px(2.))
        .rounded_full()
        .cursor_pointer()
        .bg(hex(if on {
            theme.accent
        } else {
            theme.border_strong
        }))
        .when(on, |d| d.justify_end())
        .child(div().size(px(16.)).rounded_full().bg(hex(if on {
            theme.on_accent
        } else {
            theme.text
        })))
}

pub fn segmented(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .p(px(2.))
        .gap(px(2.))
        .rounded(px(8.))
        .bg(hex(theme.raised))
}

pub fn segment(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let hover = hex(theme.hover);
    div()
        .id(id)
        .h(px(24.))
        .px(px(10.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .text_size(px(12.))
        .text_color(hex(if selected { theme.text } else { theme.muted }))
        .when(selected, |d| d.bg(hex(theme.border_strong)))
        .when(!selected, |d| d.hover(move |s| s.bg(hover)))
        .child(label.into())
}

/// Casilla de verificación.
pub fn check_box(id: impl Into<ElementId>, on: bool, theme: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(15.))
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

/// Caja con borde para alojar un campo de texto.
pub fn field(theme: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .px(px(9.))
        .py(px(5.))
        .rounded(px(7.))
        .bg(hex(theme.surface))
        .border_1()
        .border_color(hex(theme.border_strong))
        .text_size(px(12.))
        .text_color(hex(theme.text))
}

/// Botón que abre una lista para elegir.
pub fn picker(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    theme: &Theme,
) -> Stateful<Div> {
    button(id, text, Kind::Secondary, true, theme).child(icon(
        Icon::ChevronDown,
        12.,
        hex(theme.muted),
    ))
}

/// Menú emergente; se coloca dentro de un contenedor `relative`.
pub fn menu(theme: &Theme) -> Div {
    menu_panel(theme).absolute()
}

/// El mismo menú, para situarlo por coordenadas.
pub fn menu_panel(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .py(px(5.))
        .min_w(px(210.))
        .rounded(px(9.))
        .bg(hex(theme.raised))
        .border_1()
        .border_color(hex(theme.border_strong))
        .shadow_lg()
        .occlude()
        .text_color(hex(theme.text))
}

pub fn menu_item(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    enabled: bool,
    theme: &Theme,
) -> Stateful<Div> {
    menu_row(id, enabled, theme).child(text.into())
}

/// Fila de menú sin contenido, para componerlo.
pub fn menu_row(id: impl Into<ElementId>, enabled: bool, theme: &Theme) -> Stateful<Div> {
    let hover = hex(theme.hover);
    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(28.))
        .mx(px(5.))
        .px(px(9.))
        .rounded(px(6.))
        .text_size(px(12.))
        .text_color(hex(if enabled { theme.text } else { theme.faint }))
        .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(hover)))
}

pub fn menu_separator(theme: &Theme) -> Div {
    div().h(px(1.)).my(px(5.)).bg(hex(theme.border))
}
