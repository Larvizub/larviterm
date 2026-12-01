//! Texto editable por líneas: cursor, selección, historial y las órdenes
//! habituales de un editor de código. Sin interfaz.

use std::time::{Duration, Instant};

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthChar;

use super::language::Language;

/// Pausa que separa dos grupos de escritura al deshacer.
const PAUSE: Duration = Duration::from_millis(900);

/// Posición: línea y byte dentro de ella.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

pub fn pos(line: usize, col: usize) -> Pos {
    Pos { line, col }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Pos,
    pub head: Pos,
}

impl Selection {
    pub fn at(p: Pos) -> Self {
        Self { anchor: p, head: p }
    }

    pub fn start(&self) -> Pos {
        self.anchor.min(self.head)
    }

    pub fn end(&self) -> Pos {
        self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Indent {
    Tabs,
    Spaces(usize),
}

impl Indent {
    pub fn unit(self) -> String {
        match self {
            Indent::Tabs => "\t".into(),
            Indent::Spaces(n) => " ".repeat(n),
        }
    }

    /// Columnas que avanza un tabulador en pantalla.
    pub fn width(self) -> usize {
        match self {
            Indent::Tabs => 4,
            Indent::Spaces(n) => n.max(1),
        }
    }
}

/// Líneas sustituidas por una edición, para el resaltado.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Change {
    pub line: usize,
    pub old: usize,
    pub new: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Typing,
    Deleting,
    Other,
}

#[derive(Clone, Debug)]
struct Edit {
    start: Pos,
    removed: String,
    inserted: String,
}

#[derive(Clone, Debug)]
struct Group {
    edits: Vec<Edit>,
    before: Selection,
    after: Selection,
    kind: Kind,
    at: Instant,
}

pub struct Buffer {
    lines: Vec<String>,
    pub sel: Selection,
    /// Columna visual que se conserva al subir y bajar.
    goal: Option<usize>,
    /// Texto en composición (acentos, IME).
    pub marked: Option<(Pos, Pos)>,
    pub indent: Indent,
    pub language: &'static Language,
    undo: Vec<Group>,
    redo: Vec<Group>,
    /// Tamaño del historial al guardar; `None` si ese punto se perdió.
    saved: Option<usize>,
    pub revision: u64,
    changes: Vec<Change>,
}

impl Buffer {
    pub fn new(text: &str, language: &'static Language) -> Self {
        let lines: Vec<String> = text.split('\n').map(str::to_string).collect();
        let indent = detect_indent(&lines).unwrap_or(language.indent);
        Self {
            lines,
            sel: Selection::default(),
            goal: None,
            marked: None,
            indent,
            language,
            undo: Vec::new(),
            redo: Vec::new(),
            saved: Some(0),
            revision: 0,
            changes: Vec::new(),
        }
    }

