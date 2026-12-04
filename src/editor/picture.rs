//! Imágenes para verlas en un panel: se decodifican aparte, en BGRA como las pide GPUI.

use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, LazyLock};

use gpui::RenderImage;
use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::{
    AnimationDecoder, DynamicImage, Frame, Frames, ImageDecoder, ImageFormat, ImageReader, Limits,
    RgbaImage,
};
use resvg::{tiny_skia, usvg};

use super::document::{LoadError, Stamp, io_error};

/// Lado máximo de una textura en la GPU.
const MAX_SIDE: u32 = 16_384;
/// Memoria para la imagen ya decodificada, con todos sus cuadros.
const MAX_DECODED: u64 = 512 << 20;
/// Por encima de esto ni se lee.
pub const MAX_FILE: u64 = 256 << 20;
/// Lado con el que se dibuja una SVG: deja ampliarla sin que se vea borrosa.
const SVG_SIDE: f32 = 2_048.0;

/// Extensiones que se abren como imagen y no como texto.
const EXTENSIONS: &[&str] = &[
    "png", "apng", "jpg", "jpeg", "jpe", "jfif", "gif", "webp", "bmp", "ico", "cur", "tif", "tiff",
    "tga", "qoi", "pbm", "pgm", "ppm", "pnm", "pam", "hdr", "exr", "dds", "svg", "svgz",
];
/// Imágenes que no se saben leer: mejor decirlo que llamarlas binarias.
const FOREIGN: &[&str] = &[
    "heic", "heif", "avif", "icns", "psd", "raw", "cr2", "nef", "dng",
];

pub struct Picture {
    pub image: Arc<RenderImage>,
    /// Tamaño propio, en puntos.
    pub width: f32,
    pub height: f32,
    /// Píxeles del archivo; en una SVG, su tamaño declarado.
    pub pixels: (u32, u32),
    pub format: &'static str,
    pub file_size: u64,
    pub frames: usize,
    /// Sin transparencias no hace falta el damero de fondo.
    pub opaque: bool,
    pub stamp: Option<Stamp>,
}

fn extension(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// Se abre como imagen por la extensión.
pub fn is_picture(path: &Path) -> bool {
    let ext = extension(path);
    EXTENSIONS.contains(&ext.as_str()) || FOREIGN.contains(&ext.as_str())
}

pub fn is_svg(path: &Path) -> bool {
    matches!(extension(path).as_str(), "svg" | "svgz")
}

/// Un archivo sin extensión de imagen que, por su cabecera, lo es.
pub fn looks_like_picture(path: &Path) -> bool {
    let mut head = [0u8; 64];
    let Ok(n) = std::fs::File::open(path).and_then(|mut f| std::io::Read::read(&mut f, &mut head))
    else {
        return false;
    };
    image::guess_format(&head[..n]).is_ok()
}

pub fn load(path: &Path) -> Result<Picture, LoadError> {
    let ext = extension(path);
    if FOREIGN.contains(&ext.as_str()) {
        return Err(LoadError::Picture(format!(
            "Larviterm no sabe mostrar imágenes {}.",
            ext.to_uppercase()
        )));
    }
    let meta = std::fs::metadata(path).map_err(io_error)?;
    if !meta.is_file() {
        return Err(LoadError::Io("no es un archivo".into()));
    }
    if meta.len() > MAX_FILE {
        return Err(LoadError::TooBig(meta.len()));
    }
    let stamp = Stamp::of(path);
    let bytes = std::fs::read(path).map_err(io_error)?;
    let svg = is_svg(path) || (image::guess_format(&bytes).is_err() && is_xml(&bytes));
    let decoded = if svg {
        decode_svg(&bytes)
    } else {
        decode(&bytes)
    };
    let mut d = decoded.map_err(LoadError::Picture)?;
    let opaque = d.frames.iter().all(|f| {
        f.buffer()
            .as_raw()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[3] == u8::MAX)
    });
    for frame in &mut d.frames {
        to_bgra(frame.buffer_mut());
    }
    let frames = d.frames.len();
    Ok(Picture {
        image: Arc::new(RenderImage::new(d.frames)),
        width: d.size.0,
        height: d.size.1,
        pixels: d.pixels,
        format: d.format,
        file_size: meta.len(),
        frames,
        opaque,
        stamp,
    })
}

