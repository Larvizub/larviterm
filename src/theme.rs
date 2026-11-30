//! Temas. Todos los colores de la interfaz salen de aquí.

use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use gpui::{App, Global, Hsla, Rgba, rgb, rgba};

use crate::agents::AgentKind;

#[derive(Clone)]
pub struct Theme {
    pub id: &'static str,
    pub name: &'static str,
    pub is_dark: bool,
    /// Fondo de la ventana (admite transparencia).
    pub backdrop: u32,
    pub surface: u32,
    pub raised: u32,
    pub hover: u32,
    pub border: u32,
    pub border_strong: u32,
    pub text: u32,
    pub muted: u32,
    pub faint: u32,
    pub accent: u32,
    /// Texto sobre el color de acento.
    pub on_accent: u32,
    pub good: u32,
    pub warning: u32,
    pub critical: u32,
    pub term_fg: u32,
    pub cursor: u32,
    pub ansi: [u32; 16],
    /// Orden fijo: Claude, Codex, OpenCode, Gemini, Cursor, resto.
    /// Validado para daltonismo y contraste sobre `surface`.
    pub series: [u32; 6],
    /// Rampa secuencial de un solo tono, de "casi cero" a máximo.
    pub heat: [u32; 5],
}

impl Global for Theme {}

pub const THEMES: [Theme; 3] = [LARVA, MEDIANOCHE, PAPEL];

const LARVA: Theme = Theme {
    id: "larva",
    name: "Larva",
    is_dark: true,
    backdrop: 0x070b0c,
    surface: 0x0e1416,
    raised: 0x161e21,
    hover: 0x1d272b,
    border: 0x1c2629,
    border_strong: 0x32424a,
    text: 0xe4ece9,
    muted: 0x93a5a0,
    faint: 0x64756f,
    accent: 0xb5ee6d,
    on_accent: 0x12200a,
    good: 0x4cc38a,
    warning: 0xf0b23e,
    critical: 0xf0716b,
    term_fg: 0xdbe5e1,
    cursor: 0xb5ee6d,
    ansi: [
        0x3d4c52, 0xf0716b, 0x7bd88f, 0xe8c15a, 0x6cb0f5, 0xc792ea, 0x5fd3c6, 0xc9d4d0, 0x6f8288,
        0xff8f89, 0x9be9ac, 0xf7d778, 0x92c7ff, 0xdbb0f7, 0x86e8dc, 0xf1f7f4,
    ],
    series: [0xd97757, 0x3987e5, 0x199e70, 0xc98500, 0xd55181, 0x9085e9],
    heat: [0x162024, 0x2a4420, 0x47712f, 0x74a646, 0xb5ee6d],
};

const MEDIANOCHE: Theme = Theme {
    id: "medianoche",
    name: "Medianoche",
    is_dark: true,
    backdrop: 0x0a0b10,
    surface: 0x10121a,
    raised: 0x191c27,
    hover: 0x222634,
    border: 0x1f2331,
    border_strong: 0x383f57,
    text: 0xe6e8f2,
    muted: 0x9aa1b8,
    faint: 0x69708a,
    accent: 0x7cc4ff,
    on_accent: 0x071824,
    good: 0x4cc38a,
    warning: 0xf0b23e,
    critical: 0xf2727f,
    term_fg: 0xdcdfec,
    cursor: 0x7cc4ff,
    ansi: [
        0x414962, 0xf2727f, 0x85d996, 0xebc46c, 0x79aef7, 0xc49af2, 0x6ad0dd, 0xc8cddd, 0x747c98,
        0xff929c, 0xa5ebb2, 0xf8d98c, 0x9fc7ff, 0xd9b8fb, 0x92e5ef, 0xf3f5fb,
    ],
    series: [0xd97757, 0x3987e5, 0x199e70, 0xc98500, 0xd55181, 0x9085e9],
    heat: [0x191d2a, 0x1d3a5c, 0x2a5f97, 0x4a92d6, 0x8fcfff],
};

