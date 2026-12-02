//! Instalar una versión ya descargada y comprobada.
//!
//! - macOS: se descomprime aparte, se comprueba el paquete y, al salir, se
//!   cambia por el `.app` actual (el viejo va a la Papelera) y se vuelve a abrir.
//! - Windows (instalado): su instalador, en silencio, sustituye la app en su
//!   sitio, conserva la configuración y la vuelve a abrir.
//! - En los demás casos (versión portátil, sin permisos…) se descarga a mano.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use semver::Version;

use super::Package;

/// Cómo se actualiza esta copia de la app.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// macOS: el `.app` que se sustituye.
    #[cfg_attr(windows, allow(dead_code))]
    Bundle(PathBuf),
    /// Windows instalado: su instalador la sustituye en su sitio.
    #[cfg_attr(not(windows), allow(dead_code))]
    Installer,
    /// No puede actualizarse sola, y por qué.
    Manual(String),
}

impl Target {
    pub fn detect() -> Self {
        match std::env::current_exe() {
            Ok(exe) => Self::for_exe(&crate::platform::canonicalize(&exe).unwrap_or(exe)),
            Err(_) => Target::Manual("No se encontró el ejecutable de la app.".into()),
        }
    }

    pub fn package(&self) -> Option<Package> {
        match self {
            Target::Bundle(_) => Some(Package::MacZip),
            Target::Installer => Some(Package::WindowsSetup),
            Target::Manual(_) => None,
        }
    }

    #[cfg(not(windows))]
    fn for_exe(exe: &Path) -> Self {
        // …/Larviterm.app/Contents/MacOS/larviterm
        let bundle = exe
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .filter(|b| b.extension().is_some_and(|e| e == "app"))
            .filter(|b| b.join("Contents/Info.plist").is_file());
        let Some(bundle) = bundle else {
            return Target::Manual(
                "Solo se actualiza sola la app instalada (Larviterm.app).".into(),
            );
        };
        // Abierta desde la descarga, macOS la ejecuta desde una copia temporal.
        if bundle
            .components()
            .any(|c| c.as_os_str() == "AppTranslocation")
        {
            return Target::Manual(
                "Mueve Larviterm a Aplicaciones para que pueda actualizarse sola.".into(),
            );
        }
        let folder = bundle.parent().unwrap_or(Path::new("/"));
        if !writable(folder) {
            return Target::Manual(format!(
                "Tu usuario no puede cambiar {}: descárgala a mano.",
                folder.display()
            ));
        }
        Target::Bundle(bundle.to_path_buf())
    }

    #[cfg(windows)]
    fn for_exe(exe: &Path) -> Self {
        if exe.with_file_name("unins000.exe").is_file() {
            Target::Installer
        } else {
            Target::Manual("Es la versión portátil: descarga la nueva desde su página.".into())
        }
    }
}

#[cfg(not(windows))]
fn writable(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `path` es una cadena C válida durante la llamada.
    unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
}

/// Deja lista la versión descargada (`file`, ya verificada) para instalarla al
/// salir. Devuelve lo que hay que instalar.
pub fn stage(
    target: &Target,
    file: &Path,
    dir: &Path,
    version: &Version,
) -> Result<PathBuf, String> {
    match target {
        Target::Bundle(_) => stage_bundle(file, dir, version),
        Target::Installer => Ok(file.to_path_buf()),
        Target::Manual(why) => Err(why.clone()),
    }
}

/// Instala lo preparado. Se llama justo antes de salir de la app.
pub fn apply(target: &Target, staged: &Path) -> Result<(), String> {
    match target {
        Target::Bundle(bundle) => {
            let old = replace_bundle(staged, bundle)?;
            // Solo en las pruebas con guion: ni Papelera ni volver a abrirla.
            #[cfg(feature = "automation")]
            if std::env::var_os("LARVITERM_PRUEBA_ACTUALIZAR").is_some() {
                let _ = std::fs::remove_dir_all(&old);
                return Ok(());
            }
            discard(&old);
            // Si no se pudiera relanzar, la versión nueva ya está en su sitio.
            let _ = relaunch_when_closed(bundle);
            Ok(())
        }
        Target::Installer => run_installer(staged),
        Target::Manual(why) => Err(why.clone()),
    }
}

