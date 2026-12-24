use std::io::Cursor;
use std::sync::{Arc, LazyLock};

use anyhow::{anyhow, bail, Context};
use base64::Engine as _;
use image::imageops::{self, FilterType};
use image::{ImageEncoder, Rgba, RgbaImage};
use image_hasher::{HashAlg, HasherConfig, ImageHash};
use resvg::{tiny_skia, usvg};
use serde::{Deserialize, Serialize};

pub const ICO_SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];
pub const PREVIEW_SIZES: [u32; 5] = [16, 24, 32, 48, 64];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Format {
    Svg,
    Png,
    Ico,
    Webp,
    Jpeg,
    Gif,
    Bmp,
    Avif,
    Other,
}

impl Format {
    pub fn label(self) -> &'static str {
        match self {
            Format::Svg => "SVG",
            Format::Png => "PNG",
            Format::Ico => "ICO",
            Format::Webp => "WEBP",
            Format::Jpeg => "JPG",
            Format::Gif => "GIF",
            Format::Bmp => "BMP",
            Format::Avif => "AVIF",
            Format::Other => "IMG",
        }
    }
}

/// A decoded icon: the largest raster render, any native ICO frames, and the SVG source when vectorial.
#[derive(Clone)]
pub struct Decoded {
    pub format: Format,
    pub width: u32,
    pub height: u32,
    pub master: Arc<RgbaImage>,
    pub frames: Arc<Vec<RgbaImage>>,
    pub svg: Option<Arc<Vec<u8>>>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Adjust {
    /// Crop transparent margins before fitting.
    pub trim: bool,
    /// Solid background color as `#RRGGBB`.
    pub background: Option<String>,
    /// Corner radius as a percentage of the icon size (0-50).
    pub radius: u8,
    /// Inner padding as a percentage of the icon size (0-30).
    pub padding: u8,
}

impl Adjust {
    pub fn is_identity(&self) -> bool {
        !self.trim && self.background.is_none() && self.radius == 0 && self.padding == 0
    }
}

static FONTS: LazyLock<usvg::FontdbResolver> = LazyLock::new(usvg::FontdbResolver::system);

pub fn looks_like_html(bytes: &[u8]) -> bool {
    let head = lower_head(bytes, 512);
    head.starts_with("<!doctype html") || head.starts_with("<html") || head.contains("<head") || head.contains("<body")
}

fn lower_head(bytes: &[u8], n: usize) -> String {
    let slice = &bytes[..bytes.len().min(n)];
    let text = String::from_utf8_lossy(slice);
    text.trim_start_matches('\u{feff}').trim_start().to_ascii_lowercase()
}

fn is_svg(bytes: &[u8], content_type: &str, url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    if bytes.starts_with(&[0x1f, 0x8b]) {
        return content_type.contains("svg") || path.ends_with(".svgz") || path.ends_with(".svg");
    }
    let head = lower_head(bytes, 4096);
    if head.starts_with("<svg") {
        return true;
    }
    if (head.starts_with("<?xml") || head.starts_with("<!--") || head.starts_with("<!doctype svg")) && head.contains("<svg") {
        return true;
    }
    (content_type.contains("image/svg") || path.ends_with(".svg")) && head.contains("<svg")
}

pub fn decode(bytes: &[u8], content_type: &str, url: &str) -> anyhow::Result<Decoded> {
    if bytes.is_empty() {
        bail!("resposta vazia");
    }
    if is_svg(bytes, content_type, url) {
        let master = render_svg(bytes, 512)?;
        ensure_visible(&master)?;
        let tree_size = svg_size(bytes)?;
        return Ok(Decoded {
            format: Format::Svg,
            width: tree_size.0,
            height: tree_size.1,
            master: Arc::new(master),
            frames: Arc::new(Vec::new()),
            svg: Some(Arc::new(bytes.to_vec())),
        });
    }
    if looks_like_html(bytes) {
        bail!("recebeu HTML, não imagem");
    }
    if bytes.starts_with(&[0, 0, 1, 0]) {
        if let Ok(d) = decode_ico(bytes) {
            return Ok(d);
        }
    }
    let guessed = image::guess_format(bytes).map_err(|_| anyhow!("formato de imagem desconhecido"))?;
    let format = match guessed {
        image::ImageFormat::Png => Format::Png,
        image::ImageFormat::Jpeg => Format::Jpeg,
        image::ImageFormat::Gif => Format::Gif,
        image::ImageFormat::WebP => Format::Webp,
        image::ImageFormat::Bmp => Format::Bmp,
        image::ImageFormat::Ico => Format::Ico,
        image::ImageFormat::Avif => Format::Avif,
        _ => Format::Other,
    };
    let img = image::load_from_memory_with_format(bytes, guessed).context("falha ao decodificar imagem")?.to_rgba8();
    ensure_visible(&img)?;
    Ok(Decoded {
        format,
        width: img.width(),
        height: img.height(),
        master: Arc::new(img),
        frames: Arc::new(Vec::new()),
        svg: None,
    })
}

fn decode_ico(bytes: &[u8]) -> anyhow::Result<Decoded> {
    let dir = ico::IconDir::read(Cursor::new(bytes))?;
    let mut frames: Vec<RgbaImage> = dir
        .entries()
        .iter()
        .filter_map(|e| e.decode().ok())
        .filter_map(|img| RgbaImage::from_raw(img.width(), img.height(), img.into_rgba_data()))
        .collect();
    if frames.is_empty() {
        bail!("ICO sem quadros válidos");
    }
    frames.sort_by_key(|f| std::cmp::Reverse(f.width() * f.height()));
    frames.dedup_by_key(|f| (f.width(), f.height()));
    let master = frames[0].clone();
    ensure_visible(&master)?;
    Ok(Decoded {
        format: Format::Ico,
        width: master.width(),
        height: master.height(),
        master: Arc::new(master),
        frames: Arc::new(frames),
        svg: None,
    })
}

fn ensure_visible(img: &RgbaImage) -> anyhow::Result<()> {
    if img.width() == 0 || img.height() == 0 || img.pixels().all(|p| p[3] < 8) {
        bail!("imagem vazia ou transparente");
    }
    Ok(())
}

/// True when the SVG is only a wrapper around a bitmap and the render has no useful transparency.
pub fn svg_is_opaque_bitmap(bytes: &[u8], master: &RgbaImage) -> bool {
    let low = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    if !low.contains("<image") {
        return false;
    }
    let transparent = master.pixels().filter(|p| p[3] < 16).count();
    transparent * 50 < master.pixels().len()
}

fn parse_svg(bytes: &[u8]) -> anyhow::Result<usvg::Tree> {
    let opts = usvg::Options::default();
    let resolvers = usvg::Resolvers { font: &*FONTS, ..usvg::Resolvers::default() };
    usvg::Tree::from_data(bytes, &opts, &resolvers).map_err(|e| anyhow!("SVG inválido: {e}"))
}

fn svg_size(bytes: &[u8]) -> anyhow::Result<(u32, u32)> {
    let s = parse_svg(bytes)?.size();
    Ok((s.width().round().max(1.0) as u32, s.height().round().max(1.0) as u32))
}

/// Renders an SVG so that its longest side equals `max_side`, keeping the aspect ratio.
pub fn render_svg(bytes: &[u8], max_side: u32) -> anyhow::Result<RgbaImage> {
    let tree = parse_svg(bytes)?;
    let size = tree.size();
    let (w, h) = (size.width().max(0.001), size.height().max(0.001));
    let scale = max_side as f32 / w.max(h);
    let pw = ((w * scale).round() as u32).max(1);
    let ph = ((h * scale).round() as u32).max(1);
    let mut pixmap = tiny_skia::Pixmap::new(pw, ph).ok_or_else(|| anyhow!("tamanho de SVG inválido"))?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    RgbaImage::from_raw(pw, ph, pixmap.take_demultiplied()).ok_or_else(|| anyhow!("falha ao renderizar SVG"))
}

fn opaque_bounds(img: &RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let (w, h) = img.dimensions();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0u32, 0u32);
    let mut any = false;
    for (x, y, p) in img.enumerate_pixels() {
        if p[3] > 10 {
            any = true;
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    any.then_some((x0, y0, x1, y1))
}

/// The visible artwork sits in a corner instead of the middle of the canvas.
/// Some sites export a 512 px icon with the logo stuck at the top-left and the rest empty.
pub fn content_is_misplaced(img: &RgbaImage) -> bool {
    let Some((x0, y0, x1, y1)) = opaque_bounds(img) else { return false };
    let (w, h) = img.dimensions();
    if w < 8 || h < 8 {
        return false;
    }
    let cx = (x0 + x1) as f32 / 2.0;
    let cy = (y0 + y1) as f32 / 2.0;
    let dx = (cx - (w as f32 - 1.0) / 2.0).abs();
    let dy = (cy - (h as f32 - 1.0) / 2.0).abs();
    dx > w as f32 * 0.08 || dy > h as f32 * 0.08
}

/// Crops fully transparent margins.
pub fn trim_transparent(img: &RgbaImage) -> RgbaImage {
    let (w, h) = img.dimensions();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0u32, 0u32);
    for (x, y, p) in img.enumerate_pixels() {
        if p[3] > 10 {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    if x1 < x0 || y1 < y0 {
        return img.clone();
    }
    imageops::crop_imm(img, x0, y0, x1 - x0 + 1, y1 - y0 + 1).to_image()
}

/// Scales `img` to fit a `size`×`size` transparent canvas, centered. Tiny sources are upscaled with
/// nearest-neighbour in integer steps so pixel art stays sharp instead of blurry.
pub fn fit_square(img: &RgbaImage, size: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    let longest = w.max(h).max(1);
    let scale = size as f32 / longest as f32;
    let nw = ((w as f32 * scale).round() as u32).clamp(1, size);
    let nh = ((h as f32 * scale).round() as u32).clamp(1, size);
    let resized = if (nw, nh) == (w, h) {
        img.clone()
    } else if scale > 1.0 && longest <= 48 {
        let k = (size / longest).max(1);
        let step = imageops::resize(img, w * k, h * k, FilterType::Nearest);
        if (w * k, h * k) == (nw, nh) { step } else { imageops::resize(&step, nw, nh, FilterType::Lanczos3) }
    } else if scale > 1.0 {
        imageops::resize(img, nw, nh, FilterType::CatmullRom)
    } else {
        imageops::resize(img, nw, nh, FilterType::Lanczos3)
    };
    let mut canvas = RgbaImage::new(size, size);
    let ox = (size - resized.width()) / 2;
    let oy = (size - resized.height()) / 2;
    imageops::overlay(&mut canvas, &resized, ox as i64, oy as i64);
    canvas
}

fn parse_hex(color: &str) -> Option<Rgba<u8>> {
    let c = color.trim().trim_start_matches('#');
    if c.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(c, 16).ok()?;
    Some(Rgba([(v >> 16) as u8, (v >> 8) as u8, v as u8, 255]))
}

fn corner_coverage(x: u32, y: u32, size: u32, r: f32) -> f32 {
    if r <= 0.0 {
        return 1.0;
    }
    let (fx, fy, s) = (x as f32 + 0.5, y as f32 + 0.5, size as f32);
    let cx = if fx < r { r } else if fx > s - r { s - r } else { return 1.0 };
    let cy = if fy < r { r } else if fy > s - r { s - r } else { return 1.0 };
    let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
    (r - d + 0.5).clamp(0.0, 1.0)
}

/// Renders one output frame of `size` px applying the adjustments.
pub fn render_frame(d: &Decoded, size: u32, adj: &Adjust) -> RgbaImage {
    let pad = (size as f32 * adj.padding.min(30) as f32 / 100.0).round() as u32;
    let inner = size.saturating_sub(pad * 2).max(1);

    let recenter = adj.trim || content_is_misplaced(&d.master);
    let icon = if let Some(svg) = d.svg.as_ref().filter(|_| !recenter) {
        render_svg(svg, inner).map(|r| fit_square(&r, inner)).unwrap_or_else(|_| fit_square(&d.master, inner))
    } else {
        let native = (!recenter && inner == size)
            .then(|| d.frames.iter().find(|f| f.width() == size && f.height() == size))
            .flatten();
        match native {
            Some(f) => f.clone(),
            None if recenter => fit_square(&trim_transparent(&d.master), inner),
            None => fit_square(&d.master, inner),
        }
    };

    let mut canvas = RgbaImage::new(size, size);
    if let Some(bg) = adj.background.as_deref().and_then(parse_hex) {
        for p in canvas.pixels_mut() {
            *p = bg;
        }
    }
    imageops::overlay(&mut canvas, &icon, pad as i64, pad as i64);

    let r = size as f32 * adj.radius.min(50) as f32 / 100.0;
    if r > 0.0 {
        for (x, y, p) in canvas.enumerate_pixels_mut() {
            let cov = corner_coverage(x, y, size, r);
            if cov < 1.0 {
                p[3] = (p[3] as f32 * cov).round() as u8;
            }
        }
    }
    canvas
}

/// Multi-resolution ICO (16–256 px). Every frame is an RGBA PNG.
/// The `ico` crate drops the alpha channel when the image is fully opaque, and Windows then
/// reports the `.ico` as corrupted ("out of memory" in GDI+). Keeping color type 6 avoids that.
/// The 256 px PNG frame is what 1Password requires.
pub fn build_ico(d: &Decoded, adj: &Adjust) -> anyhow::Result<Vec<u8>> {
    let frames: Vec<(u32, Vec<u8>)> = ICO_SIZES.iter().map(|&s| (s, png_bytes(&render_frame(d, s, adj)))).collect();
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(frames.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * frames.len() as u32;
    for (size, png) in &frames {
        let dim = if *size >= 256 { 0 } else { *size as u8 };
        out.push(dim);
        out.push(dim);
        out.push(0);
        out.push(0);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for (_, png) in &frames {
        out.extend_from_slice(png);
    }
    Ok(out)
}

/// True when the bytes are a valid ICO containing a 256×256 PNG frame (same rule as `is_modern_ico` in the old .bat).
pub fn is_modern_ico(bytes: &[u8]) -> bool {
    if bytes.len() < 22 || bytes[..4] != [0, 0, 1, 0] {
        return false;
    }
    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    (0..count).any(|i| {
        let e = 6 + i * 16;
        if e + 16 > bytes.len() {
            return false;
        }
        let w = if bytes[e] == 0 { 256 } else { bytes[e] as u32 };
        let h = if bytes[e + 1] == 0 { 256 } else { bytes[e + 1] as u32 };
        let off = u32::from_le_bytes([bytes[e + 12], bytes[e + 13], bytes[e + 14], bytes[e + 15]]) as usize;
        w == 256 && h == 256 && bytes.get(off..off + 8) == Some(b"\x89PNG\r\n\x1a\n".as_slice())
    })
}

pub fn png_bytes(img: &RgbaImage) -> Vec<u8> {
    let mut out = Vec::new();
    let enc = image::codecs::png::PngEncoder::new_with_quality(
        &mut out,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Adaptive,
    );
    let _ = enc.write_image(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgba8);
    out
}

pub fn png_data_url(img: &RgbaImage) -> String {
    format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png_bytes(img)))
}

/// Perceptual hash used to drop near-duplicate candidates (transparency flattened on gray).
pub fn perceptual_hash(img: &RgbaImage) -> ImageHash {
    let small = fit_square(img, 64);
    let mut flat = image::RgbImage::new(64, 64);
    for (x, y, p) in small.enumerate_pixels() {
        let a = p[3] as u32;
        let mix = |c: u8| ((c as u32 * a + 128 * (255 - a)) / 255) as u8;
        flat.put_pixel(x, y, image::Rgb([mix(p[0]), mix(p[1]), mix(p[2])]));
    }
    HasherConfig::new().hash_size(8, 8).hash_alg(HashAlg::Gradient).to_hasher().hash_image(&flat)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 16"><style>.a{fill:#e11}</style><rect class="a" width="32" height="16"/></svg>"##;

    fn solid(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_pixel(w, h, Rgba([10, 120, 200, 255]))
    }

    fn ico_of(imgs: &[RgbaImage]) -> Vec<u8> {
        let mut dir = ico::IconDir::new(ico::ResourceType::Icon);
        for i in imgs {
            let ii = ico::IconImage::from_rgba_data(i.width(), i.height(), i.as_raw().clone());
            dir.add_entry(ico::IconDirEntry::encode_as_bmp(&ii).unwrap());
        }
        let mut out = Vec::new();
        dir.write(&mut out).unwrap();
        out
    }

    #[test]
    fn svg_with_css_renders() {
        let d = decode(SVG, "image/svg+xml", "https://x/favicon.svg").unwrap();
        assert_eq!(d.format, Format::Svg);
        assert_eq!((d.width, d.height), (32, 16));
        let f = render_frame(&d, 64, &Adjust::default());
        assert_eq!(f.get_pixel(32, 32)[0], 0xee);
        assert_eq!(f.get_pixel(32, 2)[3], 0, "aspect preserved with transparent bands");
    }

    #[test]
    fn html_is_rejected() {
        assert!(decode(b"<!DOCTYPE html><html></html>", "text/html", "https://x/favicon.ico").is_err());
    }

    #[test]
    fn wrapped_opaque_svg_is_detected() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"><image href="data:image/jpeg;base64,xx"/></svg>"#;
        let opaque = solid(8, 8);
        assert!(svg_is_opaque_bitmap(svg, &opaque));
        let mut clear = solid(8, 8);
        for p in clear.pixels_mut().take(16) {
            p[3] = 0;
        }
        assert!(!svg_is_opaque_bitmap(svg, &clear));
        assert!(!svg_is_opaque_bitmap(SVG, &opaque));
    }

    #[test]
    fn ico_keeps_native_frames() {
        let mut small = solid(16, 16);
        small.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        let bytes = ico_of(&[small.clone(), solid(48, 48)]);
        let d = decode(&bytes, "", "x.ico").unwrap();
        assert_eq!(d.format, Format::Ico);
        assert_eq!(d.width, 48);
        assert_eq!(render_frame(&d, 16, &Adjust::default()), small);
    }

    #[test]
    fn built_ico_is_modern() {
        let d = decode(&png_bytes(&solid(20, 20)), "image/png", "x.png").unwrap();
        let bytes = build_ico(&d, &Adjust::default()).unwrap();
        assert!(is_modern_ico(&bytes));
        let dir = ico::IconDir::read(Cursor::new(&bytes)).unwrap();
        let sizes: Vec<u32> = dir.entries().iter().map(|e| e.width()).collect();
        assert_eq!(sizes, ICO_SIZES.to_vec());
        assert!(dir.entries().iter().all(|e| e.is_png()));
        assert!(!is_modern_ico(&ico_of(&[solid(32, 32)])));
        // Opaque icons must stay RGBA. RGB PNG frames make Windows reject the .ico.
        for e in dir.entries() {
            let png = e.data();
            assert_eq!(png[25], 6, "PNG color type must be RGBA");
        }
    }

    #[test]
    fn nearest_upscale_keeps_hard_edges() {
        let mut img = RgbaImage::from_pixel(16, 16, Rgba([0, 0, 0, 255]));
        img.put_pixel(0, 0, Rgba([255, 255, 255, 255]));
        let big = fit_square(&img, 256);
        assert_eq!(big.get_pixel(15, 15), &Rgba([255, 255, 255, 255]));
        assert_eq!(big.get_pixel(16, 16), &Rgba([0, 0, 0, 255]));
    }

    #[test]
    fn corner_logo_is_centered() {
        let mut img = RgbaImage::new(64, 64);
        imageops::overlay(&mut img, &solid(16, 16), 0, 0);
        assert!(content_is_misplaced(&img));
        let d = decode(&png_bytes(&img), "", "x.png").unwrap();
        let frame = render_frame(&d, 32, &Adjust::default());
        let opaque = frame.pixels().filter(|p| p[3] > 200).count();
        assert!(opaque > 32 * 32 * 8 / 10, "corner logo should fill the frame, opaque={opaque}");
        assert_eq!(frame.get_pixel(16, 16)[3], 255);
        let mut centered = RgbaImage::new(64, 64);
        imageops::overlay(&mut centered, &solid(16, 16), 24, 24);
        assert!(!content_is_misplaced(&centered));
    }

    #[test]
    fn adjustments() {
        let mut img = RgbaImage::new(100, 100);
        imageops::overlay(&mut img, &solid(40, 40), 30, 30);
        let d = decode(&png_bytes(&img), "", "x.png").unwrap();
        let trimmed = render_frame(&d, 32, &Adjust { trim: true, ..Default::default() });
        assert_eq!(trimmed.get_pixel(0, 0)[3], 255);
        let rounded = render_frame(
            &d,
            64,
            &Adjust { background: Some("#ffffff".into()), radius: 25, ..Default::default() },
        );
        assert_eq!(rounded.get_pixel(0, 0)[3], 0);
        assert_eq!(rounded.get_pixel(32, 1)[3], 255);
    }

    #[test]
    fn phash_matches_resized_copy() {
        let mut img = RgbaImage::from_pixel(64, 64, Rgba([255, 255, 255, 255]));
        imageops::overlay(&mut img, &solid(20, 40), 5, 10);
        let a = perceptual_hash(&img);
        let b = perceptual_hash(&imageops::resize(&img, 200, 200, FilterType::Lanczos3));
        let c = perceptual_hash(&RgbaImage::from_pixel(64, 64, Rgba([0, 200, 0, 255])));
        assert!(a.dist(&b) <= 4);
        assert!(a.dist(&c) > 4);
    }
}
