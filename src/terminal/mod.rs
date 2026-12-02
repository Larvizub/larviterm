//! Núcleo del terminal: PTY, emulador VT y los hilos que los conectan.

pub mod blocks;
pub mod boxdraw;
pub mod element;
pub mod history;
pub mod keys;
pub mod mouse;
pub mod scanner;
pub mod shell;
pub mod view;

use std::collections::HashMap;
#[cfg(unix)]
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
#[cfg(unix)]
use std::os::fd::{AsRawFd, RawFd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::tty::{self, ChildEvent, EventedPty, Options, Pty, Shell};
use alacritty_terminal::vte::ansi::{
    self, CursorShape, CursorStyle, Handler, Hyperlink, StdSyncHandler,
};
use anyhow::{Context as _, Result};

use crate::theme::Theme;
use blocks::Blocks;
use scanner::{Mark, Scanner};

/// Se procesa como mucho este volumen antes de soltar el cerrojo del emulador,
/// para que la interfaz siga respondiendo con salidas enormes.
const READ_CHUNK: usize = 64 * 1024;
const MAX_PER_LOCK: usize = 512 * 1024;
/// Una pausa mayor que esta corta la racha de salida continua.
const STREAK_GAP_MS: i64 = 1_200;

pub type TermHandle = Arc<FairMutex<Term<Listener>>>;

#[derive(Clone, Debug)]
pub enum TermEvent {
    Wake,
    /// El shell terminó de dibujar su prompt y lee la línea de comando.
    Ready,
    Title(Option<String>),
    Bell,
    Cwd(PathBuf),
    Notification(String),
    ClipboardStore(String),
    Exit(Option<i32>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TermSize {
    pub columns: usize,
    pub lines: usize,
    pub cell_width: f32,
    pub cell_height: f32,
}

impl TermSize {
    fn window_size(&self) -> WindowSize {
        WindowSize {
            num_lines: self.lines as u16,
            num_cols: self.columns as u16,
            cell_width: self.cell_width.round() as u16,
            cell_height: self.cell_height.round() as u16,
        }
    }
}

impl Dimensions for TermSize {
    fn total_lines(&self) -> usize {
        self.lines
    }

    fn screen_lines(&self) -> usize {
        self.lines
    }

    fn columns(&self) -> usize {
        self.columns
    }
}

/// Estado compartido entre los hilos del terminal y la interfaz.
pub struct Shared {
    events: async_channel::Sender<TermEvent>,
    input: mpsc::Sender<Vec<u8>>,
    wake_pending: AtomicBool,
    shutdown: AtomicBool,
    last_output_ms: AtomicI64,
    /// Inicio de la racha actual de salida continua.
    streak_start_ms: AtomicI64,
    last_input_ms: AtomicI64,
    size: Mutex<TermSize>,
    theme: RwLock<Theme>,
    blocks: Mutex<Blocks>,
    /// En Windows un solo hilo lee y escribe: se le despierta al haber algo que
    /// escribir o un tamaño nuevo.
    #[cfg(windows)]
    poller: std::sync::OnceLock<Arc<polling::Poller>>,
    #[cfg(windows)]
    resize: Mutex<Option<WindowSize>>,
}

impl Shared {
    fn new(
        events: async_channel::Sender<TermEvent>,
        input: mpsc::Sender<Vec<u8>>,
        size: TermSize,
        theme: Theme,
    ) -> Self {
        Self {
            events,
            input,
            wake_pending: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            last_output_ms: AtomicI64::new(0),
            streak_start_ms: AtomicI64::new(0),
            last_input_ms: AtomicI64::new(0),
            size: Mutex::new(size),
            theme: RwLock::new(theme),
            blocks: Mutex::new(Blocks::default()),
            #[cfg(windows)]
            poller: std::sync::OnceLock::new(),
            #[cfg(windows)]
            resize: Mutex::new(None),
        }
    }

    /// Bytes para el programa del panel.
    fn send_input(&self, bytes: Vec<u8>) {
        let _ = self.input.send(bytes);
        self.notify();
    }

    fn notify(&self) {
        #[cfg(windows)]
        if let Some(p) = self.poller.get() {
            let _ = p.notify();
        }
    }

    fn wake(&self) {
        if !self.wake_pending.swap(true, Ordering::AcqRel) {
            let _ = self.events.try_send(TermEvent::Wake);
        }
    }

    fn emit(&self, event: TermEvent) {
        let _ = self.events.try_send(event);
    }
}

#[derive(Clone)]
pub struct Listener(Arc<Shared>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let shared = &self.0;
        let reply = |text: String| shared.send_input(text.into_bytes());
        match event {
            Event::PtyWrite(text) => reply(text),
            Event::Title(title) => shared.emit(TermEvent::Title(Some(title))),
            Event::ResetTitle => shared.emit(TermEvent::Title(None)),
            Event::Bell => shared.emit(TermEvent::Bell),
            Event::ClipboardStore(_, text) => shared.emit(TermEvent::ClipboardStore(text)),
            Event::ColorRequest(index, format) => {
                let rgb = shared.theme.read().unwrap().palette(index);
                reply(format(rgb));
            }
            Event::TextAreaSizeRequest(format) => {
                reply(format(shared.size.lock().unwrap().window_size()));
            }
            // La lectura del portapapeles desde el terminal está desactivada.
            Event::ClipboardLoad(..) => {}
            _ => {}
        }
    }
}

pub struct SpawnOptions {
    pub shell: Option<String>,
    pub cwd: Option<PathBuf>,
    pub scrollback: usize,
    pub theme: Theme,
    pub cursor_blink: bool,
    pub cursor: CursorShape,
    pub shell_dir: Option<PathBuf>,
    pub extra_env: Vec<(String, String)>,
}

pub struct Terminal {
    pub term: TermHandle,
    shared: Arc<Shared>,
    /// Duplicado del descriptor maestro, para redimensionar y consultar procesos.
    #[cfg(unix)]
    master: Arc<File>,
    /// Windows no tiene grupo en primer plano: se parte del shell.
    #[cfg(windows)]
    shell_pid: u32,
    #[cfg(all(test, unix))]
    pub child_pid: i32,
}

impl Terminal {
    pub fn spawn(options: SpawnOptions) -> Result<(Self, async_channel::Receiver<TermEvent>)> {
        let size = TermSize {
            columns: 80,
            lines: 24,
            cell_width: 8.0,
            cell_height: 18.0,
        };
        let (events, events_rx) = async_channel::unbounded();
        let (input, input_rx) = mpsc::channel();
        let shared = Arc::new(Shared::new(events, input, size, options.theme));

        let config = term_config(options.scrollback, options.cursor, options.cursor_blink);
        let term = Arc::new(FairMutex::new(Term::new(
            config,
            &size,
            Listener(shared.clone()),
        )));

        let launch = shell::launch(options.shell.as_deref(), options.shell_dir.as_deref());
        let mut env: HashMap<String, String> = launch.env.into_iter().collect();
        env.extend(options.extra_env);
        let cwd = options.cwd.filter(|p| p.is_dir()).or_else(dirs::home_dir);
        let pty = tty::new(
            &Options {
                shell: Some(Shell::new(launch.program, launch.args)),
                working_directory: cwd,
                drain_on_exit: true,
                env,
                #[cfg(windows)]
                escape_args: true,
            },
            size.window_size(),
            0,
        )
        .context("no se pudo iniciar el shell")?;

        #[cfg(unix)]
        {
            #[cfg(test)]
            let child_pid = pty.child().id() as i32;
            let master = Arc::new(pty.file().try_clone()?);
            let writer = pty.file().try_clone()?;

            std::thread::Builder::new()
                .name("pty-escritura".into())
                .spawn(move || write_loop(writer, input_rx))?;
            {
                let (term, shared) = (term.clone(), shared.clone());
                std::thread::Builder::new()
                    .name("pty-lectura".into())
                    .spawn(move || read_loop(pty, term, shared))?;
            }

            Ok((
                Self {
                    term,
                    shared,
                    master,
                    #[cfg(test)]
                    child_pid,
                },
                events_rx,
            ))
        }

        #[cfg(windows)]
        {
            let shell_pid = pty.child_watcher().pid().map_or(0, |p| p.get());
            let poller = Arc::new(polling::Poller::new()?);
            let _ = shared.poller.set(poller.clone());
            {
                let (term, shared) = (term.clone(), shared.clone());
                std::thread::Builder::new()
                    .name("pty".into())
                    .spawn(move || conpty_loop(pty, term, shared, input_rx, poller))?;
            }
            Ok((
                Self {
                    term,
                    shared,
                    shell_pid,
                },
                events_rx,
            ))
        }
    }

    /// Envía bytes al programa como si los hubiera tecleado el usuario.
    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        self.shared.last_input_ms.store(now_ms(), Ordering::Relaxed);
        self.shared.send_input(bytes.into());
    }

    /// Envía informes (ratón, foco) que no cuentan como actividad del usuario.
    pub fn report(&self, bytes: impl Into<Vec<u8>>) {
        self.shared.send_input(bytes.into());
    }

    pub fn resize(&self, size: TermSize) {
        {
            let mut current = self.shared.size.lock().unwrap();
            if *current == size {
                return;
            }
            *current = size;
        }
        let w = size.window_size();
        #[cfg(unix)]
        {
            let win = libc::winsize {
                ws_row: w.num_lines,
                ws_col: w.num_cols,
                ws_xpixel: w.num_cols.saturating_mul(w.cell_width),
                ws_ypixel: w.num_lines.saturating_mul(w.cell_height),
            };
            unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &win) };
        }
        #[cfg(windows)]
        {
            *self.shared.resize.lock().unwrap() = Some(w);
            self.shared.notify();
        }
        self.term.lock().resize(size);
    }

    /// Debe llamarse al atender un `Wake`, antes de redibujar.
    pub fn acknowledge_wake(&self) {
        self.shared.wake_pending.store(false, Ordering::Release);
    }

    /// Aplica en caliente lo que se puede cambiar sin reiniciar el shell.
    pub fn set_options(&self, scrollback: usize, cursor: CursorShape, blink: bool) {
        self.term
            .lock()
            .set_options(term_config(scrollback, cursor, blink));
    }

    pub fn set_theme(&self, theme: Theme) {
        *self.shared.theme.write().unwrap() = theme;
    }

    pub fn blocks(&self) -> std::sync::MutexGuard<'_, Blocks> {
        self.shared.blocks.lock().unwrap()
    }

    #[cfg(all(test, unix))]
    pub fn master(&self) -> Arc<File> {
        self.master.clone()
    }

    /// Lo que hay que inspeccionar para saber qué corre en el panel: el grupo en
    /// primer plano en Unix y el shell (con sus descendientes) en Windows.
    pub fn foreground(&self) -> Option<i32> {
        #[cfg(unix)]
        return crate::agents::process::foreground_group(self.master.as_raw_fd());
        #[cfg(windows)]
        return (self.shell_pid > 0).then_some(self.shell_pid as i32);
    }

    pub fn activity(&self) -> crate::agents::Activity {
        crate::agents::Activity {
            last_output_ms: self.shared.last_output_ms.load(Ordering::Relaxed),
            streak_start_ms: self.shared.streak_start_ms.load(Ordering::Relaxed),
            last_input_ms: self.shared.last_input_ms.load(Ordering::Relaxed),
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // El hilo de lectura es dueño del PTY: lo cierra y recoge al proceso.
        self.shared.shutdown.store(true, Ordering::Release);
        self.shared.notify();
    }
}

