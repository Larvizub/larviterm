//! Lo poco de AppKit que GPUI 0.2 no expone: arrastrar la ventana desde una
//! barra propia, y avisar en el Dock.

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

/// Salto único del icono en el Dock (solo si la app no está en primer plano).
pub fn request_attention() {
    const INFORMATIONAL: u64 = 10;
    // SAFETY: GPUI ejecuta las tareas de la interfaz en el hilo principal.
    unsafe {
        let app: Id = msg_send![class!(NSApplication), sharedApplication];
        let _: i64 = msg_send![app, requestUserAttention: INFORMATIONAL];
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
            let text: Id =
                msg_send![manager, stringWithFileSystemRepresentation: raw.as_ptr() length: len];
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

#[cfg(test)]
mod tests {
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