fn run(command: &mut Command, what: &str) -> Result<String, String> {
    let out = command
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{what}: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let detail = String::from_utf8_lossy(&out.stderr);
        let detail = detail.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        Err(format!("{what}. {detail}")
            .trim_end_matches(". ")
            .to_string())
    }
}

/// Descomprime el zip, comprueba que el paquete está intacto y que es la
/// versión anunciada.
pub fn stage_bundle(zip: &Path, dir: &Path, version: &Version) -> Result<PathBuf, String> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    run(
        Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .arg(zip)
            .arg(dir),
        "No se pudo descomprimir la versión nueva",
    )?;
    let app = dir.join("Larviterm.app");
    let plist = app.join("Contents/Info.plist");
    if !plist.is_file() {
        return Err("El archivo descargado no contiene Larviterm.app.".into());
    }
    run(
        Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(&app),
        "La app descargada está dañada",
    )?;
    let found = run(
        Command::new("/usr/bin/plutil")
            .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
            .arg(&plist),
        "No se pudo leer la versión de la app descargada",
    )?;
    if found.trim() != version.to_string() {
        return Err(format!(
            "La app descargada es la {}, no la {version}.",
            found.trim()
        ));
    }
    Ok(app)
}

/// Pone `new_app` en lugar de `bundle`. Devuelve dónde quedó la versión
/// anterior; si algo falla, la deja como estaba.
pub fn replace_bundle(new_app: &Path, bundle: &Path) -> Result<PathBuf, String> {
    let stem = bundle
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Larviterm".into());
    let old = bundle.with_file_name(format!("{stem} (anterior).app"));
    if old.exists() {
        discard(&old);
    }
    std::fs::rename(bundle, &old)
        .map_err(|e| format!("No se pudo apartar la versión actual: {e}"))?;
    // Si están en volúmenes distintos no se puede mover: se copia.
    let placed = std::fs::rename(new_app, bundle).or_else(|_| {
        run(
            Command::new("/usr/bin/ditto").arg(new_app).arg(bundle),
            "No se pudo copiar la versión nueva",
        )
        .map(|_| ())
        .map_err(std::io::Error::other)
    });
    if let Err(e) = placed {
        if bundle.exists() {
            let _ = std::fs::remove_dir_all(bundle);
        }
        return match std::fs::rename(&old, bundle) {
            Ok(()) => Err(format!("No se pudo instalar la versión nueva: {e}")),
            Err(back) => Err(format!(
                "No se pudo instalar la versión nueva ({e}) y la anterior quedó en {}: {back}",
                old.display()
            )),
        };
    }
    Ok(old)
}

/// A la Papelera; si no se puede, se borra.
pub fn discard(path: &Path) {
    if crate::platform::trash(path).is_err() {
        let _ = std::fs::remove_dir_all(path);
    }
}

/// Espera a que esta app termine (como mucho un minuto) y abre `bundle`.
#[cfg(not(windows))]
fn relaunch_when_closed(bundle: &Path) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    const SCRIPT: &str = r#"i=0
while kill -0 "$1" 2>/dev/null; do
  [ "$i" -ge 600 ] && exit 0
  i=$((i + 1))
  sleep 0.1
done
exec /usr/bin/open "$2""#;
    Command::new("/bin/sh")
        .args(["-c", SCRIPT, "larviterm-relanzar"])
        .arg(std::process::id().to_string())
        .arg(bundle)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // En su propio grupo: no termina con los procesos de la app.
        .process_group(0)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(windows)]
fn relaunch_when_closed(_bundle: &Path) -> Result<(), String> {
    Ok(())
}

/// Lanza el instalador en silencio, desligado de la app para que siga cuando
/// esta se cierre. Él mismo vuelve a abrirla al terminar (`/relanzar=si`).
#[cfg(windows)]
fn run_installer(setup: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    Command::new(setup)
        .args([
            "/VERYSILENT",
            "/SUPPRESSMSGBOXES",
            "/NORESTART",
            "/relanzar=si",
        ])
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("No se pudo abrir el instalador: {e}"))
}