    // --- Consulta ---------------------------------------------------------------

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn line(&self, i: usize) -> &str {
        self.lines.get(i).map(String::as_str).unwrap_or_default()
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn end(&self) -> Pos {
        let line = self.lines.len() - 1;
        pos(line, self.lines[line].len())
    }

    pub fn head(&self) -> Pos {
        self.sel.head
    }

    pub fn is_dirty(&self) -> bool {
        self.saved != Some(self.undo.len())
    }

    pub fn mark_saved(&mut self) {
        self.saved = Some(self.undo.len());
    }

    pub fn take_changes(&mut self) -> Vec<Change> {
        std::mem::take(&mut self.changes)
    }

    pub fn slice(&self, a: Pos, b: Pos) -> String {
        if a.line == b.line {
            return self.lines[a.line][a.col..b.col].to_string();
        }
        let mut out = self.lines[a.line][a.col..].to_string();
        for l in &self.lines[a.line + 1..b.line] {
            out.push('\n');
            out.push_str(l);
        }
        out.push('\n');
        out.push_str(&self.lines[b.line][..b.col]);
        out
    }

    pub fn selected(&self) -> String {
        self.slice(self.sel.start(), self.sel.end())
    }

    /// Ajusta a una posición válida.
    pub fn clamp(&self, p: Pos) -> Pos {
        let line = p.line.min(self.lines.len() - 1);
        let text = &self.lines[line];
        let mut col = p.col.min(text.len());
        while !text.is_char_boundary(col) {
            col -= 1;
        }
        pos(line, col)
    }

    /// Columna en pantalla de un byte: los tabuladores y los caracteres anchos
    /// ocupan más de una.
    pub fn visual(&self, p: Pos) -> usize {
        visual_col(&self.line(p.line)[..p.col], self.indent.width())
    }

    pub fn col_at_visual(&self, line: usize, col: usize) -> usize {
        let tab = self.indent.width();
        let mut at = 0;
        for (i, c) in self.line(line).char_indices() {
            let w = char_width(c, at, tab);
            // La mitad más cercana decide, como al pulsar con el ratón.
            if at + w.div_ceil(2) > col {
                return i;
            }
            at += w;
        }
        self.line(line).len()
    }

    // --- Movimiento ---------------------------------------------------------------

    pub fn move_to(&mut self, p: Pos, extend: bool) {
        let p = self.clamp(p);
        self.sel.head = p;
        if !extend {
            self.sel.anchor = p;
        }
        self.goal = None;
    }

    pub fn select(&mut self, anchor: Pos, head: Pos) {
        self.sel = Selection {
            anchor: self.clamp(anchor),
            head: self.clamp(head),
        };
        self.goal = None;
    }

    pub fn select_all(&mut self) {
        self.select(Pos::default(), self.end());
    }

    pub fn prev(&self, p: Pos) -> Pos {
        if p.col > 0 {
            let text = &self.lines[p.line][..p.col];
            let g = text.graphemes(true).next_back().map_or(0, str::len);
            return pos(p.line, p.col - g);
        }
        if p.line > 0 {
            return pos(p.line - 1, self.lines[p.line - 1].len());
        }
        p
    }

    pub fn next(&self, p: Pos) -> Pos {
        let text = &self.lines[p.line][p.col..];
        if let Some(g) = text.graphemes(true).next() {
            return pos(p.line, p.col + g.len());
        }
        if p.line + 1 < self.lines.len() {
            return pos(p.line + 1, 0);
        }
        p
    }

    pub fn left(&mut self, extend: bool) {
        let to = if !extend && !self.sel.is_empty() {
            self.sel.start()
        } else {
            self.prev(self.sel.head)
        };
        self.move_to(to, extend);
    }

    pub fn right(&mut self, extend: bool) {
        let to = if !extend && !self.sel.is_empty() {
            self.sel.end()
        } else {
            self.next(self.sel.head)
        };
        self.move_to(to, extend);
    }

    pub fn vertical(&mut self, delta: isize, extend: bool) {
        let head = self.sel.head;
        let goal = self.goal.unwrap_or_else(|| self.visual(head));
        let target = head.line as isize + delta;
        let to = if target < 0 {
            Pos::default()
        } else if target as usize >= self.lines.len() {
            self.end()
        } else {
            let line = target as usize;
            pos(line, self.col_at_visual(line, goal))
        };
        self.move_to(to, extend);
        self.goal = Some(goal);
    }

    pub fn word_left(&self, p: Pos) -> Pos {
        if p.col == 0 {
            return self.prev(p);
        }
        let chars: Vec<(usize, char)> = self.lines[p.line][..p.col].char_indices().collect();
        let mut i = chars.len();
        while i > 0 && class(chars[i - 1].1) == Class::Space {
            i -= 1;
        }
        if i > 0 {
            let c = class(chars[i - 1].1);
            while i > 0 && class(chars[i - 1].1) == c {
                i -= 1;
            }
        }
        pos(p.line, chars.get(i).map_or(0, |c| c.0))
    }

    pub fn word_right(&self, p: Pos) -> Pos {
        let text = &self.lines[p.line];
        if p.col == text.len() {
            return self.next(p);
        }
        let mut chars = text[p.col..].char_indices().peekable();
        while chars.next_if(|c| class(c.1) == Class::Space).is_some() {}
        if let Some((_, first)) = chars.peek().copied() {
            let c = class(first);
            while chars.next_if(|x| class(x.1) == c).is_some() {}
        }
        let col = chars.peek().map_or(text.len(), |c| p.col + c.0);
        pos(p.line, col)
    }

    /// Inicio de la línea; si ya está en la sangría, la columna cero.
    pub fn home(&mut self, extend: bool) {
        let head = self.sel.head;
        let indent = indentation(&self.lines[head.line]).len();
        let col = if head.col == indent { 0 } else { indent };
        self.move_to(pos(head.line, col), extend);
    }

    pub fn end_of_line(&mut self, extend: bool) {
        let line = self.sel.head.line;
        self.move_to(pos(line, self.lines[line].len()), extend);
    }

    pub fn word_at(&self, p: Pos) -> (Pos, Pos) {
        let text = &self.lines[p.line];
        let at = text[p.col..]
            .chars()
            .next()
            .or_else(|| text[..p.col].chars().next_back());
        let Some(c) = at.map(class) else {
            return (p, p);
        };
        let start = text[..p.col]
            .char_indices()
            .rev()
            .take_while(|x| class(x.1) == c)
            .last()
            .map_or(p.col, |x| x.0);
        let end = text[p.col..]
            .char_indices()
            .find(|x| class(x.1) != c)
            .map_or(text.len(), |x| p.col + x.0);
        (pos(p.line, start), pos(p.line, end))
    }

    /// Líneas tocadas por la selección. Una selección que acaba justo al
    /// principio de una línea no la incluye.
    pub fn selected_lines(&self) -> std::ops::RangeInclusive<usize> {
        let (a, b) = (self.sel.start(), self.sel.end());
        let last = if b.line > a.line && b.col == 0 {
            b.line - 1
        } else {
            b.line
        };
        a.line..=last
    }

    // --- Edición --------------------------------------------------------------------

    /// Sustituye sin tocar el historial. Devuelve dónde acaba lo insertado.
    fn splice(&mut self, a: Pos, b: Pos, text: &str) -> Pos {
        let tail = self.lines[b.line][b.col..].to_string();
        let mut parts = text.split('\n');
        let first = parts.next().unwrap_or_default();
        let head = &mut self.lines[a.line];
        head.truncate(a.col);
        head.push_str(first);
        let mut added: Vec<String> = parts.map(str::to_string).collect();
        let end = match added.last_mut() {
            Some(last) => {
                let col = last.len();
                last.push_str(&tail);
                pos(a.line + added.len(), col)
            }
            None => {
                let col = self.lines[a.line].len();
                self.lines[a.line].push_str(&tail);
                pos(a.line, col)
            }
        };
        self.changes.push(Change {
            line: a.line,
            old: b.line - a.line + 1,
            new: added.len() + 1,
        });
        self.lines.splice(a.line + 1..=b.line, added);
        self.revision += 1;
        end
    }

    /// Aplica ediciones (de atrás hacia delante si son varias) como un solo paso
    /// del historial. Después hay que fijar la selección con `finish`.
    fn apply(&mut self, kind: Kind, edits: Vec<(Pos, Pos, String)>) -> Option<Pos> {
        let before = self.sel;
        let mut done = Vec::new();
        let mut end = None;
        for (a, b, text) in edits {
            if a == b && text.is_empty() {
                continue;
            }
            let removed = self.slice(a, b);
            end = Some(self.splice(a, b, &text));
            done.push(Edit {
                start: a,
                removed,
                inserted: text,
            });
        }
        if done.is_empty() {
            return end;
        }
        self.redo.clear();
        if self.saved.is_some_and(|s| s > self.undo.len()) {
            self.saved = None;
        }
        let now = Instant::now();
        let joinable = kind != Kind::Other
            && self.saved != Some(self.undo.len())
            && self.undo.last().is_some_and(|g| {
                g.kind == kind && g.after == before && now.duration_since(g.at) < PAUSE
            });
        match self.undo.last_mut().filter(|_| joinable) {
            Some(group) => {
                group.edits.extend(done);
                group.at = now;
            }
            None => self.undo.push(Group {
                edits: done,
                before,
                after: before,
                kind,
                at: now,
            }),
        }
        self.goal = None;
        self.marked = None;
        end
    }

    fn finish(&mut self, sel: Selection) {
        self.sel = Selection {
            anchor: self.clamp(sel.anchor),
            head: self.clamp(sel.head),
        };
        if let Some(g) = self.undo.last_mut() {
            g.after = self.sel;
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(group) = self.undo.pop() else {
            return false;
        };
        for e in group.edits.iter().rev() {
            let end = advance(e.start, &e.inserted);
            self.splice(e.start, end, &e.removed);
        }
        self.sel = group.before;
        self.redo.push(group);
        self.goal = None;
        self.marked = None;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(group) = self.redo.pop() else {
            return false;
        };
        for e in &group.edits {
            let end = advance(e.start, &e.removed);
            self.splice(e.start, end, &e.inserted);
        }
        self.sel = group.after;
        self.undo.push(group);
        self.goal = None;
        self.marked = None;
        true
    }

    /// Cambia un tramo y deja el cursor detrás.
    pub fn replace(&mut self, a: Pos, b: Pos, text: &str) {
        let end = self.apply(Kind::Other, vec![(a, b, text.to_string())]);
        if let Some(end) = end {
            self.finish(Selection::at(end));
        }
    }

    /// Varias sustituciones a la vez (ordenadas de principio a fin).
    pub fn replace_many(&mut self, ranges: &[(Pos, Pos)], text: &str) {
        let edits = ranges
            .iter()
            .rev()
            .map(|(a, b)| (*a, *b, text.to_string()))
            .collect();
        let head = self.sel.head;
        self.apply(Kind::Other, edits);
        self.finish(Selection::at(head));
    }

    /// Sustituye todo el contenido (recarga desde el disco) conservando el sitio.
    pub fn set_text(&mut self, text: &str) {
        let keep = self.sel.head;
        // Solo lo que cambia: así el resaltado y el historial son mínimos.
        let new: Vec<&str> = text.split('\n').collect();
        let same = self
            .lines
            .iter()
            .zip(&new)
            .take_while(|(a, b)| a.as_str() == **b)
            .count();
        if same == self.lines.len() && same == new.len() {
            return;
        }
        let limit = self.lines.len().min(new.len()) - same;
        let tail = self
            .lines
            .iter()
            .rev()
            .zip(new.iter().rev())
            .take(limit)
            .take_while(|(a, b)| a.as_str() == **b)
            .count();
        // Siempre queda al menos una línea a cada lado de la que partir.
        let (first, last) = (same.saturating_sub(1), self.lines.len() - tail);
        let start = if same > 0 {
            pos(first, self.lines[first].len())
        } else {
            Pos::default()
        };
        let (end, middle) = if same > 0 {
            let end = pos(last - 1, self.lines[last - 1].len());
            let mut m = String::new();
            for l in &new[same..new.len() - tail] {
                m.push('\n');
                m.push_str(l);
            }
            (end, m)
        } else if tail > 0 {
            let mut m = String::new();
            for l in &new[..new.len() - tail] {
                m.push_str(l);
                m.push('\n');
            }
            (pos(last, 0), m)
        } else {
            (self.end(), text.to_string())
        };
        self.apply(Kind::Other, vec![(start, end, middle)]);
        self.finish(Selection::at(keep));
    }

    /// Texto escrito por la persona: pares automáticos incluidos.
    pub fn type_text(&mut self, text: &str) {
        let mut chars = text.chars();
        let single = chars.next().filter(|_| chars.next().is_none());
        if let Some(c) = single
            && self.type_pair(c)
        {
            return;
        }
        self.insert(text, Kind::Typing);
    }

    fn insert(&mut self, text: &str, kind: Kind) {
        let (a, b) = (self.sel.start(), self.sel.end());
        // Escribir encima de una selección es otro paso.
        let kind = if a == b { kind } else { Kind::Other };
        if let Some(end) = self.apply(kind, vec![(a, b, text.to_string())]) {
            self.finish(Selection::at(end));
        }
    }

    pub fn paste(&mut self, text: &str) {
        self.insert(&text.replace("\r\n", "\n").replace('\r', "\n"), Kind::Other);
    }

    fn type_pair(&mut self, c: char) -> bool {
        const PAIRS: [(char, char); 6] = [
            ('(', ')'),
            ('[', ']'),
            ('{', '}'),
            ('"', '"'),
            ('\'', '\''),
            ('`', '`'),
        ];
        if !self.language.pairs {
            return false;
        }
        let head = self.sel.head;
        let line = &self.lines[head.line];
        let next = line[head.col..].chars().next();
        let prev = line[..head.col].chars().next_back();
        // Escribir el cierre que ya está delante lo salta.
        if self.sel.is_empty() && next == Some(c) && PAIRS.iter().any(|p| p.1 == c) {
            self.move_to(pos(head.line, head.col + c.len_utf8()), false);
            return true;
        }
        let Some((open, close)) = PAIRS.iter().find(|p| p.0 == c).copied() else {
            return false;
        };
        let quote = open == close;
        if !self.sel.is_empty() {
            let (a, b) = (self.sel.start(), self.sel.end());
            let inner = self.selected();
            let after = advance(advance(a, &open.to_string()), &inner);
            self.apply(Kind::Other, vec![(a, b, format!("{open}{inner}{close}"))]);
            self.finish(Selection {
                anchor: advance(a, &open.to_string()),
                head: after,
            });
            return true;
        }
        let free = next.is_none_or(|n| n.is_whitespace() || ")]},;:".contains(n));
        let word = prev.is_some_and(|p| p.is_alphanumeric() || p == open || p == '\\');
        if !free || (quote && word) {
            return false;
        }
        self.apply(Kind::Typing, vec![(head, head, format!("{open}{close}"))]);
        self.finish(Selection::at(advance(head, &open.to_string())));
        true
    }

    pub fn newline(&mut self) {
        let (a, b) = (self.sel.start(), self.sel.end());
        let line = &self.lines[a.line];
        let base: String = indentation(line).chars().take(a.col).collect();
        let before = line[..a.col].trim_end();
        let after = self.lines[b.line][b.col..].trim_start();
        let opens = before.ends_with(['{', '[', '(']) || before.ends_with(self.language.opens);
        let closes = opens && after.starts_with(['}', ']', ')']);
        let deeper = if opens {
            format!("{base}{}", self.indent.unit())
        } else {
            base.clone()
        };
        let text = if closes {
            format!("\n{deeper}\n{base}")
        } else {
            format!("\n{deeper}")
        };
        self.apply(Kind::Other, vec![(a, b, text)]);
        self.finish(Selection::at(pos(a.line + 1, deeper.len())));
    }

    pub fn backspace(&mut self) {
        if !self.sel.is_empty() {
            return self.delete_selection();
        }
        let head = self.sel.head;
        let line = &self.lines[head.line];
        // Par vacío: se van los dos.
        let around = (
            line[..head.col].chars().next_back(),
            line[head.col..].chars().next(),
        );
        let pair = matches!(
            around,
            (Some('('), Some(')'))
                | (Some('['), Some(']'))
                | (Some('{'), Some('}'))
                | (Some('"'), Some('"'))
                | (Some('\''), Some('\''))
                | (Some('`'), Some('`'))
        ) && self.language.pairs;
        if pair {
            return self.delete(pos(head.line, head.col - 1), pos(head.line, head.col + 1));
        }
        // Dentro de la sangría se borra un nivel entero.
        if let Indent::Spaces(n) = self.indent
            && head.col > 0
            && line[..head.col].bytes().all(|b| b == b' ')
        {
            let back = match head.col % n {
                0 => n,
                r => r,
            };
            return self.delete(pos(head.line, head.col - back.min(head.col)), head);
        }
        self.delete(self.prev(head), head);
    }

    pub fn delete_forward(&mut self) {
        if !self.sel.is_empty() {
            return self.delete_selection();
        }
        let head = self.sel.head;
        self.delete(head, self.next(head));
    }

    pub fn delete_selection(&mut self) {
        let (a, b) = (self.sel.start(), self.sel.end());
        self.apply(Kind::Other, vec![(a, b, String::new())]);
        self.finish(Selection::at(a));
    }

    pub fn delete(&mut self, a: Pos, b: Pos) {
        if a != b {
            self.apply(Kind::Deleting, vec![(a, b, String::new())]);
            self.finish(Selection::at(a));
        }
    }

    pub fn delete_word_left(&mut self) {
        if !self.sel.is_empty() {
            return self.delete_selection();
        }
        self.delete(self.word_left(self.sel.head), self.sel.head);
    }

    pub fn delete_word_right(&mut self) {
        if !self.sel.is_empty() {
            return self.delete_selection();
        }
        self.delete(self.sel.head, self.word_right(self.sel.head));
    }

    pub fn delete_to_line_start(&mut self) {
        if !self.sel.is_empty() {
            return self.delete_selection();
        }
        let head = self.sel.head;
        let from = if head.col == 0 {
            self.prev(head)
        } else {
            pos(head.line, 0)
        };
        self.delete(from, head);
    }

    pub fn delete_to_line_end(&mut self) {
        let head = self.sel.head;
        let end = pos(head.line, self.lines[head.line].len());
        self.delete(head, if head == end { self.next(head) } else { end });
    }

    /// Tabulador: sangra las líneas elegidas o avanza hasta la siguiente parada.
    pub fn tab(&mut self) {
        if self.sel.start().line != self.sel.end().line {
            return self.indent_lines();
        }
        let text = match self.indent {
            Indent::Tabs => "\t".to_string(),
            Indent::Spaces(n) => {
                let at = self.visual(self.sel.start());
                " ".repeat(n - at % n)
            }
        };
        self.insert(&text, Kind::Typing);
    }

    fn each_line(&mut self, edit: impl Fn(&str) -> Option<(usize, usize, String)>) {
        let lines = self.selected_lines();
        let mut sel = self.sel;
        let mut edits = Vec::new();
        for i in lines.rev() {
            let Some((from, to, text)) = edit(&self.lines[i]) else {
                continue;
            };
            for p in [&mut sel.anchor, &mut sel.head] {
                if p.line == i && p.col >= from {
                    // El cursor sigue pegado al texto que tenía delante.
                    p.col = if p.col >= to {
                        p.col - (to - from) + text.len()
                    } else {
                        from
                    };
                }
            }
            edits.push((pos(i, from), pos(i, to), text));
        }
        if !edits.is_empty() {
            self.apply(Kind::Other, edits);
            self.finish(sel);
        }
    }

    pub fn indent_lines(&mut self) {
        let unit = self.indent.unit();
        self.each_line(|l| (!l.trim().is_empty()).then(|| (0, 0, unit.clone())));
    }

    pub fn outdent_lines(&mut self) {
        let width = self.indent.width();
        self.each_line(|l| {
            let n = if l.starts_with('\t') {
                1
            } else {
                l.bytes().take(width).take_while(|b| *b == b' ').count()
            };
            (n > 0).then(|| (0, n, String::new()))
        });
    }

    /// Comenta o descomenta las líneas elegidas.
    pub fn toggle_comment(&mut self) {
        let Some((open, close)) = self.language.comment else {
            return;
        };
        let used: Vec<&str> = self
            .selected_lines()
            .map(|i| self.lines[i].as_str())
            .filter(|l| !l.trim().is_empty())
            .collect();
        if used.is_empty() {
            return;
        }
        let commented = used.iter().all(|l| l.trim_start().starts_with(open));
        let column = used.iter().map(|l| indentation(l).len()).min().unwrap_or(0);
        if commented {
            if !close.is_empty() {
                self.each_line(|l| {
                    let end = l.trim_end().len();
                    let body = l.trim_end().strip_suffix(close)?;
                    Some((body.trim_end_matches(' ').len(), end, String::new()))
                });
            }
            self.each_line(|l| {
                let at = indentation(l).len();
                let rest = l[at..].strip_prefix(open)?;
                let space = usize::from(rest.starts_with(' '));
                Some((at, at + open.len() + space, String::new()))
            });
        } else {
            if !close.is_empty() {
                self.each_line(|l| {
                    (!l.trim().is_empty()).then(|| (l.len(), l.len(), format!(" {close}")))
                });
            }
            self.each_line(|l| {
                (!l.trim().is_empty()).then(|| (column, column, format!("{open} ")))
            });
        }
    }

    pub fn move_lines(&mut self, down: bool) {
        let lines = self.selected_lines();
        let (a, b) = (*lines.start(), *lines.end());
        if (down && b + 1 >= self.lines.len()) || (!down && a == 0) {
            return;
        }
        let block = self.lines[a..=b].join("\n");
        let (from, to, text) = if down {
            let next = &self.lines[b + 1];
            (
                pos(a, 0),
                pos(b + 1, next.len()),
                format!("{next}\n{block}"),
            )
        } else {
            let prev = &self.lines[a - 1];
            (
                pos(a - 1, 0),
                pos(b, self.lines[b].len()),
                format!("{block}\n{prev}"),
            )
        };
        let mut sel = self.sel;
        for p in [&mut sel.anchor, &mut sel.head] {
            p.line = if down { p.line + 1 } else { p.line - 1 };
        }
        self.apply(Kind::Other, vec![(from, to, text)]);
        self.finish(sel);
    }

    pub fn duplicate_lines(&mut self) {
        let lines = self.selected_lines();
        let (a, b) = (*lines.start(), *lines.end());
        let block = self.lines[a..=b].join("\n");
        let end = pos(b, self.lines[b].len());
        let mut sel = self.sel;
        for p in [&mut sel.anchor, &mut sel.head] {
            p.line += b - a + 1;
        }
        self.apply(Kind::Other, vec![(end, end, format!("\n{block}"))]);
        self.finish(sel);
    }

    pub fn delete_lines(&mut self) {
        let lines = self.selected_lines();
        let (a, b) = (*lines.start(), *lines.end());
        let (from, to) = if b + 1 < self.lines.len() {
            (pos(a, 0), pos(b + 1, 0))
        } else if a > 0 {
            (
                pos(a - 1, self.lines[a - 1].len()),
                pos(b, self.lines[b].len()),
            )
        } else {
            (Pos::default(), self.end())
        };
        self.apply(Kind::Other, vec![(from, to, String::new())]);
        self.finish(Selection::at(pos(a, 0)));
    }

    /// Lo que copia ⌘C: la selección o, si no hay, la línea entera.
    pub fn copy(&self) -> String {
        if self.sel.is_empty() {
            format!("{}\n", self.lines[self.sel.head.line])
        } else {
            self.selected()
        }
    }

    pub fn cut(&mut self) -> String {
        let text = self.copy();
        if self.sel.is_empty() {
            self.delete_lines();
        } else {
            self.delete_selection();
        }
        text
    }

    /// Paréntesis o llave que empareja con el que hay junto al cursor.
    pub fn matching_bracket(&self) -> Option<(Pos, Pos)> {
        const OPEN: &str = "([{";
        const CLOSE: &str = ")]}";
        const LIMIT: usize = 3_000;
        let head = self.sel.head;
        let line = &self.lines[head.line];
        let here = line[head.col..]
            .chars()
            .next()
            .filter(|c| OPEN.contains(*c) || CLOSE.contains(*c))
            .map(|c| (head, c));
        let (at, c) = here.or_else(|| {
            let c = line[..head.col].chars().next_back()?;
            (OPEN.contains(c) || CLOSE.contains(c)).then(|| (pos(head.line, head.col - 1), c))
        })?;
        let mut depth = 0;
        if let Some(k) = OPEN.find(c) {
            let close = CLOSE.as_bytes()[k];
            let below = self.lines.iter().enumerate().skip(at.line).take(LIMIT);
            for (i, line) in below {
                let from = if i == at.line { at.col } else { 0 };
                for (j, b) in line.bytes().enumerate().skip(from) {
                    if b == c as u8 {
                        depth += 1;
                    } else if b == close {
                        depth -= 1;
                        if depth == 0 {
                            return Some((at, pos(i, j)));
                        }
                    }
                }
            }
        } else {
            let k = CLOSE.find(c)?;
            let open = OPEN.as_bytes()[k];
            for i in (at.line.saturating_sub(LIMIT)..=at.line).rev() {
                let to = if i == at.line {
                    at.col + 1
                } else {
                    self.lines[i].len()
                };
                for (j, b) in self.lines[i].as_bytes()[..to].iter().enumerate().rev() {
                    if *b == c as u8 {
                        depth += 1;
                    } else if *b == open {
                        depth -= 1;
                        if depth == 0 {
                            return Some((pos(i, j), at));
                        }
                    }
                }
            }
        }
        None
    }

    // --- IME --------------------------------------------------------------------------

    /// El sistema de entrada solo ve la línea del cursor: con archivos grandes,
    /// contar todo el documento en cada tecla sería lento.
    pub fn ime_line(&self) -> &str {
        &self.lines[self.sel.head.line]
    }

    pub fn ime_range(&self, range: Option<(usize, usize)>) -> (Pos, Pos) {
        let line = self.sel.head.line;
        match range {
            Some((a, b)) => {
                let text = &self.lines[line];
                (
                    pos(line, from_utf16(text, a)),
                    pos(line, from_utf16(text, b)),
                )
            }
            None => self.marked.unwrap_or((self.sel.start(), self.sel.end())),
        }
    }

    pub fn ime_insert(&mut self, range: Option<(usize, usize)>, text: &str) {
        if range.is_none() && self.marked.is_none() {
            return self.type_text(text);
        }
        let (a, b) = self.ime_range(range);
        self.marked = None;
        if let Some(end) = self.apply(Kind::Typing, vec![(a, b, text.to_string())]) {
            self.finish(Selection::at(end));
        }
    }

    pub fn ime_mark(
        &mut self,
        range: Option<(usize, usize)>,
        text: &str,
        selected: Option<(usize, usize)>,
    ) {
        let (a, b) = self.ime_range(range);
        let Some(end) = self.apply(Kind::Typing, vec![(a, b, text.to_string())]) else {
            self.marked = None;
            return;
        };
        self.finish(Selection::at(end));
        if !text.is_empty() {
            self.marked = Some((a, end));
        }
        if let Some((from, to)) = selected {
            let at = |u| pos(a.line, a.col + from_utf16(text, u));
            self.sel = Selection {
                anchor: at(from),
                head: at(to),
            };
            if let Some(g) = self.undo.last_mut() {
                g.after = self.sel;
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Space,
    Word,
    Punctuation,
}

fn class(c: char) -> Class {
    if c.is_whitespace() {
        Class::Space
    } else if c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Punctuation
    }
}

pub fn indentation(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// Dónde acaba un texto que empieza en `p`.
pub fn advance(p: Pos, text: &str) -> Pos {
    match text.rfind('\n') {
        Some(last) => pos(p.line + text.matches('\n').count(), text.len() - last - 1),
        None => pos(p.line, p.col + text.len()),
    }
}

pub fn char_width(c: char, at: usize, tab: usize) -> usize {
    if c == '\t' {
        tab - at % tab
    } else {
        c.width().unwrap_or(0)
    }
}

pub fn visual_col(text: &str, tab: usize) -> usize {
    text.chars().fold(0, |at, c| at + char_width(c, at, tab))
}

pub fn from_utf16(text: &str, units: usize) -> usize {
    let mut seen = 0;
    for (i, c) in text.char_indices() {
        if seen >= units {
            return i;
        }
        seen += c.len_utf16();
    }
    text.len()
}

pub fn to_utf16(text: &str, byte: usize) -> usize {
    text[..byte].encode_utf16().count()
}

/// Sangría que usa el archivo: tabuladores o el salto más común de espacios.
fn detect_indent(lines: &[String]) -> Option<Indent> {
    let mut tabs = 0;
    let mut steps = [0usize; 9];
    let mut previous = 0;
    for l in lines.iter().take(2_000).filter(|l| !l.trim().is_empty()) {
        if l.starts_with('\t') {
            tabs += 1;
            continue;
        }
        let n = l.len() - l.trim_start_matches(' ').len();
        let step = n.abs_diff(previous);
        // Un espacio suelto es alineación (comentarios de bloque), no sangría.
        if (2..=8).contains(&step) {
            steps[step] += 1;
        }
        previous = n;
    }
    let (size, count) = (2..=8)
        .map(|n| (n, steps[n]))
        .max_by_key(|(n, c)| (*c, std::cmp::Reverse(*n)))?;
    if tabs > count {
        Some(Indent::Tabs)
    } else if count > 0 {
        Some(Indent::Spaces(size))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::language;

    fn buf(text: &str) -> Buffer {
        Buffer::new(text, language::by_name("Rust"))
    }

    fn at(b: &mut Buffer, line: usize, col: usize) {
        b.move_to(pos(line, col), false);
    }

    #[test]
    fn typing_and_undo_group_by_pauses() {
        let mut b = buf("");
        for c in ["h", "o", "l", "a"] {
            b.type_text(c);
        }
        assert_eq!((b.text().as_str(), b.is_dirty()), ("hola", true));
        assert!(b.undo());
        assert_eq!((b.text().as_str(), b.is_dirty()), ("", false));
        assert!(!b.undo());
        assert!(b.redo());
        assert_eq!((b.text().as_str(), b.head()), ("hola", pos(0, 4)));
        assert!(!b.redo());
    }

    #[test]
    fn dirty_follows_the_saved_point() {
        let mut b = buf("a");
        at(&mut b, 0, 1);
        b.type_text("b");
        b.mark_saved();
        // Lo escrito tras guardar no se une a lo anterior.
        b.type_text("c");
        assert!(b.is_dirty());
        b.undo();
        assert_eq!((b.text().as_str(), b.is_dirty()), ("ab", false));
        b.undo();
        assert!(b.is_dirty());
        // El punto guardado se pierde al tomar otro camino.
        b.type_text("z");
        b.undo();
        assert!(b.is_dirty());
        b.redo();
        assert!(b.is_dirty());
    }

    #[test]
    fn movement_by_grapheme_word_and_line() {
        let mut b = buf("let año = «👨‍👩‍👧»;\n\tfin");
        at(&mut b, 0, 0);
        assert_eq!(b.word_right(pos(0, 0)), pos(0, 3));
        assert_eq!(b.word_right(pos(0, 3)), pos(0, "let año".len()));
        assert_eq!(b.word_left(pos(0, 8)), pos(0, 4));
        let family = pos(0, "let año = «".len());
        let after = b.next(family);
        assert_eq!(
            after.col,
            "let año = «👨‍👩‍👧".len(),
            "un emoji compuesto es un paso"
        );
        assert_eq!(b.prev(after), family);
        let end = b.end();
        assert_eq!(b.next(end), end);
        assert_eq!(b.prev(Pos::default()), Pos::default());
        at(&mut b, 1, 3);
        b.home(false);
        assert_eq!(b.head(), pos(1, 1));
        b.home(false);
        assert_eq!(b.head(), pos(1, 0));
    }

    #[test]
    fn vertical_keeps_the_column() {
        let mut b = buf("1234567890\n12\n\t567890");
        b.indent = Indent::Spaces(4);
        at(&mut b, 0, 6);
        b.vertical(1, false);
        assert_eq!(b.head(), pos(1, 2));
        b.vertical(1, false);
        assert_eq!(b.head(), pos(2, 3), "el tabulador ocupa cuatro columnas");
        b.vertical(1, false);
        assert_eq!(b.head(), b.end());
        b.vertical(-9, true);
        assert_eq!((b.sel.head, b.sel.anchor), (Pos::default(), pos(2, 7)));
    }

    #[test]
    fn newline_indents() {
        let mut b = buf("fn a() {}");
        b.indent = Indent::Spaces(4);
        at(&mut b, 0, 8);
        b.newline();
        assert_eq!(b.text(), "fn a() {\n    \n}");
        assert_eq!(b.head(), pos(1, 4));
        b.type_text("x");
        b.newline();
        assert_eq!(b.text(), "fn a() {\n    x\n    \n}");
        let mut p = Buffer::new("def f():", language::by_name("Python"));
        p.move_to(p.end(), false);
        p.newline();
        assert_eq!(p.text(), "def f():\n    ");
        // Antes de la sangría no se duplica.
        let mut c = buf("    x");
        at(&mut c, 0, 0);
        c.newline();
        assert_eq!(c.text(), "\n    x");
    }

    #[test]
    fn pairs_close_skip_wrap_and_vanish() {
        let mut b = buf("");
        b.type_text("(");
        assert_eq!((b.text().as_str(), b.head()), ("()", pos(0, 1)));
        b.type_text(")");
        assert_eq!((b.text().as_str(), b.head()), ("()", pos(0, 2)));
        at(&mut b, 0, 1);
        b.backspace();
        assert_eq!(b.text(), "");
        b.type_text("don");
        b.type_text("'");
        assert_eq!(b.text(), "don'", "un apóstrofo no abre comillas");
        let mut w = buf("hola mundo");
        w.select(pos(0, 0), pos(0, 4));
        w.type_text("\"");
        assert_eq!(
            (w.text().as_str(), w.selected().as_str()),
            ("\"hola\" mundo", "hola")
        );
        let mut x = buf("ab");
        at(&mut x, 0, 0);
        x.type_text("(");
        assert_eq!(x.text(), "(ab", "pegado a una palabra no se cierra");
        let mut plain = Buffer::new("", language::by_name("Plain Text"));
        plain.type_text("(");
        assert_eq!(plain.text(), "(");
    }

    #[test]
    fn backspace_removes_an_indent_level() {
        let mut b = buf("        x");
        b.indent = Indent::Spaces(4);
        at(&mut b, 0, 8);
        b.backspace();
        assert_eq!(b.text(), "    x");
        at(&mut b, 0, 3);
        b.backspace();
        assert_eq!(b.text(), " x");
        at(&mut b, 0, 0);
        b.backspace();
        assert_eq!(b.text(), " x");
    }

    #[test]
    fn indent_outdent_and_comment_lines() {
        let mut b = buf("a\n\n  b\nc");
        b.indent = Indent::Spaces(2);
        b.select(pos(0, 0), pos(2, 1));
        b.tab();
        assert_eq!(b.text(), "  a\n\n    b\nc");
        assert_eq!(b.sel.head, pos(2, 3));
        b.outdent_lines();
        assert_eq!(b.text(), "a\n\n  b\nc");
        b.toggle_comment();
        assert_eq!(b.text(), "// a\n\n//   b\nc");
        b.toggle_comment();
        assert_eq!(b.text(), "a\n\n  b\nc");
        // La última línea solo cuenta si se llega a entrar en ella.
        b.select(pos(2, 0), pos(3, 0));
        b.toggle_comment();
        assert_eq!(b.text(), "a\n\n  // b\nc");
        let mut h = Buffer::new("  <p>x</p>", language::by_name("HTML"));
        h.toggle_comment();
        assert_eq!(h.text(), "  <!-- <p>x</p> -->");
        h.toggle_comment();
        assert_eq!(h.text(), "  <p>x</p>");
    }

    #[test]
    fn whole_line_commands() {
        let mut b = buf("a\nb\nc");
        at(&mut b, 1, 1);
        b.move_lines(true);
        assert_eq!((b.text().as_str(), b.head()), ("a\nc\nb", pos(2, 1)));
        b.move_lines(true);
        assert_eq!(b.text(), "a\nc\nb");
        b.move_lines(false);
        b.move_lines(false);
        assert_eq!(b.text(), "b\na\nc");
        b.duplicate_lines();
        assert_eq!((b.text().as_str(), b.head()), ("b\nb\na\nc", pos(1, 1)));
        b.delete_lines();
        assert_eq!(b.text(), "b\na\nc");
        b.move_to(b.end(), false);
        b.delete_lines();
        assert_eq!(b.text(), "b\na");
        assert_eq!(b.cut(), "a\n");
        assert_eq!(b.text(), "b");
        b.delete_lines();
        assert_eq!((b.text().as_str(), b.len()), ("", 1));
        for _ in 0..9 {
            b.undo();
        }
        assert_eq!(b.text(), "a\nb\nc");
    }

    #[test]
    fn brackets_match_across_lines() {
        let mut b = buf("fn a(x) {\n  {}\n}");
        at(&mut b, 0, 8);
        assert_eq!(b.matching_bracket(), Some((pos(0, 8), pos(2, 0))));
        at(&mut b, 2, 1);
        assert_eq!(b.matching_bracket(), Some((pos(0, 8), pos(2, 0))));
        at(&mut b, 0, 1);
        assert_eq!(b.matching_bracket(), None);
    }

    #[test]
    fn detects_indentation() {
        let d = |t: &str| detect_indent(&t.split('\n').map(String::from).collect::<Vec<_>>());
        assert_eq!(d("a\n  b\n    c\n  d"), Some(Indent::Spaces(2)));
        assert_eq!(d("a\n    b\n        c\n"), Some(Indent::Spaces(4)));
        assert_eq!(d("a\n\tb\n\t\tc"), Some(Indent::Tabs));
        assert_eq!(d("a\nb"), None);
        assert_eq!(d("/**\n * x\n */\nf\n  g"), Some(Indent::Spaces(2)));
    }

    #[test]
    fn accents_through_the_input_system() {
        let mut b = buf("x");
        at(&mut b, 0, 1);
        b.ime_mark(None, "´", Some((1, 1)));
        assert_eq!(
            (b.text().as_str(), b.marked),
            ("x´", Some((pos(0, 1), pos(0, 3))))
        );
        b.ime_insert(None, "é");
        assert_eq!(
            (b.text().as_str(), b.marked, b.head()),
            ("xé", None, pos(0, 3))
        );
        // Mantener pulsada una tecla sustituye la letra anterior.
        b.ime_insert(Some((1, 2)), "ê");
        assert_eq!(b.text(), "xê");
        b.ime_mark(None, "", None);
        assert_eq!(b.text(), "xê");
    }

    #[test]
    fn reload_touches_only_what_changed() {
        for (old, new) in [
            ("a\nb\nc", "a\nX\nc"),
            ("a\nb\nc", "a\nc"),
            ("a\nc", "a\nb\nc"),
            ("a\nb\nc", "b\nc"),
            ("b\nc", "a\nb\nc"),
            ("a\nb", "a\nb\nc"),
            ("a\nb\nc", "a\nb"),
            ("a", ""),
            ("", "a\nb"),
            ("a\na\na", "a\na"),
            ("x", "x"),
            ("a\nb\nc\n", "z\nb\ny\n"),
        ] {
            let mut b = buf(old);
            b.set_text(new);
            assert_eq!(b.text(), new, "{old:?} → {new:?}");
            b.undo();
            assert_eq!(b.text(), old);
        }
        let mut b = buf("1\n2\n3\n4\n5\n6");
        b.take_changes();
        b.set_text("1\n2\n3\nX\n5\n6");
        let c = b.take_changes();
        assert!(c.len() == 1 && c[0].old <= 2 && c[0].line >= 2, "{c:?}");
    }

    /// Ediciones al azar: deshacer todo devuelve el original, rehacer el final,
    /// y los cambios anunciados cuadran con el número de líneas.
    #[test]
    fn random_edits_undo_and_redo_exactly() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rnd = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as usize
        };
        let start = "fn main() {\n\tlet á = \"ñ👍\";\n    // x\n}\n";
        for _ in 0..60 {
            let mut b = buf(start);
            let mut count = b.len() as isize;
            for _ in 0..80 {
                let (l1, l2) = (rnd(b.len()), rnd(b.len()));
                let a = b.clamp(pos(l1, rnd(b.line(l1).len() + 1)));
                let z = b.clamp(pos(l2, rnd(b.line(l2).len() + 1)));
                b.select(a, if rnd(3) == 0 { z } else { a });
                match rnd(19) {
                    0 => b.type_text("x"),
                    1 => b.type_text("("),
                    2 => b.type_text("ñ\n  q"),
                    3 => b.newline(),
                    4 => b.backspace(),
                    5 => b.delete_forward(),
                    6 => b.tab(),
                    7 => b.outdent_lines(),
                    8 => b.toggle_comment(),
                    9 => b.move_lines(rnd(2) == 0),
                    10 => b.duplicate_lines(),
                    11 => b.delete_lines(),
                    12 => drop(b.cut()),
                    13 => b.delete_word_left(),
                    14 => b.delete_word_right(),
                    15 => b.delete_to_line_end(),
                    16 => b.delete_to_line_start(),
                    17 => drop(b.undo()),
                    _ => drop(b.redo()),
                }
                assert_eq!(
                    b.sel,
                    Selection {
                        anchor: b.clamp(b.sel.anchor),
                        head: b.clamp(b.sel.head)
                    }
                );
                for c in b.take_changes() {
                    count += c.new as isize - c.old as isize;
                }
                assert_eq!(count, b.len() as isize);
                b.matching_bracket();
            }
            while b.redo() {}
            let last = b.text();
            while b.undo() {}
            assert_eq!(b.text(), start);
            while b.redo() {}
            assert_eq!(b.text(), last);
        }
    }
}
