//! Control de versiones. Usa el `git` del sistema para respetar la
//! configuración, los hooks y las credenciales del usuario.

pub mod diff;
pub mod env;
pub mod github;
pub mod log;
pub mod message;
pub mod ops;
pub mod pulls;
pub mod review;
pub mod sessions;
pub mod status;

use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Error legible: lo que dijo git, sin sus prefijos.
#[derive(Clone, Debug, PartialEq)]
pub struct GitError {
    pub message: String,
    /// Salida completa, para mostrarla al fallar un hook.
    pub output: String,
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for GitError {}

impl GitError {
    pub fn new(message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            output: message.clone(),
            message,
        }
    }

    pub fn from_output(stderr: &[u8], stdout: &[u8]) -> Self {
        let err = String::from_utf8_lossy(stderr);
        let out = String::from_utf8_lossy(stdout);
        let both = [err.trim(), out.trim()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if let Some(message) = explain(&both) {
            return Self {
                message: message.into(),
                output: both,
            };
        }
        let important = both
            .lines()
            .map(str::trim)
            .find(|l| {
                l.starts_with("fatal:") || l.starts_with("error:") || l.starts_with("! [rejected]")
            })
            .or_else(|| {
                both.lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty() && !l.starts_with("hint:"))
            })
            .unwrap_or("git falló sin dar un motivo");
        let message = important
            .trim_start_matches("fatal: ")
            .trim_start_matches("error: ")
            .to_string();
        Self {
            message,
            output: both,
        }
    }
}

/// Traduce los fallos habituales a algo que indique qué hacer. El texto
/// original sigue disponible en el detalle.
fn explain(output: &str) -> Option<&'static str> {
    const KNOWN: &[(&[&str], &str)] = &[
        (
            &[
                "could not read Username",
                "Authentication failed",
                "terminal prompts disabled",
            ],
            "El remoto pide credenciales. Inicia sesión en GitHub desde la parte inferior del panel.",
        ),
        (
            &["Permission denied (publickey)"],
            "El remoto rechazó tu clave SSH.",
        ),
        (
            &[
                "Could not resolve host",
                "Failed to connect",
                "Network is unreachable",
                "error connecting to",
            ],
            "No hay conexión con el remoto.",
        ),
        (
            &[
                "Repository not found",
                "does not appear to be a git repository",
            ],
            "El repositorio remoto no existe o tu cuenta no tiene acceso.",
        ),
        (
            &["refusing to allow an OAuth App to create or update workflow"],
            "GitHub exige el permiso «workflow» para subir cambios en .github/workflows. Vuelve a iniciar sesión para concederlo.",
        ),
        (
            &["(stale info)", "remote ref updated since checkout"],
            "Alguien subió cambios que aún no has traído. No se forzó nada.",
        ),
        (
            &[
                "(protected branch",
                "protected branch hook declined",
                "GH006",
            ],
            "La rama está protegida: sube a otra rama y abre un pull request.",
        ),
        (
            &["(fetch first)", "(non-fast-forward)"],
            "El remoto tiene commits que tú no. Tráelos antes de subir.",
        ),
        (
            &[
                "Not possible to fast-forward",
                "Need to specify how to reconcile",
            ],
            "Tu rama y la del remoto avanzaron por separado. Consulta el remoto y pulsa Sincronizar.",
        ),
        (
            &["would be overwritten by"],
            "Tienes cambios que se perderían. Haz commit de ellos o descártalos antes.",
        ),
        (
            &[
                "Please tell me who you are",
                "unable to auto-detect email address",
            ],
            "Falta tu nombre y correo para firmar commits: Configuración → Git.",
        ),
        (
            &["already exists on this account", "Name already exists"],
            "Ya tienes un repositorio con ese nombre en GitHub.",
        ),
    ];
    KNOWN
        .iter()
        .find(|(marks, _)| marks.iter().any(|m| output.contains(m)))
        .map(|k| k.1)
}

pub type Result<T> = std::result::Result<T, GitError>;

/// Un repositorio abierto.
#[derive(Clone, Debug, PartialEq)]
pub struct Git {
    root: PathBuf,
    extra_env: Vec<(String, String)>,
}