#[cfg(not(windows))]
fn run_installer(_setup: &Path) -> Result<(), String> {
    Err("El instalador es de Windows.".into())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    /// Un `.app` mínimo, firmado como los de la app (ad hoc).
    fn fake_app(dir: &Path, version: &str, marker: &str) -> PathBuf {
        let app = dir.join("Larviterm.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.larvizub.larviterm.prueba</string>
<key>CFBundleExecutable</key><string>larviterm</string>
<key>CFBundleShortVersionString</key><string>{version}</string>
</dict></plist>"#
            ),
        )
        .unwrap();
        let exe = app.join("Contents/MacOS/larviterm");
        std::fs::write(&exe, format!("#!/bin/sh\n# {marker}\n")).unwrap();
        run(
            Command::new("/usr/bin/codesign")
                .args(["--force", "--sign", "-"])
                .arg(&app),
            "firmar",
        )
        .unwrap();
        app
    }

    fn zip(app: &Path, to: &Path) {
        run(
            Command::new("/usr/bin/ditto")
                .args(["-c", "-k", "--keepParent"])
                .arg(app)
                .arg(to),
            "comprimir",
        )
        .unwrap();
    }

    fn marker(app: &Path) -> String {
        std::fs::read_to_string(app.join("Contents/MacOS/larviterm")).unwrap()
    }

    #[test]
    fn stages_and_replaces_a_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let (apps, built) = (dir.path().join("Aplicaciones"), dir.path().join("nueva"));
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::create_dir_all(&built).unwrap();
        let installed = fake_app(&apps, "0.1.0", "vieja");
        let new = fake_app(&built, "0.2.0", "nueva");
        let package = dir.path().join("Larviterm-0.2.0-macos-arm64.zip");
        zip(&new, &package);

        let wrong = Version::parse("0.3.0").unwrap();
        let staging = dir.path().join("preparada");
        let err = stage_bundle(&package, &staging, &wrong).unwrap_err();
        assert!(err.contains("es la 0.2.0"), "{err}");

        let staged = stage_bundle(&package, &staging, &Version::parse("0.2.0").unwrap()).unwrap();
        let old = replace_bundle(&staged, &installed).unwrap();
        assert!(marker(&installed).contains("nueva"));
        assert!(marker(&old).contains("vieja"));
        assert_eq!(old.file_name().unwrap(), "Larviterm (anterior).app");
        assert!(!staged.exists());
        assert_eq!(
            Target::for_exe(&installed.join("Contents/MacOS/larviterm")),
            Target::Bundle(installed.clone())
        );
    }

    #[test]
    fn a_damaged_bundle_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let app = fake_app(dir.path(), "0.2.0", "nueva");
        // Cambiar el ejecutable después de firmar rompe el sello.
        std::fs::write(app.join("Contents/MacOS/larviterm"), "#!/bin/sh\n# otra\n").unwrap();
        let package = dir.path().join("p.zip");
        zip(&app, &package);
        let err = stage_bundle(
            &package,
            &dir.path().join("s"),
            &Version::parse("0.2.0").unwrap(),
        )
        .unwrap_err();
        assert!(err.contains("dañada"), "{err}");
    }

    #[test]
    fn a_failed_replacement_keeps_the_installed_app() {
        let dir = tempfile::tempdir().unwrap();
        let installed = fake_app(dir.path(), "0.1.0", "vieja");
        let err = replace_bundle(&dir.path().join("no-existe.app"), &installed).unwrap_err();
        assert!(err.contains("No se pudo instalar"), "{err}");
        assert!(marker(&installed).contains("vieja"));
    }

    #[test]
    fn only_a_real_bundle_updates_itself() {
        assert!(matches!(
            Target::for_exe(Path::new("/tmp/target/debug/larviterm")),
            Target::Manual(_)
        ));
        let dir = tempfile::tempdir().unwrap();
        let translocated = dir.path().join("AppTranslocation/X/d");
        let app = fake_app(&translocated, "0.1.0", "x");
        let Target::Manual(why) = Target::for_exe(&app.join("Contents/MacOS/larviterm")) else {
            panic!("debería pedir moverla");
        };
        assert!(why.contains("Aplicaciones"));
    }
}