const PAPEL: Theme = Theme {
    id: "papel",
    name: "Papel",
    is_dark: false,
    backdrop: 0xeceee9,
    surface: 0xfbfcf9,
    raised: 0xf1f3ee,
    hover: 0xe5e8e1,
    border: 0xdfe3db,
    border_strong: 0xb4bcb0,
    text: 0x1b2420,
    muted: 0x56635d,
    faint: 0x7f8b85,
    accent: 0x3f7d17,
    on_accent: 0xffffff,
    good: 0x1c7f4f,
    warning: 0xa16a00,
    critical: 0xc2382f,
    term_fg: 0x232c28,
    cursor: 0x3f7d17,
    ansi: [
        0x2a332f, 0xc2382f, 0x2c7a3f, 0x926500, 0x1f62b8, 0x8a3fb0, 0x0f7a76, 0x6b7771, 0x55615b,
        0xd44b41, 0x38914e, 0xa87600, 0x2f76d0, 0x9d52c4, 0x178f8a, 0x3a4540,
    ],
    series: [0xd5633c, 0x2a73cf, 0x0b8a63, 0xa97000, 0xc23d70, 0x6f5fd6],
    heat: [0xe6eae2, 0xc3dba9, 0x93bd69, 0x659a38, 0x3f7d17],
};

impl Theme {
    pub fn by_id(id: &str) -> Theme {
        THEMES
            .iter()
            .find(|t| t.id == id)
            .unwrap_or(&THEMES[0])
            .clone()
    }

    pub fn series_color(&self, agent: AgentKind) -> Hsla {
        hex(self.series[agent.series_slot()])
    }

    /// Resaltado translúcido para superficies que dejan ver el fondo.
    pub fn wash(&self, level: f32) -> Hsla {
        // Sobre papel, la misma veladura pesa más que sobre un fondo oscuro.
        alpha(self.text, if self.is_dark { level } else { level * 0.55 })
    }

    /// Color RGB para un índice de la paleta del terminal (0–255 y especiales).
    pub fn palette(&self, index: usize) -> Rgb {
        let value = match index {
            0..=15 => self.ansi[index],
            16..=231 => {
                let i = index - 16;
                let level = |v: usize| if v == 0 { 0u32 } else { 55 + v as u32 * 40 };
                (level(i / 36) << 16) | (level(i / 6 % 6) << 8) | level(i % 6)
            }
            232..=255 => {
                let v = 8 + (index as u32 - 232) * 10;
                (v << 16) | (v << 8) | v
            }
            256 => self.term_fg,
            257 => self.surface,
            258 => self.cursor,
            259..=266 => dim_hex(self.ansi[index - 259]),
            267 => self.text,
            268 => dim_hex(self.term_fg),
            _ => self.term_fg,
        };
        Rgb {
            r: (value >> 16) as u8,
            g: (value >> 8) as u8,
            b: value as u8,
        }
    }

    pub fn resolve(
        &self,
        color: Color,
        overrides: &alacritty_terminal::term::color::Colors,
    ) -> Rgb {
        let index = match color {
            Color::Spec(rgb) => return rgb,
            Color::Indexed(i) => i as usize,
            Color::Named(named) => match named {
                NamedColor::Foreground => 256,
                NamedColor::Background => 257,
                NamedColor::Cursor => 258,
                other => other as usize,
            },
        };
        overrides[index].unwrap_or_else(|| self.palette(index))
    }
}

fn dim_hex(v: u32) -> u32 {
    let f = |c: u32| (c * 66 / 100) & 0xff;
    (f(v >> 16 & 0xff) << 16) | (f(v >> 8 & 0xff) << 8) | f(v & 0xff)
}

pub fn to_hsla(c: Rgb) -> Hsla {
    Rgba {
        r: c.r as f32 / 255.0,
        g: c.g as f32 / 255.0,
        b: c.b as f32 / 255.0,
        a: 1.0,
    }
    .into()
}

pub fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

pub fn alpha(value: u32, a: f32) -> Hsla {
    rgba((value << 8) | (a.clamp(0.0, 1.0) * 255.0) as u32).into()
}

pub trait ActiveTheme {
    fn theme(&self) -> &Theme;
}

impl ActiveTheme for App {
    fn theme(&self) -> &Theme {
        self.global::<Theme>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xterm_cube_and_greys() {
        let t = Theme::by_id("larva");
        let p = t.palette(196);
        assert_eq!((p.r, p.g, p.b), (255, 0, 0));
        let p = t.palette(232);
        assert_eq!((p.r, p.g, p.b), (8, 8, 8));
        let p = t.palette(231);
        assert_eq!((p.r, p.g, p.b), (255, 255, 255));
    }

    #[test]
    fn unknown_theme_falls_back() {
        assert_eq!(Theme::by_id("nope").id, "larva");
    }
}
