//! Visor de imágenes dentro de un panel del editor.

use std::time::{Duration, Instant};

use gpui::{
    Bounds, ContentMask, Context, CursorStyle, EventEmitter, Hsla, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollWheelEvent, Window, canvas, div, fill,
    point, prelude::*, px, size,
};

use super::components::{Ellipsis, icon_button};
use super::label::label;
use crate::assets::Icon;
use crate::editor::picture::Picture;
use crate::theme::{ActiveTheme, Theme, hex};

const STATUS_HEIGHT: f32 = 24.0;
/// Margen alrededor de la imagen cuando se ajusta al panel.
const MARGIN: f32 = 16.0;
const CHECKER: f32 = 8.0;
const MIN_ZOOM: f32 = 0.02;
const MAX_ZOOM: f32 = 32.0;
/// Pasos de los botones y de ⌘+ / ⌘−.
const STEPS: &[f32] = &[
    0.05, 0.1, 0.25, 0.33, 0.5, 0.67, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 16.0,
    24.0, 32.0,
];

pub enum PictureEvent {
    ShowCode,
    OpenExternal,
}

pub struct PictureView {
    picture: Picture,
    svg: bool,
    /// `None`: ajustada al panel, sin agrandarla.
    zoom: Option<f32>,
    /// Punto de la imagen (en puntos) que queda en el centro del panel.
    center: Point<f32>,
    viewport: Bounds<Pixels>,
    /// Dónde empezó a arrastrarse y el centro de entonces.
    drag: Option<(Point<Pixels>, Point<f32>)>,
    frame: usize,
    frame_since: Option<Instant>,
}

impl EventEmitter<PictureEvent> for PictureView {}

/// Lo que hace falta para pintar un cuadro.
pub struct Plan {
    rect: Bounds<Pixels>,
    image: std::sync::Arc<gpui::RenderImage>,
    frame: usize,
    checker: Option<(Hsla, Hsla)>,
}

impl PictureView {
    pub fn new(picture: Picture, svg: bool, cx: &mut Context<Self>) -> Self {
        // La textura no se libera sola al cerrar el panel.
        cx.on_release(|v, cx| {
            let image = v.picture.image.clone();
            cx.defer(move |cx| cx.drop_image(image, None));
        })
        .detach();
        Self {
            center: point(picture.width / 2.0, picture.height / 2.0),
            picture,
            svg,
            zoom: None,
            viewport: Bounds::default(),
            drag: None,
            frame: 0,
            frame_since: None,
        }
    }

    pub fn picture(&self) -> &Picture {
        &self.picture
    }

    /// El archivo cambió: se conserva el zoom y lo que se estaba mirando.
    pub fn replace(&mut self, picture: Picture, cx: &mut Context<Self>) {
        let old = std::mem::replace(&mut self.picture, picture);
        if (old.width, old.height) != (self.picture.width, self.picture.height) {
            self.center = point(self.picture.width / 2.0, self.picture.height / 2.0);
        }
        self.frame = 0;
        self.frame_since = None;
        cx.defer(move |cx| cx.drop_image(old.image, None));
        cx.notify();
    }

    // --- Zoom ---------------------------------------------------------------------------------

    /// La escala que cabe en el panel, sin pasar del tamaño propio.
    fn fit(&self) -> f32 {
        let room = self.viewport.size;
        if room.width <= px(0.) || room.height <= px(0.) {
            return 1.0;
        }
        let w = (f32::from(room.width) - 2.0 * MARGIN).max(1.0) / self.picture.width;
        let h = (f32::from(room.height) - 2.0 * MARGIN).max(1.0) / self.picture.height;
        w.min(h).min(1.0)
    }

    fn scale(&self) -> f32 {
        self.zoom.unwrap_or_else(|| self.fit())
    }

    /// Cambia la escala dejando quieto el punto del panel `at`.
    fn zoom_to(&mut self, zoom: Option<f32>, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let before = self.scale();
        let at = at.unwrap_or_else(|| self.viewport.center());
        let offset = at - self.viewport.center();
        let target = point(
            self.center.x + f32::from(offset.x) / before,
            self.center.y + f32::from(offset.y) / before,
        );
        self.zoom = zoom.map(|z| z.clamp(MIN_ZOOM, MAX_ZOOM));
        let after = self.scale();
        self.center = point(
            target.x - f32::from(offset.x) / after,
            target.y - f32::from(offset.y) / after,
        );
        self.clamp();
        cx.notify();
    }