fn term_config(scrollback: usize, cursor: CursorShape, blinking: bool) -> Config {
    Config {
        scrolling_history: scrollback,
        kitty_keyboard: true,
        default_cursor_style: CursorStyle {
            shape: cursor,
            blinking,
        },
        ..Default::default()
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[cfg(unix)]
fn poll_fd(fd: RawFd, events: i16, timeout: Duration) -> bool {
    let mut p = libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
    unsafe { libc::poll(&mut p, 1, ms) > 0 }
}

#[cfg(unix)]
fn write_loop(mut file: File, rx: mpsc::Receiver<Vec<u8>>) {
    let fd = file.as_raw_fd();
    while let Ok(bytes) = rx.recv() {
        let mut rest = &bytes[..];
        while !rest.is_empty() {
            match file.write(rest) {
                Ok(0) => return,
                Ok(n) => rest = &rest[n..],
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    poll_fd(fd, libc::POLLOUT, Duration::from_secs(1));
                }
                Err(_) => return,
            }
        }
    }
}

/// Tras leer: actualiza la actividad y pide redibujar.
fn output_seen(processed: usize, parser: &ansi::Processor<StdSyncHandler>, shared: &Shared) {
    if processed == 0 {
        return;
    }
    let now = now_ms();
    let previous = shared.last_output_ms.swap(now, Ordering::Relaxed);
    if now - previous > STREAK_GAP_MS {
        shared.streak_start_ms.store(now, Ordering::Relaxed);
    }
    // Durante una actualización sincronizada no hay nada nuevo que ver.
    if parser.sync_timeout().sync_timeout().is_none() {
        shared.wake();
    }
}

/// Espera hasta el próximo evento, o lo que quede de la actualización sincronizada.
fn read_timeout(parser: &ansi::Processor<StdSyncHandler>) -> Duration {
    parser
        .sync_timeout()
        .sync_timeout()
        .map(|d| d.saturating_duration_since(Instant::now()))
        .unwrap_or(Duration::from_millis(200))
        .min(Duration::from_millis(200))
}

#[cfg(unix)]
fn read_loop(mut pty: Pty, term: TermHandle, shared: Arc<Shared>) {
    let fd = pty.file().as_raw_fd();
    let mut file = match pty.file().try_clone() {
        Ok(f) => f,
        Err(_) => return shared.emit(TermEvent::Exit(None)),
    };
    let mut parser = ansi::Processor::<StdSyncHandler>::new();
    let mut scanner = Scanner::default();
    let mut buf = vec![0u8; READ_CHUNK];
    let mut exit: Option<Option<i32>> = None;

    'outer: loop {
        if shared.shutdown.load(Ordering::Acquire) {
            return;
        }
        let timeout = read_timeout(&parser);
        let mut closed = false;

        if poll_fd(fd, libc::POLLIN, timeout) {
            // Lee todo lo disponible y lo aplica en un solo bloqueo acotado.
            let mut processed = 0;
            let mut guard = None;
            while processed < MAX_PER_LOCK {
                match file.read(&mut buf) {
                    Ok(0) => {
                        closed = true;
                        break;
                    }
                    Ok(n) => {
                        let t = guard.get_or_insert_with(|| term.lock());
                        feed(&buf[..n], t, &mut parser, &mut scanner, &shared);
                        processed += n;
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(_) => {
                        closed = true;
                        break;
                    }
                }
            }
            drop(guard);
            output_seen(processed, &parser, &shared);
        }

        if let Some(d) = parser.sync_timeout().sync_timeout()
            && Instant::now() >= d
        {
            parser.stop_sync(&mut *term.lock());
            shared.wake();
        }

        if exit.is_none()
            && let Some(ChildEvent::Exited(status)) = pty.next_child_event()
        {
            exit = Some(status.and_then(|s| s.code()));
        }
        if closed {
            // El PTY se cerró: da un margen para conocer el código de salida.
            let limit = Instant::now() + Duration::from_secs(1);
            while exit.is_none() && Instant::now() < limit {
                if let Some(ChildEvent::Exited(status)) = pty.next_child_event() {
                    exit = Some(status.and_then(|s| s.code()));
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            break 'outer;
        }
        if exit.is_some() && !poll_fd(fd, libc::POLLIN, Duration::ZERO) {
            break 'outer;
        }
    }
    shared.wake();
    shared.emit(TermEvent::Exit(exit.flatten()));
}

/// Windows: ConPTY entrega la salida por tuberías sin descriptor que vigilar, así
/// que un solo hilo espera a cualquiera de los eventos (salida, hueco para
/// escribir, fin del shell o un aviso de la interfaz) y atiende todo.
#[cfg(windows)]
fn conpty_loop(
    mut pty: Pty,
    term: TermHandle,
    shared: Arc<Shared>,
    input: mpsc::Receiver<Vec<u8>>,
    poller: Arc<polling::Poller>,
) {
    use alacritty_terminal::event::OnResize;
    use alacritty_terminal::tty::EventedReadWrite;
    use polling::{Event as Interest, Events, PollMode};

    let mut interest = Interest::readable(0);
    // SAFETY: el PTY se da de baja antes de soltarlo, al final de la función.
    if unsafe { pty.register(&poller, interest, PollMode::Level) }.is_err() {
        return shared.emit(TermEvent::Exit(None));
    }
    let mut parser = ansi::Processor::<StdSyncHandler>::new();
    let mut scanner = Scanner::default();
    let mut buf = vec![0u8; READ_CHUNK];
    let mut events = Events::new();
    let mut pending: Vec<u8> = Vec::new();
    // Quedó salida sin leer por el límite de cada bloqueo: no hay que esperar.
    let mut more = false;
    let mut exit = None;

    // Lee lo disponible (la tubería devuelve 0 cuando está vacía, no al cerrarse).
    let mut read = |pty: &mut Pty, parser: &mut ansi::Processor<StdSyncHandler>| {
        let mut processed = 0;
        let mut guard = None;
        while processed < MAX_PER_LOCK {
            match pty.reader().read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let t = guard.get_or_insert_with(|| term.lock());
                    feed(&buf[..n], t, parser, &mut scanner, &shared);
                    processed += n;
                }
            }
        }
        drop(guard);
        output_seen(processed, parser, &shared);
        processed >= MAX_PER_LOCK
    };

    loop {
        if shared.shutdown.load(Ordering::Acquire) {
            break;
        }
        let timeout = if more {
            Duration::ZERO
        } else {
            read_timeout(&parser)
        };
        events.clear();
        if let Err(e) = poller.wait(&mut events, Some(timeout))
            && e.kind() != ErrorKind::Interrupted
        {
            break;
        }

        if let Some(size) = shared.resize.lock().unwrap().take() {
            pty.on_resize(size);
        }
        pending.extend(input.try_iter().flatten());
        if !pending.is_empty() {
            let n = pty.writer().write(&pending).unwrap_or(0);
            pending.drain(..n);
        }

        more = read(&mut pty, &mut parser);

        if let Some(d) = parser.sync_timeout().sync_timeout()
            && Instant::now() >= d
        {
            parser.stop_sync(&mut *term.lock());
            shared.wake();
        }

        if let Some(ChildEvent::Exited(status)) = pty.next_child_event() {
            // Lo último que escribió antes de salir.
            let limit = Instant::now() + Duration::from_millis(300);
            while read(&mut pty, &mut parser) || Instant::now() < limit {
                std::thread::sleep(Duration::from_millis(10));
            }
            exit = Some(status.and_then(|s| s.code()));
            break;
        }

        let writable = !pending.is_empty();
        if writable != interest.writable {
            interest.writable = writable;
            let _ = pty.reregister(&poller, interest, PollMode::Level);
        }
    }
    let _ = pty.deregister(&poller);
    if let Some(code) = exit {
        shared.wake();
        shared.emit(TermEvent::Exit(code));
    }
}

fn feed(
    bytes: &[u8],
    term: &mut Term<Listener>,
    parser: &mut ansi::Processor<StdSyncHandler>,
    scanner: &mut Scanner,
    shared: &Shared,
) {
    let mut marks = Vec::new();
    scanner.scan(bytes, |end, mark| marks.push((end, mark)));
    let mut start = 0;
    for (end, mark) in marks {
        parser.advance(term, &bytes[start..end]);
        start = end;
        apply_mark(term, mark, shared);
    }
    parser.advance(term, &bytes[start..]);
}

fn apply_mark(term: &mut Term<Listener>, mark: Mark, shared: &Shared) {
    let mut blocks = shared.blocks.lock().unwrap();
    let link = |uri: String| {
        Some(Hyperlink {
            id: Some(uri.clone()),
            uri,
        })
    };
    match mark {
        Mark::PromptStart => {
            let id = blocks.prompt();
            term.set_hyperlink(link(blocks::prompt_uri(id)));
        }
        Mark::CommandStart => {
            if let Some(b) = blocks.current() {
                term.set_hyperlink(link(blocks::command_uri(b.id)));
            }
            shared.emit(TermEvent::Ready);
        }
        Mark::CommandText(text) => blocks.command_text(text),
        Mark::OutputStart(text) => {
            term.set_hyperlink(None);
            blocks.started(text);
        }
        Mark::CommandEnd(code) => {
            term.set_hyperlink(None);
            blocks.finished(code);
        }
        Mark::Cwd(path) => shared.emit(TermEvent::Cwd(PathBuf::from(path))),
        Mark::Notification(text) => shared.emit(TermEvent::Notification(text)),
    }
}

#[cfg(test)]
pub mod testing {
    use super::*;

    /// Emulador sin PTY, para probar el manejo de secuencias.
    pub struct Harness {
        pub term: Term<Listener>,
        pub shared: Arc<Shared>,
        pub input: mpsc::Receiver<Vec<u8>>,
        pub events: async_channel::Receiver<TermEvent>,
        parser: ansi::Processor<StdSyncHandler>,
        scanner: Scanner,
    }

    impl Harness {
        pub fn new(columns: usize, lines: usize) -> Self {
            let size = TermSize {
                columns,
                lines,
                cell_width: 8.0,
                cell_height: 18.0,
            };
            let (events, events_rx) = async_channel::unbounded();
            let (input, input_rx) = mpsc::channel();
            let shared = Arc::new(Shared::new(events, input, size, Theme::by_id("larva")));
            Self {
                term: Term::new(Config::default(), &size, Listener(shared.clone())),
                shared,
                input: input_rx,
                events: events_rx,
                parser: ansi::Processor::new(),
                scanner: Scanner::default(),
            }
        }

        pub fn feed(&mut self, text: &str) {
            feed(
                text.as_bytes(),
                &mut self.term,
                &mut self.parser,
                &mut self.scanner,
                &self.shared,
            );
        }

        pub fn command(&mut self, cmd: &str, output: &str, code: i32) {
            let hex: String = cmd.bytes().map(|b| format!("{b:02x}")).collect();
            self.feed(&format!("\x1b]133;A\x07~ $ \x1b]133;B\x07{cmd}\r\n"));
            self.feed(&format!("\x1b]6973;cmd;{hex}\x07\x1b]133;C\x07{output}"));
            self.feed(&format!("\x1b]133;D;{code}\x07"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::Harness;
    use super::*;
    use alacritty_terminal::index::Line;
    use blocks::{BlockState, block_at, head_at, neighbor_head, output_text};

    #[test]
    fn blocks_are_located_in_the_grid() {
        let mut h = Harness::new(40, 10);
        h.command("echo hola", "hola\r\nmundo\r\n", 0);
        h.command("false", "", 1);
        h.feed("\x1b]133;A\x07~ $ \x1b]133;B\x07");
        let grid = h.term.grid();
        assert_eq!(head_at(grid, Line(0)), Some(1));
        assert_eq!(head_at(grid, Line(1)), None);
        assert_eq!(block_at(grid, Line(2)), Some((1, Line(0))));
        assert_eq!(block_at(grid, Line(3)), Some((2, Line(3))));
        assert_eq!(output_text(&h.term, 1, Line(0)), "hola\nmundo");
        assert_eq!(output_text(&h.term, 2, Line(3)), "");
        assert_eq!(neighbor_head(grid, Line(4), true), Some(Line(3)));
        assert_eq!(neighbor_head(grid, Line(0), false), Some(Line(3)));
        let blocks = h.shared.blocks.lock().unwrap();
        assert_eq!(blocks.get(1).unwrap().command, "echo hola");
        assert_eq!(blocks.get(2).unwrap().state, BlockState::Finished(Some(1)));
        assert_eq!(blocks.current().unwrap().state, BlockState::Editing);
    }

    #[test]
    fn blocks_survive_scroll_and_reflow() {
        let mut h = Harness::new(40, 6);
        h.command(
            "seq 20",
            &(1..=20).map(|i| format!("{i}\r\n")).collect::<String>(),
            0,
        );
        h.feed("\x1b]133;A\x07~ $ \x1b]133;B\x07");
        let (id, head) = block_at(h.term.grid(), Line(0)).unwrap();
        assert_eq!(id, 1);
        assert_eq!(output_text(&h.term, id, head).lines().count(), 20);
        h.term.resize(TermSize {
            columns: 12,
            lines: 5,
            cell_width: 8.0,
            cell_height: 18.0,
        });
        let (id, head) = block_at(h.term.grid(), Line(0)).unwrap();
        assert_eq!(id, 1);
        assert_eq!(output_text(&h.term, id, head).lines().last(), Some("20"));
    }

    #[test]
    fn output_is_not_tagged_as_prompt() {
        let mut h = Harness::new(40, 6);
        h.command("x", "salida\r\n", 0);
        assert!(
            h.term.grid()[Line(1)][alacritty_terminal::index::Column(0)]
                .hyperlink()
                .is_none()
        );
    }

    #[test]
    fn replies_to_queries_and_emits_events() {
        let mut h = Harness::new(40, 6);
        h.feed("\x1b[c\x1b]11;?\x07\x1b]0;título\x07\x1b]7;file:///tmp\x07\x07");
        let replies: Vec<String> = h
            .input
            .try_iter()
            .map(|b| String::from_utf8(b).unwrap())
            .collect();
        assert!(replies.iter().any(|r| r.starts_with("\x1b[?")));
        assert!(
            replies.iter().any(|r| r.contains("rgb:0e0e/1414/1616")),
            "{replies:?}"
        );
        let mut events = Vec::new();
        while let Ok(e) = h.events.try_recv() {
            events.push(format!("{e:?}"));
        }
        assert!(events.iter().any(|e| e.contains("título")));
        assert!(events.iter().any(|e| e.contains("/tmp")));
        assert!(events.iter().any(|e| e == "Bell"));
    }

    fn wait_for(rx: &async_channel::Receiver<TermEvent>, f: impl Fn(&TermEvent) -> bool) -> bool {
        let limit = Instant::now() + Duration::from_secs(10);
        while Instant::now() < limit {
            match rx.try_recv() {
                Ok(e) if f(&e) => return true,
                Ok(_) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        false
    }

    #[cfg(unix)]
    fn spawn_sh() -> (Terminal, async_channel::Receiver<TermEvent>) {
        Terminal::spawn(SpawnOptions {
            shell: Some("/bin/sh".into()),
            cwd: Some("/".into()),
            scrollback: 1000,
            theme: Theme::by_id("larva"),
            cursor_blink: false,
            cursor: CursorShape::Block,
            shell_dir: None,
            extra_env: vec![],
        })
        .unwrap()
    }

    fn screen(t: &Terminal) -> String {
        let term = t.term.lock();
        let start = alacritty_terminal::index::Point::new(
            term.grid().topmost_line(),
            alacritty_terminal::index::Column(0),
        );
        let end = alacritty_terminal::index::Point::new(
            term.grid().bottommost_line(),
            term.grid().last_column(),
        );
        term.bounds_to_string(start, end)
    }

    #[cfg(unix)]
    #[test]
    fn real_pty_runs_resizes_and_exits() {
        let (t, rx) = spawn_sh();
        t.resize(TermSize {
            columns: 101,
            lines: 33,
            cell_width: 8.0,
            cell_height: 18.0,
        });
        t.write(b"stty size; echo ma\"\"rca; exit 7\n".to_vec());
        assert!(wait_for(&rx, |e| matches!(e, TermEvent::Exit(Some(7)))));
        let text = screen(&t);
        assert!(text.contains("33 101"), "{text}");
        assert!(text.contains("marca"), "{text}");
        assert!(t.activity().last_output_ms > 0);
    }

    #[cfg(unix)]
    #[test]
    fn dropping_the_terminal_kills_the_shell() {
        let (t, _rx) = spawn_sh();
        let pid = t.child_pid;
        assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
        drop(t);
        let limit = Instant::now() + Duration::from_secs(5);
        while unsafe { libc::kill(pid, 0) } == 0 && Instant::now() < limit {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_ne!(unsafe { libc::kill(pid, 0) }, 0, "el shell sigue vivo");
    }

    #[cfg(unix)]
    #[test]
    fn dropping_the_terminal_kills_the_foreground_job() {
        let (t, rx) = spawn_sh();
        t.write(b"sleep 977\n".to_vec());
        let fd = t.master().as_raw_fd();
        let limit = Instant::now() + Duration::from_secs(5);
        let mut job = 0;
        while Instant::now() < limit {
            let group = crate::agents::process::foreground_group(fd).unwrap_or(0);
            if group != t.child_pid && group > 0 {
                job = group;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(job > 0, "el trabajo no llegó a primer plano");
        drop(t);
        drop(rx);
        while unsafe { libc::kill(job, 0) } == 0 && Instant::now() < limit {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_ne!(unsafe { libc::kill(job, 0) }, 0, "el trabajo sigue vivo");
    }

    #[cfg(windows)]
    fn spawn_windows(
        shell: &str,
        shell_dir: Option<PathBuf>,
    ) -> (Terminal, async_channel::Receiver<TermEvent>) {
        Terminal::spawn(SpawnOptions {
            shell: Some(shell.into()),
            cwd: std::env::current_dir().ok(),
            scrollback: 1000,
            theme: Theme::by_id("larva"),
            cursor_blink: false,
            cursor: CursorShape::Block,
            shell_dir,
            extra_env: vec![],
        })
        .unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn conpty_runs_resizes_and_exits() {
        let (t, rx) = spawn_windows("cmd.exe", None);
        assert!(t.foreground().is_some_and(|p| p > 0));
        t.resize(TermSize {
            columns: 101,
            lines: 33,
            cell_width: 8.0,
            cell_height: 18.0,
        });
        std::thread::sleep(Duration::from_millis(300));
        // `^` desaparece en la salida: así no vale el eco de lo tecleado.
        t.write(b"mode con & echo ma^rca\r".to_vec());
        let limit = Instant::now() + Duration::from_secs(10);
        while !screen(&t).contains("marca") && Instant::now() < limit {
            std::thread::sleep(Duration::from_millis(50));
        }
        let text = screen(&t);
        assert!(text.contains("marca"), "{text}");
        assert!(
            text.contains("101"),
            "el tamaño no llegó a la consola:\n{text}"
        );
        t.write(b"exit 7\r".to_vec());
        assert!(wait_for(&rx, |e| matches!(e, TermEvent::Exit(Some(7)))));
    }

    /// Informativa: depende de que ConPTY deje pasar las secuencias OSC 133.
    /// `cargo test -- --ignored powershell_integration`
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn powershell_integration_marks_blocks() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("shell");
        let (t, rx) = spawn_windows(&shell::launch(None, None).program, Some(dir));
        let editing = |t: &Terminal| {
            t.blocks()
                .current()
                .is_some_and(|b| b.state == BlockState::Editing)
        };
        let limit = Instant::now() + Duration::from_secs(30);
        while !editing(&t) && Instant::now() < limit {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(editing(&t), "no llegó la marca del prompt:\n{}", screen(&t));
        // Qué consola atiende el panel: la incluida o la del sistema.
        let consoles: Vec<String> =
            crate::agents::process::group_members(std::process::id() as i32)
                .into_iter()
                .filter_map(crate::agents::process::info)
                .filter_map(|p| p.args.into_iter().next())
                .filter(|a| {
                    a.to_lowercase().contains("console") || a.to_lowercase().contains("conhost")
                })
                .collect();
        eprintln!("Consola del panel: {consoles:?}");
        std::thread::sleep(Duration::from_millis(300));
        t.write("echo 'añ ok'; cmd /c exit 3\r".to_string().into_bytes());
        while !t
            .blocks()
            .get(1)
            .is_some_and(|b| matches!(b.state, BlockState::Finished(_)))
            && Instant::now() < limit
        {
            std::thread::sleep(Duration::from_millis(50));
        }
        {
            let blocks = t.blocks();
            let b = blocks.get(1).expect("primer bloque");
            assert_eq!(b.state, BlockState::Finished(Some(3)), "{}", screen(&t));
            assert_eq!(b.command, "echo 'añ ok'; cmd /c exit 3");
        }
        assert!(wait_for(&rx, |e| matches!(e, TermEvent::Cwd(_))));
        t.write(b"exit\r".to_vec());
        assert!(wait_for(&rx, |e| matches!(e, TermEvent::Exit(_))));
    }

    #[cfg(unix)]
    #[test]
    fn zsh_integration_marks_blocks() {
        let zsh = "/bin/zsh";
        if !std::path::Path::new(zsh).exists() {
            return;
        }
        // Carpeta personal temporal con un tema que reescribe PS1 en precmd,
        // como hacen oh-my-posh o starship.
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join(".zshrc"),
            "t_precmd() { PS1='tema> ' }\nprecmd_functions+=(t_precmd)\n",
        )
        .unwrap();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("shell");
        let (t, rx) = Terminal::spawn(SpawnOptions {
            shell: Some(zsh.into()),
            cwd: Some(home.path().into()),
            scrollback: 1000,
            theme: Theme::by_id("larva"),
            cursor_blink: false,
            cursor: CursorShape::Block,
            shell_dir: Some(dir),
            extra_env: vec![("HOME".into(), home.path().to_string_lossy().into_owned())],
        })
        .unwrap();
        let editing = |t: &Terminal| {
            t.blocks()
                .current()
                .is_some_and(|b| b.state == BlockState::Editing)
        };
        let limit = Instant::now() + Duration::from_secs(10);
        while !editing(&t) && Instant::now() < limit {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(200));
        t.write("echo 'añ ok'; (exit 3)\n".to_string().into_bytes());
        while !t
            .blocks()
            .get(1)
            .is_some_and(|b| matches!(b.state, BlockState::Finished(_)))
            && Instant::now() < limit
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(300));
        {
            let blocks = t.blocks();
            let b = blocks.get(1).expect("primer bloque");
            assert_eq!(b.state, BlockState::Finished(Some(3)), "{}", screen(&t));
            assert_eq!(b.command, "echo 'añ ok'; (exit 3)");
            assert_eq!(blocks.current().unwrap().id, 2);
        }
        {
            let term = t.term.lock();
            let grid = term.grid();
            let head = (0..5)
                .map(Line)
                .find(|l| head_at(grid, *l) == Some(1))
                .unwrap();
            assert_eq!(output_text(&term, 1, head), "añ ok");
        }
        assert!(wait_for(&rx, |e| matches!(e, TermEvent::Cwd(_))));
        t.write(b"exit\n".to_vec());
        assert!(wait_for(&rx, |e| matches!(e, TermEvent::Exit(_))));
    }
}
