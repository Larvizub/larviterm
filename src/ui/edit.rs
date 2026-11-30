//! Edición de texto sin interfaz: cursor, selección e IME. La comparten el
//! campo de una línea y el área de varias.

use std::ops::Range;

#[derive(Clone, Debug, Default)]
pub struct EditBuffer {
    text: String,
    pub selection: Range<usize>,
    pub reversed: bool,
    pub marked: Option<Range<usize>>,
}

impl EditBuffer {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Sustituye todo el texto y lo deja seleccionado.
    pub fn set(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.selection = 0..self.text.len();
        self.reversed = false;
        self.marked = None;
    }

    pub fn cursor(&self) -> usize {
        if self.reversed {
            self.selection.start
        } else {
            self.selection.end
        }
    }

    pub fn selected(&self) -> &str {
        &self.text[self.selection.clone()]
    }

    pub fn prev(&self, i: usize) -> usize {
        self.text[..i].char_indices().next_back().map_or(0, |c| c.0)
    }

    pub fn next(&self, i: usize) -> usize {
        self.text[i..]
            .chars()
            .next()
            .map_or(i, |c| i + c.len_utf8())
    }

    pub fn word_left(&self, i: usize) -> usize {
        self.text[..i]
            .trim_end()
            .char_indices()
            .rev()
            .find(|(_, c)| c.is_whitespace())
            .map_or(0, |(p, c)| p + c.len_utf8())
    }

    pub fn word_right(&self, i: usize) -> usize {
        let rest = &self.text[i..];
        let start = rest.len() - rest.trim_start().len();
        rest[start..]
            .find(char::is_whitespace)
            .map_or(self.text.len(), |p| i + start + p)
    }

    pub fn line_start(&self, i: usize) -> usize {
        self.text[..i].rfind('\n').map_or(0, |p| p + 1)
    }

    pub fn line_end(&self, i: usize) -> usize {
        self.text[i..].find('\n').map_or(self.text.len(), |p| i + p)
    }

    pub fn move_to(&mut self, to: usize, extend: bool) {
        if extend {
            let anchor = if self.reversed {
                self.selection.end
            } else {
                self.selection.start
            };
            self.reversed = to < anchor;
            self.selection = anchor.min(to)..anchor.max(to);
        } else {
            self.selection = to..to;
            self.reversed = false;
        }
    }

    pub fn select_all(&mut self) {
        self.selection = 0..self.text.len();
        self.reversed = false;
    }

    /// Destino al ir a la izquierda (o derecha) sin extender: el borde de la
    /// selección, si la hay.
    pub fn left(&self, extend: bool) -> usize {
        if !extend && !self.selection.is_empty() {
            self.selection.start
        } else {
            self.prev(self.cursor())
        }
    }

    pub fn right(&self, extend: bool) -> usize {
        if !extend && !self.selection.is_empty() {
            self.selection.end
        } else {
            self.next(self.cursor())
        }
    }

    pub fn replace(&mut self, range: Range<usize>, new: &str) {
        self.text.replace_range(range.clone(), new);
        let end = range.start + new.len();
        self.selection = end..end;
        self.reversed = false;
        self.marked = None;
    }

    pub fn insert(&mut self, new: &str) {
        self.replace(self.selection.clone(), new);
    }

    pub fn delete_to(&mut self, to: usize) {
        let range = if self.selection.is_empty() {
            let c = self.cursor();
            c.min(to)..c.max(to)
        } else {
            self.selection.clone()
        };
        self.replace(range, "");
    }

    // --- Protocolo de entrada de macOS (posiciones en UTF-16) ---------------

    pub fn to_utf16(&self, i: usize) -> usize {
        self.text[..i].encode_utf16().count()
    }

    pub fn index_from_utf16(&self, i: usize) -> usize {
        let mut units = 0;
        for (pos, c) in self.text.char_indices() {
            if units >= i {
                return pos;
            }
            units += c.len_utf16();
        }
        self.text.len()
    }

    pub fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.index_from_utf16(r.start)..self.index_from_utf16(r.end)
    }

    pub fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.to_utf16(r.start)..self.to_utf16(r.end)
    }

    /// Texto definitivo del sistema de entrada.
    pub fn ime_insert(&mut self, range: Option<Range<usize>>, text: &str) {
        let range = self.ime_range(range);
        self.replace(range, text);
    }

    /// Texto aún en composición (p. ej. el acento antes de la vocal).
    pub fn ime_mark(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
    ) {
        let range = self.ime_range(range);
        let start = range.start;
        self.replace(range, text);
        if !text.is_empty() {
            self.marked = Some(start..start + text.len());
        }
        if let Some(sel) = selected {
            let base = self.to_utf16(start);
            self.selection =
                self.index_from_utf16(base + sel.start)..self.index_from_utf16(base + sel.end);
        }
    }

    fn ime_range(&self, range: Option<Range<usize>>) -> Range<usize> {
        range
            .map(|r| self.range_from_utf16(&r))
            .or(self.marked.clone())
            .unwrap_or(self.selection.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str, cursor: usize) -> EditBuffer {
        let mut b = EditBuffer::default();
        b.set(text);
        b.move_to(cursor, false);
        b
    }

    #[test]
    fn moves_by_character_word_and_line() {
        let b = at("uno dos\ntres ñ", 0);
        assert_eq!(b.next(0), 1);
        assert_eq!(b.word_right(0), 3);
        assert_eq!(b.word_left(7), 4);
        assert_eq!(b.line_end(0), 7);
        assert_eq!(b.line_start(10), 8);
        assert_eq!(b.prev(b.text().len()), b.text().len() - 'ñ'.len_utf8());
        assert_eq!(b.next(b.text().len()), b.text().len());
        assert_eq!(b.prev(0), 0);
    }

    #[test]
    fn selecting_and_replacing() {
        let mut b = at("hola mundo", 4);
        b.move_to(0, true);
        assert!(b.reversed);
        assert_eq!(b.selected(), "hola");
        assert_eq!(b.left(false), 0);
        assert_eq!(b.right(false), 4);
        b.insert("adiós");
        assert_eq!((b.text(), b.cursor()), ("adiós mundo", "adiós".len()));
        b.delete_to(b.word_left(b.cursor()));
        assert_eq!(b.text(), " mundo");
        b.select_all();
        b.delete_to(0);
        assert!(b.is_empty());
    }

    #[test]
    fn dead_keys_compose() {
        let mut b = at("caf", 3);
        b.ime_mark(None, "´", Some(1..1));
        assert_eq!((b.text(), b.marked.clone()), ("caf´", Some(3..5)));
        b.ime_insert(None, "é");
        assert_eq!((b.text(), b.marked.clone()), ("café", None));
    }

    #[test]
    fn utf16_positions_with_emoji() {
        let b = at("a🚀b", 0);
        assert_eq!(b.to_utf16(b.text().len()), 4);
        assert_eq!(b.index_from_utf16(3), 5);
        assert_eq!(b.range_to_utf16(&(1..5)), 1..3);
    }
}