struct Decoded {
    frames: Vec<Frame>,
    size: (f32, f32),
    pixels: (u32, u32),
    format: &'static str,
}

fn limits() -> Limits {
    let mut l = Limits::default();
    l.max_image_width = Some(MAX_SIDE);
    l.max_image_height = Some(MAX_SIDE);
    l.max_alloc = Some(MAX_DECODED);
    l
}

fn why(e: image::ImageError) -> String {
    match e {
        image::ImageError::Limits(_) => "Es demasiado grande para mostrarla aquí.".into(),
        image::ImageError::Unsupported(_) => "Este formato de imagen no se puede mostrar.".into(),
        _ => "La imagen está dañada o incompleta.".into(),
    }
}

fn decode(bytes: &[u8]) -> Result<Decoded, String> {
    let format =
        image::guess_format(bytes).map_err(|_| "No se reconoce el formato de la imagen.")?;
    let frames = match format {
        ImageFormat::Gif => {
            let mut d = GifDecoder::new(Cursor::new(bytes)).map_err(why)?;
            d.set_limits(limits()).map_err(why)?;
            let size = d.dimensions();
            animation(d.into_frames(), size)?
        }
        ImageFormat::WebP => {
            let mut d = WebPDecoder::new(Cursor::new(bytes)).map_err(why)?;
            if d.has_animation() {
                d.set_limits(limits()).map_err(why)?;
                let size = d.dimensions();
                animation(d.into_frames(), size)?
            } else {
                still(bytes, format)?
            }
        }
        ImageFormat::Png => {
            let mut d = PngDecoder::new(Cursor::new(bytes)).map_err(why)?;
            if d.is_apng().map_err(why)? {
                d.set_limits(limits()).map_err(why)?;
                let size = d.dimensions();
                animation(d.apng().map_err(why)?.into_frames(), size)?
            } else {
                still(bytes, format)?
            }
        }
        _ => still(bytes, format)?,
    };
    let (w, h) = frames[0].buffer().dimensions();
    Ok(Decoded {
        frames,
        size: (w as f32, h as f32),
        pixels: (w, h),
        format: name(format),
    })
}

/// Una sola imagen, ya girada como dice su EXIF (las fotos del móvil).
fn still(bytes: &[u8], format: ImageFormat) -> Result<Vec<Frame>, String> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits());
    let mut decoder = reader.into_decoder().map_err(why)?;
    let orientation = decoder.orientation().map_err(why)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(why)?;
    image.apply_orientation(orientation);
    Ok(vec![Frame::new(image.into_rgba8())])
}

/// Todos los cuadros; si no caben en memoria, solo el primero.
fn animation(all: Frames<'_>, (w, h): (u32, u32)) -> Result<Vec<Frame>, String> {
    if w > MAX_SIDE || h > MAX_SIDE {
        return Err("Es demasiado grande para mostrarla aquí.".into());
    }
    let each = u64::from(w) * u64::from(h) * 4;
    let mut frames = Vec::new();
    for frame in all {
        let frame = match frame {
            Ok(f) => f,
            // Un cuadro roto al final no estropea los anteriores.
            Err(_) if !frames.is_empty() => break,
            Err(e) => return Err(why(e)),
        };
        frames.push(frame);
        if each * frames.len() as u64 > MAX_DECODED {
            frames.truncate(1);
            break;
        }
    }
    if frames.is_empty() {
        return Err("La imagen no tiene ningún cuadro.".into());
    }
    Ok(frames)
}

