//! Traducción de pulsaciones a secuencias de escape (xterm + protocolo kitty).

use alacritty_terminal::term::TermMode;
use gpui::{Keystroke, Modifiers};

/// Parámetro de modificadores al estilo xterm (1 + máscara de bits).
fn modifier_param(m: &Modifiers) -> u8 {
    1 + (m.shift as u8) + ((m.alt as u8) << 1) + ((m.control as u8) << 2)
}

/// Devuelve los bytes que hay que enviar al PTY, o `None` si la pulsación debe
/// seguir hacia el sistema de entrada de texto (acentos, IME, texto normal).
pub fn to_escape(key: &Keystroke, mode: TermMode, option_as_meta: bool) -> Option<Vec<u8>> {
    let m = &key.modifiers;
    if m.platform {
        return platform_shortcut(key);
    }
    // AltGr llega como Ctrl+Alt en las distribuciones que GPUI no reconoce
    // (la latinoamericana, p. ej.): si escribe un carácter (@, #, €), es texto.
    if cfg!(windows) && m.control && m.alt && is_text(key.key_char.as_deref()) {
        return None;
    }
    // En Windows Alt no compone caracteres (eso es AltGr): siempre es Meta.
    let option_as_meta = option_as_meta || cfg!(windows);

    let kitty = mode.contains(TermMode::DISAMBIGUATE_ESC_CODES)
        || mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC);
    let report_all = mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC);
    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    let param = modifier_param(m);
    let modified = param > 1;

    let csi_u = |code: u32| {
        Some(if modified {
            format!("\x1b[{code};{param}u").into_bytes()
        } else {
            format!("\x1b[{code}u").into_bytes()
        })
    };
    // Flechas, Inicio y Fin.
    let cursor = |c: char| {
        Some(if modified {
            format!("\x1b[1;{param}{c}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        })
    };
    let tilde = |n: u8| {
        Some(if modified {
            format!("\x1b[{n};{param}~").into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        })
    };

    match key.key.as_str() {
        // Opción+flecha salta por palabras en zsh, bash y la mayoría de editores.
        "left" if m.alt && !m.control && !m.shift && !kitty => return Some(b"\x1bb".to_vec()),
        "right" if m.alt && !m.control && !m.shift && !kitty => return Some(b"\x1bf".to_vec()),
        "up" => return cursor('A'),
        "down" => return cursor('B'),
        "right" => return cursor('C'),
        "left" => return cursor('D'),
        "home" => return cursor('H'),
        "end" => return cursor('F'),
        "insert" => return tilde(2),
        "delete" => return tilde(3),
        "pageup" => return tilde(5),
        "pagedown" => return tilde(6),
        "f1" | "f2" | "f3" | "f4" => {
            let c = match key.key.as_str() {
                "f1" => 'P',
                "f2" => 'Q',
                "f3" => 'R',
                _ => 'S',
            };
            return Some(if modified {
                // F3 modificado choca con el informe de cursor: usa la forma con tilde.
                if c == 'R' {
                    format!("\x1b[13;{param}~").into_bytes()
                } else {
                    format!("\x1b[1;{param}{c}").into_bytes()
                }
            } else {
                format!("\x1bO{c}").into_bytes()
            });
        }
        "f5" => return tilde(15),
        "f6" => return tilde(17),
        "f7" => return tilde(18),
        "f8" => return tilde(19),
        "f9" => return tilde(20),
        "f10" => return tilde(21),
        "f11" => return tilde(23),
        "f12" => return tilde(24),
        "enter" => {
            if kitty && (modified || report_all) {
                return csi_u(13);
            }
            // Sin protocolo kitty, Shift/Opción+Enter inserta un salto de línea
            // tanto en zsh como en los agentes de IA.
            return Some(if m.shift || m.alt {
                b"\x1b\r".to_vec()
            } else {
                b"\r".to_vec()
            });
        }
        "tab" => {
            if kitty && (report_all || (modified && !(m.shift && param == 2))) {
                return csi_u(9);
            }
            return Some(if m.shift {
                b"\x1b[Z".to_vec()
            } else {
                b"\t".to_vec()
            });
        }
        "backspace" => {
            if kitty && (report_all || (modified && param != 2)) {
                return csi_u(127);
            }
            return Some(match (m.alt, m.control) {
                (true, _) => b"\x1b\x7f".to_vec(),
                (_, true) => b"\x08".to_vec(),
                _ => b"\x7f".to_vec(),
            });
        }
        "escape" => {
            return if kitty {
                csi_u(27)
            } else {
                Some(b"\x1b".to_vec())
            };
        }
        "space" if m.control => {
            return if kitty { csi_u(32) } else { Some(vec![0]) };
        }
        _ => {}
    }

    let single = single_char(&key.key);

    if m.control {
        let c = single?;
        if kitty {
            return csi_u(c as u32);
        }
        let byte = control_byte(c)?;
        return Some(if m.alt { vec![0x1b, byte] } else { vec![byte] });
    }

    if m.alt && option_as_meta {
        let c = single?;
        if kitty {
            return csi_u(c as u32);
        }
        let c = if m.shift { c.to_ascii_uppercase() } else { c };
        let mut out = vec![0x1b];
        out.extend(c.to_string().into_bytes());
        return Some(out);
    }

    if report_all && !m.alt {
        let c = single?;
        return csi_u(c as u32);
    }
    None
}

/// Atajos de edición con ⌘ que los usuarios de macOS esperan en cualquier campo.
fn platform_shortcut(key: &Keystroke) -> Option<Vec<u8>> {
    let m = &key.modifiers;
    if m.alt || m.control || m.shift {
        return None;
    }
    match key.key.as_str() {
        "left" => Some(vec![0x01]),      // inicio de línea
        "right" => Some(vec![0x05]),     // fin de línea
        "backspace" => Some(vec![0x15]), // borrar hasta el inicio
        _ => None,
    }
}

fn is_text(c: Option<&str>) -> bool {
    c.is_some_and(|c| !c.is_empty() && !c.chars().any(char::is_control))
}

fn single_char(key: &str) -> Option<char> {
    if key == "space" {
        return Some(' ');
    }
    let mut chars = key.chars();
    let c = chars.next()?;
    chars.next().is_none().then_some(c)
}

fn control_byte(c: char) -> Option<u8> {
    match c {
        'a'..='z' => Some(c as u8 - b'a' + 1),
        'A'..='Z' => Some(c as u8 - b'A' + 1),
        '@' | '2' | ' ' => Some(0),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '7' | '/' | '-' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn esc(s: &str, mode: TermMode) -> Option<String> {
        to_escape(&Keystroke::parse(s).unwrap(), mode, false).map(|b| String::from_utf8(b).unwrap())
    }

    const N: TermMode = TermMode::NONE;

    #[test]
    fn plain_text_goes_to_the_input_method() {
        for k in ["a", "shift-a", "ñ", "space"] {
            assert_eq!(esc(k, N), None, "{k}");
        }
        // ⌥2 escribe un carácter en macOS; en Windows eso es AltGr.
        assert_eq!(esc("alt-2", N).is_none(), cfg!(target_os = "macos"));
    }

    #[test]
    fn arrows_follow_application_mode() {
        assert_eq!(esc("up", N).unwrap(), "\x1b[A");
        assert_eq!(esc("up", TermMode::APP_CURSOR).unwrap(), "\x1bOA");
        assert_eq!(
            esc("ctrl-right", TermMode::APP_CURSOR).unwrap(),
            "\x1b[1;5C"
        );
        assert_eq!(esc("alt-left", N).unwrap(), "\x1bb");
    }

    #[test]
    fn control_keys() {
        assert_eq!(esc("ctrl-c", N).unwrap(), "\x03");
        assert_eq!(esc("ctrl-space", N).unwrap(), "\0");
        assert_eq!(esc("ctrl-alt-a", N).unwrap(), "\x1b\x01");
        assert_eq!(esc("shift-tab", N).unwrap(), "\x1b[Z");
        assert_eq!(esc("alt-backspace", N).unwrap(), "\x1b\x7f");
    }

    #[test]
    fn newline_inside_agents() {
        assert_eq!(esc("enter", N).unwrap(), "\r");
        assert_eq!(esc("shift-enter", N).unwrap(), "\x1b\r");
        assert_eq!(
            esc("shift-enter", TermMode::DISAMBIGUATE_ESC_CODES).unwrap(),
            "\x1b[13;2u"
        );
    }

    #[test]
    fn kitty_disambiguates() {
        let k = TermMode::DISAMBIGUATE_ESC_CODES;
        assert_eq!(esc("escape", k).unwrap(), "\x1b[27u");
        assert_eq!(esc("ctrl-c", k).unwrap(), "\x1b[99;5u");
        assert_eq!(esc("enter", k).unwrap(), "\r");
        assert_eq!(esc("shift-tab", k).unwrap(), "\x1b[Z");
        assert_eq!(esc("a", k), None);
        assert_eq!(
            esc("a", TermMode::REPORT_ALL_KEYS_AS_ESC).unwrap(),
            "\x1b[97u"
        );
    }

    #[test]
    fn mac_line_editing() {
        assert_eq!(esc("cmd-left", N).unwrap(), "\x01");
        assert_eq!(esc("cmd-backspace", N).unwrap(), "\x15");
        assert_eq!(esc("cmd-k", N), None);
        assert_eq!(esc("cmd-alt-left", N), None);
    }

    #[test]
    fn option_as_meta() {
        let k = Keystroke::parse("alt-f").unwrap();
        assert_eq!(to_escape(&k, N, true).unwrap(), b"\x1bf");
        // En Windows Alt no compone caracteres: siempre es Meta.
        let plain = to_escape(&k, N, false);
        assert_eq!(plain.is_some(), cfg!(windows));
    }

    #[test]
    fn function_keys() {
        assert_eq!(esc("f1", N).unwrap(), "\x1bOP");
        assert_eq!(esc("f5", N).unwrap(), "\x1b[15~");
        assert_eq!(esc("shift-f3", N).unwrap(), "\x1b[13;2~");
        assert_eq!(esc("delete", N).unwrap(), "\x1b[3~");
    }
}