    pub fn step(&mut self, bigger: bool, cx: &mut Context<Self>) {
        let now = self.scale();
        let next = if bigger {
            STEPS.iter().copied().find(|s| *s > now * 1.01)
        } else {
            STEPS.iter().rev().copied().find(|s| *s < now * 0.99)
        };
        if let Some(next) = next {
            self.zoom_to(Some(next), None, cx);
        }
    }

    pub fn fit_to_panel(&mut self, cx: &mut Context<Self>) {
        self.zoom_to(None, None, cx);
    }

    /// Ajustada ↔ tamaño propio.
    fn toggle_actual(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let actual = self.zoom.is_none() && self.fit() < 0.999;
        self.zoom_to(actual.then_some(1.0), at, cx);
    }

    /// Sobresale del panel: se puede mover.
    fn pannable(&self) -> bool {
        let s = self.scale();
        self.picture.width * s > f32::from(self.viewport.size.width) + 0.5
            || self.picture.height * s > f32::from(self.viewport.size.height) + 0.5
    }

    /// Si la imagen cabe en un eje, va centrada; si no, sin dejar hueco en los bordes.
    fn clamp(&mut self) {
        let s = self.scale();
        let axis = |center: f32, length: f32, room: Pixels| {
            let half = f32::from(room) / 2.0 / s;
            if length * s <= f32::from(room) {
                length / 2.0
            } else {
                center.clamp(half, length - half)
            }
        };
        self.center.x = axis(self.center.x, self.picture.width, self.viewport.size.width);
        self.center.y = axis(
            self.center.y,
            self.picture.height,
            self.viewport.size.height,
        );
    }

    // --- Ratón -------------------------------------------------------------------------------

    fn on_mouse_down(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.click_count == 2 {
            self.toggle_actual(Some(event.position), cx);
        } else if self.pannable() {
            self.drag = Some((event.position, self.center));
            cx.notify();
        }
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some((from, center)) = self.drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            cx.notify();
            return;
        }
        let s = self.scale();
        let moved = event.position - from;
        self.center = point(
            center.x - f32::from(moved.x) / s,
            center.y - f32::from(moved.y) / s,
        );
        self.clamp();
        cx.notify();
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            cx.notify();
        }
    }

    fn on_scroll(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let delta = event.delta.pixel_delta(px(20.));
        let m = event.modifiers;
        if m.platform || m.control {
            let factor = (f32::from(delta.y) * 0.01).exp();
            self.zoom_to(Some(self.scale() * factor), Some(event.position), cx);
            return;
        }
        let s = self.scale();
        let (dx, dy) = if m.shift && delta.x == px(0.) {
            (delta.y, px(0.))
        } else {
            (delta.x, delta.y)
        };
        self.center.x -= f32::from(dx) / s;
        self.center.y -= f32::from(dy) / s;
        self.clamp();
        cx.notify();
    }

    // --- Pintar ------------------------------------------------------------------------------

    fn prepaint(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Plan {
        if bounds.size != self.viewport.size {
            // El porcentaje de la barra depende del tamaño del panel.
            cx.notify();
        }
        self.viewport = bounds;
        self.clamp();
        let s = self.scale();
        let (w, h) = (self.picture.width * s, self.picture.height * s);
        let center = bounds.center();
        let origin = point(
            (center.x - px(self.center.x * s)).round(),
            (center.y - px(self.center.y * s)).round(),
        );
        let image = self.picture.image.clone();
        let frames = image.frame_count();
        if frames > 1 {
            let now = Instant::now();
            let since = *self.frame_since.get_or_insert(now);
            let delay = Duration::from(image.delay(self.frame)).max(Duration::from_millis(20));
            if now - since >= delay {
                self.frame = (self.frame + 1) % frames;
                self.frame_since = Some(now);
            }
            window.request_animation_frame();
        }
        let theme = cx.theme();
        let checker = (!self.picture.opaque).then(|| {
            if theme.is_dark {
                (hex(0x3a3a3a), hex(0x2e2e2e))
            } else {
                (hex(0xffffff), hex(0xe6e6e6))
            }
        });
        Plan {
            rect: Bounds::new(origin, size(px(w), px(h))),
            image,
            frame: self.frame.min(frames - 1),
            checker,
        }
    }

    fn render_status(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &self.picture;
        let mut facts = vec![
            p.format.to_string(),
            format!("{} × {}", p.pixels.0, p.pixels.1),
            file_size(p.file_size),
        ];
        if p.frames > 1 {
            facts.push(format!("{} cuadros", p.frames));
        }
        let percent = format!("{:.0} %", self.scale() * 100.0);
        let fitted = self.zoom.is_none();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(STATUS_HEIGHT))
            .pl(px(12.))
            .pr(px(6.))
            .border_t_1()
            .border_color(hex(theme.border))
            .text_size(px(11.))
            .text_color(hex(theme.muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .ellipsis()
                    .child(label(facts.join(" · "))),
            )
            .when(self.svg, |d| {
                d.child(
                    icon_button("picture-code", Icon::Code, "Ver el código", theme)
                        .size(px(20.))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(PictureEvent::ShowCode))),
                )
            })
            .child(
                icon_button(
                    "picture-external",
                    Icon::External,
                    "Abrir con su aplicación",
                    theme,
                )
                .size(px(20.))
                .on_click(cx.listener(|_, _, _, cx| cx.emit(PictureEvent::OpenExternal))),
            )
            .child(div().w(px(1.)).h(px(12.)).bg(hex(theme.border)))
            .child(
                icon_button("picture-smaller", Icon::Minus, "Reducir", theme)
                    .size(px(20.))
                    .on_click(cx.listener(|v, _, _, cx| v.step(false, cx))),
            )
            .child(
                div()
                    .id("picture-percent")
                    .flex_none()
                    .min_w(px(40.))
                    .text_center()
                    .cursor_pointer()
                    .hover(|s| s.text_color(hex(theme.text)))
                    .child(percent)
                    .on_click(cx.listener(|v, _, _, cx| v.toggle_actual(None, cx))),
            )
            .child(
                icon_button("picture-bigger", Icon::Plus, "Ampliar", theme)
                    .size(px(20.))
                    .on_click(cx.listener(|v, _, _, cx| v.step(true, cx))),
            )
            .child(
                div()
                    .id("picture-fit")
                    .flex_none()
                    .px(px(6.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .when(fitted, |d| {
                        d.text_color(hex(theme.text)).bg(theme.wash(0.08))
                    })
                    .hover(|s| s.text_color(hex(theme.text)))
                    .child("Ajustar")
                    .on_click(cx.listener(|v, _, _, cx| v.fit_to_panel(cx))),
            )
    }
}

