//! Observador de secuencias OSC que el emulador VT no expone.
//!
//! No modifica el flujo: recorre los bytes y avisa en qué posición termina cada
//! secuencia de interés, para asociarla con el estado exacto del cursor.

const MAX_OSC: usize = 16 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mark {
    /// OSC 133;A — empieza el prompt.
    PromptStart,
    /// OSC 133;B — termina el prompt, empieza la línea de comando.
    CommandStart,
    /// OSC 133;C — el comando empieza a ejecutarse. Fish adjunta su texto aquí.
    OutputStart(Option<String>),
    /// OSC 133;D[;código] — el comando terminó.
    CommandEnd(Option<i32>),
    /// OSC 6973;cmd;<hex> — texto del comando, enviado por nuestra integración.
    CommandText(String),
    /// OSC 7 — directorio de trabajo.
    Cwd(String),
    /// OSC 9 / OSC 777 — notificación de un programa.
    Notification(String),
}

#[derive(Default)]
enum State {
    #[default]
    Ground,
    Escape,
    Osc,
    /// Dentro de OSC tras un ESC: se espera `\`.
    OscEscape,
}

#[derive(Default)]
pub struct Scanner {
    state: State,
    buf: Vec<u8>,
}

impl Scanner {
    /// Procesa `bytes` y llama a `emit(fin, marca)`, donde `fin` es el índice
    /// justo después del terminador de la secuencia.
    pub fn scan(&mut self, bytes: &[u8], mut emit: impl FnMut(usize, Mark)) {
        for (i, &b) in bytes.iter().enumerate() {
            match self.state {
                State::Ground => {
                    if b == 0x1b {
                        self.state = State::Escape;
                    }
                }
                State::Escape => {
                    self.state = match b {
                        b']' => {
                            self.buf.clear();
                            State::Osc
                        }
                        0x1b => State::Escape,
                        _ => State::Ground,
                    };
                }
                State::Osc => match b {
                    0x07 => {
                        if let Some(mark) = parse(&self.buf) {
                            emit(i + 1, mark);
                        }
                        self.state = State::Ground;
                    }
                    0x1b => self.state = State::OscEscape,
                    // CAN y SUB abortan la secuencia.
                    0x18 | 0x1a => self.state = State::Ground,
                    _ if self.buf.len() >= MAX_OSC => self.state = State::Ground,
                    _ => self.buf.push(b),
                },
                State::OscEscape => {
                    if b == b'\\'
                        && let Some(mark) = parse(&self.buf)
                    {
                        emit(i + 1, mark);
                    }
                    self.state = match b {
                        b']' => {
                            self.buf.clear();
                            State::Osc
                        }
                        0x1b => State::Escape,
                        _ => State::Ground,
                    };
                }
            }
        }
    }
}

fn parse(raw: &[u8]) -> Option<Mark> {
    let text = std::str::from_utf8(raw).ok()?;
    let (code, rest) = text.split_once(';')?;
    match code {
        "133" => {
            let (kind, args) = rest.split_once(';').unwrap_or((rest, ""));
            match kind {
                "A" => Some(Mark::PromptStart),
                "B" => Some(Mark::CommandStart),
                "C" => Some(Mark::OutputStart(
                    args.split(';')
                        .find_map(|a| a.strip_prefix("cmdline_url="))
                        .and_then(percent_decode),
                )),
                "D" => Some(Mark::CommandEnd(
                    args.split(';').next().and_then(|c| c.parse().ok()),
                )),
                _ => None,
            }
        }
        "6973" => {
            let hex = rest.strip_prefix("cmd;")?;
            Some(Mark::CommandText(decode_hex(hex)?))
        }
        "7" => Some(Mark::Cwd(parse_file_url(rest)?)),
        // OSC 9;4 es la barra de progreso de ConEmu, no una notificación.
        "9" if !rest.starts_with("4;") && !rest.is_empty() => {
            Some(Mark::Notification(rest.to_string()))
        }
        "777" => {
            let body = rest.strip_prefix("notify;")?;
            let (title, message) = body.split_once(';').unwrap_or((body, ""));
            Some(Mark::Notification(if message.is_empty() {
                title.to_string()
            } else {
                message.to_string()
            }))
        }
        _ => None,
    }
}

