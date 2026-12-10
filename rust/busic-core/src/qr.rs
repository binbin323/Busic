use std::io::Cursor;

use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use qrcode::{Color, QrCode};

#[derive(Debug, Clone)]
pub struct QrImageData {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub png_bytes: Vec<u8>,
}

/// Generates a crisp, quiet-zone padded 768x768 QR code image + PNG bytes from a URL string.
pub fn generate_qr_image(content: &str) -> Result<QrImageData, String> {
    let code = QrCode::new(content.as_bytes()).map_err(|e| format!("QR encode error: {e}"))?;
    let modules = code.width() as u32;
    let canvas_size: u32 = 768;
    let max_qr: u32 = 640;
    let module_px = (max_qr / modules.max(1)).max(1);
    let qr_px = module_px * modules;
    let margin = (canvas_size.saturating_sub(qr_px)) / 2;

    let mut img = RgbaImage::from_pixel(canvas_size, canvas_size, Rgba([255, 255, 255, 255]));
    for y in 0..modules {
        for x in 0..modules {
            if code[(x as usize, y as usize)] == Color::Dark {
                let px0 = margin + x * module_px;
                let py0 = margin + y * module_px;
                for dy in 0..module_px {
                    for dx in 0..module_px {
                        let px = px0 + dx;
                        let py = py0 + dy;
                        if px < canvas_size && py < canvas_size {
                            img.put_pixel(px, py, Rgba([16, 16, 20, 255]));
                        }
                    }
                }
            }
        }
    }

    encode_rgba_to_qr_data(img)
}

/// Normalizes a server-provided QR image (QQ / WeChat PNG/JPG) onto a 768x768 crisp white canvas.
pub fn normalize_remote_qr_image(raw_bytes: &[u8]) -> Result<QrImageData, String> {
    let decoded = image::load_from_memory(raw_bytes)
        .map_err(|e| format!("Decode QR image failed: {e}"))?
        .to_rgba8();
    let sw = decoded.width().max(1);
    let sh = decoded.height().max(1);
    let longest = sw.max(sh);
    let target_w;
    let target_h;
    if longest <= 640 {
        let scale = (640 / longest).max(1);
        target_w = sw * scale;
        target_h = sh * scale;
    } else {
        target_w = sw * 640 / longest;
        target_h = sh * 640 / longest;
    }

    let resized = image::imageops::resize(
        &decoded,
        target_w.max(1),
        target_h.max(1),
        image::imageops::FilterType::Nearest,
    );
    let canvas_size: u32 = 768;
    let mut canvas = RgbaImage::from_pixel(canvas_size, canvas_size, Rgba([255, 255, 255, 255]));
    let left = (canvas_size.saturating_sub(resized.width())) / 2;
    let top = (canvas_size.saturating_sub(resized.height())) / 2;
    image::imageops::overlay(&mut canvas, &resized, left as i64, top as i64);
    encode_rgba_to_qr_data(canvas)
}

fn encode_rgba_to_qr_data(img: RgbaImage) -> Result<QrImageData, String> {
    let width = img.width();
    let height = img.height();
    let rgba = img.as_raw().clone();
    let mut png_bytes = Vec::new();
    DynamicImage::ImageRgba8(img)
        .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
        .map_err(|e| format!("PNG encode failed: {e}"))?;
    Ok(QrImageData {
        width,
        height,
        rgba,
        png_bytes,
    })
}
