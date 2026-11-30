//! Cómo lanzar el shell del usuario con la integración de Larviterm.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// Shell preferido: configuración → $SHELL → cuenta del sistema → zsh.
fn default_shell() -> String {
    if let Ok(shell) = std::env::var("SHELL")
        && Path::new(&shell).exists()
    {
        return shell;
    }
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if !pw.is_null() {
            let shell = std::ffi::CStr::from_ptr((*pw).pw_shell)
                .to_string_lossy()
                .into_owned();
            if Path::new(&shell).exists() {
                return shell;
            }
        }
    }
    "/bin/zsh".into()
}

/// Las apps lanzadas desde Finder no heredan LANG: se deduce del sistema.
fn locale() -> String {
    static LOCALE: OnceLock<String> = OnceLock::new();
    LOCALE
        .get_or_init(|| {
            let system = std::process::Command::new("/usr/bin/defaults")
                .args(["read", "-g", "AppleLocale"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
            let base = system.split('@').next().unwrap_or_default();
            let candidate = format!("{base}.UTF-8");
            if !base.is_empty() && Path::new("/usr/share/locale").join(&candidate).exists() {
                candidate
            } else {
                "en_US.UTF-8".into()
            }
        })
        .clone()
}

pub fn launch(configured: Option<&str>, shell_dir: Option<&Path>) -> Launch {
    let program = configured
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(default_shell);
    let name = Path::new(&program)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();

    let mut env = vec![
        ("TERM".to_string(), "xterm-256color".to_string()),
        ("COLORTERM".into(), "truecolor".into()),
        ("TERM_PROGRAM".into(), "Larviterm".into()),
        (
            "TERM_PROGRAM_VERSION".into(),
            env!("CARGO_PKG_VERSION").into(),
        ),
    ];
    if std::env::var_os("LANG").is_none() && std::env::var_os("LC_ALL").is_none() {
        env.push(("LANG".into(), locale()));
    }

    let mut args = Vec::new();
    match name.as_str() {
        "zsh" => {
            args.push("-l".into());
            if let Some(dir) = shell_dir {
                if let Ok(original) = std::env::var("ZDOTDIR") {
                    env.push(("LARVITERM_ORIG_ZDOTDIR".into(), original));
                }
                env.push(("ZDOTDIR".into(), dir.join("zsh").to_string_lossy().into()));
                env.push(("LARVITERM_SHELL_DIR".into(), dir.to_string_lossy().into()));
            }
        }
        // fish ≥ 4 emite OSC 133 y OSC 7 por sí mismo.
        "bash" | "fish" | "sh" | "dash" | "ksh" => args.push("-l".into()),
        _ => {}
    }
    Launch { program, args, env }
}

/// Copia la integración a la carpeta de datos (va incrustada en el ejecutable).
pub fn install_integration(data_dir: &Path) -> std::io::Result<PathBuf> {
    let root = data_dir.join("shell");
    let zsh = root.join("zsh");
    std::fs::create_dir_all(&zsh)?;
    for (name, body) in [
        (".zshenv", include_str!("../../shell/zsh/.zshenv")),
        (
            "integration.zsh",
            include_str!("../../shell/zsh/integration.zsh"),
        ),
    ] {
        let path = zsh.join(name);
        if std::fs::read_to_string(&path).ok().as_deref() != Some(body) {
            std::fs::write(path, body)?;
        }
    }
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zsh_gets_integration_and_others_do_not() {
        let dir = Path::new("/data/shell");
        let z = launch(Some("/bin/zsh"), Some(dir));
        assert_eq!(z.args, vec!["-l"]);
        assert!(
            z.env
                .iter()
                .any(|(k, v)| k == "ZDOTDIR" && v == "/data/shell/zsh")
        );
        let b = launch(Some("/bin/bash"), Some(dir));
        assert!(!b.env.iter().any(|(k, _)| k == "ZDOTDIR"));
        let custom = launch(Some("/opt/nu"), Some(dir));
        assert!(custom.args.is_empty());
    }

    #[test]
    fn integration_is_written_once() {
        let d = tempfile::tempdir().unwrap();
        let root = install_integration(d.path()).unwrap();
        assert!(root.join("zsh/.zshenv").exists());
        install_integration(d.path()).unwrap();
    }
}
