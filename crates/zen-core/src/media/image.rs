//! Image downscale + data-URL encoding (Python `_encode_image` parity, with
//! the upscale bug fixed).
//!
//! Rules:
//! - `IMAGE_INTAKE_MAX_DIM == 0` or undecodable bytes -> original bytes/mime.
//! - already small enough on its longest side -> original bytes/mime, no
//!   re-encode (so small GIFs stay animated, like Python).
//! - otherwise downscale to `IMAGE_INTAKE_MAX_DIM` longest side (never
//!   upscale; the Python bridge did when a small image was >1.5 MB).
//! - alpha -> PNG; otherwise JPEG quality 85.
//! - no Pillow, no EXIF rotation (Pillow code here ignored it; parity kept).

use std::io::Cursor;

use base64::Engine;
use image::{DynamicImage, ExtendedColorType, ImageEncoder, ImageFormat};

fn passthrough(mime: &str, raw: &[u8]) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(raw);
    format!("data:{};base64,{}", mime, encoded)
}

fn encode_png(img: &DynamicImage) -> Option<Vec<u8>> {
    let mut buf: Vec<u8> = Vec::new();
    let mut cursor = Cursor::new(&mut buf);
    img.write_to(&mut cursor, ImageFormat::Png).ok()?;
    Some(buf)
}

fn encode_jpeg(img: &DynamicImage) -> Option<Vec<u8>> {
    let rgb = img.to_rgb8();
    let mut buf: Vec<u8> = Vec::new();
    {
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 85);
        encoder
            .write_image(
                rgb.as_raw(),
                rgb.width(),
                rgb.height(),
                ExtendedColorType::Rgb8,
            )
            .ok()?;
    }
    Some(buf)
}

/// Return a `data:<mime>;base64,<one line>` URL for the image.
pub fn encode_data_url(mime: &str, raw: &[u8], max_dim: u32, max_pixels: u64) -> String {
    if max_dim == 0 || raw.is_empty() {
        return passthrough(mime, raw);
    }
    let reader = match image::ImageReader::new(Cursor::new(raw)).with_guessed_format() {
        Ok(reader) => reader,
        Err(_) => return passthrough(mime, raw),
    };
    let (width, height) = match reader.into_dimensions() {
        Ok((w, h)) if w > 0 && h > 0 => (w, h),
        _ => return passthrough(mime, raw),
    };
    // Decompression-bomb guard before any full decode.
    if u64::from(width) * u64::from(height) > max_pixels.saturating_mul(2) {
        tracing::warn!(
            "[imgintake] image {}x{} exceeds pixel guard {} — passing through",
            width,
            height,
            max_pixels
        );
        return passthrough(mime, raw);
    }
    let longest = width.max(height);
    if longest <= max_dim {
        // Already small enough: keep original bytes (and animation/metadata).
        return passthrough(mime, raw);
    }

    let scale = f64::from(max_dim) / f64::from(longest);
    let new_w = ((f64::from(width) * scale).round() as u32).max(1);
    let new_h = ((f64::from(height) * scale).round() as u32).max(1);

    let img = match image::load_from_memory(raw) {
        Ok(img) => img,
        Err(_) => return passthrough(mime, raw),
    };
    let resized = img.resize_exact(new_w, new_h, image::imageops::FilterType::Lanczos3);

    let has_alpha = resized.color().has_alpha();
    if has_alpha {
        if let Some(png) = encode_png(&resized) {
            return passthrough("image/png", &png);
        }
    } else if let Some(jpeg) = encode_jpeg(&resized) {
        return passthrough("image/jpeg", &jpeg);
    }
    passthrough(mime, raw)
}

