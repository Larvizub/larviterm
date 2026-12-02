//! En Windows incrusta el icono y los datos del ejecutable.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/Larviterm.ico");
    // `cfg(windows)` es el sistema que compila: el recurso solo se puede
    // generar con las herramientas de Windows.
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/Larviterm.ico")
            .set("FileDescription", "Larviterm")
            .set("ProductName", "Larviterm")
            .set("LegalCopyright", "Larvizub");
        res.compile().expect("no se pudo incrustar el icono");
    }
}
