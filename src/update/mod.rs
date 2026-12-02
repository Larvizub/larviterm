//! Actualizaciones: consulta las versiones publicadas en GitHub, descarga la de
//! este sistema, comprueba su firma y la instala.
//!
//! Cada archivo de una versión lleva al lado `<archivo>.sig`, su firma Ed25519
//! hecha con la clave del proyecto (`examples/firmar.rs`). La app solo instala
//! lo que firma una de las claves públicas de aquí: sin firma válida, como
//! mucho ofrece abrir la página de la versión.
//!
//! Lo único que sale del equipo es la consulta a la API pública de GitHub y la
//! descarga, con `curl` del sistema (certificados del propio sistema).

pub mod install;

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use ed25519_compact::{PublicKey, Signature};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// Claves que firman las versiones, en hexadecimal. Para cambiar de clave sin
/// dejar atrás a nadie, se añade la nueva y se quita la vieja una versión
/// después.
pub const PUBLIC_KEYS: &[&str] =
    &["3ab9347883bc770745284c310f1dac121852ba5cf7e157dac58c3cbee299fdda"];

const API: &str = "https://api.github.com/repos/Larvizub/larviterm";
const USER_AGENT: &str = concat!("Larviterm/", env!("CARGO_PKG_VERSION"));
/// Un archivo mayor no es una versión de Larviterm.
const MAX_SIZE: u64 = 300 << 20;

pub fn current() -> Version {
    // Solo en las pruebas con guion: hacerse pasar por otra versión.
    #[cfg(feature = "automation")]
    if let Some(v) = std::env::var("LARVITERM_FINGIR_VERSION")
        .ok()
        .and_then(|v| Version::parse(&v).ok())
    {
        return v;
    }
    Version::parse(env!("CARGO_PKG_VERSION")).expect("versión de Cargo.toml válida")
}

/// Qué archivo de cada versión instala esta copia de la app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Package {
    MacZip,
    WindowsSetup,
}

impl Package {
    pub fn file_name(self, version: &Version) -> String {
        let suffix = match self {
            Package::MacZip => "macos-arm64.zip",
            Package::WindowsSetup => "windows-x64-setup.exe",
        };
        format!("Larviterm-{version}-{suffix}")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// `sha256:<hex>`, si GitHub lo publica.
    pub digest: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: Version,
    /// Página de la versión en GitHub.
    pub page: String,
    pub notes: String,
    pub prerelease: bool,
    /// El archivo de este sistema y su firma, si están publicados los dos.
    pub download: Option<(Asset, Asset)>,
}

#[derive(Deserialize)]
struct RawRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<RawAsset>,
}

