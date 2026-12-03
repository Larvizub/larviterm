//! Cómo lanzar el shell del usuario con la integración de Larviterm.

use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::sync::OnceLock;

pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// Shell preferido en Windows: PowerShell 7, la de Windows o cmd.
#[cfg(windows)]
fn default_shell() -> String {
    for name in ["pwsh", "powershell"] {
        if let Some(path) = crate::platform::which(std::ffi::OsStr::new(name)) {
            return path.to_string_lossy().into_owned();
        }
    }
    std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into())
}

/// Shell preferido: configuración → $SHELL → cuenta del sistema → zsh.
#[cfg(unix)]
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
#[cfg(target_os = "macos")]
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
    let name = shell_name(&program);

    let mut env = vec![
        ("TERM".to_string(), "xterm-256color".to_string()),
        ("COLORTERM".into(), "truecolor".into()),
        ("TERM_PROGRAM".into(), "Larviterm".into()),
        (
            "TERM_PROGRAM_VERSION".into(),
            env!("CARGO_PKG_VERSION").into(),
        ),
    ];
    #[cfg(target_os = "macos")]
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
        "pwsh" | "powershell" => {
            args.push("-NoLogo".into());
            if let Some(dir) = shell_dir {
                // Se carga como texto: la política de ejecución de scripts no
                // afecta, y el perfil del usuario ya se cargó antes.
                let script = dir.join("pwsh").join("integration.ps1");
                let quoted = script.to_string_lossy().replace('\'', "''");
                args.extend([
                    "-NoExit".into(),
                    "-Command".into(),
                    format!(". ([scriptblock]::Create([IO.File]::ReadAllText('{quoted}')))"),
                ]);
            }
        }
        _ => {}
    }
    Launch { program, args, env }
}

/// Cita un texto como un solo argumento para el shell con el que se abren
/// los paneles.
pub fn quote(configured: Option<&str>, text: &str) -> String {
    let program = configured
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(default_shell);
    quote_for(&shell_name(&program).to_ascii_lowercase(), text)
}

fn quote_for(shell: &str, text: &str) -> String {
    match shell {
        // PowerShell también cierra las comillas simples con las tipográficas.
        "pwsh" | "powershell" => {
            let mut out = String::from("'");
            for c in text.chars() {
                if matches!(c, '\'' | '‘' | '’' | '‚' | '‛') {
                    out.push(c);
                }
                out.push(c);
            }
            out.push('\'');
            out
        }
        // cmd no tiene cómo escapar unas comillas dobles dentro de otras.
        "cmd" => format!("\"{}\"", text.replace('"', "'")),
        _ => format!("'{}'", text.replace('\'', r"'\''")),
    }
}

/// `zsh`, `pwsh`… sin carpeta ni `.exe`.
fn shell_name(program: &str) -> String {
    let base = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let lower = base.to_ascii_lowercase();
    match lower.strip_suffix(".exe") {
        Some(stem) => base[..stem.len()].to_string(),
        None => base.to_string(),
    }
}

/// Copia la integración a la carpeta de datos (va incrustada en el ejecutable).
pub fn install_integration(data_dir: &Path) -> std::io::Result<PathBuf> {
    let root = data_dir.join("shell");
    for (name, body) in [
        ("zsh/.zshenv", include_str!("../../shell/zsh/.zshenv")),
        (
            "zsh/integration.zsh",
            include_str!("../../shell/zsh/integration.zsh"),
        ),
        (
            "pwsh/integration.ps1",
            include_str!("../../shell/pwsh/integration.ps1"),
        ),
    ] {
        let path = root.join(name);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if std::fs::read_to_string(&path).ok().as_deref() != Some(body) {
            std::fs::write(path, body)?;
        }
    }
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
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
        assert!(root.join("pwsh/integration.ps1").exists());
        install_integration(d.path()).unwrap();
    }

    #[test]
    fn powershell_loads_the_script_as_text() {
        let p = launch(
            Some(r"C:\Program Files\PowerShell\7\pwsh.exe"),
            Some(Path::new("C:/d/o'k")),
        );
        assert_eq!(p.args[..3], ["-NoLogo", "-NoExit", "-Command"]);
        assert!(
            p.args[3].contains("ReadAllText('C:/d/o''k"),
            "{}",
            p.args[3]
        );
        let bare = launch(Some("powershell.EXE"), None);
        assert_eq!(bare.args, vec!["-NoLogo"]);
        assert_eq!(shell_name("/bin/zsh"), "zsh");
    }

    #[test]
    fn quotes_one_argument_per_shell() {
        let text = "Revisa #3 («it's», 100 %) $HOME `x` \"y\" ’z’";
        assert_eq!(
            quote(Some("/bin/zsh"), text),
            r#"'Revisa #3 («it'\''s», 100 %) $HOME `x` "y" ’z’'"#
        );
        assert_eq!(quote_for("fish", "a'b"), r"'a'\''b'");
        assert_eq!(
            quote(Some(r"C:\Program Files\PowerShell\7\pwsh.exe"), text),
            r#"'Revisa #3 («it''s», 100 %) $HOME `x` "y" ’’z’’'"#
        );
        assert_eq!(
            quote(Some("C:/Windows/System32/CMD.EXE"), text),
            r#""Revisa #3 («it's», 100 %) $HOME `x` 'y' ’z’""#
        );
    }
}
