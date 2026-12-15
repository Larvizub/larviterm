//! Lo que GPUI 0.2 no expone y depende del sistema: arrastrar la ventana, avisar
//! en el Dock o la barra de tareas, la papelera y lanzar programas auxiliares.

use std::ffi::OsStr;
use std::process::Command;

#[cfg(target_os = "macos")]
pub use mac::*;
#[cfg(windows)]
pub use win::*;

/// Programa auxiliar (git, gh, agentes) que corre sin terminal propia.
///
/// En Windows busca también los `.cmd` de npm y evita que cada llamada abra
/// una ventana de consola.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let program = program.as_ref();
        let mut c = Command::new(which(program).unwrap_or_else(|| program.into()));
        c.creation_flags(CREATE_NO_WINDOW);
        c
    }
    #[cfg(not(windows))]
    Command::new(program)
}

/// Ruta completa de un programa del PATH, con las extensiones de Windows.
#[cfg(windows)]
pub fn which(program: &OsStr) -> Option<std::path::PathBuf> {
    let path = std::path::Path::new(program);
    if path.components().count() > 1 || path.extension().is_some() {
        return None;
    }
    let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    std::env::split_paths(&std::env::var_os("PATH")?).find_map(|dir| {
        exts.split(';')
            .filter(|e| !e.is_empty())
            .map(|ext| dir.join(path).with_extension(ext.trim_start_matches('.')))
            .find(|p| p.is_file())
    })
}

/// Ruta real (sin enlaces, `..` ni barra final). En Windows, sin el prefijo
/// `\\?\` que añade `canonicalize`: las rutas del shell y de git no lo llevan.
pub fn canonicalize(path: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    let real = std::fs::canonicalize(path)?;
    Ok(strip_verbatim(real))
}

fn strip_verbatim(path: std::path::PathBuf) -> std::path::PathBuf {
    let text = path.to_string_lossy();
    let plain = if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        Some(format!(r"\\{rest}"))
    } else {
        text.strip_prefix(r"\\?\")
            .filter(|rest| rest.as_bytes().get(1) == Some(&b':'))
            .map(str::to_string)
    };
    plain.map_or(path, Into::into)
}