#[derive(Deserialize)]
struct RawAsset {
    name: String,
    browser_download_url: String,
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

fn unexpected() -> String {
    "GitHub respondió algo inesperado.".into()
}

/// Etiquetas de versiones más nuevas que la actual (respuesta de `/tags`), de
/// la más nueva a la más vieja. Sin `betas`, sin las de prueba.
pub fn candidates(
    tags_json: &str,
    current: &Version,
    betas: bool,
) -> Result<Vec<(Version, String)>, String> {
    #[derive(Deserialize)]
    struct Tag {
        name: String,
    }
    let tags: Vec<Tag> = serde_json::from_str(tags_json).map_err(|_| unexpected())?;
    let mut found: Vec<(Version, String)> = tags
        .into_iter()
        .filter_map(|t| Some((Version::parse(t.name.strip_prefix('v')?).ok()?, t.name)))
        .filter(|(v, _)| *v > *current && (betas || v.pre.is_empty()))
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.dedup_by(|a, b| a.0 == b.0);
    Ok(found)
}

/// Lee la ficha de una versión (`/releases/tags/<etiqueta>`). `None` si es un
/// borrador o, sin `betas`, una de prueba.
pub fn parse_release(
    json: &str,
    betas: bool,
    package: Option<Package>,
) -> Result<Option<Release>, String> {
    let r: RawRelease = serde_json::from_str(json).map_err(|_| unexpected())?;
    let Some(version) = r
        .tag_name
        .strip_prefix('v')
        .and_then(|t| Version::parse(t).ok())
    else {
        return Ok(None);
    };
    let prerelease = r.prerelease || !version.pre.is_empty();
    if r.draft || (prerelease && !betas) {
        return Ok(None);
    }
    let asset = |name: &str| {
        r.assets.iter().find(|a| a.name == name).map(|a| Asset {
            name: a.name.clone(),
            url: a.browser_download_url.clone(),
            size: a.size,
            digest: a.digest.clone(),
        })
    };
    let download = package.and_then(|p| {
        let name = p.file_name(&version);
        asset(&name).zip(asset(&format!("{name}.sig")))
    });
    Ok(Some(Release {
        page: r.html_url,
        notes: r.body.unwrap_or_default(),
        prerelease,
        download,
        version,
    }))
}

/// Busca en GitHub la versión publicada más nueva que la instalada.
///
/// Parte de las etiquetas y consulta la ficha de cada una, en vez de la lista
/// de versiones: esa lista a veces tarda en incluir la última publicada.
pub fn find_newest(
    current: &Version,
    betas: bool,
    package: Option<Package>,
) -> Result<Option<Release>, String> {
    let tags = api_get(&format!("{API}/tags?per_page=100"))?.ok_or_else(unexpected)?;
    for (_, tag) in candidates(&tags, current, betas)?.into_iter().take(5) {
        // Una etiqueta sin versión publicada (o en borrador) no cuenta.
        let Some(json) = api_get(&format!("{API}/releases/tags/{tag}"))? else {
            continue;
        };
        if let Some(release) = parse_release(&json, betas, package)? {
            return Ok(Some(release));
        }
    }
    Ok(None)
}

/// Una línea de las novedades, ya sin Markdown.
#[derive(Clone, Debug, PartialEq)]
pub enum Note {
    Heading(String),
    Item(String),
    Text(String),
}

/// Lo que cambia en una versión: las notas hasta la primera sección (`## …`),
/// que ya trata de instalar, probar, etc.
pub fn highlights(notes: &str) -> Vec<Note> {
    notes
        .lines()
        .map(str::trim)
        .take_while(|l| !l.starts_with("## "))
        .filter(|l| !l.is_empty())
        .map(|l| {
            if let Some(item) = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")) {
                Note::Item(plain(item))
            } else if l.starts_with("**") && l.ends_with("**") && l.len() > 4 {
                Note::Heading(plain(l))
            } else {
                Note::Text(plain(l))
            }
        })
        .collect()
}

/// Quita negritas, código y enlaces (`[texto](url)` → `texto`).
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('[') {
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        match after
            .find("](")
            .and_then(|mid| Some((mid, after[mid..].find(')')? + mid)))
        {
            Some((mid, end)) => {
                out.push_str(&after[1..mid]);
                rest = &after[end + 1..];
            }
            None => {
                out.push('[');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    out.replace("**", "").replace('`', "")
}

// --- Red ---------------------------------------------------------------------------

/// `curl` del sistema: en macOS siempre está y en Windows viene desde Windows 10
/// 1803. Usa los certificados del sistema y no añade una pila TLS a la app.
fn curl() -> Command {
    #[cfg(windows)]
    let mut c = {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        crate::platform::command(Path::new(&root).join(r"System32\curl.exe"))
    };
    #[cfg(not(windows))]
    let mut c = Command::new("/usr/bin/curl");
    c.args(["--silent", "--show-error", "--location"])
        // Solo HTTPS, también en las redirecciones.
        .args(["--proto", "=https", "--proto-redir", "=https"])
        .args(["--connect-timeout", "15", "--user-agent", USER_AGENT])
        .stdin(Stdio::null());
    c
}

fn curl_error(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let last = text.lines().rev().find(|l| !l.trim().is_empty());
    let detail = last.map_or("sin respuesta".into(), |l| {
        l.trim().trim_start_matches("curl: ").to_string()
    });
    format!("No se pudo conectar con GitHub ({detail}).")
}

/// GET a la API de GitHub. `None` si no existe (404).
fn api_get(url: &str) -> Result<Option<String>, String> {
    let out = curl()
        .args(["--max-time", "30"])
        .args(["--header", "Accept: application/vnd.github+json"])
        .args(["--header", "X-GitHub-Api-Version: 2022-11-28"])
        .args(["--write-out", "\n%{http_code}"])
        .arg(url)
        .output()
        .map_err(|e| format!("No se pudo ejecutar curl: {e}"))?;
    if !out.status.success() {
        return Err(curl_error(&out.stderr));
    }
    let text = String::from_utf8(out.stdout).map_err(|_| unexpected())?;
    let (body, code) = text.rsplit_once('\n').ok_or_else(unexpected)?;
    match code.trim() {
        "200" => Ok(Some(body.to_string())),
        "404" => Ok(None),
        "403" | "429" => Err("GitHub limita las consultas seguidas: prueba más tarde.".into()),
        other => Err(format!("GitHub respondió con el código {other}.")),
    }
}

/// Descarga un archivo publicado. `progress` recibe la fracción descargada.
pub fn download(asset: &Asset, dest: &Path, progress: impl Fn(f32)) -> Result<(), String> {
    if asset.size > MAX_SIZE {
        return Err(format!("{} es demasiado grande.", asset.name));
    }
    let _ = std::fs::remove_file(dest);
    let mut child = curl()
        .args(["--fail", "--max-time", "900"])
        .args(["--max-filesize", &MAX_SIZE.to_string()])
        .arg("--output")
        .arg(dest)
        .arg(&asset.url)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("No se pudo ejecutar curl: {e}"))?;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        let done = std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
        progress((done as f32 / asset.size.max(1) as f32).min(1.0));
        std::thread::sleep(Duration::from_millis(200));
    };
    if !status.success() {
        let mut stderr = Vec::new();
        if let Some(mut pipe) = child.stderr.take() {
            let _ = std::io::Read::read_to_end(&mut pipe, &mut stderr);
        }
        let _ = std::fs::remove_file(dest);
        return Err(curl_error(&stderr));
    }
    let size = std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
    if size != asset.size {
        let _ = std::fs::remove_file(dest);
        return Err(format!("La descarga de {} quedó incompleta.", asset.name));
    }
    progress(1.0);
    Ok(())
}