impl Git {
    /// Busca el repositorio que contiene `dir`.
    pub fn discover(dir: &Path) -> Result<Option<Git>> {
        Self::discover_with(dir, Vec::new())
    }

    fn discover_with(dir: &Path, extra_env: Vec<(String, String)>) -> Result<Option<Git>> {
        let probe = Git {
            root: dir.to_path_buf(),
            extra_env,
        };
        let output = probe
            .command(&["rev-parse", "--show-toplevel"])
            .output()
            .map_err(|e| GitError::new(format!("no se pudo ejecutar git: {e}")))?;
        if !output.status.success() {
            return Ok(None);
        }
        let root = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if root.is_empty() {
            // Dentro de `.git` o de un repositorio sin árbol de trabajo.
            return Ok(None);
        }
        Ok(Some(Git {
            root: native_path(&root),
            extra_env: probe.extra_env,
        }))
    }

    pub fn init(dir: &Path) -> Result<Git> {
        let git = Git {
            root: dir.to_path_buf(),
            extra_env: Vec::new(),
        };
        git.run(&["init", "-b", "main"])?;
        Ok(git)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn name(&self) -> String {
        self.root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "/".into())
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = crate::platform::command("git");
        c.current_dir(&self.root)
            // Un repositorio ajeno puede traer en su configuración programas que
            // git ejecutaría solo por mirar el estado: se desactivan.
            .args(["-c", "core.fsmonitor=false"])
            .args(["-c", "core.quotepath=off"])
            .args(["-c", "log.showSignature=false"])
            .args(["-c", "color.ui=false"])
            .args(args)
            .env("PATH", env::user_path())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_EDITOR", "true")
            .env("LC_ALL", "en_US.UTF-8")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .stdin(Stdio::null());
        for (k, v) in &self.extra_env {
            c.env(k, v);
        }
        c
    }

    pub fn run_bytes(&self, args: &[&str]) -> Result<Vec<u8>> {
        let output = self
            .command(args)
            .output()
            .map_err(|e| GitError::new(format!("no se pudo ejecutar git: {e}")))?;
        if output.status.success() {
            Ok(output.stdout)
        } else {
            Err(GitError::from_output(&output.stderr, &output.stdout))
        }
    }

    pub fn run(&self, args: &[&str]) -> Result<String> {
        Ok(String::from_utf8_lossy(&self.run_bytes(args)?).into_owned())
    }

    /// Salida recortada, o `None` si el comando falla.
    pub fn query(&self, args: &[&str]) -> Option<String> {
        self.run(args)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    pub fn run_input(&self, args: &[&str], input: &[u8]) -> Result<String> {
        let mut child = self
            .command(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| GitError::new(format!("no se pudo ejecutar git: {e}")))?;
        let mut stdin = child.stdin.take().expect("stdin con tubería");
        let input = input.to_vec();
        // En otro hilo: con entradas grandes git podría llenar su salida antes
        // de terminar de leer, y ambos quedarían esperando.
        let writer = std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
        let output = child
            .wait_with_output()
            .map_err(|e| GitError::new(e.to_string()))?;
        let _ = writer.join();
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        } else {
            Err(GitError::from_output(&output.stderr, &output.stdout))
        }
    }

    /// Igual que `run`, con credenciales de GitHub tomadas de `gh` si la sesión
    /// está iniciada. No modifica la configuración global de git.
    pub fn run_remote(&self, args: &[&str]) -> Result<String> {
        let mut full: Vec<&str> = Vec::new();
        if github::is_available() {
            full.extend([
                "-c",
                "credential.https://github.com.helper=",
                "-c",
                "credential.https://github.com.helper=!gh auth git-credential",
            ]);
        }
        full.extend(args);
        self.run(&full)
    }

    pub fn git_dir(&self) -> Option<PathBuf> {
        self.query(&["rev-parse", "--absolute-git-dir"])
            .map(|p| native_path(&p))
    }
}

/// Ruta de git (`C:/a/b` en Windows) con los separadores del sistema.
pub fn native_path(path: &str) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(path.replace('/', "\\"))
    } else {
        PathBuf::from(path)
    }
}