/// Termina un programa auxiliar y lo que haya lanzado.
#[cfg(windows)]
pub fn terminate(child: &mut std::process::Child) {
    use std::process::Stdio;
    // `/T` alcanza también a los procesos que haya lanzado.
    let _ = command("taskkill")
        .args(["/T", "/F", "/PID", &child.id().to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = child.kill();
    let _ = child.wait();
}

/// Termina un programa auxiliar lanzado en su propio grupo de procesos, y lo
/// que haya lanzado; si no obedece, a la fuerza.
#[cfg(unix)]
pub fn terminate(child: &mut std::process::Child) {
    let group = -(child.id() as i32);
    unsafe { libc::kill(group, libc::SIGTERM) };
    for _ in 0..20 {
        if matches!(child.try_wait(), Ok(Some(_))) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    unsafe { libc::kill(group, libc::SIGKILL) };
    let _ = child.wait();
}

/// Nombre del gestor de archivos del sistema, para los menús.
pub const FILE_MANAGER: &str = if cfg!(windows) {
    "el Explorador"
} else {
    "Finder"
};

#[cfg(target_os = "macos")]
mod mac {
    use gpui::{App, Window};
    use objc::rc::StrongPtr;
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};

    type Id = *mut Object;

    /// Empieza a mover la ventana con el clic en curso.
    pub fn drag_window(window: &Window, cx: &App) {
        // SAFETY: se llama en el hilo principal, atendiendo un evento de ratón.
        let event = unsafe {
            let app: Id = msg_send![class!(NSApplication), sharedApplication];
            let event: Id = msg_send![app, currentEvent];
            if event.is_null() {
                return;
            }
            // AppKit lanza una excepción si el evento no es el clic que inicia el arrastre.
            const LEFT_MOUSE_DOWN: u64 = 1;
            let kind: u64 = msg_send![event, type];
            if kind != LEFT_MOUSE_DOWN {
                return;
            }
            StrongPtr::retain(event)
        };
        // AppKit puede volver a llamar a GPUI mientras mueve la ventana: hay que
        // salir antes del manejador actual.
        window
            .spawn(cx, async move |_| unsafe {
                let ns_window: Id = msg_send![*event, window];
                if !ns_window.is_null() {
                    let _: () = msg_send![ns_window, performWindowDragWithEvent: *event];
                }
            })
            .detach();
    }

    /// Deja que solo las zonas que lo piden (`titlebar_area`) muevan la ventana.
    ///
    /// Con la barra de título transparente, AppKit trata la franja de arriba
    /// (unos 32 pt) como barra de título: el servidor de ventanas mueve la ventana
    /// al arrastrar cualquier cosa de esa franja, como una pestaña. Lo único que la
    /// excluye es que la vista diga en `_opaqueRectForWindowMoveWhenInTitlebar`
    /// qué parte es suya, como hacen los botones; `mouseDownCanMoveWindow` no
    /// cuenta (macOS 27). La vista de GPUI reclama todo su rectángulo, igual que
    /// hace el GPUI de Zed. Devuelve si quedó aplicado.
    pub fn disable_native_window_drag() -> bool {
        use objc::runtime::{Class, Imp, Sel, class_addMethod};

        #[repr(C)]
        struct Rect {
            origin: [f64; 2],
            size: [f64; 2],
        }
        extern "C" fn whole_view(this: &Object, _: Sel) -> Rect {
            // SAFETY: `this` es una vista viva; AppKit pregunta desde el hilo principal.
            unsafe { msg_send![this, bounds] }
        }
        // GPUI registra su vista al cargarse, antes de abrir ninguna ventana.
        let Some(class) = Class::get("GPUIView") else {
            return false;
        };
        let selector = sel!(_opaqueRectForWindowMoveWhenInTitlebar);
        // SAFETY: la función tiene la firma del selector (NSRect, id, SEL).
        let ours =
            unsafe { std::mem::transmute::<extern "C" fn(&Object, Sel) -> Rect, Imp>(whole_view) };
        // SAFETY: GPUI no define el método en su vista: se añade por encima del de
        // NSView, y la función vive lo que el proceso. Si ya está, no cambia nada.
        unsafe {
            class_addMethod(
                class as *const Class as *mut Class,
                selector,
                ours,
                c"{CGRect={CGPoint=dd}{CGSize=dd}}@:".as_ptr(),
            )
        };
        class
            .instance_method(selector)
            .is_some_and(|m| std::ptr::fn_addr_eq(m.implementation(), ours))
    }

    /// Radio del desenfoque del fondo. Con 30 ya no se lee el texto de detrás;
    /// con 50 solo quedan manchas de color.
    const BLUR_RADIUS: i64 = 50;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        // API privada del servidor de ventanas: la usan Terminal, iTerm2 y Ghostty.
        fn CGSMainConnectionID() -> *mut std::ffi::c_void;
        fn CGSSetWindowBackgroundBlurRadius(
            connection: *mut std::ffi::c_void,
            window: isize,
            radius: i64,
        ) -> i32;
    }

    /// Desenfoca lo que hay detrás de la ventana, o deja de hacerlo.
    ///
    /// El `NSVisualEffectView` que pone GPUI con `WindowBackgroundAppearance::Blurred`
    /// apenas desenfoca en las versiones recientes de macOS: el texto de las
    /// ventanas de detrás se sigue leyendo.
    pub fn set_blur(window: &Window, on: bool) {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        // `Window` tiene también un `window_handle` propio que no es el nativo.
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return;
        };
        // SAFETY: hilo principal; la vista es la de GPUI y vive tanto como la ventana.
        unsafe {
            let view = appkit.ns_view.as_ptr() as Id;
            let ns_window: Id = msg_send![view, window];
            if ns_window.is_null() {
                return;
            }
            let number: isize = msg_send![ns_window, windowNumber];
            let radius = if on { BLUR_RADIUS } else { 0 };
            CGSSetWindowBackgroundBlurRadius(CGSMainConnectionID(), number, radius);
        }
    }

    /// Salto único del icono en el Dock (solo si la app no está en primer plano).
    pub fn request_attention() {
        const INFORMATIONAL: u64 = 10;
        // SAFETY: GPUI ejecuta las tareas de la interfaz en el hilo principal.
        unsafe {
            let app: Id = msg_send![class!(NSApplication), sharedApplication];
            let _: i64 = msg_send![app, requestUserAttention: INFORMATIONAL];
        }
    }

    /// Trabajo de los agentes en curso. Mientras viva, macOS no frena la app
    /// aunque esté oculta (App Nap) y, con `awake`, no duerme la Mac por
    /// inactividad; la pantalla sí puede apagarse. Cerrar la tapa o elegir
    /// «Reposo» la duerme igual.
    pub struct Activity(StrongPtr);

    impl Activity {
        pub const REASON: &str = "Agentes trabajando en Larviterm";

        pub fn begin(awake: bool) -> Self {
            // Los valores de `NSActivityOptions`.
            const IDLE_SYSTEM_SLEEP_DISABLED: u64 = 1 << 20;
            const USER_INITIATED: u64 = 0x00FF_FFFF | IDLE_SYSTEM_SLEEP_DISABLED;
            let options = if awake {
                USER_INITIATED
            } else {
                USER_INITIATED & !IDLE_SYSTEM_SLEEP_DISABLED
            };
            let text = std::ffi::CString::new(Self::REASON).unwrap();
            // SAFETY: NSProcessInfo admite llamadas desde cualquier hilo; el
            // testigo se retiene hasta `endActivity:`.
            let token = objc::rc::autoreleasepool(|| unsafe {
                let reason: Id = msg_send![class!(NSString), alloc];
                let reason = StrongPtr::new(msg_send![reason, initWithUTF8String: text.as_ptr()]);
                let info: Id = msg_send![class!(NSProcessInfo), processInfo];
                let token: Id = msg_send![info, beginActivityWithOptions: options reason: *reason];
                StrongPtr::retain(token)
            });
            Self(token)
        }
    }

    impl Drop for Activity {
        fn drop(&mut self) {
            // SAFETY: el testigo es el que devolvió `beginActivityWithOptions:`.
            objc::rc::autoreleasepool(|| unsafe {
                let info: Id = msg_send![class!(NSProcessInfo), processInfo];
                let _: () = msg_send![info, endActivity: *self.0];
            });
        }
    }

    /// Número sobre el icono del Dock; 0 lo quita.
    pub fn set_badge(count: usize) {
        // SAFETY: hilo principal; la cadena se libera al final del bloque.
        unsafe {
            let app: Id = msg_send![class!(NSApplication), sharedApplication];
            let tile: Id = msg_send![app, dockTile];
            if count == 0 {
                let _: () = msg_send![tile, setBadgeLabel: std::ptr::null_mut::<Object>()];
                return;
            }
            let text = std::ffi::CString::new(count.to_string()).unwrap();
            let label: Id = msg_send![class!(NSString), alloc];
            let label: Id = msg_send![label, initWithUTF8String: text.as_ptr()];
            let label = StrongPtr::new(label);
            let _: () = msg_send![tile, setBadgeLabel: *label];
        }
    }

    /// Mueve un archivo o carpeta a la papelera.
    pub fn trash(path: &std::path::Path) -> Result<(), String> {
        use std::os::unix::ffi::OsStrExt;
        let raw = std::ffi::CString::new(path.as_os_str().as_bytes())
            .map_err(|_| "Ruta no válida.".to_string())?;
        // SAFETY: NSFileManager admite llamadas desde cualquier hilo; el bloque de
        // autorelease libera los objetos temporales.
        unsafe {
            objc::rc::autoreleasepool(|| {
                let manager: Id = msg_send![class!(NSFileManager), defaultManager];
                let len = raw.as_bytes().len();
                let text: Id = msg_send![manager, stringWithFileSystemRepresentation: raw.as_ptr() length: len];
                let url: Id = msg_send![class!(NSURL), fileURLWithPath: text];
                let null = std::ptr::null_mut::<Id>();
                let ok: objc::runtime::BOOL =
                    msg_send![manager, trashItemAtURL: url resultingItemURL: null error: null];
                if ok == objc::runtime::YES {
                    Ok(())
                } else {
                    Err(format!(
                        "No se pudo mover a la papelera: {}",
                        path.display()
                    ))
                }
            })
        }
    }
}

