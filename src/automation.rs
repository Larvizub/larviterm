//! Guiones de prueba (solo con `--features automation`).
//!
//! Lee órdenes de `LARVITERM_SCRIPT` y las aplica a la ventana real:
//!   wait <ms> · key <atajo> · type <texto> · enter · shot <ruta.png>
//!   resize <ancho> <alto> · move|down|up <x> <y> · scroll <x> <y> <líneas> · quit
//!   titlebar <x> <y>: si macOS movería la ventana al arrastrar desde ahí
//!   close: pulsa el botón rojo de la ventana

use std::ffi::{CString, c_void};
use std::time::Duration;

use gpui::{App, Keystroke, Modifiers, Window, WindowHandle, px, size};
use objc::runtime::{BOOL, Object, YES};
use objc::{class, msg_send, sel, sel_impl};

use crate::ui::workspace::Root;

pub fn start(window: WindowHandle<Root>, cx: &mut App) {
    let Ok(path) = std::env::var("LARVITERM_SCRIPT") else {
        return;
    };
    let script = std::fs::read_to_string(path).expect("guion ilegible");
    // Sin tipo: no se presta la vista raíz mientras se procesan los eventos.
    let window = gpui::AnyWindowHandle::from(window);
    cx.spawn(async move |cx| {
        for line in script.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
            if verb == "wait" {
                let ms = rest.parse().unwrap_or(100);
                cx.background_executor()
                    .timer(Duration::from_millis(ms))
                    .await;
                continue;
            }
            // Los eventos nativos vuelven a entrar en GPUI: la app no puede estar
            // prestada mientras se envían.
            if !native(verb, rest) {
                let _ = window.update(cx, |_, window, cx| run(verb, rest, window, cx));
            }
            cx.background_executor()
                .timer(Duration::from_millis(40))
                .await;
        }
    })
    .detach();
}

