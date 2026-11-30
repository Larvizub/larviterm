//! Limpieza del texto de las conversaciones antes de indexarlo.

/// Un pegado enorme no mejora la búsqueda y engorda el índice.
pub const MAX_TEXT: usize = 8_000;

/// Deja solo lo que escribió la persona. `None` si la línea es interna del
/// agente (avisos, salidas de comandos, resúmenes automáticos…).
pub fn clean_prompt(text: &str) -> Option<String> {
    const INTERNAL: [&str; 9] = [
        "<task-notification",
        "<local-command-stdout",
        "<local-command-stderr",
        "<bash-stdout",
        "<bash-stderr",
        "<fork-boilerplate",
        "<user-prompt-submit-hook",
        "<artifact-content",
        "[Request interrupted",
    ];
    let text = text.trim();
    if INTERNAL.iter().any(|p| text.starts_with(p)) {
        return None;
    }
    if let Some(command) = between(text, "<bash-input>", "</bash-input>") {
        return non_empty(&format!("! {command}"));
    }
    if let Some(name) = between(text, "<command-name>", "</command-name>") {
        let args = between(text, "<command-args>", "</command-args>").unwrap_or_default();
        return non_empty(&format!("{} {args}", name.trim()));
    }
    let mut out = remove_blocks(text, "system-reminder");
    for tag in [
        "ide_opened_file",
        "ide_selection",
        "environment_context",
        "user_instructions",
    ] {
        out = remove_blocks(&out, tag);
    }
    non_empty(&strip_tags(&out, "pasted_content"))
}

pub fn clean_reply(text: &str) -> Option<String> {
    non_empty(&remove_blocks(text, "system-reminder"))
}

fn non_empty(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let mut end = text.len().min(MAX_TEXT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    Some(text[..end].to_string())
}

fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = text.find(open)? + open.len();
    let end = start + text[start..].find(close)?;
    Some(&text[start..end])
}

/// Quita `<tag …>…</tag>` con su contenido.
fn remove_blocks(text: &str, tag: &str) -> String {
    let (open, close) = (format!("<{tag}"), format!("</{tag}>"));
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(&open) {
        out.push_str(&rest[..start]);
        match rest[start..].find(&close) {
            Some(end) => rest = &rest[start + end + close.len()..],
            // Sin cierre: lo que queda es del bloque.
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// Quita las etiquetas pero conserva su contenido.
fn strip_tags(text: &str, tag: &str) -> String {
    let (open, close) = (format!("<{tag}"), format!("</{tag}>"));
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(&open) {
        out.push_str(&rest[..start]);
        rest = match rest[start..].find('>') {
            Some(end) => &rest[start + end + 1..],
            None => "",
        };
    }
    out.push_str(rest);
    out.replace(&close, "")
}

/// Primera línea útil, para usarla de título.
pub fn headline(text: &str) -> String {
    let line = text
        .lines()
        .map(|l| l.trim().trim_start_matches(['#', '-', '*', '>', ' ']))
        .find(|l| !l.is_empty())
        .unwrap_or_default();
    let mut out: String = line.chars().take(120).collect();
    if line.chars().count() > 120 {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_the_person_wrote() {
        let s = |t: &str| clean_prompt(t);
        assert_eq!(s("  hola  ").as_deref(), Some("hola"));
        assert_eq!(
            s("<bash-input>ls -la</bash-input>").as_deref(),
            Some("! ls -la")
        );
        assert_eq!(
            s("<command-name>/review</command-name><command-args>12</command-args>").as_deref(),
            Some("/review 12")
        );
        assert_eq!(
            s("<system-reminder>secreto</system-reminder>arregla esto").as_deref(),
            Some("arregla esto")
        );
        assert_eq!(
            s("mira <pasted_content id=\"a1\">el log</pasted_content> ya").as_deref(),
            Some("mira el log ya")
        );
        assert_eq!(s("a < b y c > d").as_deref(), Some("a < b y c > d"));
    }

    #[test]
    fn drops_internal_lines() {
        for t in [
            "",
            "   ",
            "<task-notification>x</task-notification>",
            "<bash-stdout>x</bash-stdout>",
            "[Request interrupted by user]",
            "<system-reminder>solo esto</system-reminder>",
            "<system-reminder>sin cierre",
        ] {
            assert_eq!(clean_prompt(t), None, "{t}");
        }
    }

    #[test]
    fn long_text_is_cut_on_a_character() {
        let t = clean_prompt(&"ñ".repeat(MAX_TEXT)).unwrap();
        assert!(t.len() <= MAX_TEXT && t.chars().all(|c| c == 'ñ'));
    }

    #[test]
    fn headlines() {
        assert_eq!(headline("\n\n## Título\nresto"), "Título");
        assert_eq!(headline(""), "");
        assert!(headline(&"a".repeat(500)).ends_with('…'));
    }
}