impl Render for PictureView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let entity = cx.entity();
        let cursor = match (self.drag.is_some(), self.pannable()) {
            (true, _) => CursorStyle::ClosedHand,
            (_, true) => CursorStyle::OpenHand,
            _ => CursorStyle::Arrow,
        };
        let stage = div()
            .id("picture")
            .flex_1()
            .min_h_0()
            .relative()
            .overflow_hidden()
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        entity.update(cx, |v, cx| v.prepaint(bounds, window, cx))
                    },
                    |bounds, plan, window, _| paint(bounds, plan, window),
                )
                .absolute()
                .size_full(),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(stage)
            .child(self.render_status(&theme, cx))
    }
}

fn paint(bounds: Bounds<Pixels>, plan: Plan, window: &mut Window) {
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        let rect = plan.rect;
        if let Some((light, dark)) = plan.checker {
            checkerboard(rect, bounds, light, dark, window);
        }
        let _ = window.paint_image(rect, Default::default(), plan.image, plan.frame, false);
    });
}

/// Damero bajo las imágenes con transparencia; solo en la parte visible.
fn checkerboard(
    rect: Bounds<Pixels>,
    bounds: Bounds<Pixels>,
    light: Hsla,
    dark: Hsla,
    window: &mut Window,
) {
    let visible = rect.intersect(&bounds);
    if visible.size.width <= px(0.) || visible.size.height <= px(0.) {
        return;
    }
    window.paint_quad(fill(visible, light));
    let cell = px(CHECKER);
    let first = |from: Pixels, origin: Pixels| ((from - origin) / cell).floor() as i64;
    let (x0, y0) = (
        first(visible.left(), rect.left()),
        first(visible.top(), rect.top()),
    );
    let (x1, y1) = (
        first(visible.right(), rect.left()),
        first(visible.bottom(), rect.top()),
    );
    for y in y0..=y1 {
        for x in x0..=x1 {
            if (x + y) % 2 == 0 {
                continue;
            }
            let square = Bounds::new(
                point(rect.left() + cell * x as f32, rect.top() + cell * y as f32),
                size(cell, cell),
            )
            .intersect(&visible);
            if square.size.width > px(0.) && square.size.height > px(0.) {
                window.paint_quad(fill(square, dark));
            }
        }
    }
}

fn file_size(n: u64) -> String {
    match n {
        0..1_024 => format!("{n} B"),
        1_024..1_048_576 => format!("{:.0} KB", n as f64 / 1_024.0),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_well() {
        assert_eq!(file_size(512), "512 B");
        assert_eq!(file_size(250_000), "244 KB");
        assert_eq!(file_size(3 << 20), "3.0 MB");
    }
}
