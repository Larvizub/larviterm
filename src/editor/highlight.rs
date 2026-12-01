//! Resaltado de sintaxis incremental. Cada línea guarda el estado con el que
//! acaba: tras una edición solo se recalcula hasta que ese estado coincide.

use std::ops::Range;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxSet};

use super::buffer::Change;
use super::language::Language;

/// Las líneas desmesuradas (archivos minificados) no se analizan.
const MAX_LINE: usize = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Token {
    Comment,
    Keyword,
    String,
    Escape,
    Number,
    Constant,
    Function,
    Type,
    Property,
    Tag,
    Attribute,
    Parameter,
    Operator,
    Heading,
    Link,
    Emphasis,
    Inserted,
    Deleted,
}

/// Todas las gramáticas, con los saltos de línea incluidos.
pub fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(two_face::syntax::extra_newlines)
}

/// Del ámbito más específico al más general: gana el primero que coincida.
fn rules() -> &'static [(Scope, Option<Token>)] {
    static RULES: OnceLock<Vec<(Scope, Option<Token>)>> = OnceLock::new();
    RULES.get_or_init(|| {
        use Token::*;
        [
            ("comment", Some(Comment)),
            ("punctuation.definition.comment", Some(Comment)),
            ("constant.character.escape", Some(Escape)),
            ("constant.other.placeholder", Some(Escape)),
            ("punctuation.definition.string", Some(String)),
            // El código dentro de una cadena no es cadena.
            ("meta.interpolation", None),
            ("meta.template.expression", None),
            ("source.js.embedded", None),
            ("string.unquoted.plain.out.yaml", Some(String)),
            ("string", Some(String)),
            ("constant.numeric", Some(Number)),
            ("constant.language", Some(Constant)),
            ("constant.other.color", Some(Number)),
            ("constant.other", Some(Constant)),
            ("constant", Some(Constant)),
            ("keyword.operator.word", Some(Keyword)),
            ("keyword.operator.new", Some(Keyword)),
            ("keyword.operator", Some(Operator)),
            ("keyword.other.unit", Some(Number)),
            ("keyword", Some(Keyword)),
            ("storage.type.function.arrow", Some(Operator)),
            ("storage.modifier.lifetime", Some(Parameter)),
            ("storage", Some(Keyword)),
            ("entity.name.function", Some(Function)),
            ("entity.name.macro", Some(Function)),
            ("entity.name.tag", Some(Tag)),
            ("entity.other.attribute-name", Some(Attribute)),
            ("entity.other.inherited-class", Some(Type)),
            ("entity.name.section", Some(Heading)),
            ("entity.name.heading", Some(Heading)),
            ("markup.heading", Some(Heading)),
            ("entity.name.class", Some(Type)),
            ("entity.name.type", Some(Type)),
            ("entity.name.struct", Some(Type)),
            ("entity.name.enum", Some(Type)),
            ("entity.name.union", Some(Type)),
            ("entity.name.trait", Some(Type)),
            ("entity.name.impl", Some(Type)),
            ("entity.name.interface", Some(Type)),
            ("entity.name.namespace", Some(Type)),
            ("entity.name.constant", Some(Constant)),
            ("entity.name", Some(Type)),
            ("variable.function", Some(Function)),
            ("variable.annotation", Some(Attribute)),
            ("variable.parameter", Some(Parameter)),
            ("variable.language", Some(Keyword)),
            ("variable.other.member", Some(Property)),
            ("variable.other.property", Some(Property)),
            ("variable.other.constant", Some(Constant)),
            ("support.function", Some(Function)),
            ("support.macro", Some(Function)),
            ("support.type.property-name", Some(Property)),
            ("support.constant", Some(Constant)),
            ("support.type", Some(Type)),
            ("support.class", Some(Type)),
            ("support", Some(Type)),
            ("meta.mapping.key", Some(Property)),
            ("meta.property-name", Some(Property)),
            ("markup.underline.link", Some(Link)),
            ("markup.inserted", Some(Inserted)),
            ("markup.deleted", Some(Deleted)),
            ("markup.raw", Some(String)),
            ("markup.bold", Some(Emphasis)),
            ("markup.italic", Some(Emphasis)),
            ("markup.list", None),
            ("meta.diff.header", Some(Heading)),
            ("meta.diff.range", Some(Function)),
        ]
        .into_iter()
        .map(|(name, token)| (Scope::new(name).expect("ámbito válido"), token))
        .collect()
    })
}

fn classify(stack: &ScopeStack) -> Option<Token> {
    let scopes = stack.as_slice();
    // Las claves de JSON son cadenas dentro de una clave: pesa la clave.
    static KEY: OnceLock<[Scope; 2]> = OnceLock::new();
    let keys = KEY.get_or_init(|| {
        ["meta.mapping.key", "meta.structure.dictionary.key"]
            .map(|s| Scope::new(s).expect("ámbito válido"))
    });
    if scopes
        .iter()
        .any(|s| keys.iter().any(|k| k.is_prefix_of(*s)))
    {
        return Some(Token::Property);
    }
    for scope in scopes.iter().rev() {
        if let Some((_, token)) = rules().iter().find(|(r, _)| r.is_prefix_of(*scope)) {
            return *token;
        }
    }
    None
}