#[cfg(windows)]
mod win {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::System::Power::{
        ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
    };
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW,
        SHFileOperationW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FlashWindowEx, GetForegroundWindow,
        GetWindowThreadProcessId, IsWindowVisible,
    };

    /// La ventana visible de este proceso (Larviterm solo abre una).
    fn own_window() -> Option<HWND> {
        unsafe extern "system" fn visit(hwnd: HWND, found: LPARAM) -> i32 {
            let mut pid = 0u32;
            // SAFETY: `found` apunta al `Option<HWND>` de `own_window`.
            unsafe {
                GetWindowThreadProcessId(hwnd, &mut pid);
                if pid == std::process::id() && IsWindowVisible(hwnd) != 0 {
                    *(found as *mut Option<HWND>) = Some(hwnd);
                    return 0;
                }
            }
            1
        }
        let mut found: Option<HWND> = None;
        // SAFETY: la retrollamada solo escribe en `found` mientras dura la llamada.
        unsafe { EnumWindows(Some(visit), &mut found as *mut _ as LPARAM) };
        found
    }

    /// Parpadeo del botón en la barra de tareas hasta que la ventana se active.
    pub fn request_attention() {
        let Some(hwnd) = own_window() else { return };
        // SAFETY: ventana de este proceso; la estructura vive durante la llamada.
        unsafe {
            if GetForegroundWindow() == hwnd {
                return;
            }
            let info = FLASHWINFO {
                cbSize: size_of::<FLASHWINFO>() as u32,
                hwnd,
                dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
                uCount: 0,
                dwTimeout: 0,
            };
            FlashWindowEx(&info);
        }
    }

    /// En Windows el aviso es el parpadeo de `request_attention`.
    pub fn set_badge(_count: usize) {}

    /// Trabajo de los agentes en curso. Mientras viva, y con `awake`, Windows
    /// no suspende el equipo por inactividad; la pantalla sí puede apagarse.
    /// Elegir «Suspender» o cerrar la tapa lo suspende igual.
    ///
    /// El estado es del hilo que lo pide: se crea y se suelta en el de la interfaz.
    pub struct Activity {
        awake: bool,
    }

    impl Activity {
        pub fn begin(awake: bool) -> Self {
            if awake {
                // SAFETY: solo cambia el estado de energía de este hilo.
                unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
            }
            Self { awake }
        }
    }

    impl Drop for Activity {
        fn drop(&mut self) {
            if self.awake {
                // SAFETY: vuelve al estado normal del hilo.
                unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
            }
        }
    }

    /// Mueve un archivo o carpeta a la papelera de reciclaje.
    pub fn trash(path: &std::path::Path) -> Result<(), String> {
        let path = std::path::absolute(path).map_err(|e| e.to_string())?;
        // Lista terminada en dos ceros, como pide la API.
        let mut from: Vec<u16> = path.as_os_str().encode_wide().collect();
        from.extend([0, 0]);
        let mut op = SHFILEOPSTRUCTW {
            hwnd: std::ptr::null_mut(),
            wFunc: FO_DELETE,
            pFrom: from.as_ptr(),
            pTo: std::ptr::null(),
            fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as _,
            fAnyOperationsAborted: 0,
            hNameMappings: std::ptr::null_mut(),
            lpszProgressTitle: std::ptr::null(),
        };
        // SAFETY: las cadenas viven durante la llamada.
        let code = unsafe { SHFileOperationW(&mut op) };
        if code == 0 && op.fAnyOperationsAborted == 0 {
            Ok(())
        } else {
            Err(format!(
                "No se pudo mover a la papelera: {}",
                path.display()
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn verbatim_prefix_is_removed() {
        use std::path::PathBuf;
        let strip = |p: &str| super::strip_verbatim(PathBuf::from(p));
        assert_eq!(strip(r"\\?\C:\Users\a"), PathBuf::from(r"C:\Users\a"));
        assert_eq!(strip(r"\\?\UNC\srv\share"), PathBuf::from(r"\\srv\share"));
        assert_eq!(strip("/Users/a"), PathBuf::from("/Users/a"));
    }

    /// Si GPUI cambia el nombre de su vista, arrastrar una pestaña volvería a
    /// mover la ventana. Lo que hace AppKit con el método lo comprueba la orden
    /// `titlebar` de los guiones de prueba.
    #[cfg(target_os = "macos")]
    #[test]
    fn native_window_drag_is_disabled() {
        assert!(super::disable_native_window_drag());
        assert!(super::disable_native_window_drag(), "dos veces da igual");
    }

    /// `pmset` lista lo que impide el reposo: la actividad sale con su motivo
    /// mientras vive, y solo si la pide despierta.
    #[cfg(target_os = "macos")]
    #[test]
    fn activity_keeps_the_mac_awake() {
        use super::Activity;
        let blocking_sleep = || {
            let out = std::process::Command::new("pmset")
                .args(["-g", "assertions"])
                .output()
                .unwrap();
            let me = format!("pid {}(", std::process::id());
            String::from_utf8_lossy(&out.stdout).lines().any(|l| {
                l.contains(&me)
                    && l.contains(Activity::REASON)
                    && l.contains("PreventUserIdleSystemSleep")
            })
        };
        let awake = Activity::begin(true);
        assert!(blocking_sleep());
        drop(awake);
        assert!(!blocking_sleep(), "al soltarla deja de impedirlo");
        let _nap = Activity::begin(false);
        assert!(!blocking_sleep(), "sin `awake` la Mac duerme");
    }

    /// Prueba manual: deja un archivo en la papelera.
    /// `cargo test trash_moves -- --ignored`
    #[test]
    #[ignore]
    fn trash_moves_the_file() {
        let path = dirs::home_dir()
            .unwrap()
            .join("larviterm prueba de papelera ñ.txt");
        std::fs::write(&path, "x").unwrap();
        super::trash(&path).unwrap();
        assert!(!path.exists());
        assert!(super::trash(&path).is_err(), "ya no existe");
    }
}
