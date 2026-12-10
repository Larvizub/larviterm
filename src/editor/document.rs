//! Lectura y guardado de archivos sin alterar lo que no se edita.

use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// Por encima de esto conviene otra herramienta.
pub const MAX_SIZE: u64 = 10 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Eol {
    Lf,
    Crlf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Latin1,
}

impl Encoding {
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 con BOM",
            Encoding::Latin1 => "Latin-1",
        }
    }
}

/// Huella del archivo, para notar cambios hechos por otros.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    size: u64,
    modified_ns: i128,
    inode: u64,
}

impl Stamp {
    pub fn of(path: &Path) -> Option<Self> {
        let m = std::fs::metadata(path).ok()?;
        #[cfg(unix)]
        return Some(Self {
            size: m.len(),
            modified_ns: m.mtime() as i128 * 1_000_000_000 + m.mtime_nsec() as i128,
            inode: m.ino(),
        });
        #[cfg(not(unix))]
        return Some(Self {
            size: m.len(),
            modified_ns: m
                .modified()
                .ok()?
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos() as i128),
            inode: 0,
        });
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Document {
    pub text: String,
    pub eol: Eol,
    pub encoding: Encoding,
    pub stamp: Option<Stamp>,
    pub writable: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LoadError {
    Binary,
    TooBig(u64),
    Missing,
    Io(String),
    /// Una imagen que no se pudo mostrar; el texto dice por qué.
    Picture(String),
}

impl LoadError {
    pub fn message(&self) -> String {
        match self {
            LoadError::Binary => "Este archivo no es de texto.".into(),
            LoadError::TooBig(n) => format!(
                "Este archivo es demasiado grande para editarlo aquí ({} MB).",
                n >> 20
            ),
            LoadError::Missing => "El archivo ya no existe.".into(),
            LoadError::Io(e) => format!("No se pudo abrir: {e}"),
            LoadError::Picture(why) => why.clone(),
        }
    }
}

pub fn load(path: &Path) -> Result<Document, LoadError> {
    let meta = std::fs::metadata(path).map_err(io_error)?;
    if !meta.is_file() {
        return Err(LoadError::Io("no es un archivo".into()));
    }
    if meta.len() > MAX_SIZE {
        return Err(LoadError::TooBig(meta.len()));
    }
    // La huella se toma antes de leer: si cambia entremedias, se notará.
    let stamp = Stamp::of(path);
    let bytes = std::fs::read(path).map_err(io_error)?;
    let (text, encoding) = decode(bytes)?;
    let (text, eol) = normalize(text);
    Ok(Document {
        text,
        eol,
        encoding,
        stamp,
        writable: is_writable(path),
    })
}

/// Otra versión del archivo (la del último commit), leída como se lee del disco.
/// `None` si no es texto.
pub fn decode_text(bytes: Vec<u8>) -> Option<String> {
    let (text, _) = decode(bytes).ok()?;
    Some(normalize(text).0)
}

pub(crate) fn io_error(e: std::io::Error) -> LoadError {
    match e.kind() {
        std::io::ErrorKind::NotFound => LoadError::Missing,
        std::io::ErrorKind::PermissionDenied => {
            LoadError::Io("no tienes permiso para leerlo".into())
        }
        _ => LoadError::Io(e.to_string()),
    }
}

#[cfg(unix)]
fn is_writable(path: &Path) -> bool {
    let Ok(c) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    // SAFETY: cadena válida terminada en cero.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(not(unix))]
fn is_writable(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| !m.permissions().readonly())
}

fn decode(bytes: Vec<u8>) -> Result<(String, Encoding), LoadError> {
    if bytes[..bytes.len().min(8_192)].contains(&0) {
        return Err(LoadError::Binary);
    }
    let (bytes, bom) = match bytes.strip_prefix(b"\xef\xbb\xbf") {
        Some(rest) => (rest.to_vec(), true),
        None => (bytes, false),
    };
    match String::from_utf8(bytes) {
        Ok(text) if bom => Ok((text, Encoding::Utf8Bom)),
        Ok(text) => Ok((text, Encoding::Utf8)),
        Err(e) => {
            let bytes = e.into_bytes();
            // Muchos bytes de control: no es texto en ninguna codificación.
            let odd = bytes
                .iter()
                .filter(|b| **b < 32 && !b"\t\n\r\x0c\x1b".contains(b))
                .count();
            if bom || odd * 50 > bytes.len() {
                return Err(LoadError::Binary);
            }
            Ok((bytes.iter().map(|b| *b as char).collect(), Encoding::Latin1))
        }
    }
}

/// Solo se considera CRLF si todos los saltos lo son: con saltos mezclados, los
/// `\r` se conservan como están.
fn normalize(text: String) -> (String, Eol) {
    let lf = text.matches('\n').count();
    let crlf = text.matches("\r\n").count();
    if lf > 0 && lf == crlf && text.matches('\r').count() == crlf {
        (text.replace("\r\n", "\n"), Eol::Crlf)
    } else {
        (text, Eol::Lf)
    }
}

pub fn encode(text: &str, eol: Eol, encoding: Encoding) -> Result<Vec<u8>, String> {
    let text = match eol {
        Eol::Lf => text.to_string(),
        Eol::Crlf => text.replace('\n', "\r\n"),
    };
    match encoding {
        Encoding::Utf8 => Ok(text.into_bytes()),
        Encoding::Utf8Bom => Ok([b"\xef\xbb\xbf", text.as_bytes()].concat()),
        Encoding::Latin1 => text
            .chars()
            .map(|c| u8::try_from(c as u32).map_err(|_| c))
            .collect::<Result<_, _>>()
            .map_err(|c| format!("«{c}» no existe en Latin-1")),
    }
}

/// Guarda de forma que un corte a medias no deje el archivo a medias.
pub fn save(path: &Path, bytes: &[u8]) -> std::io::Result<Option<Stamp>> {
    // Un enlace se sigue: se guarda el archivo al que apunta.
    let target = crate::platform::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let exists = std::fs::metadata(&target).ok();
    if exists
        .as_ref()
        .is_some_and(|m| !is_writable(&target) || !m.is_file())
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "es de solo lectura",
        ));
    }
    #[cfg(unix)]
    let linked = exists.as_ref().is_some_and(|m| m.nlink() > 1);
    #[cfg(not(unix))]
    let linked = false;
    // Sustituir el archivo rompería los enlaces duros, y en algunas carpetas no
    // se pueden crear archivos: entonces se escribe encima.
    if linked || replace(&target, bytes, exists.is_some()).is_err() {
        let mut f = std::fs::File::create(&target)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    Ok(Stamp::of(&target))
}

