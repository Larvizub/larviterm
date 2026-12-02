//! Lo que un cambio propuesto dejaría en el disco, para revisarlo antes de que
//! el agente lo escriba.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// Archivos mayores no se previsualizan.
const MAX_FILE: u64 = 4 * 1024 * 1024;

/// Herramientas que cambian archivos.
pub fn is_edit(tool: &str) -> bool {
    matches!(tool, "Edit" | "Write" | "MultiEdit" | "NotebookEdit")
}

/// Archivo al que apunta una herramienta, relativo a `cwd` si hace falta.
pub fn target(input: &Value, cwd: &Path) -> Option<PathBuf> {
    let path = input
        .get("file_path")
        .or_else(|| input.get("notebook_path"))?
        .as_str()
        .filter(|p| !p.is_empty())?;
    Some(cwd.join(path))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Proposal {
    pub path: PathBuf,
    /// Contenido actual; `None` si el archivo aún no existe.
    pub before: Option<String>,
    pub after: String,
}

/// Contenido que tendría el archivo si se aprobara el cambio.
pub fn propose(tool: &str, input: &Value, cwd: &Path) -> Result<Proposal, String> {
    let path = target(input, cwd).ok_or("El agente no indicó el archivo.")?;
    let before = read(&path)?;
    let text = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or_default();
    let after = match tool {
        "Write" => text("content").to_string(),
        "Edit" => replace(
            before.as_deref(),
            text("old_string"),
            text("new_string"),
            input["replace_all"].as_bool().unwrap_or(false),
        )?,
        "MultiEdit" => {
            let mut current = before.clone();
            for edit in input["edits"].as_array().into_iter().flatten() {
                let s = |key: &str| edit.get(key).and_then(Value::as_str).unwrap_or_default();
                let all = edit["replace_all"].as_bool().unwrap_or(false);
                current = Some(replace(
                    current.as_deref(),
                    s("old_string"),
                    s("new_string"),
                    all,
                )?);
            }
            current.unwrap_or_default()
        }
        _ => return Err("No hay vista previa para este tipo de cambio.".into()),
    };
    Ok(Proposal {
        path,
        before,
        after,
    })
}

fn read(path: &Path) -> Result<Option<String>, String> {
    match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("No se pudo leer: {e}")),
        Ok(m) if m.is_dir() => return Err("La ruta es una carpeta.".into()),
        Ok(m) if m.len() > MAX_FILE => {
            return Err("El archivo es demasiado grande para mostrarlo aquí.".into());
        }
        Ok(_) => {}
    }
    let data = std::fs::read(path).map_err(|e| format!("No se pudo leer: {e}"))?;
    String::from_utf8(data)
        .map(Some)
        .map_err(|_| "El archivo no es texto UTF-8.".into())
}

/// Sustitución como la hace Claude Code: una aparición, o todas si se pide.
fn replace(before: Option<&str>, old: &str, new: &str, all: bool) -> Result<String, String> {
    let Some(text) = before else {
        // Con el texto antiguo vacío, Edit crea el archivo.
        return if old.is_empty() {
            Ok(new.to_string())
        } else {
            Err("El archivo no existe.".into())
        };
    };
    if old.is_empty() {
        return if text.is_empty() {
            Ok(new.to_string())
        } else {
            Err("El cambio no indica qué texto sustituir.".into())
        };
    }
    let swap = |text: &str, old: &str, new: &str| {
        if all {
            text.replace(old, new)
        } else {
            text.replacen(old, new, 1)
        }
    };
    if text.contains(old) {
        return Ok(swap(text, old, new));
    }
    // Los archivos con CRLF se comparan con saltos de línea simples.
    if text.contains("\r\n") {
        let plain = text.replace("\r\n", "\n");
        let old = old.replace("\r\n", "\n");
        if plain.contains(&old) {
            let new = new.replace("\r\n", "\n");
            return Ok(swap(&plain, &old, &new).replace('\n', "\r\n"));
        }
    }
    Err("El texto que sustituye ya no está en el archivo: quizá dependa de otro cambio aún sin aprobar.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn edits_replace_once_or_everywhere() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "uno dos uno\n").unwrap();
        let p = propose(
            "Edit",
            &json!({"file_path": "a.txt", "old_string": "uno", "new_string": "1"}),
            dir.path(),
        )
        .unwrap();
        assert_eq!(p.before.as_deref(), Some("uno dos uno\n"));
        assert_eq!(p.after, "1 dos uno\n");
        assert_eq!(p.path, dir.path().join("a.txt"));
        let all = json!({"file_path": dir.path().join("a.txt"), "old_string": "uno", "new_string": "1", "replace_all": true});
        assert_eq!(
            propose("Edit", &all, Path::new("/")).unwrap().after,
            "1 dos 1\n"
        );
    }

    #[test]
    fn writes_and_new_files() {
        let dir = tempfile::tempdir().unwrap();
        let p = propose(
            "Write",
            &json!({"file_path": "nuevo/b.rs", "content": "fn main() {}\n"}),
            dir.path(),
        )
        .unwrap();
        assert_eq!((p.before, p.after.as_str()), (None, "fn main() {}\n"));
        let created = json!({"file_path": "c.txt", "old_string": "", "new_string": "hola"});
        assert_eq!(propose("Edit", &created, dir.path()).unwrap().after, "hola");
    }

    #[test]
    fn crlf_files_still_match() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("w.txt"), "a\r\nb\r\nc\r\n").unwrap();
        let input = json!({"file_path": "w.txt", "old_string": "a\nb", "new_string": "a\nB"});
        assert_eq!(
            propose("Edit", &input, dir.path()).unwrap().after,
            "a\r\nB\r\nc\r\n"
        );
    }

    #[test]
    fn multi_edits_apply_in_order() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("m.txt"), "x y\n").unwrap();
        let input = json!({"file_path": "m.txt", "edits": [
            {"old_string": "x", "new_string": "z"},
            {"old_string": "z y", "new_string": "listo"}
        ]});
        assert_eq!(
            propose("MultiEdit", &input, dir.path()).unwrap().after,
            "listo\n"
        );
    }

    #[test]
    fn problems_are_explained() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hola\n").unwrap();
        std::fs::write(dir.path().join("bin"), [0xff, 0xfe, 0x00]).unwrap();
        let missing = json!({"file_path": "a.txt", "old_string": "adiós", "new_string": "x"});
        assert!(
            propose("Edit", &missing, dir.path())
                .unwrap_err()
                .contains("ya no está")
        );
        let gone = json!({"file_path": "no.txt", "old_string": "a", "new_string": "b"});
        assert!(
            propose("Edit", &gone, dir.path())
                .unwrap_err()
                .contains("no existe")
        );
        let binary = json!({"file_path": "bin", "content": "x"});
        assert!(
            propose("Write", &binary, dir.path())
                .unwrap_err()
                .contains("UTF-8")
        );
        assert!(propose("Write", &json!({}), dir.path()).is_err());
        assert!(
            propose(
                "NotebookEdit",
                &json!({"notebook_path": "n.ipynb"}),
                dir.path()
            )
            .is_err()
        );
        assert_eq!(
            target(&json!({"notebook_path": "n.ipynb"}), dir.path()),
            Some(dir.path().join("n.ipynb"))
        );
    }
}
