//! Barra de desplazamiento vertical para las zonas que se desplazan: aparece
//! cuando el contenido no cabe, y se puede arrastrar o pulsar en su carril.
//!
//! Es un elemento sin tamaño que se pinta sobre la zona visible de lo que
//! desplaza. Va dentro de esa zona (como último hijo) o justo después de ella:
//! así se prepara cuando la zona ya sabe cuánto mide su contenido.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, CursorStyle, Div, Element, ElementId, GlobalElementId, Hitbox, HitboxBehavior,
    InspectorElementId, IntoElement, LayoutId, ListState, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Position, ScrollHandle, Style, UniformListScrollHandle,
    Window, div, fill, point, prelude::*, px, size,
};

use crate::theme::ActiveTheme;

/// Ancho de la parte que se ve y de la que responde al ratón.
const WIDTH: f32 = 6.0;
const GRAB: f32 = 12.0;
/// Separación del borde derecho.
const INSET: f32 = 3.0;
/// La barra nunca es más corta, aunque el contenido sea enorme.
const MIN_LEN: f32 = 24.0;

/// Lo que desplaza la barra.
#[derive(Clone)]
pub enum Source {
    Div(ScrollHandle),
    List(ListState),
}

impl From<&ScrollHandle> for Source {
    fn from(h: &ScrollHandle) -> Self {
        Source::Div(h.clone())
    }
}

impl From<&UniformListScrollHandle> for Source {
    fn from(h: &UniformListScrollHandle) -> Self {
        Source::Div(h.0.borrow().base_handle.clone())
    }
}

impl From<&ListState> for Source {
    fn from(s: &ListState) -> Self {
        Source::List(s.clone())
    }
}

impl Source {
    fn viewport(&self) -> Bounds<Pixels> {
        match self {
            Source::Div(h) => h.bounds(),
            Source::List(s) => s.viewport_bounds(),
        }
    }

    fn max(&self) -> Pixels {
        match self {
            Source::Div(h) => h.max_offset().height,
            Source::List(s) => s.max_offset_for_scrollbar().height,
        }
    }

    /// Cuánto se ha bajado, en positivo.
    fn offset(&self) -> Pixels {
        match self {
            Source::Div(h) => -h.offset().y,
            Source::List(s) => -s.scroll_px_offset_for_scrollbar().y,
        }
    }

    fn set(&self, y: Pixels) {
        match self {
            Source::Div(h) => h.set_offset(point(h.offset().x, -y)),
            Source::List(s) => s.set_offset_from_scrollbar(point(px(0.), -y)),
        }
    }

    fn drag(&self, started: bool) {
        if let Source::List(s) = self {
            if started {
                s.scrollbar_drag_started();
            } else {
                s.scrollbar_drag_ended();
            }
        }
    }
}

/// Dónde empieza la barra y cuánto mide a lo largo de un carril de `track`,
/// para una vista de `view` con `max` de contenido por debajo y `offset` bajado.
/// Nada si todo cabe.
pub fn thumb_span(track: f32, view: f32, max: f32, offset: f32) -> Option<(f32, f32)> {
    if max <= 0.5 || view <= 0.0 || track <= 0.0 {
        return None;
    }
    let len = (track * view / (view + max)).max(MIN_LEN).min(track);
    let start = (track - len) * (offset / max).clamp(0.0, 1.0);
    Some((start, len))
}

/// El desplazamiento que deja la barra empezando en `start`.
pub fn offset_at(track: f32, len: f32, max: f32, start: f32) -> f32 {
    let room = (track - len).max(1.0);
    max * (start / room).clamp(0.0, 1.0)
}

/// Una lista (`uniform_list` o `list`) junto con su barra: así la barra solo
/// existe mientras se ve la lista.
pub fn with_scrollbar(
    list: impl IntoElement,
    id: impl Into<ElementId>,
    source: impl Into<Source>,
) -> Div {
    div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .child(list)
        .child(scrollbar(id, source))
}

pub fn scrollbar(id: impl Into<ElementId>, source: impl Into<Source>) -> Scrollbar {
    Scrollbar {
        id: id.into(),
        source: source.into(),
    }
}

pub struct Scrollbar {
    id: ElementId,
    source: Source,
}

pub struct Prepared {
    view: Bounds<Pixels>,
    max: Pixels,
    thumb: Bounds<Pixels>,
    hitbox: Hitbox,
}