/// MIME from magic bytes (v3 improvement: never embed a non-image 200 body as
/// if it were a JPEG).
pub fn sniff_mime(raw: &[u8]) -> Option<&'static str> {
    match image::guess_format(raw).ok()? {
        ImageFormat::Png => Some("image/png"),
        ImageFormat::Jpeg => Some("image/jpeg"),
        ImageFormat::Gif => Some("image/gif"),
        ImageFormat::WebP => Some("image/webp"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_of(w: u32, h: u32, alpha: bool) -> Vec<u8> {
        let mut buf = Vec::new();
        if alpha {
            let img = image::RgbaImage::from_fn(w, h, |x, y| {
                image::Rgba([(x % 255) as u8, (y % 255) as u8, 77, 255])
            });
            let mut cursor = Cursor::new(&mut buf);
            DynamicImage::ImageRgba8(img)
                .write_to(&mut cursor, ImageFormat::Png)
                .unwrap();
        } else {
            let img = image::RgbImage::from_fn(w, h, |x, y| {
                image::Rgb([(x % 255) as u8, (y % 255) as u8, 77])
            });
            let mut cursor = Cursor::new(&mut buf);
            DynamicImage::ImageRgb8(img)
                .write_to(&mut cursor, ImageFormat::Png)
                .unwrap();
        }
        buf
    }

    fn decode_data_url(url: &str) -> (String, Vec<u8>) {
        let (meta, data) = url.split_once(',').unwrap();
        let mime = meta
            .trim_start_matches("data:")
            .trim_end_matches(";base64")
            .to_string();
        (
            mime,
            base64::engine::general_purpose::STANDARD
                .decode(data)
                .unwrap(),
        )
    }

    #[test]
    fn small_image_passes_through_byte_identically() {
        let raw = png_of(100, 100, false);
        let url = encode_data_url("image/png", &raw, 1568, 50_000_000);
        assert!(url.starts_with("data:image/png;base64,"));
        let (_, decoded) = decode_data_url(&url);
        assert_eq!(decoded, raw);
    }

    #[test]
    fn large_image_is_downscaled_not_upscaled() {
        let raw = png_of(3000, 1000, false);
        let url = encode_data_url("image/png", &raw, 1568, 50_000_000);
        let (mime, decoded) = decode_data_url(&url);
        assert_eq!(mime, "image/jpeg");
        let img = image::load_from_memory(&decoded).unwrap();
        assert_eq!(img.width(), 1568);
        assert_eq!(img.height(), 523);
        // (encoded size is not guaranteed smaller for flat synthetic images)
    }

    #[test]
    fn no_upscale_regression() {
        // A small-dimension image bigger than the old 1.5 MB passthrough cutoff
        // used to be UPSCALED to 1568px by Python; v3 must keep it untouched.
        let raw = png_of(1000, 1000, false);
        let url = encode_data_url("image/png", &raw, 1568, 50_000_000);
        let (_, decoded) = decode_data_url(&url);
        let img = image::load_from_memory(&decoded).unwrap();
        assert_eq!((img.width(), img.height()), (1000, 1000));
    }

    #[test]
    fn alpha_png_keeps_alpha() {
        let raw = png_of(2000, 1000, true);
        let url = encode_data_url("image/png", &raw, 1568, 50_000_000);
        let (mime, decoded) = decode_data_url(&url);
        assert_eq!(mime, "image/png");
        let img = image::load_from_memory(&decoded).unwrap();
        assert_eq!((img.width(), img.height()), (1568, 784));
        assert!(img.color().has_alpha());
    }

    #[test]
    fn undecodable_bytes_pass_through_with_declared_mime() {
        let url = encode_data_url("image/webp", b"not an image", 1568, 50_000_000);
        let (mime, decoded) = decode_data_url(&url);
        assert_eq!(mime, "image/webp");
        assert_eq!(decoded, b"not an image");
    }

    #[test]
    fn max_dim_zero_disables_resizing() {
        let raw = png_of(3000, 1000, false);
        let url = encode_data_url("image/png", &raw, 0, 50_000_000);
        let (_, decoded) = decode_data_url(&url);
        assert_eq!(decoded, raw);
    }

    #[test]
    fn pixel_bomb_passes_through_instead_of_decoding() {
        let raw = png_of(100, 100, false);
        // max_pixels tiny -> guard trips, raw passthrough (no decode).
        let url = encode_data_url("image/png", &raw, 1568, 10);
        let (_, decoded) = decode_data_url(&url);
        assert_eq!(decoded, raw);
    }

    #[test]
    fn sniff_mime_detects_supported_formats() {
        assert_eq!(sniff_mime(&png_of(2, 2, false)), Some("image/png"));
        assert_eq!(sniff_mime(b"hello"), None);
    }
}