fn native(verb: &str, rest: &str) -> bool {
    let n: Vec<f32> = rest
        .split_whitespace()
        .filter_map(|n| n.parse().ok())
        .collect();
    match verb {
        "move" => mouse(if n.len() > 2 { 6 } else { 5 }, n[0], n[1], 1),
        "down" => mouse(1, n[0], n[1], 1),
        "click2" => mouse(1, n[0], n[1], 2),
        "rdown" => mouse(3, n[0], n[1], 1),
        "up" => mouse(2, n[0], n[1], 1),
        // Igual que `down`/`up`, pero por la cola de eventos de la app.
        "post" => post_click(n[0], n[1], 1),
        // Pulsa un botón del aviso nativo abierto.
        "answer" => answer(rest),
        // Como el botón rojo de la ventana.
        "close" => unsafe {
            let null: Id = std::ptr::null_mut();
            let _: () = msg_send![ns_window(), performClose: null];
        },
        "double" => {
            post_click(n[0], n[1], 1);
            post_click(n[0], n[1], 2);
        }
        "right" => right_click(n[0], n[1]),
        "scroll" => scroll(n[0], n[1], n[2]),
        // Los eventos de estos guiones no pasan por el servidor de ventanas, que
        // es quien mueve la ventana desde la franja de arriba: se le pregunta a AppKit.
        "titlebar" => titlebar(n[0], n[1]),
        // Pasa por el sistema de entrada de macOS (acentos, IME).
        "native" => {
            let mut parts = rest.split(' ');
            let code: u16 = parts.next().unwrap().parse().unwrap();
            let chars = parts.next().unwrap_or("");
            let flags: u64 = parts.next().and_then(|f| f.parse().ok()).unwrap_or(0);
            native_key(code, chars, flags);
        }
        // Composición de acentos como la hace macOS: marcar y luego insertar.
        "mark" | "insert" => unsafe {
            let view: Id = msg_send![ns_window(), firstResponder];
            let text = cfstr(rest) as Id;
            let none = NSRange {
                location: i64::MAX as u64,
                length: 0,
            };
            if verb == "mark" {
                let sel = NSRange {
                    location: 0,
                    length: rest.encode_utf16().count() as u64,
                };
                let _: () =
                    msg_send![view, setMarkedText: text selectedRange: sel replacementRange: none];
            } else {
                let _: () = msg_send![view, insertText: text replacementRange: none];
            }
        },
        _ => return false,
    }
    true
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NSRange {
    location: u64,
    length: u64,
}

fn run(verb: &str, rest: &str, window: &mut Window, cx: &mut App) {
    let nums: Vec<f32> = rest
        .split_whitespace()
        .filter_map(|n| n.parse().ok())
        .collect();
    match verb {
        "key" => {
            for k in rest.split_whitespace() {
                window.dispatch_keystroke(Keystroke::parse(k).unwrap(), cx);
            }
        }
        "type" => {
            for c in rest.chars() {
                let key = Keystroke {
                    modifiers: Modifiers::default(),
                    key: if c == ' ' {
                        "space".into()
                    } else {
                        c.to_lowercase().to_string()
                    },
                    key_char: Some(c.to_string()),
                };
                window.dispatch_keystroke(key, cx);
            }
        }
        "enter" => {
            window.dispatch_keystroke(Keystroke::parse("enter").unwrap(), cx);
        }
        "resize" => window.resize(size(px(nums[0]), px(nums[1]))),
        "clip" => println!(
            "PORTAPAPELES: {:?}",
            cx.read_from_clipboard().and_then(|c| c.text())
        ),
        "shot" => capture(rest),
        "quit" => cx.quit(),
        other => eprintln!("orden desconocida: {other}"),
    }
}

// --- Eventos nativos dirigidos a la propia ventana ----------------------------

type Id = *mut Object;

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Frame {
    origin: CGPoint,
    size: CGPoint,
}

unsafe impl objc::Encode for CGPoint {
    fn encode() -> objc::Encoding {
        unsafe { objc::Encoding::from_str("{CGPoint=dd}") }
    }
}

unsafe fn ns_window() -> Id {
    unsafe {
        let app: Id = msg_send![class!(NSApplication), sharedApplication];
        let windows: Id = msg_send![app, windows];
        let n: usize = msg_send![windows, count];
        for i in 0..n {
            let w: Id = msg_send![windows, objectAtIndex: i];
            let visible: BOOL = msg_send![w, isVisible];
            let f: Frame = msg_send![w, frame];
            if visible == YES && f.size.y > 200.0 {
                return w;
            }
        }
        std::ptr::null_mut()
    }
}

fn mouse(kind: u64, x: f32, y: f32, clicks: i64) {
    unsafe {
        let w = ns_window();
        let f: Frame = msg_send![w, frame];
        let at = CGPoint {
            x: x as f64,
            y: f.size.y - y as f64,
        };
        let number: i64 = msg_send![w, windowNumber];
        let null: Id = std::ptr::null_mut();
        let event: Id = msg_send![class!(NSEvent), mouseEventWithType: kind location: at
            modifierFlags: 0u64 timestamp: 0f64 windowNumber: number context: null
            eventNumber: 0i64 clickCount: clicks pressure: 1f32];
        let _: () = msg_send![w, sendEvent: event];
    }
}

/// Si AppKit dejaría que el servidor de ventanas moviera la ventana al arrastrar
/// desde (x, y), y el tamaño de la región que le envía (12 bytes: vacía).
fn titlebar(x: f32, y: f32) {
    unsafe {
        let w = ns_window();
        let f: Frame = msg_send![w, frame];
        let content: Id = msg_send![w, contentView];
        let theme: Id = msg_send![content, superview];
        let at = CGPoint {
            x: x as f64,
            y: f.size.y - y as f64,
        };
        let strip: Frame = msg_send![w, _draggableFrame];
        let inside = at.x >= strip.origin.x
            && at.x < strip.origin.x + strip.size.x
            && at.y >= strip.origin.y
            && at.y < strip.origin.y + strip.size.y;
        let owned: BOOL = msg_send![theme, _pointCoincidesWithOpaqueSubview: at];
        let region: Id = msg_send![w, _lastDragRegionData];
        let bytes: usize = if region.is_null() {
            0
        } else {
            msg_send![region, length]
        };
        let what = if !inside {
            "fuera de la franja"
        } else if owned == YES {
            "de la app"
        } else {
            "mueve la ventana"
        };
        println!("FRANJA {x} {y}: {what} (región de arrastre: {bytes} bytes)");
    }
}

/// Clic derecho creado como evento del sistema: los de `NSEvent` llegan siempre
/// con el número de botón izquierdo.
fn right_click(x: f32, y: f32) {
    unsafe {
        let w = ns_window();
        let view: Id = msg_send![w, firstResponder];
        let f: Frame = msg_send![w, frame];
        let screens: Id = msg_send![class!(NSScreen), screens];
        let primary: Id = msg_send![screens, objectAtIndex: 0usize];
        let s: Frame = msg_send![primary, frame];
        // Sin ventana asociada, `locationInWindow` son coordenadas de pantalla:
        // se elige el punto que GPUI interpretará como (x, y) de la ventana.
        let at = CGPoint {
            x: x as f64,
            y: s.size.y - (f.size.y - y as f64),
        };
        for (kind, down) in [(3u32, true), (4, false)] {
            let event = CGEventCreateMouseEvent(std::ptr::null(), kind, at, 1);
            let ns: Id = msg_send![class!(NSEvent), eventWithCGEvent: event];
            if down {
                let _: () = msg_send![view, rightMouseDown: ns];
            } else {
                let _: () = msg_send![view, rightMouseUp: ns];
            }
        }
    }
}

fn answer(title: &str) {
    unsafe fn find(view: Id, title: &str) -> Option<Id> {
        unsafe {
            let is_button: objc::runtime::BOOL = msg_send![view, isKindOfClass: class!(NSButton)];
            if is_button == objc::runtime::YES {
                let text: Id = msg_send![view, title];
                let raw: *const std::ffi::c_char = msg_send![text, UTF8String];
                if std::ffi::CStr::from_ptr(raw).to_string_lossy() == title {
                    return Some(view);
                }
            }
            let children: Id = msg_send![view, subviews];
            let count: usize = msg_send![children, count];
            (0..count).find_map(|i| {
                let child: Id = msg_send![children, objectAtIndex: i];
                find(child, title)
            })
        }
    }
    unsafe {
        let sheet: Id = msg_send![ns_window(), attachedSheet];
        if sheet.is_null() {
            eprintln!("no hay ningún aviso");
            return;
        }
        let content: Id = msg_send![sheet, contentView];
        match find(content, title) {
            Some(button) => {
                let null: Id = std::ptr::null_mut();
                let _: () = msg_send![button, performClick: null];
            }
            None => eprintln!("el aviso no tiene «{title}»"),
        }
    }
}

fn post_click(x: f32, y: f32, count: i64) {
    unsafe {
        let app: Id = msg_send![class!(NSApplication), sharedApplication];
        let w = ns_window();
        let f: Frame = msg_send![w, frame];
        let number: i64 = msg_send![w, windowNumber];
        let null: Id = std::ptr::null_mut();
        for kind in [1u64, 2] {
            let at = CGPoint {
                x: x as f64,
                y: f.size.y - y as f64,
            };
            let event: Id = msg_send![class!(NSEvent), mouseEventWithType: kind location: at
                modifierFlags: 0u64 timestamp: 0f64 windowNumber: number context: null
                eventNumber: 0i64 clickCount: count pressure: 1f32];
            let _: () = msg_send![app, postEvent: event atStart: objc::runtime::NO];
        }
    }
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreateScrollWheelEvent2(
        source: *const c_void,
        units: u32,
        count: u32,
        w1: i32,
        w2: i32,
        w3: i32,
    ) -> *const c_void;
    fn CGEventSetLocation(event: *const c_void, at: CGPoint);
    fn CGEventCreateMouseEvent(
        source: *const c_void,
        kind: u32,
        at: CGPoint,
        button: u32,
    ) -> *const c_void;
}

fn scroll(x: f32, y: f32, lines: f32) {
    unsafe {
        let w = ns_window();
        let f: Frame = msg_send![w, frame];
        let screen: Id = msg_send![w, screen];
        let s: Frame = msg_send![screen, frame];
        let event = CGEventCreateScrollWheelEvent2(std::ptr::null(), 1, 1, lines as i32, 0, 0);
        CGEventSetLocation(
            event,
            CGPoint {
                x: f.origin.x + x as f64,
                y: s.size.y - (f.origin.y + f.size.y) + y as f64,
            },
        );
        let ns: Id = msg_send![class!(NSEvent), eventWithCGEvent: event];
        let _: () = msg_send![w, sendEvent: ns];
    }
}

fn native_key(code: u16, chars: &str, flags: u64) {
    unsafe {
        let w = ns_window();
        let number: i64 = msg_send![w, windowNumber];
        let null: Id = std::ptr::null_mut();
        let text = cfstr(chars) as Id;
        for kind in [10u64, 11] {
            let event: Id = msg_send![class!(NSEvent), keyEventWithType: kind
                location: CGPoint { x: 0.0, y: 0.0 } modifierFlags: flags timestamp: 0f64
                windowNumber: number context: null characters: text
                charactersIgnoringModifiers: text isARepeat: objc::runtime::NO keyCode: code];
            let _: () = msg_send![w, sendEvent: event];
        }
    }
}

// --- Captura de la propia ventana: no necesita permiso de grabación -----------

#[repr(C)]
struct CGRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    fn CGWindowListCopyWindowInfo(option: u32, window: u32) -> *const c_void;
    fn CFArrayGetCount(a: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(a: *const c_void, i: isize) -> *const c_void;
    fn CFDictionaryGetValue(d: *const c_void, k: *const c_void) -> *const c_void;
    fn CFNumberGetValue(n: *const c_void, kind: isize, out: *mut c_void) -> u8;
    fn CFStringCreateWithCString(a: *const c_void, s: *const i8, e: u32) -> *const c_void;
    fn CFURLCreateFromFileSystemRepresentation(
        a: *const c_void,
        b: *const u8,
        len: isize,
        dir: u8,
    ) -> *const c_void;
    fn CGImageDestinationCreateWithURL(
        url: *const c_void,
        kind: *const c_void,
        n: usize,
        o: *const c_void,
    ) -> *const c_void;
    fn CGImageDestinationAddImage(d: *const c_void, i: *const c_void, o: *const c_void);
    fn CGImageDestinationFinalize(d: *const c_void) -> u8;
}

fn cfstr(s: &str) -> *const c_void {
    let c = CString::new(s).unwrap();
    unsafe { CFStringCreateWithCString(std::ptr::null(), c.as_ptr().cast(), 0x0800_0100) }
}

fn capture(path: &str) {
    unsafe {
        let pid = std::process::id() as i32;
        let list = CGWindowListCopyWindowInfo(1, 0);
        let int = |d, key: &str| {
            let mut v = 0i32;
            let n = CFDictionaryGetValue(d, cfstr(key));
            if !n.is_null() {
                CFNumberGetValue(n, 3, (&raw mut v).cast());
            }
            v
        };
        let mut target = None;
        for i in 0..CFArrayGetCount(list) {
            let d = CFArrayGetValueAtIndex(list, i);
            if int(d, "kCGWindowOwnerPID") == pid && int(d, "kCGWindowLayer") == 0 {
                target = Some(int(d, "kCGWindowNumber") as u32);
                break;
            }
        }
        let Some(id) = target else {
            eprintln!("sin ventana visible");
            return;
        };
        let f = libc::dlsym(
            libc::RTLD_DEFAULT,
            c"CGWindowListCreateImage".as_ptr().cast(),
        );
        if f.is_null() {
            eprintln!("captura no disponible");
            return;
        }
        let f: extern "C" fn(CGRect, u32, u32, u32) -> *const c_void = std::mem::transmute(f);
        let null = CGRect {
            x: f64::INFINITY,
            y: f64::INFINITY,
            w: 0.0,
            h: 0.0,
        };
        let image = f(null, 8, id, 1 | 8);
        if image.is_null() {
            eprintln!("captura vacía");
            return;
        }
        let url = CFURLCreateFromFileSystemRepresentation(
            std::ptr::null(),
            path.as_ptr(),
            path.len() as isize,
            0,
        );
        let d = CGImageDestinationCreateWithURL(url, cfstr("public.png"), 1, std::ptr::null());
        CGImageDestinationAddImage(d, image, std::ptr::null());
        println!("captura {path}: {}", CGImageDestinationFinalize(d));
    }
}