impl IntoElement for Scrollbar {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for Scrollbar {
    type RequestLayoutState = ();
    type PrepaintState = Option<Prepared>;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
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
        // Fuera del flujo y sin tamaño: no cambia el contenido que desplaza.
        let style = Style {
            position: Position::Absolute,
            ..Default::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) -> Option<Prepared> {
        let view = self.source.viewport();
        let max = self.source.max();
        let height = f32::from(view.size.height);
        let (start, len) = thumb_span(height, height, max.into(), self.source.offset().into())?;
        let thumb = Bounds::new(
            point(view.right() - px(WIDTH + INSET), view.top() + px(start)),
            size(px(WIDTH), px(len)),
        );
        // La rueda sigue llegando a la zona que hay debajo.
        let hitbox = window.insert_hitbox(
            Bounds::new(
                point(view.right() - px(GRAB), view.top()),
                size(px(GRAB), view.size.height),
            ),
            HitboxBehavior::BlockMouseExceptScroll,
        );
        Some(Prepared {
            view,
            max,
            thumb,
            hitbox,
        })
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        prepared: &mut Option<Prepared>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(p) = prepared.take() else { return };
        let Some(id) = id else { return };
        // Dónde se agarró la barra, mientras se arrastra.
        let grab: Rc<Cell<Option<Pixels>>> = window.with_element_state(id, |state, _| {
            let state: Rc<Cell<Option<Pixels>>> = state.unwrap_or_default();
            (state.clone(), state)
        });
        let hovered = p.hitbox.is_hovered(window);
        let strong = hovered || grab.get().is_some();
        let theme = cx.theme();
        window.paint_quad(
            fill(p.thumb, theme.wash(if strong { 0.36 } else { 0.2 })).corner_radii(px(WIDTH / 2.)),
        );
        window.set_cursor_style(CursorStyle::Arrow, &p.hitbox);

        let track = f32::from(p.view.size.height);
        let len = f32::from(p.thumb.size.height);
        let (top, max) = (p.view.top(), f32::from(p.max));
        let move_to = {
            let source = self.source.clone();
            move |y: Pixels, grabbed: Pixels| {
                let start = f32::from(y - top - grabbed);
                source.set(px(offset_at(track, len, max, start)));
            }
        };

        window.on_mouse_event({
            let (grab, source, hitbox, thumb) =
                (grab.clone(), self.source.clone(), p.hitbox.clone(), p.thumb);
            let move_to = move_to.clone();
            move |e: &MouseDownEvent, phase, window, cx| {
                if !phase.bubble() || e.button != MouseButton::Left || !hitbox.is_hovered(window) {
                    return;
                }
                // En la barra se agarra por donde se pulsa; en el carril, por el
                // centro, y salta ahí.
                let grabbed = if thumb.contains(&e.position) {
                    e.position.y - thumb.top()
                } else {
                    thumb.size.height / 2.
                };
                grab.set(Some(grabbed));
                source.drag(true);
                move_to(e.position.y, grabbed);
                cx.stop_propagation();
                window.refresh();
            }
        });
        window.on_mouse_event({
            let (grab, source, hitbox) = (grab.clone(), self.source.clone(), p.hitbox);
            move |e: &MouseMoveEvent, phase, window, cx| {
                if !phase.bubble() {
                    return;
                }
                match grab.get() {
                    Some(grabbed) if e.pressed_button == Some(MouseButton::Left) => {
                        move_to(e.position.y, grabbed);
                        cx.stop_propagation();
                        window.refresh();
                    }
                    // Soltado fuera de la ventana.
                    Some(_) => {
                        grab.set(None);
                        source.drag(false);
                        window.refresh();
                    }
                    // Se aviva al pasar por encima.
                    None if hitbox.is_hovered(window) != hovered => window.refresh(),
                    None => {}
                }
            }
        });
        window.on_mouse_event({
            let source = self.source.clone();
            move |_: &MouseUpEvent, phase, window, _| {
                if phase.bubble() && grab.take().is_some() {
                    source.drag(false);
                    window.refresh();
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_bar_when_everything_fits() {
        assert_eq!(thumb_span(300.0, 300.0, 0.0, 0.0), None);
        assert_eq!(thumb_span(300.0, 300.0, 0.3, 0.0), None);
    }

    #[test]
    fn bar_length_and_position_follow_the_content() {
        // La mitad del contenido a la vista: media barra.
        assert_eq!(thumb_span(300.0, 300.0, 300.0, 0.0), Some((0.0, 150.0)));
        assert_eq!(thumb_span(300.0, 300.0, 300.0, 300.0), Some((150.0, 150.0)));
        assert_eq!(thumb_span(300.0, 300.0, 300.0, 150.0), Some((75.0, 150.0)));
        // Con mucho contenido no baja del mínimo, y llega al final del carril.
        let (start, len) = thumb_span(300.0, 300.0, 1_000_000.0, 1_000_000.0).unwrap();
        assert_eq!(len, MIN_LEN);
        assert_eq!(start + len, 300.0);
    }

    #[test]
    fn dragging_maps_back_to_the_offset() {
        let (track, max) = (300.0, 600.0);
        let (_, len) = thumb_span(track, track, max, 0.0).unwrap();
        assert_eq!(offset_at(track, len, max, 0.0), 0.0);
        assert_eq!(offset_at(track, len, max, track - len), max);
        assert_eq!(offset_at(track, len, max, (track - len) / 2.0), max / 2.0);
        // Fuera del carril se queda en los extremos.
        assert_eq!(offset_at(track, len, max, -50.0), 0.0);
        assert_eq!(offset_at(track, len, max, 10_000.0), max);
    }
}
