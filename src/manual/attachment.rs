//! Imágenes que acompañan a un mensaje del Modo Manual. Van dentro del propio
//! mensaje (en base64): con `--restricted` el agente no puede leer archivos de
//! fuera de la carpeta. Claude no ve vídeos, así que se rechazan.

use std::path::Path;

/// Lo que admite la API por imagen, ya en base64.
const MAX_ENCODED: usize = 5 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
    pub name: String,
    pub media_type: &'static str,
    pub data: Vec<u8>,
}

impl Attachment {
    pub fn base64(&self) -> String {
        base64(&self.data)
    }
}

/// Tipo de imagen que entiende Claude, por la extensión.
pub fn media_type(extension: &str) -> Option<&'static str> {
    match extension.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

fn is_video(extension: &str) -> bool {
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "mp4" | "mov" | "m4v" | "webm" | "mkv" | "avi" | "wmv" | "flv" | "mpg" | "mpeg"
    )
}

fn encoded_len(bytes: usize) -> usize {
    bytes.div_ceil(3) * 4
}

/// Lee una imagen del disco; si no se puede adjuntar, dice por qué.
pub fn from_path(path: &Path) -> Result<Attachment, String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let extension = path
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    if is_video(&extension) {
        return Err(format!(
            "«{name}»: Claude no puede ver vídeos. Adjunta una captura en su lugar."
        ));
    }
    let Some(media_type) = media_type(&extension) else {
        return Err(format!(
            "«{name}»: solo se pueden adjuntar imágenes PNG, JPEG, GIF o WebP."
        ));
    };
    let size = std::fs::metadata(path)
        .map_err(|e| format!("«{name}»: {e}"))?
        .len();
    if encoded_len(usize::try_from(size).unwrap_or(usize::MAX)) > MAX_ENCODED {
        return Err(too_big(&name));
    }
    let data = std::fs::read(path).map_err(|e| format!("«{name}»: {e}"))?;
    from_bytes(name, media_type, data)
}

/// Una imagen que ya está en memoria (pegada del portapapeles).
pub fn from_bytes(
    name: String,
    media_type: &'static str,
    data: Vec<u8>,
) -> Result<Attachment, String> {
    if data.is_empty() {
        return Err(format!("«{name}» está vacía."));
    }
    if encoded_len(data.len()) > MAX_ENCODED {
        return Err(too_big(&name));
    }
    Ok(Attachment {
        name,
        media_type,
        data,
    })
}

fn too_big(name: &str) -> String {
    format!("«{name}» pesa demasiado: el máximo por imagen es de 3,75 MB.")
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(encoded_len(data.len()));
    for chunk in data.chunks(3) {
        let byte = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let n = (byte(0) << 16) | (byte(1) << 8) | byte(2);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_base64() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"M"), "TQ==");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(&[0xff, 0xfe, 0xfd, 0x00]), "//79AA==");
    }

    #[test]
    fn only_images_are_attached() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("Captura.PNG");
        std::fs::write(&png, [1, 2, 3]).unwrap();
        let a = from_path(&png).unwrap();
        assert_eq!(
            (a.name.as_str(), a.media_type),
            ("Captura.PNG", "image/png")
        );
        assert_eq!(a.base64(), "AQID");

        let video = dir.path().join("demo.mov");
        std::fs::write(&video, [0]).unwrap();
        assert!(from_path(&video).unwrap_err().contains("vídeos"));
        let other = dir.path().join("notas.txt");
        std::fs::write(&other, "hola").unwrap();
        assert!(from_path(&other).unwrap_err().contains("solo se pueden"));
        assert!(from_bytes("x".into(), "image/png", Vec::new()).is_err());
        let big = vec![0; MAX_ENCODED];
        assert!(
            from_bytes("x".into(), "image/png", big)
                .unwrap_err()
                .contains("demasiado")
        );
    }
}
