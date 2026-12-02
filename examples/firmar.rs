//! Firma los archivos de una versión para que Larviterm acepte instalarlos.
//!
//! ```sh
//! # Una sola vez: crea la clave privada y muestra la pública para la app.
//! cargo run --example firmar -- generar ~/.larviterm-firma/clave
//!
//! # En cada versión (GitHub Actions la toma de un secreto):
//! LARVITERM_CLAVE_FIRMA=<hex> cargo run --example firmar -- firmar <archivos…>
//! cargo run --example firmar -- firmar --clave <archivo> <archivos…>
//! ```
//!
//! Cada archivo recibe a su lado `<archivo>.sig` con su firma Ed25519 en
//! hexadecimal. La clave privada es una semilla de 32 bytes en hexadecimal; la
//! pública va en `PUBLIC_KEYS` (src/update/mod.rs).

use std::io::Write;
use std::path::Path;

use ed25519_compact::{KeyPair, Seed};

const USE: &str = "Uso:
  firmar generar <archivo-clave>
  firmar firmar [--clave <archivo-clave>] <archivos…>   (o LARVITERM_CLAVE_FIRMA)
  firmar publica [--clave <archivo-clave>]";

/// Las claves que la app acepta: firmar con otra no serviría de nada.
const APP: &str = include_str!("../src/update/mod.rs");

fn main() {
    if let Err(e) = run(std::env::args().skip(1).collect()) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

fn run(mut args: Vec<String>) -> Result<(), String> {
    if args.is_empty() {
        return Err(USE.into());
    }
    let command = args.remove(0);
    match command.as_str() {
        "generar" => match args.as_slice() {
            [path] => generate(Path::new(path)),
            _ => Err(USE.into()),
        },
        "firmar" => {
            let key = key(&mut args)?;
            if args.is_empty() {
                return Err(USE.into());
            }
            let public = hex::encode(key.pk.as_ref());
            if !APP.contains(&public) {
                return Err(format!(
                    "La clave pública {public} no está en src/update/mod.rs: la app no \
                     aceptaría estas firmas."
                ));
            }
            for file in &args {
                sign(&key, Path::new(file))?;
            }
            Ok(())
        }
        "publica" => {
            let key = key(&mut args)?;
            println!("{}", hex::encode(key.pk.as_ref()));
            Ok(())
        }
        _ => Err(USE.into()),
    }
}

fn generate(path: &Path) -> Result<(), String> {
    if path.exists() {
        return Err(format!("{} ya existe: no se sobrescribe.", path.display()));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let seed = Seed::generate();
    let pair = KeyPair::from_seed(seed);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|e| e.to_string())?;
    writeln!(file, "{}", hex::encode(seed.as_ref())).map_err(|e| e.to_string())?;
    println!("Clave privada: {}", path.display());
    println!("Clave pública: {}", hex::encode(pair.pk.as_ref()));
    Ok(())
}

/// La clave de `--clave <archivo>` o de `LARVITERM_CLAVE_FIRMA`.
fn key(args: &mut Vec<String>) -> Result<KeyPair, String> {
    let text = match args.iter().position(|a| a == "--clave") {
        Some(i) => {
            let path = args.get(i + 1).cloned().ok_or(USE)?;
            args.drain(i..=i + 1);
            std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?
        }
        None => std::env::var("LARVITERM_CLAVE_FIRMA")
            .map_err(|_| "Falta la clave: --clave <archivo> o LARVITERM_CLAVE_FIRMA.")?,
    };
    let bytes = hex::decode(text.trim()).map_err(|_| "La clave no es hexadecimal.")?;
    let seed = Seed::from_slice(&bytes).map_err(|_| "La clave debe tener 32 bytes.")?;
    Ok(KeyPair::from_seed(seed))
}

fn sign(key: &KeyPair, path: &Path) -> Result<(), String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let signature = key.sk.sign(&data, None);
    key.pk
        .verify(&data, &signature)
        .map_err(|_| "La firma recién hecha no se verifica.")?;
    let mut name = path.as_os_str().to_owned();
    name.push(".sig");
    std::fs::write(&name, format!("{}\n", hex::encode(signature.as_ref())))
        .map_err(|e| e.to_string())?;
    println!("Firmado: {}", path.display());
    Ok(())
}