type State = (ParseState, ScopeStack);

#[derive(Clone)]
struct Line {
    spans: Vec<(Range<usize>, Token)>,
    /// Estado al acabar la línea; `None` si aún no se ha analizado.
    end: Option<Box<State>>,
    stale: bool,
}

impl Line {
    fn new() -> Self {
        Self {
            spans: Vec::new(),
            end: None,
            stale: true,
        }
    }
}

pub struct Highlighter {
    start: Option<State>,
    lines: Vec<Line>,
    /// Ninguna línea anterior está pendiente.
    first_stale: usize,
}

impl Highlighter {
    /// Para texto plano no guarda nada.
    pub fn new(language: &Language, lines: usize) -> Self {
        let set = syntaxes();
        let start = set
            .find_syntax_by_name(language.syntax())
            .filter(|s| s.name != "Plain Text")
            .map(|s| (ParseState::new(s), ScopeStack::new()));
        Self {
            lines: match start {
                Some(_) => vec![Line::new(); lines],
                None => Vec::new(),
            },
            start,
            first_stale: 0,
        }
    }

    pub fn change(&mut self, c: Change) {
        if self.start.is_none() {
            return;
        }
        let to = (c.line + c.old).min(self.lines.len());
        // La última línea sustituida conserva su estado final: si coincide con
        // el nuevo, lo que sigue no cambia.
        let last_end = self
            .lines
            .get(to.wrapping_sub(1))
            .and_then(|l| l.end.clone());
        let keep = self
            .lines
            .get(c.line)
            .map(|l| l.spans.clone())
            .unwrap_or_default();
        let mut new = vec![Line::new(); c.new];
        // Mientras se recalcula se ve lo anterior, en lugar de parpadear.
        if let Some(first) = new.first_mut() {
            first.spans = keep;
        }
        if let Some(last) = new.last_mut() {
            last.end = last_end;
        }
        self.lines.splice(c.line..to, new);
        self.first_stale = self.first_stale.min(c.line);
    }

    /// Analiza hasta agotar el tiempo. Devuelve `true` si queda trabajo.
    pub fn advance(&mut self, text: &[String], budget: Duration) -> bool {
        let Some(start) = self.start.clone() else {
            return false;
        };
        debug_assert_eq!(text.len(), self.lines.len());
        let began = Instant::now();
        let mut i = self.first_stale;
        let mut steps = 0;
        while i < self.lines.len() {
            if !self.lines[i].stale {
                i += 1;
                continue;
            }
            let mut state = match i {
                0 => start.clone(),
                _ => match &self.lines[i - 1].end {
                    Some(s) => (**s).clone(),
                    None => start.clone(),
                },
            };
            let spans = parse(&mut state, &text[i]);
            let line = &mut self.lines[i];
            let changed = line.end.as_deref() != Some(&state);
            line.spans = spans;
            line.stale = false;
            if changed {
                line.end = Some(Box::new(state));
                if let Some(next) = self.lines.get_mut(i + 1) {
                    next.stale = true;
                }
            }
            i += 1;
            steps += 1;
            if steps % 8 == 0 && began.elapsed() > budget {
                self.first_stale = i;
                return true;
            }
        }
        self.first_stale = self.lines.len();
        false
    }

    pub fn spans(&self, line: usize) -> &[(Range<usize>, Token)] {
        self.lines
            .get(line)
            .map(|l| l.spans.as_slice())
            .unwrap_or_default()
    }
}

