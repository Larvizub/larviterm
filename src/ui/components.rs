//! Piezas pequeñas compartidas por toda la interfaz.

use gpui::{
    AnyView, App, Div, ElementId, Hsla, Pixels, SharedString, Stateful, Styled, Svg,
    Transformation, Window, div, percentage, prelude::*, px, svg,
};

use crate::agents::{AgentKind, AgentState};
use crate::assets::Icon;
use crate::theme::{ActiveTheme, Theme, hex};

/// Permite encoger un contenedor de `label`, que se recorta con «…».
pub trait Ellipsis: Styled + Sized {
    fn ellipsis(self) -> Self {
        self.min_w_0().overflow_x_hidden()
    }
}

impl<T: Styled> Ellipsis for T {}

pub fn icon(icon: Icon, size: f32, color: Hsla) -> Svg {
    svg()
        .path(icon.path())
        .size(px(size))
        .flex_none()
        .text_color(color)
}

/// Botón cuadrado con un icono y una pista emergente.
pub fn icon_button(
    id: impl Into<ElementId>,
    glyph: Icon,
    tooltip: impl Into<SharedString>,
    theme: &Theme,
) -> Stateful<Div> {
    let tooltip = tooltip.into();
    let hover = theme.wash(0.1);
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(24.))
        .flex_none()
        .rounded(px(6.))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .tooltip(move |_, cx| tip(tooltip.clone(), cx))
        .child(icon(glyph, 14., hex(theme.muted)))
}

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        div().pt(px(6.)).child(
            div()
                .px(px(8.))
                .py(px(4.))
                .rounded(px(6.))
                .bg(hex(t.raised))
                .border_1()
                .border_color(hex(t.border_strong))
                .text_size(px(11.))
                .text_color(hex(t.text))
                .shadow_md()
                .child(self.0.clone()),
        )
    }
}

pub fn tip(text: SharedString, cx: &mut App) -> AnyView {
    cx.new(|_| Tip(text)).into()
}

pub fn dot(color: Hsla, size: f32) -> Div {
    div().size(px(size)).flex_none().rounded_full().bg(color)
}

/// Marca de un agente: cuadrado de su color con el icono encima.
pub fn agent_badge(kind: AgentKind, size: Pixels, theme: &Theme) -> Div {
    let color = theme.series_color(kind);
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(size)
        .flex_none()
        .rounded(size * 0.3)
        .bg(color.opacity(0.18))
        .child(icon(Icon::Agent, f32::from(size) * 0.68, color))
}

pub fn state_color(state: AgentState, theme: &Theme) -> Hsla {
    hex(match state {
        AgentState::Working => theme.accent,
        AgentState::NeedsInput => theme.warning,
        AgentState::Idle => theme.faint,
    })
}

/// Estado de un agente: siempre icono + texto, nunca solo color.
pub fn state_label(state: AgentState, tick: usize, theme: &Theme) -> Div {
    let color = state_color(state, theme);
    let mark = match state {
        AgentState::Working => div().child(icon(Icon::Agent, 11., color).with_transformation(
            Transformation::rotate(percentage((tick % 16) as f32 / 16.0)),
        )),
        AgentState::NeedsInput => div().child(icon(Icon::Bell, 11., color)),
        AgentState::Idle => div().child(dot(color, 6.)),
    };
    div()
        .flex()
        .items_center()
        .gap(px(5.))
        .text_size(px(11.))
        .text_color(hex(if state == AgentState::Idle {
            theme.muted
        } else {
            theme.text
        }))
        .child(mark)
        .child(state.label())
}

pub fn format_tokens(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=99_949 => format!("{:.1}K", n as f64 / 1e3),
        99_950..=999_499 => format!("{:.0}K", n as f64 / 1e3),
        999_500..=99_949_999 => format!("{:.1}M", n as f64 / 1e6),
        99_950_000..=999_499_999 => format!("{:.0}M", n as f64 / 1e6),
        // «B» significaría otra cosa en español: miles de millones en millones.
        _ => format!("{}M", group((n as f64 / 1e6).round() as u64)),
    }
}

pub fn format_cost(usd: f64) -> String {
    if usd == 0.0 {
        "$0".into()
    } else if usd < 0.01 {
        "<$0.01".into()
    } else if usd < 1000.0 {
        format!("${usd:.2}")
    } else {
        format!("${}", group(usd.round() as u64))
    }
}

pub fn group(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn format_bytes(n: u64) -> String {
    if n >= 1 << 30 {
        format!("{:.1} GB", n as f64 / (1u64 << 30) as f64)
    } else {
        format!("{} MB", n >> 20)
    }
}

/// Duración legible a partir de milisegundos.
pub fn format_span(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m", s / 60),
        3600..=86_399 => format!("{}h {:02}m", s / 3600, s / 60 % 60),
        _ => format!("{}d {}h", s / 86_400, s / 3600 % 24),
    }
}

/// Último componente de una ruta, con `~` para la carpeta personal.
pub fn short_path(path: &str) -> String {
    if path.is_empty() {
        return "sin proyecto".into();
    }
    if let Some(home) = dirs::home_dir()
        && std::path::Path::new(path) == home
    {
        return "~".into();
    }
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("/")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(format_tokens(950), "950");
        assert_eq!(format_tokens(12_345), "12.3K");
        assert_eq!(format_tokens(99_960), "100K");
        assert_eq!(format_tokens(999_600), "1.0M");
        assert_eq!(format_tokens(5_616_393_327), "5,616M");
        assert_eq!(format_cost(0.0), "$0");
        assert_eq!(format_cost(0.004), "<$0.01");
        assert_eq!(format_cost(12.5), "$12.50");
        assert_eq!(format_cost(2055.6), "$2,056");
        assert_eq!(group(1_234_567), "1,234,567");
    }

    #[test]
    fn spans_and_paths() {
        assert_eq!(format_span(45_000), "45s");
        assert_eq!(format_span(3_720_000), "1h 02m");
        assert_eq!(format_span(90_000_000), "1d 1h");
        assert_eq!(short_path("/a/b/proyecto/"), "proyecto");
        assert_eq!(short_path("/"), "/");
        assert_eq!(short_path(""), "sin proyecto");
    }
}
