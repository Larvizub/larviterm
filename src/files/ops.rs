//! Crear y renombrar. Nunca sobrescribe algo que ya exista.

use std::path::{Path, PathBuf};

/// Comprueba un nombre. Se admiten subcarpetas («a/b.rs») al crear.
fn check(name: &str, nested: bool) -> Result<&str, String> {
    let name = name.trim();
    let name = if nested {
        name.trim_end_matches('/')
    } else {
        name
    };
    if name.is_empty() {
        return Err("Escribe un nombre.".into());
    }
    if name.starts_with('/') || name.contains('\0') || (!nested && name.contains('/')) {
        return Err("Ese nombre no es válido.".into());
    }
    if name
        .split('/')
        .any(|p| p.is_empty() || p == "." || p == "..")
    {
        return Err("Ese nombre no es válido.".into());
    }
    if name.split('/').any(|p| p.len() > 255) {
        return Err("Ese nombre es demasiado largo.".into());
    }
    Ok(name)
}

fn exists(path: &Path) -> bool {
    // Un enlace roto también ocupa el nombre.
    std::fs::symlink_metadata(path).is_ok()
}

pub fn create(parent: &Path, name: &str, dir: bool) -> Result<PathBuf, String> {
    let name = check(name, true)?;
    let path = parent.join(name);
    if exists(&path) {
        return Err(format!("Ya existe «{name}»."));
    }
    let made = if dir {
        std::fs::create_dir_all(&path)
    } else {
        path.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| std::fs::File::create_new(&path).map(drop))
    };
    made.map(|_| path)
        .map_err(|e| format!("No se pudo crear: {e}"))
}

pub fn rename(path: &Path, name: &str) -> Result<PathBuf, String> {
    let name = check(name, false)?;
    let target = path.with_file_name(name);
    if target == path {
        return Ok(target);
    }
    // En un disco que no distingue mayúsculas, «A» y «a» son el mismo archivo.
    #[cfg(unix)]
    let same = |a: &Path, b: &Path| {
        use std::os::unix::fs::MetadataExt;
        let id = |p: &Path| {
            std::fs::symlink_metadata(p)
                .ok()
                .map(|m| (m.dev(), m.ino()))
        };
        id(a).is_some() && id(a) == id(b)
    };
    // Windows devuelve la ruta real con sus mayúsculas: coinciden si es el mismo.
    #[cfg(not(unix))]
    let same = |a: &Path, b: &Path| {
        let real = |p: &Path| std::fs::canonicalize(p).ok();
        real(a).is_some() && real(a) == real(b)
    };
    if exists(&target) && !same(path, &target) {
        return Err(format!("Ya existe «{name}»."));
    }
    std::fs::rename(path, &target)
        .map(|_| target)
        .map_err(|e| format!("No se pudo cambiar el nombre: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_and_rename_never_overwrite() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let a = create(root, " a.txt ", false).unwrap();
        assert!(a.is_file() && a.ends_with("a.txt"));
        std::fs::write(&a, "contenido").unwrap();
        assert!(create(root, "a.txt", false).is_err());
        assert!(create(root, "a.txt", true).is_err());
        assert!(create(root, "x/y/z.rs", false).unwrap().is_file());
        assert!(create(root, "carpeta/", true).unwrap().is_dir());
        let b = create(root, "b.txt", false).unwrap();
        assert!(rename(&b, "a.txt").is_err());
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "contenido");
        let c = rename(&b, "ñ c.txt").unwrap();
        assert!(c.is_file() && !b.exists());
        let upper = rename(&c, "Ñ C.txt").unwrap();
        assert!(upper.is_file());
        assert_eq!(rename(&upper, "Ñ C.txt").unwrap(), upper);
    }

    #[test]
    fn bad_names() {
        let d = tempfile::tempdir().unwrap();
        for n in [
            "",
            "  ",
            "/abs",
            "../fuera",
            "a/../../b",
            "a//b",
            ".",
            "..",
            &"x".repeat(300),
        ] {
            assert!(create(d.path(), n, false).is_err(), "{n}");
        }
        let f = create(d.path(), "f", false).unwrap();
        for n in ["a/b", "../f", "", ".."] {
            assert!(rename(&f, n).is_err(), "{n}");
        }
        assert!(!d.path().parent().unwrap().join("fuera").exists());
    }
}