fn parse(state: &mut State, line: &str) -> Vec<(Range<usize>, Token)> {
    if line.len() > MAX_LINE {
        return Vec::new();
    }
    let (parser, stack) = state;
    let text = format!("{line}\n");
    let Ok(ops) = parser.parse_line(&text, syntaxes()) else {
        return Vec::new();
    };
    let mut spans: Vec<(Range<usize>, Token)> = Vec::new();
    let mut from = 0;
    let mut push = |range: Range<usize>, stack: &ScopeStack| {
        let range = range.start..range.end.min(line.len());
        if range.is_empty() {
            return;
        }
        let Some(token) = classify(stack) else { return };
        match spans.last_mut() {
            Some((last, t)) if *t == token && last.end == range.start => last.end = range.end,
            _ => spans.push((range, token)),
        }
    };
    for (at, op) in ops {
        push(from..at, stack);
        from = at.max(from);
        if stack.apply(&op).is_err() {
            break;
        }
    }
    push(from..line.len(), stack);
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::buffer::{Buffer, pos};
    use crate::editor::language;

    fn all(text: &str, lang: &str) -> Vec<Vec<(String, Token)>> {
        let lines: Vec<String> = text.split('\n').map(String::from).collect();
        let mut h = Highlighter::new(language::by_name(lang), lines.len());
        while h.advance(&lines, Duration::from_secs(1)) {}
        lines
            .iter()
            .enumerate()
            .map(|(i, l)| {
                h.spans(i)
                    .iter()
                    .map(|(r, t)| (l[r.clone()].to_string(), *t))
                    .collect()
            })
            .collect()
    }

    fn token(text: &str, lang: &str, word: &str) -> Option<Token> {
        all(text, lang)
            .into_iter()
            .flatten()
            .find(|(w, _)| w.contains(word))
            .map(|x| x.1)
    }

    #[test]
    fn common_tokens() {
        let rust = "// nota\nfn saludar(n: u32) -> String { let x = \"hola\"; 42 }";
        assert_eq!(token(rust, "Rust", "nota"), Some(Token::Comment));
        assert_eq!(token(rust, "Rust", "fn"), Some(Token::Keyword));
        assert_eq!(token(rust, "Rust", "saludar"), Some(Token::Function));
        assert_eq!(token(rust, "Rust", "hola"), Some(Token::String));
        assert_eq!(token(rust, "Rust", "42"), Some(Token::Number));
        let ts = "const a: Foo = `x ${b.c} y`;";
        assert_eq!(token(ts, "TypeScript", "const"), Some(Token::Keyword));
        assert_ne!(token(ts, "TypeScript", "b.c"), Some(Token::String));
        assert_eq!(
            token("{\"clave\": \"valor\"}", "JSON", "clave"),
            Some(Token::Property)
        );
        assert_eq!(
            token("{\"clave\": \"valor\"}", "JSON", "valor"),
            Some(Token::String)
        );
        assert_eq!(token("<p class=\"a\">x</p>", "HTML", "p"), Some(Token::Tag));
        assert_eq!(
            token("# Título", "Markdown", "Título"),
            Some(Token::Heading)
        );
        assert_eq!(token("a = 1 # x", "Python", "x"), Some(Token::Comment));
    }

    #[test]
    fn state_crosses_lines_and_converges() {
        let mut b = Buffer::new(
            "let a = 1;\nlet b = 2;\nlet c = 3;",
            language::by_name("Rust"),
        );
        let mut h = Highlighter::new(b.language, b.len());
        let run = |h: &mut Highlighter, b: &mut Buffer| {
            for c in b.take_changes() {
                h.change(c);
            }
            while h.advance(b.lines(), Duration::from_secs(1)) {}
        };
        run(&mut h, &mut b);
        let before = h.spans(2).to_vec();
        // Abrir un comentario de bloque afecta a todo lo que sigue.
        b.move_to(pos(0, 0), false);
        b.paste("/* ");
        run(&mut h, &mut b);
        assert_eq!(h.spans(2), &[(0..10, Token::Comment)]);
        b.undo();
        run(&mut h, &mut b);
        assert_eq!(h.spans(2), before.as_slice());
    }

    /// El resultado incremental es idéntico al de analizarlo todo de nuevo.
    #[test]
    fn incremental_equals_full() {
        let mut seed = 99u64;
        let mut rnd = |n: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((seed >> 33) % n.max(1) as u64) as usize
        };
        let pieces = [
            "/*", "*/", "\"", "\n", "fn x() {", "}", "// c", "'a'", "ñ", " ",
        ];
        let mut b = Buffer::new(
            "fn main() {\n    let s = \"a\";\n    /* b\n    c */\n}\n",
            language::by_name("Rust"),
        );
        let mut h = Highlighter::new(b.language, b.len());
        for round in 0..250 {
            let l = rnd(b.len());
            let a = b.clamp(pos(l, rnd(b.line(l).len() + 1)));
            b.move_to(a, false);
            match rnd(4) {
                0 => b.delete_forward(),
                1 => b.backspace(),
                2 => drop(b.undo()),
                _ => b.paste(pieces[rnd(pieces.len())]),
            }
            for c in b.take_changes() {
                h.change(c);
            }
            // A veces se interrumpe a medias, como en la app.
            if round % 3 == 0 {
                h.advance(b.lines(), Duration::ZERO);
                continue;
            }
            while h.advance(b.lines(), Duration::from_secs(1)) {}
            let mut full = Highlighter::new(b.language, b.len());
            while full.advance(b.lines(), Duration::from_secs(1)) {}
            for i in 0..b.len() {
                assert_eq!(h.spans(i), full.spans(i), "línea {i}\n{}", b.text());
            }
        }
    }

    #[test]
    fn huge_lines_are_left_alone() {
        let text = format!("let a = \"{}\";\nlet b = 1;", "x".repeat(MAX_LINE));
        let got = all(&text, "Rust");
        assert!(got[0].is_empty() && !got[1].is_empty());
    }

    /// `cargo test --release highlight_speed -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn highlight_speed() {
        for file in ["src/ui/workspace.rs", "README.md", "src/ui/chrome.rs"] {
            let text = std::fs::read_to_string(file).unwrap();
            let lines: Vec<String> = text.split('\n').map(String::from).collect();
            let t = Instant::now();
            let mut h = Highlighter::new(
                language::detect(std::path::Path::new(file), ""),
                lines.len(),
            );
            let set = t.elapsed();
            let t = Instant::now();
            while h.advance(&lines, Duration::from_millis(4)) {}
            println!(
                "{file}: {} líneas en {:?} (gramáticas {set:?})",
                lines.len(),
                t.elapsed()
            );
        }
    }
}