fn name(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Png => "PNG",
        ImageFormat::Jpeg => "JPEG",
        ImageFormat::Gif => "GIF",
        ImageFormat::WebP => "WebP",
        ImageFormat::Bmp => "BMP",
        ImageFormat::Ico => "ICO",
        ImageFormat::Tiff => "TIFF",
        ImageFormat::Tga => "TGA",
        ImageFormat::Qoi => "QOI",
        ImageFormat::Pnm => "PNM",
        ImageFormat::Hdr => "HDR",
        ImageFormat::OpenExr => "OpenEXR",
        ImageFormat::Dds => "DDS",
        ImageFormat::Farbfeld => "Farbfeld",
        _ => "Imagen",
    }
}

fn is_xml(bytes: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]);
    let head = head.trim_start_matches('\u{feff}').trim_start();
    head.starts_with("<?xml") || head.starts_with("<svg") || head.starts_with("<!--")
}

/// Las fuentes del sistema se cargan solo si una SVG lleva texto.
fn svg_options() -> usvg::Options<'static> {
    static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        Arc::new(db)
    });
    let pick = usvg::FontResolver::default_font_selector();
    usvg::Options {
        font_resolver: usvg::FontResolver {
            select_font: Box::new(move |font, db| {
                if db.is_empty() {
                    *db = FONTS.clone();
                }
                pick(font, db)
            }),
            select_fallback: usvg::FontResolver::default_fallback_selector(),
        },
        ..Default::default()
    }
}

fn decode_svg(bytes: &[u8]) -> Result<Decoded, String> {
    let tree = usvg::Tree::from_data(bytes, &svg_options()).map_err(|_| "La SVG no es válida.")?;
    let (w, h) = (tree.size().width(), tree.size().height());
    let side = w.max(h);
    let scale = (SVG_SIDE / side).min(MAX_SIDE as f32 / side);
    let mut pixmap = tiny_skia::Pixmap::new(
        ((w * scale).round() as u32).max(1),
        ((h * scale).round() as u32).max(1),
    )
    .ok_or("La SVG no tiene un tamaño válido.")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let (pw, ph) = (pixmap.width(), pixmap.height());
    // tiny-skia da el alfa premultiplicado; GPUI lo quiere sin premultiplicar.
    let raw = pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    let buffer = RgbaImage::from_raw(pw, ph, raw).ok_or("La SVG no se pudo dibujar.")?;
    Ok(Decoded {
        frames: vec![Frame::new(buffer)],
        size: (w, h),
        pixels: (w.round() as u32, h.round() as u32),
        format: "SVG",
    })
}

fn to_bgra(buffer: &mut RgbaImage) {
    for p in buffer.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
}