fn replace(target: &Path, bytes: &[u8], exists: bool) -> std::io::Result<()> {
    let dir = target.parent().unwrap_or(Path::new("."));
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let temp: PathBuf = dir.join(format!(".{name}.larviterm-{}", std::process::id()));
    let result = (|| {
        let mut f = std::fs::File::create_new(&temp)?;
        if exists {
            copy_metadata(target, &temp)?;
        }
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&temp, target)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// Permisos, atributos extendidos y listas de acceso.
#[cfg(target_os = "macos")]
fn copy_metadata(from: &Path, to: &Path) -> std::io::Result<()> {
    let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_encoded_bytes());
    let (from, to) = (c(from)?, c(to)?);
    // COPYFILE_ACL | COPYFILE_STAT | COPYFILE_XATTR
    const METADATA: libc::copyfile_flags_t = (1 << 0) | (1 << 1) | (1 << 2);
    // SAFETY: cadenas válidas; sin estado.
    let r = unsafe { libc::copyfile(from.as_ptr(), to.as_ptr(), std::ptr::null_mut(), METADATA) };
    if r == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// En Windows basta con conservar el atributo de solo lectura.
#[cfg(not(target_os = "macos"))]
fn copy_metadata(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::set_permissions(to, std::fs::metadata(from)?.permissions())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    fn dir() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = crate::platform::canonicalize(d.path()).unwrap();
        (d, p)
    }

    #[test]
    fn any_text_survives_untouched() {
        let (_d, p) = dir();
        let f = p.join("a.txt");
        for bytes in [
            &b""[..],
            b"hola",
            b"a\n",
            b"a\nb\n\n",
            b"a\r\nb\r\n",
            b"a\r\nb\nc\r",
            b"\xef\xbb\xbfcon bom\n",
            "ñandú 👍\n".as_bytes(),
            b"a\xf1o en latin-1\r\n",
            b"\n",
            b"\r\n",
        ] {
            std::fs::write(&f, bytes).unwrap();
            let d = load(&f).unwrap();
            // Pasa por el editor sin cambios.
            let b = crate::editor::buffer::Buffer::new(&d.text, crate::editor::language::plain());
            let out = encode(&b.text(), d.eol, d.encoding).unwrap();
            assert_eq!(out, bytes, "{:?}", String::from_utf8_lossy(bytes));
            save(&f, &out).unwrap();
            assert_eq!(std::fs::read(&f).unwrap(), bytes);
        }
    }

    #[test]
    fn what_cannot_be_edited() {
        let (_d, p) = dir();
        let f = p.join("x");
        std::fs::write(&f, b"\x7fELF\0\0").unwrap();
        assert_eq!(load(&f), Err(LoadError::Binary));
        std::fs::write(&f, [0xff, 1, 2, 3, 4, 5, 6]).unwrap();
        assert_eq!(load(&f), Err(LoadError::Binary));
        assert_eq!(load(&p.join("nada")), Err(LoadError::Missing));
        assert!(matches!(load(&p), Err(LoadError::Io(_))));
        let big = std::fs::File::create(&f).unwrap();
        big.set_len(MAX_SIZE + 1).unwrap();
        assert!(matches!(load(&f), Err(LoadError::TooBig(_))));
        assert!(encode("€", Eol::Lf, Encoding::Latin1).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn saving_keeps_permissions_links_and_leaves_nothing_behind() {
        let (_d, p) = dir();
        let f = p.join("script.sh");
        std::fs::write(&f, "a").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        let link = p.join("enlace");
        std::os::unix::fs::symlink(&f, &link).unwrap();
        save(&link, b"b").unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(std::fs::read(&f).unwrap(), b"b");
        assert_eq!(
            std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o755
        );
        let hard = p.join("duro");
        std::fs::hard_link(&f, &hard).unwrap();
        save(&f, b"c").unwrap();
        assert_eq!(
            std::fs::read(&hard).unwrap(),
            b"c",
            "los enlaces duros siguen unidos"
        );
        save(&p.join("nuevo"), b"n").unwrap();
        let names: Vec<_> = std::fs::read_dir(&p)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names.len(), 4, "{names:?}");
    }

    #[cfg(unix)]
    #[test]
    fn read_only_files_are_respected() {
        let (_d, p) = dir();
        let f = p.join("ro");
        std::fs::write(&f, "a").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o444)).unwrap();
        assert!(!load(&f).unwrap().writable);
        assert!(save(&f, b"b").is_err());
        assert_eq!(std::fs::read(&f).unwrap(), b"a");
    }

    #[test]
    fn stamps_notice_changes() {
        let (_d, p) = dir();
        let f = p.join("a");
        std::fs::write(&f, "1").unwrap();
        let a = Stamp::of(&f);
        assert_eq!(a, Stamp::of(&f));
        std::fs::write(&f, "12").unwrap();
        assert_ne!(a, Stamp::of(&f));
        let saved = save(&f, b"123").unwrap();
        assert_eq!(saved, Stamp::of(&f));
        std::fs::remove_file(&f).unwrap();
        assert_eq!(Stamp::of(&f), None);
    }
}