/// Descarga un archivo pequeño (la firma) a memoria.
pub fn fetch_text(asset: &Asset) -> Result<String, String> {
    if asset.size > 4096 {
        return Err(format!("{} no parece una firma.", asset.name));
    }
    let out = curl()
        .args(["--fail", "--max-time", "60"])
        .arg(&asset.url)
        .output()
        .map_err(|e| format!("No se pudo ejecutar curl: {e}"))?;
    if !out.status.success() {
        return Err(curl_error(&out.stderr));
    }
    String::from_utf8(out.stdout).map_err(|_| format!("{} no es texto.", asset.name))
}

// --- Firma -------------------------------------------------------------------------

pub fn trusted_keys() -> Vec<PublicKey> {
    PUBLIC_KEYS
        .iter()
        .filter_map(|k| PublicKey::from_slice(&hex::decode(k).ok()?).ok())
        .collect()
}

/// Comprueba que el archivo es el publicado (huella de GitHub, si la hay) y que
/// lo firmó una de las claves de confianza.
pub fn verify(
    file: &Path,
    signature: &str,
    digest: Option<&str>,
    keys: &[PublicKey],
) -> Result<(), String> {
    let data = std::fs::read(file).map_err(|e| e.to_string())?;
    if let Some(expected) = digest.and_then(|d| d.strip_prefix("sha256:")) {
        let actual = hex::encode(Sha256::digest(&data));
        if !actual.eq_ignore_ascii_case(expected.trim()) {
            return Err("El archivo descargado no coincide con el publicado.".into());
        }
    }
    let signature = hex::decode(signature.trim())
        .ok()
        .and_then(|b| Signature::from_slice(&b).ok())
        .ok_or("La firma de la versión no es válida.")?;
    if keys.iter().any(|k| k.verify(&data, &signature).is_ok()) {
        Ok(())
    } else {
        Err("La firma no corresponde a Larviterm: no se instala.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_compact::{KeyPair, Seed};

    fn release(tag: &str, prerelease: bool, assets: &[&str]) -> serde_json::Value {
        serde_json::json!({
            "tag_name": tag,
            "html_url": format!("https://github.com/x/releases/tag/{tag}"),
            "body": "notas",
            "draft": false,
            "prerelease": prerelease,
            "assets": assets.iter().map(|name| serde_json::json!({
                "name": name,
                "browser_download_url": format!("https://github.com/x/{name}"),
                "size": 10,
                "digest": "sha256:ab",
            })).collect::<Vec<_>>(),
        })
    }

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn candidates_come_from_tags() {
        let tags = r#"[{"name":"v0.10.0"},{"name":"v0.11.0-beta.4"},{"name":"v0.10.1"},
                       {"name":"nada"},{"name":"0.99.0"},{"name":"v0.11.0-beta.10"}]"#;
        let names = |current: &str, betas: bool| -> Vec<String> {
            candidates(tags, &v(current), betas)
                .unwrap()
                .into_iter()
                .map(|(_, t)| t)
                .collect()
        };
        // Por versión, no por texto: la beta.10 va antes que la beta.4.
        assert_eq!(
            names("0.10.0", true),
            ["v0.11.0-beta.10", "v0.11.0-beta.4", "v0.10.1"]
        );
        assert_eq!(names("0.10.0", false), ["v0.10.1"]);
        // Una beta de la 0.11 no es más nueva que la 0.11.0 estable.
        assert!(names("0.11.0", true).is_empty());
        assert!(candidates("{\"message\":\"límite\"}", &v("0.1.0"), true).is_err());
    }

    #[test]
    fn reads_a_release_and_its_signed_file() {
        let mac = Some(Package::MacZip);
        let json = release(
            "v0.11.0-beta.4",
            true,
            &[
                "Larviterm-0.11.0-beta.4-macos-arm64.zip",
                "Larviterm-0.11.0-beta.4-macos-arm64.zip.sig",
                "Larviterm-0.11.0-beta.4-windows-x64-setup.exe",
            ],
        )
        .to_string();
        let beta = parse_release(&json, true, mac).unwrap().unwrap();
        assert_eq!(beta.version, v("0.11.0-beta.4"));
        assert!(beta.prerelease);
        let (file, sig) = beta.download.unwrap();
        assert_eq!(file.name, "Larviterm-0.11.0-beta.4-macos-arm64.zip");
        assert_eq!(sig.name, "Larviterm-0.11.0-beta.4-macos-arm64.zip.sig");
        assert_eq!(file.digest.as_deref(), Some("sha256:ab"));
        // Sin su firma, el instalador de Windows no se ofrece.
        let win = parse_release(&json, true, Some(Package::WindowsSetup)).unwrap();
        assert!(win.unwrap().download.is_none());
        // Sin betas no cuenta; un borrador, nunca.
        assert!(parse_release(&json, false, mac).unwrap().is_none());
        let mut draft = release("v0.12.0", false, &[]);
        draft["draft"] = true.into();
        assert!(
            parse_release(&draft.to_string(), true, mac)
                .unwrap()
                .is_none()
        );
        assert!(parse_release("[]", true, mac).is_err());
    }

    #[test]
    fn highlights_skip_the_install_sections() {
        let notes = "Tercera beta, **en pruebas**.\n\n**Kimi Code**\n- Se reconoce con `kimi`.\n\
                     - Ver [la 0.10.0](https://x/y) y [corchetes\n\n## Instalar\n- Descarga";
        assert_eq!(
            highlights(notes),
            vec![
                Note::Text("Tercera beta, en pruebas.".into()),
                Note::Heading("Kimi Code".into()),
                Note::Item("Se reconoce con kimi.".into()),
                Note::Item("Ver la 0.10.0 y [corchetes".into()),
            ]
        );
    }

    #[test]
    fn signatures_and_digests() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Larviterm.zip");
        std::fs::write(&file, b"contenido").unwrap();
        let pair = KeyPair::from_seed(Seed::from_slice(&[7; 32]).unwrap());
        let other = KeyPair::from_seed(Seed::from_slice(&[8; 32]).unwrap());
        let sign = |k: &KeyPair| hex::encode(k.sk.sign(b"contenido", None).as_ref());
        let digest = format!("sha256:{}", hex::encode(Sha256::digest(b"contenido")));

        assert!(verify(&file, &sign(&pair), Some(&digest), &[pair.pk]).is_ok());
        assert!(
            verify(
                &file,
                &format!("{}\n", sign(&pair)),
                None,
                &[other.pk, pair.pk]
            )
            .is_ok()
        );
        assert!(verify(&file, &sign(&other), None, &[pair.pk]).is_err());
        assert!(verify(&file, &sign(&pair), Some("sha256:00"), &[pair.pk]).is_err());
        assert!(verify(&file, "zz", None, &[pair.pk]).is_err());
        assert!(verify(&file, &sign(&pair), None, &[]).is_err());
    }

    #[test]
    fn the_app_trusts_a_key_and_its_version_parses() {
        assert!(
            !trusted_keys().is_empty(),
            "falta la clave pública en PUBLIC_KEYS"
        );
        assert_eq!(current().to_string(), env!("CARGO_PKG_VERSION"));
        assert_eq!(
            Package::WindowsSetup.file_name(&v("0.11.0-beta.4")),
            "Larviterm-0.11.0-beta.4-windows-x64-setup.exe"
        );
    }

    /// Prueba manual contra GitHub: `cargo test real_releases -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_releases() {
        for betas in [false, true] {
            let r = find_newest(&v("0.10.0"), betas, Some(Package::MacZip)).unwrap();
            println!(
                "betas={betas}: {:?}",
                r.map(|r| (r.version.to_string(), r.download.map(|d| d.0.name)))
            );
        }
    }
}