/// Archivo de la salida de git (relativo y con `/`) dentro del repositorio.
pub fn repo_path(root: &Path, raw: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        root.join(std::ffi::OsStr::from_bytes(raw))
    }
    #[cfg(not(unix))]
    root.join(native_path(&String::from_utf8_lossy(raw)))
}

#[cfg(test)]
pub mod testing {
    use super::*;

    /// Repositorio temporal aislado de la configuración del usuario.
    pub struct Repo {
        /// Se borra al soltarlo.
        _dir: tempfile::TempDir,
        pub git: Git,
    }

    pub fn isolated() -> Vec<(String, String)> {
        [
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_AUTHOR_NAME", "Prueba"),
            ("GIT_AUTHOR_EMAIL", "p@example.com"),
            ("GIT_COMMITTER_NAME", "Prueba"),
            ("GIT_COMMITTER_EMAIL", "p@example.com"),
        ]
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .to_vec()
    }

    impl Repo {
        pub fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = crate::platform::canonicalize(dir.path()).unwrap();
            let git = Git {
                root: root.clone(),
                extra_env: isolated(),
            };
            git.run(&["init", "-b", "main"]).unwrap();
            Self { _dir: dir, git }
        }

        pub fn clone_of(origin: &Path) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = crate::platform::canonicalize(dir.path()).unwrap();
            let git = Git {
                root,
                extra_env: isolated(),
            };
            git.run(&["clone", "-q", &origin.to_string_lossy(), "."])
                .unwrap();
            Self { _dir: dir, git }
        }

        pub fn bare() -> tempfile::TempDir {
            let dir = tempfile::tempdir().unwrap();
            let git = Git {
                root: dir.path().into(),
                extra_env: isolated(),
            };
            git.run(&["init", "--bare", "-b", "main"]).unwrap();
            dir
        }

        pub fn write(&self, path: &str, text: &str) {
            let full = self.git.root.join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, text).unwrap();
        }

        pub fn read(&self, path: &str) -> String {
            std::fs::read_to_string(self.git.root.join(path)).unwrap()
        }

        pub fn commit(&self, message: &str) {
            self.git.run(&["add", "-A"]).unwrap();
            self.git.run(&["commit", "-q", "-m", message]).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{Repo, isolated};
    use super::*;

    #[test]
    fn discovers_from_subfolders_and_ignores_plain_folders() {
        let r = Repo::new();
        r.write("a/b/c.txt", "x");
        let found = Git::discover_with(&r.git.root.join("a/b"), isolated())
            .unwrap()
            .unwrap();
        assert_eq!(found.root(), r.git.root());
        let plain = tempfile::tempdir().unwrap();
        assert!(
            Git::discover_with(plain.path(), isolated())
                .unwrap()
                .is_none()
        );
        assert!(
            Git::discover_with(&r.git.root.join(".git"), isolated())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn errors_are_readable() {
        let e = GitError::from_output(b"hint: x\nfatal: no existe la rama\n", b"");
        assert_eq!(e.message, "no existe la rama");
        let hook = GitError::from_output(b"", b"lint: 3 problemas\n");
        assert_eq!(hook.message, "lint: 3 problemas");
        let auth = GitError::from_output(
            b"fatal: could not read Username for 'https://github.com': terminal prompts disabled",
            b"",
        );
        assert!(auth.message.contains("Inicia sesi"));
        assert!(auth.output.contains("Username"));
        let rejected = GitError::from_output(b" ! [rejected] main -> main (fetch first)", b"");
        assert!(rejected.message.contains("antes de subir"));
        let r = Repo::new();
        assert!(r.git.run(&["checkout", "nada"]).is_err());
    }

    #[test]
    fn hostile_fsmonitor_is_not_executed() {
        let r = Repo::new();
        let marker = r.git.root.join("ejecutado");
        r.git
            .run(&[
                "config",
                "core.fsmonitor",
                &format!("touch '{}'", marker.display()),
            ])
            .unwrap();
        r.write("a.txt", "x");
        r.git.run(&["status"]).unwrap();
        assert!(!marker.exists());
    }

    #[test]
    fn large_input_does_not_deadlock() {
        let r = Repo::new();
        let big = vec![b'a'; 4 << 20];
        let hash = r.git.run_input(&["hash-object", "--stdin"], &big).unwrap();
        assert_eq!(hash.trim().len(), 40);
    }
}