fn decode_hex(hex: &str) -> Option<String> {
    if !hex.len().is_multiple_of(2) || !hex.is_ascii() {
        return None;
    }
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect::<Option<Vec<_>>>()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn parse_file_url(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("file://")
        .or_else(|| url.strip_prefix("kitty-shell-cwd://"))?;
    let path = percent_decode(&rest[rest.find('/')?..])?;
    if cfg!(windows) {
        return Some(windows_path(&path).unwrap_or(path));
    }
    Some(path)
}

/// En Windows la URL lleva la unidad: `/C:/Users/x` → `C:\Users\x`.
fn windows_path(path: &str) -> Option<String> {
    let rest = path.strip_prefix('/')?;
    let b = rest.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':').then(|| rest.replace('/', "\\"))
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = bytes.get(i + 1..i + 3)
            && let Ok(hex) = std::str::from_utf8(hex)
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(chunks: &[&[u8]]) -> Vec<(usize, Mark)> {
        let mut s = Scanner::default();
        let mut out = Vec::new();
        for c in chunks {
            s.scan(c, |i, m| out.push((i, m)));
        }
        out
    }

    #[test]
    fn recognizes_prompt_marks_with_both_terminators() {
        let got = all(&[b"hi\x1b]133;A\x07$ \x1b]133;B\x1b\\ls\x1b]133;D;127\x07"]);
        assert_eq!(
            got,
            vec![
                (10, Mark::PromptStart),
                (21, Mark::CommandStart),
                (35, Mark::CommandEnd(Some(127))),
            ]
        );
    }

    #[test]
    fn survives_split_across_reads() {
        let got = all(&[b"\x1b", b"]13", b"3;C\x1b", b"\\x"]);
        assert_eq!(got, vec![(1, Mark::OutputStart(None))]);
        let fish = all(&[b"\x1b]133;C;cmdline_url=ls%20-la\x07"]);
        assert_eq!(fish[0].1, Mark::OutputStart(Some("ls -la".into())));
    }

    #[test]
    fn windows_urls_become_drive_paths() {
        assert_eq!(
            windows_path("/C:/Users/a b").as_deref(),
            Some(r"C:\Users\a b")
        );
        assert_eq!(windows_path("/C:/").as_deref(), Some(r"C:\"));
        assert_eq!(windows_path("/Users/x"), None);
    }

    #[test]
    fn decodes_command_and_cwd() {
        let got = all(&[b"\x1b]6973;cmd;6c73c3b1\x07\x1b]7;file://mac/Users/a%20b/%C3%B1\x07"]);
        assert_eq!(got[0].1, Mark::CommandText("lsñ".into()));
        assert_eq!(got[1].1, Mark::Cwd("/Users/a b/ñ".into()));
    }

    #[test]
    fn notifications_but_not_progress() {
        let got = all(&[b"\x1b]9;listo\x07\x1b]9;4;1;50\x07\x1b]777;notify;T;cuerpo\x07"]);
        assert_eq!(
            got.into_iter().map(|g| g.1).collect::<Vec<_>>(),
            vec![
                Mark::Notification("listo".into()),
                Mark::Notification("cuerpo".into())
            ]
        );
    }

    #[test]
    fn ignores_malformed_and_unbounded() {
        assert!(all(&[b"\x1b]6973;cmd;zz\x07\x1b]6973;cmd;abc\x07\x1b]133;Z\x07"]).is_empty());
        assert!(all(&[b"\x1b]133;A\x18\x07"]).is_empty());
        let mut big = b"\x1b]133;A".to_vec();
        big.extend(std::iter::repeat_n(b'x', MAX_OSC + 10));
        big.push(0x07);
        assert!(all(&[&big]).is_empty());
        // y se recupera después
        let got = all(&[&big, b"\x1b]133;A\x07"]);
        assert_eq!(got.len(), 1);
    }

    #[test]
    fn missing_exit_code_is_none() {
        assert_eq!(all(&[b"\x1b]133;D\x07"])[0].1, Mark::CommandEnd(None));
    }
}
