//! Lectura del historial del shell para la búsqueda de comandos.

use std::path::Path;

const MAX_ENTRIES: usize = 3_000;

/// Comandos del historial del shell, del más reciente al más antiguo, sin repetir.
pub fn load(home: &Path) -> Vec<String> {
    // PSReadLine: las líneas que siguen a la anterior terminan en acento grave.
    #[cfg(windows)]
    if let Some(path) = dirs::data_dir()
        .map(|d| d.join(r"Microsoft\Windows\PowerShell\PSReadLine\ConsoleHost_history.txt"))
        && let Ok(raw) = std::fs::read(path)
    {
        return parse_lines(&String::from_utf8_lossy(&raw), '`');
    }
    let zdot = std::env::var_os("ZDOTDIR").map(std::path::PathBuf::from);
    let candidates = [
        zdot.map(|d| d.join(".zsh_history")),
        Some(home.join(".zsh_history")),
        Some(home.join(".bash_history")),
    ];
    for path in candidates.into_iter().flatten() {
        if let Ok(raw) = std::fs::read(&path) {
            return parse(&raw);
        }
    }
    Vec::new()
}

fn parse(raw: &[u8]) -> Vec<String> {
    parse_lines(&String::from_utf8_lossy(&unmetafy(raw)), '\\')
}

fn parse_lines(text: &str, continuation: char) -> Vec<String> {
    let mut entries: Vec<String> = Vec::new();
    let mut continued = false;
    for line in text.lines() {
        // Una barra final une la línea siguiente al mismo comando.
        let (body, more) = match line.strip_suffix(continuation) {
            Some(b) => (b, true),
            None => (line, false),
        };
        if continued {
            if let Some(last) = entries.last_mut() {
                last.push('\n');
                last.push_str(body);
            }
        } else {
            entries.push(strip_timestamp(body).to_string());
        }
        continued = more;
    }
    let mut seen = std::collections::HashSet::new();
    entries
        .into_iter()
        .rev()
        .map(|e| e.trim().to_string())
        .filter(|e| !e.is_empty() && seen.insert(e.clone()))
        .take(MAX_ENTRIES)
        .collect()
}

/// Formato extendido de zsh: `: 1700000000:0;comando`.
fn strip_timestamp(line: &str) -> &str {
    let Some((meta, command)) = line.strip_prefix(": ").and_then(|r| r.split_once(';')) else {
        return line;
    };
    let numeric = meta.bytes().all(|b| b.is_ascii_digit() || b == b':');
    if numeric { command } else { line }
}

/// zsh escapa ciertos bytes como 0x83 seguido del byte XOR 32.
fn unmetafy(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut bytes = raw.iter();
    while let Some(&b) = bytes.next() {
        match (b, bytes.as_slice().first()) {
            (0x83, Some(&next)) => {
                out.push(next ^ 0x20);
                bytes.next();
            }
            _ => out.push(b),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zsh_extended_format() {
        let raw = b": 1700000000:0;ls\n: 1700000001:2;git status\n: 1700000002:0;ls\n";
        assert_eq!(parse(raw), vec!["ls", "git status"]);
    }

    #[test]
    fn plain_and_multiline() {
        let raw = b"echo a;b\nfor i in 1 2; do\\\necho $i\\\ndone\n: no es marca; x\n";
        assert_eq!(
            parse(raw),
            vec![
                ": no es marca; x",
                "for i in 1 2; do\necho $i\ndone",
                "echo a;b"
            ]
        );
    }

    #[test]
    fn metafied_utf8() {
        // «ñ» es C3 B1; zsh no la escapa, pero sí bytes como 0x83–0xA2.
        let mut raw = b"echo ".to_vec();
        raw.extend([0xc3, 0x83, 0xa1 ^ 0x20, b'\n']);
        assert_eq!(parse(&raw), vec!["echo á"]);
        assert_eq!(unmetafy(&[0x83]), vec![0x83]);
    }

    #[test]
    fn missing_history_is_empty() {
        assert!(load(Path::new("/no/existe")).is_empty() || std::env::var_os("ZDOTDIR").is_some());
    }
}
