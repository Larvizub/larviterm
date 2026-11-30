//! Texto de una línea que se recorta con «…» según el ancho real que recibe.
//!
//! El texto de GPUI 0.2 guarda en caché su primera medida y no vuelve a
//! recortar cuando el contenedor encoge; este elemento decide al dibujar.

use gpui::{
    App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, ShapedLine, SharedString, Style, TextRun, TextStyle, Window, px,
    size,
};

pub struct Label(SharedString);

pub fn label(text: impl Into<SharedString>) -> Label {
    // Una línea: los saltos harían fallar el dibujo.
    let text: SharedString = text.into();
    Label(if text.contains(['\n', '\r']) {
        text.replace(['\n', '\r'], " ").into()
    } else {
        text
    })
}

fn shape(text: SharedString, style: &TextStyle, window: &Window) -> ShapedLine {
    let size = style.font_size.to_pixels(window.rem_size());
    let run = TextRun {
        len: text.len(),
        font: style.font(),
        color: style.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window.text_system().shape_line(text, size, &[run], None)
}

/// Índice de byte hasta donde cabe el texto dejando sitio para «…».
fn cut(text: &str, line: &ShapedLine, width: Pixels) -> usize {
    let mut i = line.closest_index_for_x(width.max(px(0.))).min(text.len());
    while i > 0 && (!text.is_char_boundary(i) || line.x_for_index(i) > width) {
        i -= 1;
    }
    i
}

impl Element for Label {
    type RequestLayoutState = (ShapedLine, TextStyle);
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
        _: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let style = window.text_style();
        let line = shape(self.0.clone(), &style, window);
        let natural = line.width.ceil();
        let height = style.line_height_in_pixels(window.rem_size());
        let id = window.request_measured_layout(Style::default(), move |known, available, _, _| {
            let width = known.width.unwrap_or(match available.width {
                AvailableSpace::Definite(w) => natural.min(w),
                AvailableSpace::MinContent => natural.min(px(20.)),
                AvailableSpace::MaxContent => natural,
            });
            size(width, known.height.unwrap_or(height))
        });
        (id, (line, style))
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (line, style): &mut Self::RequestLayoutState,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let height = style.line_height_in_pixels(window.rem_size());
        // El ancho que manda es el del contenedor que recorta: el propio puede ser
        // el mínimo con el que se midió antes de repartir el espacio sobrante.
        let visible = window.content_mask().bounds.right() - bounds.left();
        let width = bounds.size.width.max(visible);
        if line.width <= width + px(0.5) {
            let _ = line.paint(bounds.origin, height, window, cx);
            return;
        }
        let dots = shape("…".into(), style, window).width;
        let end = cut(&self.0, line, width - dots);
        let text = format!("{}…", self.0[..end].trim_end());
        let short = shape(text.into(), style, window);
        let _ = short.paint(bounds.origin, height, window, cx);
    }
}

impl IntoElement for Label {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}
