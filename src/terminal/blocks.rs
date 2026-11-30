//! Bloques de comandos al estilo de las terminales modernas.
//!
//! El shell marca cada prompt con OSC 133. En lugar de recordar números de
//! línea (que cambian al hacer scroll o redimensionar), las celdas del prompt y
//! del comando se etiquetan con un hipervínculo interno; así la posición del
//! bloque sobrevive a cualquier reflujo del texto.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use alacritty_terminal::grid::{Dimensions, Grid};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Cell;

const PROMPT_SCHEME: &str = "larviterm-prompt:";
const COMMAND_SCHEME: &str = "larviterm-cmd:";
const MAX_BLOCKS: usize = 2_000;
/// Columnas que se examinan para reconocer una línea de prompt.
const PROBE_COLUMNS: usize = 12;

#[derive(Clone, Debug, PartialEq)]
pub enum BlockState {
    /// El usuario aún está escribiendo el comando.
    Editing,
    Running,
    Finished(Option<i32>),
}

#[derive(Clone, Debug)]
pub struct Block {
    pub id: u64,
    pub command: String,
    pub state: BlockState,
    started: Option<Instant>,
    finished: Option<Instant>,
}

impl Block {
    pub fn elapsed(&self) -> Option<Duration> {
        let start = self.started?;
        Some(self.finished.unwrap_or_else(Instant::now) - start)
    }
}

#[derive(Default)]
pub struct Blocks {
    list: VecDeque<Block>,
    next_id: u64,
    pending_command: Option<String>,
}

impl Blocks {
    /// Empieza (o redibuja) un prompt y devuelve el id de su bloque.
    pub fn prompt(&mut self) -> u64 {
        if let Some(last) = self.list.back()
            && last.state == BlockState::Editing
        {
            return last.id;
        }
        self.next_id += 1;
        if self.list.len() >= MAX_BLOCKS {
            self.list.pop_front();
        }
        self.list.push_back(Block {
            id: self.next_id,
            command: String::new(),
            state: BlockState::Editing,
            started: None,
            finished: None,
        });
        self.next_id
    }

    pub fn command_text(&mut self, text: String) {
        self.pending_command = Some(text);
    }

    pub fn started(&mut self, command: Option<String>) {
        let command = command.or(self.pending_command.take());
        if let Some(b) = self.list.back_mut()
            && b.state == BlockState::Editing
        {
            b.command = command.unwrap_or_default().trim().to_string();
            b.state = BlockState::Running;
            b.started = Some(Instant::now());
        }
    }

    pub fn finished(&mut self, code: Option<i32>) {
        let Some(b) = self.list.back_mut() else {
            return;
        };
        match b.state {
            BlockState::Running => {
                b.state = BlockState::Finished(code);
                b.finished = Some(Instant::now());
            }
            // Línea cancelada (Ctrl-C) o vacía: el siguiente prompt es otro bloque.
            BlockState::Editing => b.state = BlockState::Finished(None),
            BlockState::Finished(_) => {}
        }
    }

    pub fn current(&self) -> Option<&Block> {
        self.list.back()
    }

    pub fn get(&self, id: u64) -> Option<&Block> {
        // Los ids son consecutivos: acceso directo sin recorrer la lista.
        let first = self.list.front()?.id;
        self.list.get(usize::try_from(id.checked_sub(first)?).ok()?)
    }

    /// Comandos ejecutados, del más reciente al más antiguo.
    pub fn recent_commands(&self) -> impl Iterator<Item = &str> {
        self.list
            .iter()
            .rev()
            .map(|b| b.command.as_str())
            .filter(|c| !c.is_empty())
    }
}

pub fn prompt_uri(id: u64) -> String {
    format!("{PROMPT_SCHEME}{id}")
}

pub fn command_uri(id: u64) -> String {
    format!("{COMMAND_SCHEME}{id}")
}

pub fn is_internal_uri(uri: &str) -> bool {
    uri.starts_with(PROMPT_SCHEME) || uri.starts_with(COMMAND_SCHEME)
}

/// Id de bloque si la línea forma parte de su cabecera (prompt o comando).
pub fn head_at(grid: &Grid<Cell>, line: Line) -> Option<u64> {
    let columns = grid.columns().min(PROBE_COLUMNS);
    (0..columns).find_map(|c| {
        let link = grid[line][Column(c)].hyperlink()?;
        let uri = link.uri();
        uri.strip_prefix(PROMPT_SCHEME)
            .or_else(|| uri.strip_prefix(COMMAND_SCHEME))?
            .parse()
            .ok()
    })
}