/// Lo que se copia al portapapeles: el propio archivo si las demás aplicaciones
/// lo entienden; si no, el primer cuadro en PNG.
pub fn for_clipboard(path: &Path, image: &RenderImage) -> Option<gpui::Image> {
    let bytes = std::fs::read(path).ok()?;
    let format = match image::guess_format(&bytes) {
        Ok(ImageFormat::Png) => Some(gpui::ImageFormat::Png),
        Ok(ImageFormat::Jpeg) => Some(gpui::ImageFormat::Jpeg),
        Ok(ImageFormat::Gif) => Some(gpui::ImageFormat::Gif),
        Ok(ImageFormat::Tiff) => Some(gpui::ImageFormat::Tiff),
        _ => None,
    };
    if let Some(format) = format {
        return Some(gpui::Image::from_bytes(format, bytes));
    }
    let size = image.size(0);
    let mut buffer = RgbaImage::from_raw(
        size.width.0 as u32,
        size.height.0 as u32,
        image.as_bytes(0)?.to_vec(),
    )?;
    to_bgra(&mut buffer);
    let mut png = Vec::new();
    buffer
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .ok()?;
    Some(gpui::Image::from_bytes(gpui::ImageFormat::Png, png))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> (tempfile::TempDir, std::path::PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = crate::platform::canonicalize(d.path()).unwrap();
        (d, p)
    }

    fn png(w: u32, h: u32, alpha: u8) -> Vec<u8> {
        let image = RgbaImage::from_pixel(w, h, image::Rgba([255, 0, 0, alpha]));
        let mut out = Vec::new();
        image
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn what_opens_as_a_picture() {
        assert!(is_picture(Path::new("a/captura.PNG")));
        assert!(is_picture(Path::new("icono.svg")));
        assert!(is_picture(Path::new("foto.heic")));
        assert!(!is_picture(Path::new("main.rs")));
        assert!(!is_picture(Path::new("png")));
        assert!(is_svg(Path::new("logo.svgz")));
        assert!(!is_svg(Path::new("logo.png")));
    }

    #[test]
    fn rasters_come_out_in_bgra() {
        let (_d, p) = dir();
        let f = p.join("rojo.png");
        std::fs::write(&f, png(3, 2, 255)).unwrap();
        let pic = load(&f).unwrap();
        assert_eq!((pic.width, pic.height, pic.pixels), (3.0, 2.0, (3, 2)));
        assert_eq!((pic.format, pic.frames), ("PNG", 1));
        assert!(pic.opaque);
        assert_eq!(&pic.image.as_bytes(0).unwrap()[..4], &[0, 0, 255, 255]);

        std::fs::write(&f, png(1, 1, 10)).unwrap();
        assert!(!load(&f).unwrap().opaque);

        // Sin extensión de imagen también se reconoce.
        let g = p.join("sin_extension");
        std::fs::write(&g, png(1, 1, 255)).unwrap();
        assert!(looks_like_picture(&g));
        std::fs::write(&g, "hola").unwrap();
        assert!(!looks_like_picture(&g));
    }

    #[test]
    fn svgs_are_drawn_sharp() {
        let (_d, p) = dir();
        let f = p.join("icono.svg");
        std::fs::write(
            &f,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="8"><rect width="16" height="8" fill="#0000ff"/></svg>"##,
        )
        .unwrap();
        let pic = load(&f).unwrap();
        assert_eq!((pic.width, pic.height, pic.format), (16.0, 8.0, "SVG"));
        assert_eq!(pic.image.size(0).width.0, SVG_SIDE as i32);
        // Azul en BGRA.
        assert_eq!(&pic.image.as_bytes(0).unwrap()[..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn what_cannot_be_shown() {
        let (_d, p) = dir();
        let f = p.join("rota.png");
        std::fs::write(&f, &png(4, 4, 255)[..30]).unwrap();
        assert!(matches!(load(&f), Err(LoadError::Picture(_))));
        let f = p.join("foto.heic");
        std::fs::write(&f, b"lo que sea").unwrap();
        assert!(matches!(load(&f), Err(LoadError::Picture(_))));
        let f = p.join("mal.svg");
        std::fs::write(&f, "<svg").unwrap();
        assert!(matches!(load(&f), Err(LoadError::Picture(_))));
        assert_eq!(load(&p.join("nada.png")).err(), Some(LoadError::Missing));
    }

    #[test]
    fn copies_what_other_apps_understand() {
        let (_d, p) = dir();
        let f = p.join("a.png");
        let bytes = png(2, 2, 255);
        std::fs::write(&f, &bytes).unwrap();
        let pic = load(&f).unwrap();
        let clip = for_clipboard(&f, &pic.image).unwrap();
        assert_eq!(clip.format, gpui::ImageFormat::Png);
        assert_eq!(clip.bytes, bytes);

        // Una BMP se copia como PNG, con sus colores de verdad.
        let f = p.join("a.bmp");
        RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]))
            .save(&f)
            .unwrap();
        let pic = load(&f).unwrap();
        let clip = for_clipboard(&f, &pic.image).unwrap();
        assert_eq!(clip.format, gpui::ImageFormat::Png);
        let back = image::load_from_memory(&clip.bytes).unwrap().into_rgba8();
        assert_eq!(back.get_pixel(0, 0).0, [255, 0, 0, 255]);
    }
}
