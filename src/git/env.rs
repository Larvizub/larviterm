//! PATH del usuario. Las apps abiertas desde Finder solo heredan el del
//! sistema, y los hooks de git (node, pnpm…) y `gh` suelen vivir fuera de él.
//! En Windows las apps ya reciben el PATH completo de la cuenta.

#[cfg(unix)]
use std::process::{Command, Stdio};
use std::sync::OnceLock;
#[cfg(unix)]
use std::sync::mpsc;
#[cfg(unix)]
use std::time::Duration;

static USER_PATH: OnceLock<String> = OnceLock::new();
#[cfg(unix)]
const MARK: &str = "__LARVITERM_PATH__";

/// Nunca bloquea mucho: si el shell tarda, se usa una lista razonable.
pub fn user_path() -> &'static str {
    USER_PATH.get_or_init(resolve)
}

/// Calcula el PATH en segundo plano para que esté listo al primer uso.
pub fn warm_up() {
    std::thread::spawn(|| {
        user_path();
    });
}

#[cfg(windows)]
fn resolve() -> String {
    std::env::var("PATH").unwrap_or_default()
}

#[cfg(unix)]
fn resolve() -> String {
    let current = std::env::var("PATH").unwrap_or_default();
    let fallback = merge(&current, &default_dirs().join(":"));
    if cfg!(test) {
        return fallback;
    }
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let output = Command::new(shell)
            .args([
                "-l",
                "-i",
                "-c",
                &format!("printf '{MARK}%s{MARK}' \"$PATH\""),
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        let _ = tx.send(output.ok().map(|o| o.stdout));
    });
    match rx.recv_timeout(Duration::from_secs(6)) {
        Ok(Some(out)) => extract(&String::from_utf8_lossy(&out))
            .map(|p| merge(&p, &fallback))
            .unwrap_or(fallback),
        _ => fallback,
    }
}

/// El shell puede imprimir otras cosas al arrancar: solo vale lo marcado.
#[cfg(unix)]
fn extract(text: &str) -> Option<String> {
    let start = text.find(MARK)? + MARK.len();
    let end = start + text[start..].find(MARK)?;
    let path = &text[start..end];
    (!path.is_empty()).then(|| path.to_string())
}

#[cfg(unix)]
fn default_dirs() -> Vec<String> {
    let home = dirs::home_dir().unwrap_or_default();
    let mut out = vec![
        "/opt/homebrew/bin".to_string(),
        "/usr/local/bin".into(),
        home.join(".local/bin").to_string_lossy().into_owned(),
    ];
    out.extend(["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(String::from));
    out
}

#[cfg(unix)]
fn merge(first: &str, second: &str) -> String {
    let mut seen = std::collections::HashSet::new();
    first
        .split(':')
        .chain(second.split(':'))
        .filter(|p| !p.is_empty() && seen.insert(*p))
        .collect::<Vec<_>>()
        .join(":")
}

/// Busca un ejecutable en el PATH del usuario.
pub fn find(program: &str) -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    return crate::platform::which(std::ffi::OsStr::new(program));
    #[cfg(unix)]
    user_path()
        .split(':')
        .map(|d| std::path::Path::new(d).join(program))
        .find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn extracts_only_the_marked_value() {
        let noisy = format!("bienvenido\n{MARK}/a:/b{MARK}\nadiós");
        assert_eq!(extract(&noisy).as_deref(), Some("/a:/b"));
        assert_eq!(extract("nada"), None);
        assert_eq!(extract(&format!("{MARK}{MARK}")), None);
    }

    #[cfg(unix)]
    #[test]
    fn merge_keeps_order_without_duplicates() {
        assert_eq!(merge("/a:/b", "/b::/c"), "/a:/b:/c");
    }

    #[test]
    fn finds_system_tools() {
        assert!(find("git").is_some());
        assert!(find("no-existe-este-programa").is_none());
    }
}