/// Busca hacia arriba (incluida `line`) la cabecera a la que pertenece.
pub fn block_at(grid: &Grid<Cell>, line: Line) -> Option<(u64, Line)> {
    let mut l = line;
    loop {
        if let Some(id) = head_at(grid, l) {
            // Sube hasta la primera línea de una cabecera de varias líneas.
            while l > grid.topmost_line() && head_at(grid, l - 1i32) == Some(id) {
                l -= 1i32;
            }
            return Some((id, l));
        }
        if l <= grid.topmost_line() {
            return None;
        }
        l -= 1i32;
    }
}

/// Primera línea de la siguiente cabecera por debajo de `line`.
fn next_head(grid: &Grid<Cell>, line: Line, not: u64) -> Option<Line> {
    let mut l = line + 1i32;
    while l <= grid.bottommost_line() {
        if head_at(grid, l).is_some_and(|id| id != not) {
            return Some(l);
        }
        l += 1i32;
    }
    None
}

/// Texto de la salida del bloque cuya cabecera empieza en `head`.
pub fn output_text<T>(term: &Term<T>, id: u64, head: Line) -> String {
    let grid = term.grid();
    let mut start = head;
    while start <= grid.bottommost_line() && head_at(grid, start) == Some(id) {
        start += 1i32;
    }
    let end = next_head(grid, start - 1i32, id)
        .map(|l| l - 1i32)
        .unwrap_or_else(|| grid.bottommost_line());
    if end < start {
        return String::new();
    }
    let text = term.bounds_to_string(
        Point::new(start, Column(0)),
        Point::new(end, grid.last_column()),
    );
    text.trim_end().to_string()
}

/// Línea de la cabecera anterior o siguiente respecto a `from`.
pub fn neighbor_head(grid: &Grid<Cell>, from: Line, up: bool) -> Option<Line> {
    if up {
        let mut l = from - 1i32;
        while l >= grid.topmost_line() {
            if head_at(grid, l).is_some() {
                return block_at(grid, l).map(|(_, line)| line);
            }
            l -= 1i32;
        }
        None
    } else {
        let here = head_at(grid, from).unwrap_or(0);
        next_head(grid, from, here)
    }
}

pub fn format_duration(d: Duration) -> String {
    let s = d.as_secs_f64();
    if s < 1.0 {
        format!("{} ms", d.as_millis())
    } else if s < 60.0 {
        format!("{s:.1} s")
    } else if s < 3600.0 {
        format!("{}m {:02}s", d.as_secs() / 60, d.as_secs() % 60)
    } else {
        format!("{}h {:02}m", d.as_secs() / 3600, d.as_secs() / 60 % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lifecycle() {
        let mut b = Blocks::default();
        let id = b.prompt();
        assert_eq!(b.prompt(), id, "redibujar el prompt no crea otro bloque");
        b.command_text("  ls -la ".into());
        b.started(None);
        assert_eq!(b.current().unwrap().command, "ls -la");
        assert_eq!(b.current().unwrap().state, BlockState::Running);
        b.finished(Some(2));
        assert_eq!(b.get(id).unwrap().state, BlockState::Finished(Some(2)));
        assert!(b.get(id).unwrap().elapsed().is_some());
        let next = b.prompt();
        assert_ne!(next, id);
        b.finished(None); // Ctrl-C en el prompt
        assert_ne!(b.prompt(), next);
        assert_eq!(b.recent_commands().collect::<Vec<_>>(), vec!["ls -la"]);
    }

    #[test]
    fn history_is_bounded() {
        let mut b = Blocks::default();
        for i in 0..MAX_BLOCKS + 10 {
            b.prompt();
            b.started(Some(format!("c{i}")));
            b.finished(Some(0));
        }
        assert_eq!(b.list.len(), MAX_BLOCKS);
        assert!(b.get(1).is_none());
        assert_eq!(b.get(11).unwrap().command, "c10");
        assert!(b.get(999_999).is_none());
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration(Duration::from_millis(42)), "42 ms");
        assert_eq!(format_duration(Duration::from_millis(1530)), "1.5 s");
        assert_eq!(format_duration(Duration::from_secs(125)), "2m 05s");
        assert_eq!(format_duration(Duration::from_secs(7300)), "2h 01m");
    }
}
