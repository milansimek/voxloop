//! Native multi-monitor desktop screenshot capture (Linux GNOME/KDE/Hyprland/Sway/XFCE
//! Wayland & X11, Windows 10/11, macOS) plus headless-testable PNG/DIB/base64 helpers.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// Standard PNG MIME type.
pub const PNG_MIME: &str = "image/png";

/// 8-byte PNG file signature (`\x89PNG\r\n\x1a\n`).
pub const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Maximum pixel dimension accepted when decoding untrusted DIB headers.
const MAX_CAPTURE_DIMENSION: u32 = 32_768;

/// Screenshot capture mode requested by the desktop UI or voice action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenshotMode {
    ActiveWindow,
    /// Capture strictly the currently focused window; never silently fall back to
    /// current monitor (`-m`) or full desktop (`-f`) captures.
    StrictActiveWindow,
    CurrentMonitor,
    FullDesktop,
    Region,
    Clipboard,
}

impl ScreenshotMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ActiveWindow => "active_window",
            Self::StrictActiveWindow => "strict_active_window",
            Self::CurrentMonitor => "current_monitor",
            Self::FullDesktop => "full_desktop",
            Self::Region => "region",
            Self::Clipboard => "clipboard",
        }
    }
}

impl fmt::Display for ScreenshotMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ScreenshotMode {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "active_window" => Ok(Self::ActiveWindow),
            "strict_active_window" => Ok(Self::StrictActiveWindow),
            "current_monitor" => Ok(Self::CurrentMonitor),
            "full_desktop" => Ok(Self::FullDesktop),
            "region" => Ok(Self::Region),
            "clipboard" => Ok(Self::Clipboard),
            other => Err(format!(
                "invalid screenshot mode '{other}' (expected active_window, strict_active_window, current_monitor, full_desktop, region, or clipboard)"
            )),
        }
    }
}

/// Captured PNG image payload with parsed dimensions and mode metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapturedScreenshot {
    pub png_bytes: Vec<u8>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub mime: String,
    pub mode: ScreenshotMode,
}

/// Capture a desktop screenshot using native OS APIs/tools.
///
/// This function performs blocking OS I/O (and may wait for interactive region selection),
/// so callers in async/UI runtimes should run it on a blocking worker thread.
pub fn capture_screenshot(mode: ScreenshotMode) -> Result<CapturedScreenshot, String> {
    platform::capture_screenshot(mode)
}

/// Capture a specific mapped X11 window by hex window ID (`0x...`) using ImageMagick `import`
/// without focusing or raising the target window.
///
/// Always fails on Wayland and non-Linux platforms.
pub fn capture_x11_window_by_id(window_id: &str) -> Result<CapturedScreenshot, String> {
    platform::capture_x11_window_by_id(window_id)
}

/// Capture an explicit X11 monitor rectangle `(x, y, width, height)` using ImageMagick
/// `import -window root -crop WxH+X+Y +repage`, independent of mouse pointer position and
/// without changing window focus.
///
/// Always fails on Wayland and non-Linux platforms.
pub fn capture_x11_monitor_region(
    x: i32,
    y: i32,
    width: u32,
    height: u32,
) -> Result<CapturedScreenshot, String> {
    platform::capture_x11_monitor_region(x, y, width, height)
}

/// Capture an explicit Wayland output by connector name (`grim -o <output_name>`), independent
/// of mouse pointer position (for wlroots compositors when KWin ScreenShot2 is unavailable).
///
/// Always fails outside Linux Wayland sessions.
pub fn capture_grim_output(output_name: &str) -> Result<CapturedScreenshot, String> {
    platform::capture_grim_output(output_name)
}

#[inline]
fn unpremultiply_u8(c: u8, a: u8) -> u8 {
    if a == 0 {
        0
    } else if a == 255 {
        c
    } else {
        ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8
    }
}

#[inline]
fn scale_10bit_to_u8(c10: u32) -> u8 {
    ((c10 * 255 + 511) / 1023).min(255) as u8
}

#[inline]
fn unpremultiply_10bit_a2_to_u8(c10: u32, a2: u32) -> u8 {
    if a2 == 0 {
        0
    } else if a2 == 3 {
        scale_10bit_to_u8(c10)
    } else {
        let denom = a2 * 1023;
        ((c10 * 3 * 255 + denom / 2) / denom).min(255) as u8
    }
}

/// Decode raw pixel bytes produced by KDE KWin `org.kde.KWin.ScreenShot2` (`QImage::constBits()`)
/// into tightly-packed 8-bit RGBA (`width * height * 4` bytes).
///
/// Supports Qt 6 `QImage::Format` values:
/// - `4`: `Format_RGB32` (little-endian `[B, G, R, _]`)
/// - `5`: `Format_ARGB32` (little-endian `[B, G, R, A]`)
/// - `6`: `Format_ARGB32_Premultiplied`
/// - `13`: `Format_RGB888` (`[R, G, B]`)
/// - `16`: `Format_RGBX8888` (`[R, G, B, _]`)
/// - `17`: `Format_RGBA8888` (`[R, G, B, A]`)
/// - `18`: `Format_RGBA8888_Premultiplied`
/// - `24`: `Format_BGR30` (32-bit LE packed `x2 B10 G10 R10`)
/// - `25`: `Format_A2BGR30_Premultiplied`
/// - `26`: `Format_RGB30` (32-bit LE packed `x2 R10 G10 B10`)
/// - `27`: `Format_A2RGB30_Premultiplied`
pub fn decode_qimage_raw_to_rgba(
    raw: &[u8],
    width: u32,
    height: u32,
    stride: u32,
    qt_format: u32,
) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err(format!(
            "invalid QImage dimensions ({width}x{height}): must be non-zero"
        ));
    }
    if width > MAX_CAPTURE_DIMENSION || height > MAX_CAPTURE_DIMENSION {
        return Err(format!(
            "QImage dimensions exceed supported limit ({width}x{height})"
        ));
    }

    let bpp: usize = match qt_format {
        13 => 3,
        4 | 5 | 6 | 16 | 17 | 18 | 24 | 25 | 26 | 27 => 4,
        other => return Err(format!("unsupported Qt QImage::Format ({other})")),
    };

    let w = width as usize;
    let h = height as usize;
    let stride_usize = stride as usize;
    let min_stride = w
        .checked_mul(bpp)
        .ok_or_else(|| "QImage row stride overflow".to_string())?;
    if stride_usize < min_stride {
        return Err(format!(
            "invalid QImage stride ({stride_usize} < minimum {min_stride} for width {width} at {bpp} Bpp)"
        ));
    }
    let needed = stride_usize
        .checked_mul(h)
        .ok_or_else(|| "QImage buffer size overflow".to_string())?;
    if raw.len() < needed {
        return Err(format!(
            "truncated QImage raw buffer: expected at least {needed} bytes ({height} rows * stride {stride}), got {}",
            raw.len()
        ));
    }

    let out_len = w
        .checked_mul(h)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "RGBA output buffer size overflow".to_string())?;
    let mut out = vec![0u8; out_len];

    for y in 0..h {
        let src_row = &raw[y * stride_usize..y * stride_usize + min_stride];
        let dst_row = &mut out[y * w * 4..(y + 1) * w * 4];

        match qt_format {
            // Format_RGB32: LE [B, G, R, _] -> [R, G, B, 255]
            4 => {
                for x in 0..w {
                    let s = x * 4;
                    let d = x * 4;
                    dst_row[d] = src_row[s + 2];
                    dst_row[d + 1] = src_row[s + 1];
                    dst_row[d + 2] = src_row[s];
                    dst_row[d + 3] = 255;
                }
            }
            // Format_ARGB32: LE [B, G, R, A] -> [R, G, B, A]
            5 => {
                for x in 0..w {
                    let s = x * 4;
                    let d = x * 4;
                    dst_row[d] = src_row[s + 2];
                    dst_row[d + 1] = src_row[s + 1];
                    dst_row[d + 2] = src_row[s];
                    dst_row[d + 3] = src_row[s + 3];
                }
            }
            // Format_ARGB32_Premultiplied: LE [B, G, R, A] -> unpremultiplied [R, G, B, A]
            6 => {
                for x in 0..w {
                    let s = x * 4;
                    let d = x * 4;
                    let a = src_row[s + 3];
                    dst_row[d] = unpremultiply_u8(src_row[s + 2], a);
                    dst_row[d + 1] = unpremultiply_u8(src_row[s + 1], a);
                    dst_row[d + 2] = unpremultiply_u8(src_row[s], a);
                    dst_row[d + 3] = a;
                }
            }
            // Format_RGB888: [R, G, B] -> [R, G, B, 255]
            13 => {
                for x in 0..w {
                    let s = x * 3;
                    let d = x * 4;
                    dst_row[d] = src_row[s];
                    dst_row[d + 1] = src_row[s + 1];
                    dst_row[d + 2] = src_row[s + 2];
                    dst_row[d + 3] = 255;
                }
            }
            // Format_RGBX8888: [R, G, B, _] -> [R, G, B, 255]
            16 => {
                for x in 0..w {
                    let s = x * 4;
                    let d = x * 4;
                    dst_row[d] = src_row[s];
                    dst_row[d + 1] = src_row[s + 1];
                    dst_row[d + 2] = src_row[s + 2];
                    dst_row[d + 3] = 255;
                }
            }
            // Format_RGBA8888: [R, G, B, A]
            17 => {
                dst_row.copy_from_slice(src_row);
            }
            // Format_RGBA8888_Premultiplied: unpremultiply [R, G, B, A]
            18 => {
                for x in 0..w {
                    let s = x * 4;
                    let d = x * 4;
                    let a = src_row[s + 3];
                    dst_row[d] = unpremultiply_u8(src_row[s], a);
                    dst_row[d + 1] = unpremultiply_u8(src_row[s + 1], a);
                    dst_row[d + 2] = unpremultiply_u8(src_row[s + 2], a);
                    dst_row[d + 3] = a;
                }
            }
            // Format_BGR30: 32-bit LE packed x2 B10 G10 R10
            24 => {
                for x in 0..w {
                    let s = x * 4;
                    let d = x * 4;
                    let px = u32::from_le_bytes([
                        src_row[s],
                        src_row[s + 1],
                        src_row[s + 2],
                        src_row[s + 3],
                    ]);
                    dst_row[d] = scale_10bit_to_u8(px & 0x3FF);
                    dst_row[d + 1] = scale_10bit_to_u8((px >> 10) & 0x3FF);
                    dst_row[d + 2] = scale_10bit_to_u8((px >> 20) & 0x3FF);
                    dst_row[d + 3] = 255;
                }
            }
            // Format_A2BGR30_Premultiplied: 32-bit LE packed A2 B10 G10 R10
            25 => {
                for x in 0..w {
                    let s = x * 4;
                    let d = x * 4;
                    let px = u32::from_le_bytes([
                        src_row[s],
                        src_row[s + 1],
                        src_row[s + 2],
                        src_row[s + 3],
                    ]);
                    let a2 = (px >> 30) & 0x3;
                    dst_row[d] = unpremultiply_10bit_a2_to_u8(px & 0x3FF, a2);
                    dst_row[d + 1] = unpremultiply_10bit_a2_to_u8((px >> 10) & 0x3FF, a2);
                    dst_row[d + 2] = unpremultiply_10bit_a2_to_u8((px >> 20) & 0x3FF, a2);
                    dst_row[d + 3] = (a2 * 85) as u8;
                }
            }
            // Format_RGB30: 32-bit LE packed x2 R10 G10 B10
            26 => {
                for x in 0..w {
                    let s = x * 4;
                    let d = x * 4;
                    let px = u32::from_le_bytes([
                        src_row[s],
                        src_row[s + 1],
                        src_row[s + 2],
                        src_row[s + 3],
                    ]);
                    dst_row[d] = scale_10bit_to_u8((px >> 20) & 0x3FF);
                    dst_row[d + 1] = scale_10bit_to_u8((px >> 10) & 0x3FF);
                    dst_row[d + 2] = scale_10bit_to_u8(px & 0x3FF);
                    dst_row[d + 3] = 255;
                }
            }
            // Format_A2RGB30_Premultiplied: 32-bit LE packed A2 R10 G10 B10
            27 => {
                for x in 0..w {
                    let s = x * 4;
                    let d = x * 4;
                    let px = u32::from_le_bytes([
                        src_row[s],
                        src_row[s + 1],
                        src_row[s + 2],
                        src_row[s + 3],
                    ]);
                    let a2 = (px >> 30) & 0x3;
                    dst_row[d] = unpremultiply_10bit_a2_to_u8((px >> 20) & 0x3FF, a2);
                    dst_row[d + 1] = unpremultiply_10bit_a2_to_u8((px >> 10) & 0x3FF, a2);
                    dst_row[d + 2] = unpremultiply_10bit_a2_to_u8(px & 0x3FF, a2);
                    dst_row[d + 3] = (a2 * 85) as u8;
                }
            }
            _ => unreachable!("validated above"),
        }
    }

    Ok(out)
}

/// Returns `true` when `bytes` begins with the 8-byte PNG signature.
pub fn is_png(bytes: &[u8]) -> bool {
    bytes.len() >= PNG_SIGNATURE.len() && bytes[..PNG_SIGNATURE.len()] == PNG_SIGNATURE
}

/// Parse `(width, height)` from a PNG buffer's IHDR chunk (`bytes[16..24]`).
pub fn parse_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || !is_png(bytes) {
        return None;
    }
    let ihdr_len = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    if ihdr_len != 13 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if width == 0 || height == 0 {
        return None;
    }
    Some((width, height))
}

/// Trim trailing padding bytes after the PNG `IEND` chunk (common in Win32 `GlobalSize` allocations).
pub fn trim_png_after_iend(bytes: &[u8]) -> &[u8] {
    if !is_png(bytes) {
        return bytes;
    }
    let mut pos = PNG_SIGNATURE.len();
    while pos + 12 <= bytes.len() {
        let len =
            u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
                as usize;
        let chunk_type = &bytes[pos + 4..pos + 8];
        let Some(next_pos) = pos
            .checked_add(12)
            .and_then(|base| base.checked_add(len))
        else {
            break;
        };
        if next_pos > bytes.len() {
            break;
        }
        if chunk_type == b"IEND" {
            return &bytes[..next_pos];
        }
        pos = next_pos;
    }
    bytes
}

/// Encode tightly-packed 8-bit RGBA pixels into a PNG byte buffer.
pub fn encode_rgba_to_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err("cannot encode PNG with zero width or height".to_string());
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "image dimensions overflow buffer size".to_string())?;
    if rgba.len() != expected {
        return Err(format!(
            "RGBA buffer length mismatch: expected {expected} bytes for {width}x{height}, got {}",
            rgba.len()
        ));
    }

    let mut out = Vec::with_capacity((expected / 4).max(1024));
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("failed to write PNG header: {e}"))?;
        writer
            .write_image_data(rgba)
            .map_err(|e| format!("failed to write PNG pixel data: {e}"))?;
    }
    Ok(out)
}

/// Convert 32-bit BGRA pixel bytes into RGBA pixel bytes.
///
/// When `force_opaque_alpha` is `true`, every pixel's alpha channel is forced to `255`
/// (necessary for Win32 screen `BitBlt` buffers whose unused alpha byte is often `0`).
pub fn bgra_to_rgba(bgra: &[u8], force_opaque_alpha: bool) -> Vec<u8> {
    let (pixels, _) = bgra.as_chunks::<4>();
    let mut rgba = Vec::with_capacity(pixels.len() * 4);
    for px in pixels {
        rgba.push(px[2]);
        rgba.push(px[1]);
        rgba.push(px[0]);
        rgba.push(if force_opaque_alpha { 255 } else { px[3] });
    }
    rgba
}

/// Crop a sub-rectangle from a tightly-packed RGBA buffer.
pub fn crop_rgba(
    rgba: &[u8],
    src_w: u32,
    src_h: u32,
    x: u32,
    y: u32,
    crop_w: u32,
    crop_h: u32,
) -> Option<Vec<u8>> {
    if crop_w == 0 || crop_h == 0 {
        return None;
    }
    let end_x = x.checked_add(crop_w)?;
    let end_y = y.checked_add(crop_h)?;
    if end_x > src_w || end_y > src_h {
        return None;
    }
    let expected = (src_w as usize)
        .checked_mul(src_h as usize)?
        .checked_mul(4)?;
    if rgba.len() != expected {
        return None;
    }
    let src_stride = (src_w as usize) * 4;
    let dst_stride = (crop_w as usize) * 4;
    let mut out = Vec::with_capacity(dst_stride.checked_mul(crop_h as usize)?);
    for row in 0..(crop_h as usize) {
        let start = ((y as usize) + row) * src_stride + (x as usize) * 4;
        out.extend_from_slice(&rgba[start..start + dst_stride]);
    }
    Some(out)
}

/// Returns `true` when an RGBA buffer is empty or every pixel has `R == 0 && G == 0 && B == 0`.
pub fn is_all_black_rgba(rgba: &[u8]) -> bool {
    let (pixels, _) = rgba.as_chunks::<4>();
    if pixels.is_empty() {
        return true;
    }
    pixels.iter().all(|px| px[0] == 0 && px[1] == 0 && px[2] == 0)
}

/// Extract a normalized 8-bit channel value from a 32-bit masked pixel (`BI_BITFIELDS`).
fn extract_masked_channel(pixel: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let shifted_mask = mask >> shift;
    let raw = (pixel & mask) >> shift;
    if shifted_mask == 0xFF {
        raw as u8
    } else if shifted_mask == 0 {
        0
    } else {
        ((u64::from(raw) * 255 + u64::from(shifted_mask) / 2) / u64::from(shifted_mask)) as u8
    }
}

/// Convert a Windows `CF_DIB` / `CF_DIBV5` buffer (`BITMAPINFOHEADER` + pixel bits) to RGBA8888.
///
/// Supports 24bpp and 32bpp bitmaps, bottom-up (`biHeight > 0`) and top-down (`biHeight < 0`),
/// and both `BI_RGB` (`0`) and `BI_BITFIELDS` (`3`) layouts.
pub fn dib_to_rgba(dib: &[u8]) -> Result<(Vec<u8>, u32, u32), String> {
    const BI_RGB: u32 = 0;
    const BI_BITFIELDS: u32 = 3;

    if dib.len() < 40 {
        return Err("clipboard DIB data is truncated (header smaller than 40 bytes)".to_string());
    }

    let bi_size = u32::from_le_bytes([dib[0], dib[1], dib[2], dib[3]]) as usize;
    if bi_size < 40 || bi_size > dib.len() {
        return Err(format!("invalid DIB header size ({bi_size})"));
    }

    let bi_width = i32::from_le_bytes([dib[4], dib[5], dib[6], dib[7]]);
    let bi_height = i32::from_le_bytes([dib[8], dib[9], dib[10], dib[11]]);
    let bi_bit_count = u16::from_le_bytes([dib[14], dib[15]]);
    let bi_compression = u32::from_le_bytes([dib[16], dib[17], dib[18], dib[19]]);
    let bi_clr_used = u32::from_le_bytes([dib[32], dib[33], dib[34], dib[35]]) as usize;

    if bi_width <= 0 || bi_height == 0 {
        return Err(format!(
            "invalid DIB dimensions ({bi_width}x{bi_height})"
        ));
    }

    let width = bi_width as u32;
    let height = bi_height.unsigned_abs();
    let bottom_up = bi_height > 0;

    if width > MAX_CAPTURE_DIMENSION || height > MAX_CAPTURE_DIMENSION {
        return Err(format!(
            "DIB dimensions exceed supported limit ({width}x{height})"
        ));
    }

    if !matches!(bi_bit_count, 24 | 32) {
        return Err(format!(
            "unsupported clipboard DIB bit depth ({bi_bit_count}bpp; expected 24 or 32)"
        ));
    }

    let (r_mask, g_mask, b_mask, a_mask, masks_after_header) = match bi_compression {
        BI_RGB => (0x00FF_0000u32, 0x0000_FF00u32, 0x0000_00FFu32, 0xFF00_0000u32, 0usize),
        BI_BITFIELDS => {
            if bi_bit_count != 32 {
                return Err("BI_BITFIELDS DIB is only supported for 32bpp bitmaps".to_string());
            }
            if bi_size == 40 {
                if dib.len() < 52 {
                    return Err("truncated BI_BITFIELDS channel masks".to_string());
                }
                let r = u32::from_le_bytes([dib[40], dib[41], dib[42], dib[43]]);
                let g = u32::from_le_bytes([dib[44], dib[45], dib[46], dib[47]]);
                let b = u32::from_le_bytes([dib[48], dib[49], dib[50], dib[51]]);
                (r, g, b, 0, 12)
            } else if bi_size >= 52 {
                let r = u32::from_le_bytes([dib[40], dib[41], dib[42], dib[43]]);
                let g = u32::from_le_bytes([dib[44], dib[45], dib[46], dib[47]]);
                let b = u32::from_le_bytes([dib[48], dib[49], dib[50], dib[51]]);
                let a = if bi_size >= 56 {
                    u32::from_le_bytes([dib[52], dib[53], dib[54], dib[55]])
                } else {
                    0
                };
                (r, g, b, a, 0)
            } else {
                return Err(format!(
                    "unsupported BI_BITFIELDS DIB header size ({bi_size})"
                ));
            }
        }
        other => {
            return Err(format!(
                "unsupported clipboard DIB compression format ({other})"
            ));
        }
    };

    let row_bits = (width as usize)
        .checked_mul(bi_bit_count as usize)
        .ok_or_else(|| "DIB row stride overflow".to_string())?;
    let src_stride = row_bits
        .checked_add(31)
        .map(|bits| (bits / 32) * 4)
        .ok_or_else(|| "DIB row stride overflow".to_string())?;
    let pixel_bytes_needed = src_stride
        .checked_mul(height as usize)
        .ok_or_else(|| "DIB pixel buffer size overflow".to_string())?;

    let base_offset = bi_size
        .checked_add(masks_after_header)
        .ok_or_else(|| "DIB offset overflow".to_string())?;
    let palette_bytes = bi_clr_used.saturating_mul(4);
    let pixel_offset = if base_offset
        .checked_add(palette_bytes)
        .and_then(|off| off.checked_add(pixel_bytes_needed))
        .is_some_and(|end| end <= dib.len())
    {
        base_offset + palette_bytes
    } else if base_offset
        .checked_add(pixel_bytes_needed)
        .is_some_and(|end| end <= dib.len())
    {
        base_offset
    } else {
        return Err("clipboard DIB pixel data is truncated".to_string());
    };

    let dst_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "RGBA buffer size overflow".to_string())?;
    let mut rgba = vec![0u8; dst_len];
    let mut any_non_zero_alpha = false;

    for dst_y in 0..(height as usize) {
        let src_y = if bottom_up {
            (height as usize) - 1 - dst_y
        } else {
            dst_y
        };
        let src_row_start = pixel_offset + src_y * src_stride;
        let dst_row_start = dst_y * (width as usize) * 4;

        if bi_bit_count == 24 {
            for x in 0..(width as usize) {
                let s = src_row_start + x * 3;
                let d = dst_row_start + x * 4;
                rgba[d] = dib[s + 2];
                rgba[d + 1] = dib[s + 1];
                rgba[d + 2] = dib[s];
                rgba[d + 3] = 255;
            }
            any_non_zero_alpha = true;
        } else if bi_compression == BI_RGB {
            for x in 0..(width as usize) {
                let s = src_row_start + x * 4;
                let d = dst_row_start + x * 4;
                let a = dib[s + 3];
                if a != 0 {
                    any_non_zero_alpha = true;
                }
                rgba[d] = dib[s + 2];
                rgba[d + 1] = dib[s + 1];
                rgba[d + 2] = dib[s];
                rgba[d + 3] = a;
            }
        } else {
            for x in 0..(width as usize) {
                let s = src_row_start + x * 4;
                let d = dst_row_start + x * 4;
                let px = u32::from_le_bytes([dib[s], dib[s + 1], dib[s + 2], dib[s + 3]]);
                let a = if a_mask != 0 {
                    extract_masked_channel(px, a_mask)
                } else {
                    255
                };
                if a != 0 {
                    any_non_zero_alpha = true;
                }
                rgba[d] = extract_masked_channel(px, r_mask);
                rgba[d + 1] = extract_masked_channel(px, g_mask);
                rgba[d + 2] = extract_masked_channel(px, b_mask);
                rgba[d + 3] = a;
            }
        }
    }

    // Many Windows GDI sources leave the 4th byte of 32bpp DIBs zeroed (unused padding).
    if !any_non_zero_alpha {
        for px in rgba.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
    }

    Ok((rgba, width, height))
}

/// Encode raw bytes using standard RFC 4648 base64 with `=` padding.
pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    if input.is_empty() {
        return String::new();
    }

    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let (chunks, remainder) = input.as_chunks::<3>();
    for chunk in chunks {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        out.push(TABLE[(n & 0x3F) as usize] as char);
    }

    match remainder {
        [a] => {
            let n = u32::from(*a) << 16;
            out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
            out.push('=');
            out.push('=');
        }
        [a, b] => {
            let n = (u32::from(*a) << 16) | (u32::from(*b) << 8);
            out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
            out.push('=');
        }
        _ => {}
    }

    out
}

/// Linux screenshot capture backends ordered by desktop environment and display server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxScreenshotTool {
    Spectacle,
    GnomeScreenshot,
    GnomeShellDbus,
    XdgDesktopPortal,
    Grim,
    Xfce4Screenshooter,
    Import,
    Scrot,
}

/// Return the ordered list of Linux screenshot capture backends to attempt for the given
/// `$XDG_CURRENT_DESKTOP` value and session type (`is_wayland`).
pub fn linux_capture_tool_order(
    xdg_current_desktop: Option<&str>,
    is_wayland: bool,
) -> Vec<LinuxScreenshotTool> {
    use LinuxScreenshotTool::*;

    let tokens: Vec<String> = xdg_current_desktop
        .unwrap_or("")
        .split([':', ';'])
        .map(|part| part.trim().to_ascii_lowercase())
        .filter(|part| !part.is_empty())
        .collect();

    let is_kde = tokens.iter().any(|t| t == "kde" || t == "plasma" || t.contains("kde"));
    let is_gnome = tokens.iter().any(|t| t == "gnome" || t.contains("gnome"));
    let is_wlroots = tokens.iter().any(|t| {
        matches!(
            t.as_str(),
            "hyprland" | "sway" | "river" | "wayfire" | "labwc" | "niri" | "wlroots"
        )
    });
    let is_xfce = tokens.iter().any(|t| t == "xfce" || t == "xfce4" || t.contains("xfce"));

    if is_kde {
        if is_wayland {
            vec![
                Spectacle,
                XdgDesktopPortal,
                Grim,
                GnomeScreenshot,
                Xfce4Screenshooter,
            ]
        } else {
            vec![
                Spectacle,
                GnomeScreenshot,
                Xfce4Screenshooter,
                Import,
                Scrot,
                XdgDesktopPortal,
                Grim,
            ]
        }
    } else if is_gnome {
        if is_wayland {
            vec![
                GnomeScreenshot,
                GnomeShellDbus,
                XdgDesktopPortal,
                Grim,
                Xfce4Screenshooter,
                Spectacle,
            ]
        } else {
            vec![
                GnomeScreenshot,
                GnomeShellDbus,
                Xfce4Screenshooter,
                Import,
                Scrot,
                XdgDesktopPortal,
                Spectacle,
                Grim,
            ]
        }
    } else if is_wlroots {
        vec![
            Grim,
            XdgDesktopPortal,
            Spectacle,
            GnomeScreenshot,
            Xfce4Screenshooter,
        ]
    } else if is_xfce {
        if is_wayland {
            vec![
                Xfce4Screenshooter,
                XdgDesktopPortal,
                Grim,
                Spectacle,
                GnomeScreenshot,
            ]
        } else {
            vec![
                Xfce4Screenshooter,
                Import,
                Scrot,
                GnomeScreenshot,
                Spectacle,
                XdgDesktopPortal,
                Grim,
            ]
        }
    } else if is_wayland {
        vec![
            Spectacle,
            GnomeScreenshot,
            Grim,
            XdgDesktopPortal,
            Xfce4Screenshooter,
        ]
    } else {
        vec![
            Spectacle,
            GnomeScreenshot,
            Xfce4Screenshooter,
            Import,
            Scrot,
            XdgDesktopPortal,
            Grim,
        ]
    }
}

/// Ordered `spectacle` capture mode flags to try for each `ScreenshotMode`.
///
/// On KDE Plasma 6 Wayland, `-a` (active window) can fail right after hiding VoxLoop when
/// KWin has no focused toplevel, and `-m` (current monitor) can fail if output focus is
/// transiently unavailable. Falling back `-a` -> `-m` -> `-f` (and `-m` -> `-f`) recovers
/// reliably while keeping `-r` strictly interactive so Escape cancels cleanly.
#[cfg(any(target_os = "linux", test))]
fn spectacle_flag_sequence(mode: ScreenshotMode) -> &'static [&'static str] {
    match mode {
        ScreenshotMode::ActiveWindow => &["-a", "-m", "-f"],
        ScreenshotMode::StrictActiveWindow => &["-a"],
        ScreenshotMode::CurrentMonitor => &["-m", "-f"],
        ScreenshotMode::FullDesktop => &["-f"],
        ScreenshotMode::Region => &["-r"],
        ScreenshotMode::Clipboard => &[],
    }
}

/// Detect when KDE `spectacle -a` accidentally captured the full multi-monitor `plasmashell`
/// desktop canvas (e.g., `8160×4229` when the tray panel or desktop had focus) instead of a
/// single application window. When `-a` exceeds single-display bounds and `-m` produces a
/// strictly smaller capture, prefer `-m` (active monitor).
#[cfg(any(target_os = "linux", test))]
fn is_suspicious_multimonitor_active_capture(width: Option<u32>, height: Option<u32>) -> bool {
    match (width, height) {
        (Some(w), Some(h)) => w > 4096 || h > 2560,
        _ => false,
    }
}

#[cfg(any(target_os = "linux", test))]
fn should_prefer_single_monitor_over_active(
    active_dims: Option<(u32, u32)>,
    monitor_dims: Option<(u32, u32)>,
) -> bool {
    match (active_dims, monitor_dims) {
        (Some((aw, ah)), Some((mw, mh))) => {
            let active_area = u64::from(aw) * u64::from(ah);
            let monitor_area = u64::from(mw) * u64::from(mh);
            monitor_area > 0 && monitor_area < active_area
        }
        _ => false,
    }
}

/// Parse an X11 window ID from `xprop -root _NET_ACTIVE_WINDOW` output.
#[cfg(any(target_os = "linux", test))]
fn parse_xprop_active_window_id(stdout: &str) -> Option<String> {
    let token = stdout
        .split('#')
        .nth(1)?
        .split(|c: char| c.is_whitespace() || c == ',')
        .find(|s| !s.is_empty())?;
    let hex = token.strip_prefix("0x").or_else(|| token.strip_prefix("0X"))?;
    let val = u64::from_str_radix(hex, 16).ok()?;
    if val == 0 {
        return None;
    }
    Some(format!("0x{val:x}"))
}

/// Parse a `grim -g` geometry string (`"X,Y WxH"`) from `hyprctl activewindow -j` JSON output.
#[cfg(any(target_os = "linux", test))]
fn parse_hyprctl_activewindow_geometry(stdout: &str) -> Option<String> {
    let val: serde_json::Value = serde_json::from_str(stdout).ok()?;
    let at = val.get("at")?.as_array()?;
    let size = val.get("size")?.as_array()?;
    if at.len() < 2 || size.len() < 2 {
        return None;
    }
    let x = at[0].as_i64()?;
    let y = at[1].as_i64()?;
    let w = size[0].as_i64()?;
    let h = size[1].as_i64()?;
    if w <= 0 || h <= 0 {
        return None;
    }
    Some(format!("{x},{y} {w}x{h}"))
}

/// Parse the focused output name from `hyprctl monitors -j` JSON output.
#[cfg(any(target_os = "linux", test))]
fn parse_hyprctl_focused_monitor(stdout: &str) -> Option<String> {
    let arr = serde_json::from_str::<serde_json::Value>(stdout).ok()?;
    for mon in arr.as_array()? {
        if mon.get("focused").and_then(|v| v.as_bool()) == Some(true)
            && let Some(name) = mon.get("name").and_then(|v| v.as_str())
            && !name.is_empty()
        {
            return Some(name.to_string());
        }
    }
    None
}

/// Parse a `grim -g` geometry string (`"X,Y WxH"`) for the focused window in `swaymsg -t get_tree`.
#[cfg(any(target_os = "linux", test))]
fn parse_sway_focused_window_geometry(stdout: &str) -> Option<String> {
    fn find_focused(node: &serde_json::Value) -> Option<String> {
        if node.get("focused").and_then(|v| v.as_bool()) == Some(true)
            && let Some(rect) = node.get("rect")
            && let (Some(x), Some(y), Some(w), Some(h)) = (
                rect.get("x").and_then(|v| v.as_i64()),
                rect.get("y").and_then(|v| v.as_i64()),
                rect.get("width").and_then(|v| v.as_i64()),
                rect.get("height").and_then(|v| v.as_i64()),
            )
            && w > 0
            && h > 0
        {
            return Some(format!("{x},{y} {w}x{h}"));
        }
        for key in ["nodes", "floating_nodes"] {
            if let Some(children) = node.get(key).and_then(|v| v.as_array()) {
                for child in children {
                    if let Some(geom) = find_focused(child) {
                        return Some(geom);
                    }
                }
            }
        }
        None
    }

    let root: serde_json::Value = serde_json::from_str(stdout).ok()?;
    find_focused(&root)
}

/// Parse `(x, y, width, height)` from `gdbus call ... org.gnome.Shell.Screenshot.SelectArea`.
#[cfg(any(target_os = "linux", test))]
fn parse_gdbus_area_tuple(stdout: &str) -> Option<(i32, i32, i32, i32)> {
    let trimmed = stdout.trim();
    let inner = trimmed.strip_prefix('(')?.strip_suffix(')')?;
    let mut parts = inner.split(',').map(|p| p.trim().parse::<i32>().ok());
    let x = parts.next()??;
    let y = parts.next()??;
    let w = parts.next()??;
    let h = parts.next()??;
    if parts.next().is_some() || w <= 0 || h <= 0 {
        return None;
    }
    Some((x, y, w, h))
}

/// Decode a `file://` URI (as returned by `org.freedesktop.portal.Screenshot`) into a local path.
#[cfg(any(target_os = "linux", test))]
fn decode_file_uri(uri: &str) -> Option<String> {
    let trimmed = uri.trim();
    let rest = trimmed
        .strip_prefix("file://localhost")
        .or_else(|| trimmed.strip_prefix("file://"))?;
    if !rest.starts_with('/') {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

fn build_captured_screenshot(
    png_bytes: Vec<u8>,
    mode: ScreenshotMode,
) -> Result<CapturedScreenshot, String> {
    if !is_png(&png_bytes) {
        return Err("captured screenshot data is not a valid PNG".to_string());
    }
    let dims = parse_png_dimensions(&png_bytes);
    Ok(CapturedScreenshot {
        png_bytes,
        width: dims.map(|(w, _)| w),
        height: dims.map(|(_, h)| h),
        mime: PNG_MIME.to_string(),
        mode,
    })
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod temp_file {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    pub struct TempPngFile {
        path: PathBuf,
    }

    impl TempPngFile {
        pub fn new() -> Self {
            let pid = std::process::id();
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("voxloop-shot-{pid}-{nanos}-{seq}.png"));
            let _ = std::fs::remove_file(&path);
            Self { path }
        }

        pub fn path(&self) -> &Path {
            &self.path
        }

        pub fn read_non_empty(&self) -> Option<Vec<u8>> {
            let bytes = std::fs::read(&self.path).ok()?;
            if bytes.is_empty() {
                None
            } else {
                Some(bytes)
            }
        }
    }

    impl Drop for TempPngFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::temp_file::TempPngFile;
    use super::{
        CapturedScreenshot, LinuxScreenshotTool, ScreenshotMode, build_captured_screenshot,
        decode_file_uri, is_png, is_suspicious_multimonitor_active_capture,
        linux_capture_tool_order, parse_gdbus_area_tuple, parse_hyprctl_activewindow_geometry,
        parse_hyprctl_focused_monitor, parse_sway_focused_window_geometry,
        parse_xprop_active_window_id, should_prefer_single_monitor_over_active,
        spectacle_flag_sequence,
    };
    use std::io::ErrorKind;
    use std::process::{Command, Output, Stdio};

    enum ToolRun {
        NotFound,
        Ran(Output),
        Failed(String),
    }

    enum ToolAttempt {
        Captured(CapturedScreenshot),
        Unavailable,
        Cancelled,
        Failed(String),
    }

    fn run_command(bin: &str, args: &[&str]) -> ToolRun {
        match Command::new(bin)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
        {
            Ok(out) => ToolRun::Ran(out),
            Err(err) if err.kind() == ErrorKind::NotFound => ToolRun::NotFound,
            Err(err) => ToolRun::Failed(format!("failed to run {bin}: {err}")),
        }
    }

    fn command_exists(bin: &str) -> bool {
        Command::new(bin)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok()
    }

    fn is_wayland_session() -> bool {
        if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
            return true;
        }
        std::env::var("XDG_SESSION_TYPE")
            .map(|v| v.eq_ignore_ascii_case("wayland"))
            .unwrap_or(false)
    }

    fn format_stderr(bin: &str, output: &Output) -> String {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if stderr.is_empty() {
            format!("{bin} exited with status {}", output.status)
        } else {
            format!("{bin} failed: {stderr}")
        }
    }

    fn query_x11_active_window_id() -> Option<String> {
        if let ToolRun::Ran(out) = run_command("xdotool", &["getactivewindow"])
            && out.status.success()
        {
            let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !id.is_empty() && id != "0" {
                return Some(id);
            }
        }
        if let ToolRun::Ran(out) = run_command("xprop", &["-root", "_NET_ACTIVE_WINDOW"])
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            if let Some(id) = parse_xprop_active_window_id(&text) {
                return Some(id);
            }
        }
        None
    }

    fn query_wlroots_active_window_geometry() -> Option<String> {
        if let ToolRun::Ran(out) = run_command("hyprctl", &["activewindow", "-j"])
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            if let Some(geom) = parse_hyprctl_activewindow_geometry(&text) {
                return Some(geom);
            }
        }
        if let ToolRun::Ran(out) = run_command("swaymsg", &["-t", "get_tree"])
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            if let Some(geom) = parse_sway_focused_window_geometry(&text) {
                return Some(geom);
            }
        }
        None
    }

    fn query_hyprland_focused_monitor() -> Option<String> {
        if let ToolRun::Ran(out) = run_command("hyprctl", &["monitors", "-j"])
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            if let Some(name) = parse_hyprctl_focused_monitor(&text) {
                return Some(name);
            }
        }
        None
    }

    fn finalize_temp_capture(
        bin: &str,
        tmp: &TempPngFile,
        out: &Output,
        mode: ScreenshotMode,
        treat_missing_region_as_cancel: bool,
    ) -> ToolAttempt {
        if let Some(bytes) = tmp.read_non_empty()
            && is_png(&bytes)
        {
            return match build_captured_screenshot(bytes, mode) {
                Ok(shot) => ToolAttempt::Captured(shot),
                Err(err) => ToolAttempt::Failed(err),
            };
        }
        if mode == ScreenshotMode::Region && treat_missing_region_as_cancel {
            return ToolAttempt::Cancelled;
        }
        if !out.status.success() {
            return ToolAttempt::Failed(format_stderr(bin, out));
        }
        ToolAttempt::Failed(format!("{bin} exited without producing a screenshot"))
    }

    fn capture_with_spectacle(mode: ScreenshotMode) -> ToolAttempt {
        let flags = spectacle_flag_sequence(mode);
        if flags.is_empty() {
            return ToolAttempt::Unavailable;
        }

        let mut last_error: Option<String> = None;
        for (attempt_idx, &flag) in flags.iter().enumerate() {
            if attempt_idx > 0 {
                // Spectacle is a single-instance KDE D-Bus app; wait briefly for the prior
                // background invocation to release `org.kde.Spectacle` before trying fallback
                // flags (`-a` -> `-m` -> `-f`), otherwise `-m` can transiently fail and drop
                // through to `-f` (full multi-monitor canvas).
                std::thread::sleep(std::time::Duration::from_millis(160));
            }
            let tmp = TempPngFile::new();
            let Some(path_str) = tmp.path().to_str() else {
                return ToolAttempt::Failed(
                    "temporary screenshot path is not valid UTF-8".to_string(),
                );
            };

            // Always pass `-i` (`--new-instance`) so an already-open Spectacle GUI window
            // (e.g. an unsaved screenshot) does not hijack the single-instance D-Bus call.
            match run_command("spectacle", &["-i", "-b", "-n", flag, "-o", path_str]) {
                ToolRun::NotFound => return ToolAttempt::Unavailable,
                ToolRun::Failed(err) => {
                    last_error = Some(err);
                }
                ToolRun::Ran(out) => {
                    match finalize_temp_capture("spectacle", &tmp, &out, mode, true) {
                        ToolAttempt::Captured(shot) => {
                            if mode == ScreenshotMode::ActiveWindow
                                && flag == "-a"
                                && is_suspicious_multimonitor_active_capture(
                                    shot.width,
                                    shot.height,
                                )
                            {
                                // Wait briefly for `spectacle -a`'s D-Bus teardown, then try
                                // `-m` (current monitor under cursor) up to twice so KDE
                                // `plasmashell` focus never leaks a full 4-monitor canvas.
                                for settle_ms in [160u64, 280u64] {
                                    std::thread::sleep(std::time::Duration::from_millis(settle_ms));
                                    let mon_tmp = TempPngFile::new();
                                    let Some(mon_path) = mon_tmp.path().to_str() else {
                                        break;
                                    };
                                    if let ToolRun::Ran(mon_out) =
                                        run_command("spectacle", &["-i", "-b", "-n", "-m", "-o", mon_path])
                                        && let ToolAttempt::Captured(mon_shot) = finalize_temp_capture(
                                            "spectacle",
                                            &mon_tmp,
                                            &mon_out,
                                            ScreenshotMode::CurrentMonitor,
                                            false,
                                        )
                                        && should_prefer_single_monitor_over_active(
                                            shot.width.zip(shot.height),
                                            mon_shot.width.zip(mon_shot.height),
                                        )
                                    {
                                        return ToolAttempt::Captured(mon_shot);
                                    }
                                }
                            }
                            return ToolAttempt::Captured(shot);
                        }
                        ToolAttempt::Cancelled => return ToolAttempt::Cancelled,
                        ToolAttempt::Unavailable => return ToolAttempt::Unavailable,
                        ToolAttempt::Failed(err) => {
                            last_error = Some(err);
                        }
                    }
                }
            }
        }

        ToolAttempt::Failed(
            last_error.unwrap_or_else(|| "spectacle failed to capture screenshot".to_string()),
        )
    }

    fn capture_with_gnome_screenshot(mode: ScreenshotMode) -> ToolAttempt {
        let tmp = TempPngFile::new();
        let Some(path_str) = tmp.path().to_str() else {
            return ToolAttempt::Failed("temporary screenshot path is not valid UTF-8".to_string());
        };

        let run = match mode {
            ScreenshotMode::ActiveWindow | ScreenshotMode::StrictActiveWindow => {
                run_command("gnome-screenshot", &["-w", "-f", path_str])
            }
            ScreenshotMode::Region => run_command("gnome-screenshot", &["-a", "-f", path_str]),
            ScreenshotMode::CurrentMonitor | ScreenshotMode::FullDesktop => {
                run_command("gnome-screenshot", &["-f", path_str])
            }
            ScreenshotMode::Clipboard => return ToolAttempt::Unavailable,
        };

        match run {
            ToolRun::NotFound => ToolAttempt::Unavailable,
            ToolRun::Failed(err) => ToolAttempt::Failed(err),
            ToolRun::Ran(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                let stderr_lower = stderr.to_ascii_lowercase();
                let looks_like_backend_error = !out.status.success()
                    && (stderr_lower.contains("unable to")
                        || stderr_lower.contains("cannot")
                        || stderr_lower.contains("not supported")
                        || stderr_lower.contains("accessdenied")
                        || stderr_lower.contains("serviceunknown"));
                finalize_temp_capture(
                    "gnome-screenshot",
                    &tmp,
                    &out,
                    mode,
                    !looks_like_backend_error,
                )
            }
        }
    }

    fn capture_with_gnome_shell_dbus(mode: ScreenshotMode) -> ToolAttempt {
        let tmp = TempPngFile::new();
        let Some(path_str) = tmp.path().to_str() else {
            return ToolAttempt::Failed("temporary screenshot path is not valid UTF-8".to_string());
        };

        let base_args = [
            "call",
            "--session",
            "--dest",
            "org.gnome.Shell.Screenshot",
            "--object-path",
            "/org/gnome/Shell/Screenshot",
            "--method",
        ];

        let run = match mode {
            ScreenshotMode::ActiveWindow | ScreenshotMode::StrictActiveWindow => {
                let mut args = base_args.to_vec();
                args.extend_from_slice(&[
                    "org.gnome.Shell.Screenshot.ScreenshotWindow",
                    "true",
                    "false",
                    "false",
                    path_str,
                ]);
                run_command("gdbus", &args)
            }
            ScreenshotMode::CurrentMonitor | ScreenshotMode::FullDesktop => {
                let mut args = base_args.to_vec();
                args.extend_from_slice(&[
                    "org.gnome.Shell.Screenshot.Screenshot",
                    "false",
                    "false",
                    path_str,
                ]);
                run_command("gdbus", &args)
            }
            ScreenshotMode::Region => {
                let mut select_args = base_args.to_vec();
                select_args.push("org.gnome.Shell.Screenshot.SelectArea");
                let (x, y, w, h) = match run_command("gdbus", &select_args) {
                    ToolRun::NotFound => return ToolAttempt::Unavailable,
                    ToolRun::Failed(err) => return ToolAttempt::Failed(err),
                    ToolRun::Ran(out) => {
                        if !out.status.success() {
                            let stderr = String::from_utf8_lossy(&out.stderr).to_ascii_lowercase();
                            if stderr.contains("cancel") {
                                return ToolAttempt::Cancelled;
                            }
                            return ToolAttempt::Failed(format_stderr("gdbus", &out));
                        }
                        let stdout = String::from_utf8_lossy(&out.stdout);
                        let Some(coords) = parse_gdbus_area_tuple(&stdout) else {
                            return ToolAttempt::Cancelled;
                        };
                        coords
                    }
                };
                let (xs, ys, ws, hs) = (x.to_string(), y.to_string(), w.to_string(), h.to_string());
                let mut area_args = base_args.to_vec();
                area_args.extend_from_slice(&[
                    "org.gnome.Shell.Screenshot.ScreenshotArea",
                    &xs,
                    &ys,
                    &ws,
                    &hs,
                    "false",
                    path_str,
                ]);
                run_command("gdbus", &area_args)
            }
            ScreenshotMode::Clipboard => return ToolAttempt::Unavailable,
        };

        match run {
            ToolRun::NotFound => ToolAttempt::Unavailable,
            ToolRun::Failed(err) => ToolAttempt::Failed(err),
            ToolRun::Ran(out) => finalize_temp_capture("gdbus", &tmp, &out, mode, false),
        }
    }

    fn capture_with_xdg_portal(mode: ScreenshotMode) -> ToolAttempt {
        let interactive = match mode {
            ScreenshotMode::Region => "1",
            ScreenshotMode::ActiveWindow
            | ScreenshotMode::CurrentMonitor
            | ScreenshotMode::FullDesktop => "0",
            ScreenshotMode::StrictActiveWindow | ScreenshotMode::Clipboard => {
                return ToolAttempt::Unavailable;
            }
        };

        const PORTAL_SCRIPT: &str = r#"
import sys, uuid
try:
    from gi.repository import Gio, GLib
except Exception:
    sys.exit(125)

interactive = (sys.argv[1] == "1")
bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
sender = bus.get_unique_name()[1:].replace(".", "_")
token = "voxloop_" + uuid.uuid4().hex[:16]
handle_path = f"/org/freedesktop/portal/desktop/request/{sender}/{token}"
loop = GLib.MainLoop()
result = {"code": 2, "uri": ""}

def on_response(_conn, _sender, _path, _iface, _signal, params):
    code, res = params.unpack()
    result["code"] = code
    result["uri"] = res.get("uri", "") if isinstance(res, dict) else ""
    loop.quit()

sub_id = bus.signal_subscribe(
    "org.freedesktop.portal.Desktop",
    "org.freedesktop.portal.Request",
    "Response",
    handle_path,
    None,
    Gio.DBusSignalFlags.NONE,
    on_response,
)

def on_timeout():
    result["code"] = 1
    loop.quit()
    return False

GLib.timeout_add_seconds(60, on_timeout)
try:
    opts = {
        "handle_token": GLib.Variant("s", token),
        "modal": GLib.Variant("b", True),
        "interactive": GLib.Variant("b", interactive),
    }
    bus.call_sync(
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Screenshot",
        "Screenshot",
        GLib.Variant("(sa{sv})", ("", opts)),
        GLib.VariantType("(o)"),
        Gio.DBusCallFlags.NONE,
        10000,
        None,
    )
    loop.run()
finally:
    bus.signal_unsubscribe(sub_id)

if result["code"] == 0 and result["uri"]:
    print(result["uri"])
    sys.exit(0)
elif result["code"] == 1:
    sys.exit(126)
else:
    sys.exit(1)
"#;

        match run_command("python3", &["-c", PORTAL_SCRIPT, interactive]) {
            ToolRun::NotFound => ToolAttempt::Unavailable,
            ToolRun::Failed(err) => ToolAttempt::Failed(err),
            ToolRun::Ran(out) => match out.status.code() {
                Some(125) => ToolAttempt::Unavailable,
                Some(126) => ToolAttempt::Cancelled,
                Some(0) => {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    let Some(path) = decode_file_uri(&stdout) else {
                        return ToolAttempt::Failed(
                            "xdg-desktop-portal returned an invalid screenshot URI".to_string(),
                        );
                    };
                    match std::fs::read(&path) {
                        Ok(bytes) if is_png(&bytes) => {
                            match build_captured_screenshot(bytes, mode) {
                                Ok(shot) => ToolAttempt::Captured(shot),
                                Err(err) => ToolAttempt::Failed(err),
                            }
                        }
                        Ok(_) => ToolAttempt::Failed(
                            "xdg-desktop-portal screenshot file is not a valid PNG".to_string(),
                        ),
                        Err(err) => ToolAttempt::Failed(format!(
                            "failed to read xdg-desktop-portal screenshot: {err}"
                        )),
                    }
                }
                _ => ToolAttempt::Failed(format_stderr("xdg-desktop-portal", &out)),
            },
        }
    }

    fn capture_with_grim(mode: ScreenshotMode) -> ToolAttempt {
        let tmp = TempPngFile::new();
        let Some(path_str) = tmp.path().to_str() else {
            return ToolAttempt::Failed("temporary screenshot path is not valid UTF-8".to_string());
        };

        let run = match mode {
            ScreenshotMode::Region => match run_command("slurp", &[]) {
                ToolRun::NotFound => return ToolAttempt::Unavailable,
                ToolRun::Failed(err) => return ToolAttempt::Failed(err),
                ToolRun::Ran(out) => {
                    if !out.status.success() {
                        return ToolAttempt::Cancelled;
                    }
                    let geom = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if geom.is_empty() {
                        return ToolAttempt::Cancelled;
                    }
                    run_command("grim", &["-g", &geom, path_str])
                }
            },
            ScreenshotMode::ActiveWindow => match query_wlroots_active_window_geometry() {
                Some(geom) => run_command("grim", &["-g", &geom, path_str]),
                None => run_command("grim", &[path_str]),
            },
            ScreenshotMode::StrictActiveWindow => match query_wlroots_active_window_geometry() {
                Some(geom) => run_command("grim", &["-g", &geom, path_str]),
                None => {
                    return ToolAttempt::Failed(
                        "cannot determine active window geometry on wlroots".to_string(),
                    );
                }
            },
            ScreenshotMode::CurrentMonitor => match query_hyprland_focused_monitor() {
                Some(output_name) => run_command("grim", &["-o", &output_name, path_str]),
                None => run_command("grim", &[path_str]),
            },
            ScreenshotMode::FullDesktop => run_command("grim", &[path_str]),
            ScreenshotMode::Clipboard => return ToolAttempt::Unavailable,
        };

        match run {
            ToolRun::NotFound => ToolAttempt::Unavailable,
            ToolRun::Failed(err) => ToolAttempt::Failed(err),
            ToolRun::Ran(out) => finalize_temp_capture("grim", &tmp, &out, mode, false),
        }
    }

    fn capture_with_xfce4_screenshooter(mode: ScreenshotMode) -> ToolAttempt {
        let flag = match mode {
            ScreenshotMode::ActiveWindow | ScreenshotMode::StrictActiveWindow => "-w",
            ScreenshotMode::Region => "-r",
            ScreenshotMode::CurrentMonitor | ScreenshotMode::FullDesktop => "-f",
            ScreenshotMode::Clipboard => return ToolAttempt::Unavailable,
        };
        let tmp = TempPngFile::new();
        let Some(path_str) = tmp.path().to_str() else {
            return ToolAttempt::Failed("temporary screenshot path is not valid UTF-8".to_string());
        };

        match run_command("xfce4-screenshooter", &[flag, "-s", path_str]) {
            ToolRun::NotFound => ToolAttempt::Unavailable,
            ToolRun::Failed(err) => ToolAttempt::Failed(err),
            ToolRun::Ran(out) => {
                finalize_temp_capture("xfce4-screenshooter", &tmp, &out, mode, true)
            }
        }
    }

    fn capture_with_import(mode: ScreenshotMode) -> ToolAttempt {
        let tmp = TempPngFile::new();
        let Some(path_str) = tmp.path().to_str() else {
            return ToolAttempt::Failed("temporary screenshot path is not valid UTF-8".to_string());
        };

        let run = match mode {
            ScreenshotMode::ActiveWindow => {
                let target = query_x11_active_window_id();
                run_command(
                    "import",
                    &["-window", target.as_deref().unwrap_or("root"), path_str],
                )
            }
            ScreenshotMode::StrictActiveWindow => {
                let Some(target) = query_x11_active_window_id() else {
                    return ToolAttempt::Failed(
                        "cannot determine active X11 window ID for strict capture".to_string(),
                    );
                };
                run_command("import", &["-window", &target, path_str])
            }
            ScreenshotMode::CurrentMonitor | ScreenshotMode::FullDesktop => {
                run_command("import", &["-window", "root", path_str])
            }
            ScreenshotMode::Region => run_command("import", &[path_str]),
            ScreenshotMode::Clipboard => return ToolAttempt::Unavailable,
        };

        match run {
            ToolRun::NotFound => ToolAttempt::Unavailable,
            ToolRun::Failed(err) => ToolAttempt::Failed(err),
            ToolRun::Ran(out) => finalize_temp_capture("import", &tmp, &out, mode, true),
        }
    }

    fn capture_with_scrot(mode: ScreenshotMode) -> ToolAttempt {
        let tmp = TempPngFile::new();
        let Some(path_str) = tmp.path().to_str() else {
            return ToolAttempt::Failed("temporary screenshot path is not valid UTF-8".to_string());
        };

        let run = match mode {
            ScreenshotMode::ActiveWindow | ScreenshotMode::StrictActiveWindow => {
                run_command("scrot", &["-u", path_str])
            }
            ScreenshotMode::CurrentMonitor | ScreenshotMode::FullDesktop => {
                run_command("scrot", &[path_str])
            }
            ScreenshotMode::Region => run_command("scrot", &["-s", path_str]),
            ScreenshotMode::Clipboard => return ToolAttempt::Unavailable,
        };

        match run {
            ToolRun::NotFound => ToolAttempt::Unavailable,
            ToolRun::Failed(err) => ToolAttempt::Failed(err),
            ToolRun::Ran(out) => finalize_temp_capture("scrot", &tmp, &out, mode, true),
        }
    }

    fn capture_screen_mode(mode: ScreenshotMode) -> Result<CapturedScreenshot, String> {
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").ok();
        let tools = linux_capture_tool_order(desktop.as_deref(), is_wayland_session());
        let mut errors: Vec<String> = Vec::new();

        for tool in tools {
            let attempt = match tool {
                LinuxScreenshotTool::Spectacle => capture_with_spectacle(mode),
                LinuxScreenshotTool::GnomeScreenshot => capture_with_gnome_screenshot(mode),
                LinuxScreenshotTool::GnomeShellDbus => capture_with_gnome_shell_dbus(mode),
                LinuxScreenshotTool::XdgDesktopPortal => capture_with_xdg_portal(mode),
                LinuxScreenshotTool::Grim => capture_with_grim(mode),
                LinuxScreenshotTool::Xfce4Screenshooter => capture_with_xfce4_screenshooter(mode),
                LinuxScreenshotTool::Import => capture_with_import(mode),
                LinuxScreenshotTool::Scrot => capture_with_scrot(mode),
            };
            match attempt {
                ToolAttempt::Captured(shot) => return Ok(shot),
                ToolAttempt::Cancelled => return Err("Screenshot cancelled".to_string()),
                ToolAttempt::Unavailable => {}
                ToolAttempt::Failed(err) => {
                    if !errors.contains(&err) {
                        errors.push(err);
                    }
                }
            }
        }

        if !errors.is_empty() {
            return Err(errors.join("; "));
        }

        if mode == ScreenshotMode::Region {
            Err(
                "No interactive region screenshot tool found (install spectacle, gnome-screenshot, slurp + grim, xfce4-screenshooter, scrot, or ImageMagick import)"
                    .to_string(),
            )
        } else {
            Err(
                "No screenshot tool found (install spectacle, gnome-screenshot, grim, xfce4-screenshooter, scrot, or ImageMagick import)"
                    .to_string(),
            )
        }
    }

    fn capture_clipboard() -> Result<CapturedScreenshot, String> {
        let mut any_tool_found = false;
        let commands: [(&str, &[&str]); 2] = if is_wayland_session() {
            [
                ("wl-paste", &["--no-newline", "--type", "image/png"]),
                ("xclip", &["-selection", "clipboard", "-t", "image/png", "-o"]),
            ]
        } else {
            [
                ("xclip", &["-selection", "clipboard", "-t", "image/png", "-o"]),
                ("wl-paste", &["--no-newline", "--type", "image/png"]),
            ]
        };

        for (bin, args) in commands {
            match run_command(bin, args) {
                ToolRun::NotFound => {}
                ToolRun::Failed(err) => return Err(err),
                ToolRun::Ran(out) => {
                    any_tool_found = true;
                    if out.status.success() && is_png(&out.stdout) {
                        return build_captured_screenshot(out.stdout, ScreenshotMode::Clipboard);
                    }
                }
            }
        }

        if any_tool_found {
            Err("No image found on clipboard".to_string())
        } else if command_exists("xsel") {
            Err(
                "xsel only supports text clipboards; install wl-clipboard (Wayland) or xclip (X11) for image clipboard capture"
                    .to_string(),
            )
        } else {
            Err(
                "No clipboard image tool found (install wl-clipboard on Wayland or xclip on X11; note xsel does not support PNG images)"
                    .to_string(),
            )
        }
    }

    pub fn capture_screenshot(mode: ScreenshotMode) -> Result<CapturedScreenshot, String> {
        match mode {
            ScreenshotMode::ActiveWindow
            | ScreenshotMode::StrictActiveWindow
            | ScreenshotMode::CurrentMonitor
            | ScreenshotMode::FullDesktop
            | ScreenshotMode::Region => capture_screen_mode(mode),
            ScreenshotMode::Clipboard => capture_clipboard(),
        }
    }

    pub fn capture_x11_window_by_id(window_id: &str) -> Result<CapturedScreenshot, String> {
        if is_wayland_session() {
            return Err("X11 window-ID capture is unavailable on Wayland".to_string());
        }
        let norm_id = crate::window_control::normalize_x11_window_id(window_id)
            .ok_or_else(|| format!("invalid X11 window ID '{}'", window_id.trim()))?;
        let tmp = TempPngFile::new();
        let path_str = tmp
            .path()
            .to_str()
            .ok_or_else(|| "temporary screenshot path is not valid UTF-8".to_string())?;
        match run_command("import", &["-window", &norm_id, path_str]) {
            ToolRun::NotFound => Err("ImageMagick 'import' is not installed".to_string()),
            ToolRun::Failed(err) => Err(err),
            ToolRun::Ran(out) => {
                match finalize_temp_capture(
                    "import",
                    &tmp,
                    &out,
                    ScreenshotMode::StrictActiveWindow,
                    false,
                ) {
                    ToolAttempt::Captured(shot) => Ok(shot),
                    ToolAttempt::Failed(err) => Err(err),
                    ToolAttempt::Unavailable => {
                        Err("ImageMagick 'import' is unavailable".to_string())
                    }
                    ToolAttempt::Cancelled => Err("Screenshot cancelled".to_string()),
                }
            }
        }
    }

    pub fn capture_x11_monitor_region(
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    ) -> Result<CapturedScreenshot, String> {
        if is_wayland_session() {
            return Err("X11 monitor region capture is unavailable on Wayland".to_string());
        }
        if width == 0 || height == 0 {
            return Err(format!(
                "invalid X11 monitor capture geometry ({width}x{height})"
            ));
        }
        let crop_geom = format!("{width}x{height}{x:+}{y:+}");
        let tmp = TempPngFile::new();
        let path_str = tmp
            .path()
            .to_str()
            .ok_or_else(|| "temporary screenshot path is not valid UTF-8".to_string())?;
        match run_command(
            "import",
            &["-window", "root", "-crop", &crop_geom, "+repage", path_str],
        ) {
            ToolRun::NotFound => Err("ImageMagick 'import' is not installed".to_string()),
            ToolRun::Failed(err) => Err(err),
            ToolRun::Ran(out) => {
                match finalize_temp_capture(
                    "import",
                    &tmp,
                    &out,
                    ScreenshotMode::CurrentMonitor,
                    false,
                ) {
                    ToolAttempt::Captured(shot) => Ok(shot),
                    ToolAttempt::Failed(err) => Err(err),
                    ToolAttempt::Unavailable => {
                        Err("ImageMagick 'import' is unavailable".to_string())
                    }
                    ToolAttempt::Cancelled => Err("Screenshot cancelled".to_string()),
                }
            }
        }
    }

    pub fn capture_grim_output(output_name: &str) -> Result<CapturedScreenshot, String> {
        if !is_wayland_session() {
            return Err("grim output capture requires a Wayland session".to_string());
        }
        let trimmed = output_name.trim();
        if trimmed.is_empty() || trimmed.starts_with('-') {
            return Err(format!("invalid Wayland output name '{trimmed}'"));
        }
        let tmp = TempPngFile::new();
        let path_str = tmp
            .path()
            .to_str()
            .ok_or_else(|| "temporary screenshot path is not valid UTF-8".to_string())?;
        match run_command("grim", &["-o", trimmed, path_str]) {
            ToolRun::NotFound => Err("'grim' is not installed".to_string()),
            ToolRun::Failed(err) => Err(err),
            ToolRun::Ran(out) => {
                match finalize_temp_capture(
                    "grim",
                    &tmp,
                    &out,
                    ScreenshotMode::CurrentMonitor,
                    false,
                ) {
                    ToolAttempt::Captured(shot) => Ok(shot),
                    ToolAttempt::Failed(err) => Err(err),
                    ToolAttempt::Unavailable => Err("'grim' is unavailable".to_string()),
                    ToolAttempt::Cancelled => Err("Screenshot cancelled".to_string()),
                }
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::{
        CapturedScreenshot, ScreenshotMode, bgra_to_rgba, build_captured_screenshot, crop_rgba,
        dib_to_rgba, encode_rgba_to_png, is_all_black_rgba, is_png, trim_png_after_iend,
    };
    use std::ffi::{OsStr, c_void};
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use std::thread;
    use std::time::{Duration, Instant};

    const MONITOR_DEFAULTTONEAREST: u32 = 2;
    const DWMWA_EXTENDED_FRAME_BOUNDS: u32 = 9;
    const PW_RENDERFULLCONTENT: u32 = 2;
    const SRCCOPY: u32 = 0x00CC_0020;
    const CAPTUREBLT: u32 = 0x4000_0000;
    const DIB_RGB_COLORS: u32 = 0;
    const BI_RGB: u32 = 0;
    const CF_DIB: u32 = 8;
    const CF_DIBV5: u32 = 17;
    const SW_SHOWNORMAL: i32 = 1;
    const SM_XVIRTUALSCREEN: i32 = 76;
    const SM_YVIRTUALSCREEN: i32 = 77;
    const SM_CXVIRTUALSCREEN: i32 = 78;
    const SM_CYVIRTUALSCREEN: i32 = 79;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    impl Rect {
        fn width(self) -> i32 {
            self.right - self.left
        }

        fn height(self) -> i32 {
            self.bottom - self.top
        }
    }

    #[repr(C)]
    struct MonitorInfo {
        cb_size: u32,
        rc_monitor: Rect,
        rc_work: Rect,
        dw_flags: u32,
    }

    #[repr(C)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[repr(C)]
    struct BitmapInfo {
        bmi_header: BitmapInfoHeader,
        bmi_colors: [u32; 1],
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetForegroundWindow() -> *mut c_void;
        fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
        fn PrintWindow(hwnd: *mut c_void, hdc_blt: *mut c_void, n_flags: u32) -> i32;
        fn GetCursorPos(pt: *mut Point) -> i32;
        fn MonitorFromPoint(pt: Point, dw_flags: u32) -> *mut c_void;
        fn GetMonitorInfoW(hmonitor: *mut c_void, lpmi: *mut MonitorInfo) -> i32;
        fn GetDC(hwnd: *mut c_void) -> *mut c_void;
        fn ReleaseDC(hwnd: *mut c_void, hdc: *mut c_void) -> i32;
        fn OpenClipboard(hwnd_new_owner: *mut c_void) -> i32;
        fn CloseClipboard() -> i32;
        fn GetClipboardData(u_format: u32) -> *mut c_void;
        fn IsClipboardFormatAvailable(format: u32) -> i32;
        fn RegisterClipboardFormatW(lpsz_format: *const u16) -> u32;
        fn GetClipboardSequenceNumber() -> u32;
        fn GetSystemMetrics(n_index: i32) -> i32;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
        fn DeleteDC(hdc: *mut c_void) -> i32;
        fn SelectObject(hdc: *mut c_void, h: *mut c_void) -> *mut c_void;
        fn DeleteObject(ho: *mut c_void) -> i32;
        fn CreateDIBSection(
            hdc: *mut c_void,
            pbmi: *const BitmapInfo,
            usage: u32,
            ppv_bits: *mut *mut c_void,
            h_section: *mut c_void,
            offset: u32,
        ) -> *mut c_void;
        fn BitBlt(
            hdc: *mut c_void,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            hdc_src: *mut c_void,
            x1: i32,
            y1: i32,
            rop: u32,
        ) -> i32;
        fn GdiFlush() -> i32;
    }

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmGetWindowAttribute(
            hwnd: *mut c_void,
            dw_attribute: u32,
            pv_attribute: *mut c_void,
            cb_attribute: u32,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalLock(hmem: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(hmem: *mut c_void) -> i32;
        fn GlobalSize(hmem: *mut c_void) -> usize;
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: *mut c_void,
            lp_operation: *const u16,
            lp_file: *const u16,
            lp_parameters: *const u16,
            lp_directory: *const u16,
            n_show_cmd: i32,
        ) -> isize;
    }

    struct ScreenDc(*mut c_void);
    impl Drop for ScreenDc {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    ReleaseDC(ptr::null_mut(), self.0);
                }
            }
        }
    }

    struct MemDc(*mut c_void);
    impl Drop for MemDc {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    DeleteDC(self.0);
                }
            }
        }
    }

    struct DibSurface {
        mem_dc: MemDc,
        bitmap: *mut c_void,
        prev_obj: *mut c_void,
        bits: *mut u8,
        byte_len: usize,
    }

    impl DibSurface {
        fn new(screen_dc: *mut c_void, width: u32, height: u32) -> Result<Self, String> {
            let mem_dc = unsafe { CreateCompatibleDC(screen_dc) };
            if mem_dc.is_null() {
                return Err("CreateCompatibleDC failed".to_string());
            }
            let mem_dc = MemDc(mem_dc);

            let byte_len = (width as usize)
                .checked_mul(height as usize)
                .and_then(|px| px.checked_mul(4))
                .ok_or_else(|| "screenshot buffer size overflow".to_string())?;

            let bmi = BitmapInfo {
                bmi_header: BitmapInfoHeader {
                    bi_size: size_of::<BitmapInfoHeader>() as u32,
                    bi_width: width as i32,
                    bi_height: -(height as i32), // top-down DIB
                    bi_planes: 1,
                    bi_bit_count: 32,
                    bi_compression: BI_RGB,
                    bi_size_image: 0,
                    bi_x_pels_per_meter: 0,
                    bi_y_pels_per_meter: 0,
                    bi_clr_used: 0,
                    bi_clr_important: 0,
                },
                bmi_colors: [0],
            };

            let mut bits_ptr: *mut c_void = ptr::null_mut();
            let bitmap = unsafe {
                CreateDIBSection(
                    mem_dc.0,
                    &bmi,
                    DIB_RGB_COLORS,
                    &mut bits_ptr,
                    ptr::null_mut(),
                    0,
                )
            };
            if bitmap.is_null() || bits_ptr.is_null() {
                if !bitmap.is_null() {
                    unsafe {
                        DeleteObject(bitmap);
                    }
                }
                return Err("CreateDIBSection failed".to_string());
            }

            let prev_obj = unsafe { SelectObject(mem_dc.0, bitmap) };
            if prev_obj.is_null() {
                unsafe {
                    DeleteObject(bitmap);
                }
                return Err("SelectObject failed".to_string());
            }

            Ok(Self {
                mem_dc,
                bitmap,
                prev_obj,
                bits: bits_ptr as *mut u8,
                byte_len,
            })
        }

        fn copy_bgra_as_opaque_rgba(&self) -> Vec<u8> {
            unsafe {
                GdiFlush();
                let slice = std::slice::from_raw_parts(self.bits, self.byte_len);
                bgra_to_rgba(slice, true)
            }
        }
    }

    impl Drop for DibSurface {
        fn drop(&mut self) {
            unsafe {
                if !self.prev_obj.is_null() {
                    SelectObject(self.mem_dc.0, self.prev_obj);
                }
                if !self.bitmap.is_null() {
                    DeleteObject(self.bitmap);
                }
            }
        }
    }

    struct ClipboardGuard;
    impl ClipboardGuard {
        fn open() -> Result<Self, String> {
            for attempt in 0..5 {
                if unsafe { OpenClipboard(ptr::null_mut()) } != 0 {
                    return Ok(Self);
                }
                if attempt < 4 {
                    thread::sleep(Duration::from_millis(20));
                }
            }
            Err("failed to open Windows clipboard".to_string())
        }
    }

    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            unsafe {
                CloseClipboard();
            }
        }
    }

    fn to_wide_null(text: &str) -> Vec<u16> {
        OsStr::new(text)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn bitblt_screen_rect(rect: Rect) -> Result<(Vec<u8>, u32, u32), String> {
        let w = rect.width();
        let h = rect.height();
        if w <= 0 || h <= 0 {
            return Err(format!("invalid capture rectangle ({w}x{h})"));
        }
        let width = w as u32;
        let height = h as u32;

        let raw_dc = unsafe { GetDC(ptr::null_mut()) };
        if raw_dc.is_null() {
            return Err("GetDC(NULL) failed".to_string());
        }
        let screen_dc = ScreenDc(raw_dc);
        let surface = DibSurface::new(screen_dc.0, width, height)?;

        let ok = unsafe {
            BitBlt(
                surface.mem_dc.0,
                0,
                0,
                w,
                h,
                screen_dc.0,
                rect.left,
                rect.top,
                SRCCOPY | CAPTUREBLT,
            )
        };
        if ok == 0 {
            return Err("BitBlt screen capture failed".to_string());
        }

        Ok((surface.copy_bgra_as_opaque_rgba(), width, height))
    }

    fn capture_active_window() -> Result<CapturedScreenshot, String> {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.is_null() {
            return Err("No active foreground window found".to_string());
        }

        let mut win_rect = Rect::default();
        if unsafe { GetWindowRect(hwnd, &mut win_rect) } == 0 {
            return Err("GetWindowRect failed for active window".to_string());
        }

        let mut dwm_rect = Rect::default();
        let has_dwm_bounds = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&mut dwm_rect as *mut Rect).cast::<c_void>(),
                size_of::<Rect>() as u32,
            ) == 0
        } && dwm_rect.width() > 0
            && dwm_rect.height() > 0;

        let target_rect = if has_dwm_bounds { dwm_rect } else { win_rect };
        if target_rect.width() <= 0 || target_rect.height() <= 0 {
            return Err("Active window has zero size".to_string());
        }

        // First attempt PrintWindow into a DIB matching win_rect (PrintWindow's coordinate space),
        // then crop to DWM extended frame bounds to remove invisible Windows 10/11 shadow margins.
        let print_rgba = if win_rect.width() > 0 && win_rect.height() > 0 {
            let raw_dc = unsafe { GetDC(ptr::null_mut()) };
            if !raw_dc.is_null() {
                let screen_dc = ScreenDc(raw_dc);
                let win_w = win_rect.width() as u32;
                let win_h = win_rect.height() as u32;
                if let Ok(surface) = DibSurface::new(screen_dc.0, win_w, win_h) {
                    let rendered =
                        unsafe { PrintWindow(hwnd, surface.mem_dc.0, PW_RENDERFULLCONTENT) } != 0;
                    if rendered {
                        let full = surface.copy_bgra_as_opaque_rgba();
                        let cropped = if has_dwm_bounds
                            && dwm_rect.left >= win_rect.left
                            && dwm_rect.top >= win_rect.top
                            && dwm_rect.right <= win_rect.right
                            && dwm_rect.bottom <= win_rect.bottom
                        {
                            let ox = (dwm_rect.left - win_rect.left) as u32;
                            let oy = (dwm_rect.top - win_rect.top) as u32;
                            let cw = dwm_rect.width() as u32;
                            let ch = dwm_rect.height() as u32;
                            crop_rgba(&full, win_w, win_h, ox, oy, cw, ch)
                                .map(|buf| (buf, cw, ch))
                        } else {
                            Some((full, win_w, win_h))
                        };
                        cropped.filter(|(buf, _, _)| !is_all_black_rgba(buf))
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        let (rgba, width, height) = match print_rgba {
            Some(result) => result,
            None => bitblt_screen_rect(target_rect)?,
        };

        let png_bytes = encode_rgba_to_png(&rgba, width, height)?;
        build_captured_screenshot(png_bytes, ScreenshotMode::ActiveWindow)
    }

    fn capture_current_monitor() -> Result<CapturedScreenshot, String> {
        let mut cursor = Point::default();
        if unsafe { GetCursorPos(&mut cursor) } == 0 {
            return Err("GetCursorPos failed".to_string());
        }

        let hmon = unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) };
        if hmon.is_null() {
            return Err("MonitorFromPoint returned null".to_string());
        }

        let mut info = MonitorInfo {
            cb_size: size_of::<MonitorInfo>() as u32,
            rc_monitor: Rect::default(),
            rc_work: Rect::default(),
            dw_flags: 0,
        };
        if unsafe { GetMonitorInfoW(hmon, &mut info) } == 0 {
            return Err("GetMonitorInfoW failed".to_string());
        }

        let (rgba, width, height) = bitblt_screen_rect(info.rc_monitor)?;
        let png_bytes = encode_rgba_to_png(&rgba, width, height)?;
        build_captured_screenshot(png_bytes, ScreenshotMode::CurrentMonitor)
    }

    fn capture_full_desktop() -> Result<CapturedScreenshot, String> {
        let left = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let top = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        let height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
        let rect = Rect {
            left,
            top,
            right: left + width,
            bottom: top + height,
        };
        let (rgba, w, h) = bitblt_screen_rect(rect)?;
        let png_bytes = encode_rgba_to_png(&rgba, w, h)?;
        build_captured_screenshot(png_bytes, ScreenshotMode::FullDesktop)
    }

    fn read_clipboard_format_bytes(format: u32) -> Option<Vec<u8>> {
        if format == 0 || unsafe { IsClipboardFormatAvailable(format) } == 0 {
            return None;
        }
        let handle = unsafe { GetClipboardData(format) };
        if handle.is_null() {
            return None;
        }
        let size = unsafe { GlobalSize(handle) };
        if size == 0 {
            return None;
        }
        let ptr = unsafe { GlobalLock(handle) };
        if ptr.is_null() {
            return None;
        }
        let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, size) }.to_vec();
        unsafe {
            GlobalUnlock(handle);
        }
        Some(bytes)
    }

    fn capture_clipboard() -> Result<CapturedScreenshot, String> {
        enum RawClipboardImage {
            Png(Vec<u8>),
            Dib(Vec<u8>),
        }

        let png_format_name = to_wide_null("PNG");
        let png_format = unsafe { RegisterClipboardFormatW(png_format_name.as_ptr()) };

        let raw = {
            let _guard = ClipboardGuard::open()?;
            if let Some(png_raw) = read_clipboard_format_bytes(png_format) {
                let trimmed = trim_png_after_iend(&png_raw);
                if is_png(trimmed) {
                    Some(RawClipboardImage::Png(trimmed.to_vec()))
                } else {
                    None
                }
            } else {
                None
            }
            .or_else(|| read_clipboard_format_bytes(CF_DIBV5).map(RawClipboardImage::Dib))
            .or_else(|| read_clipboard_format_bytes(CF_DIB).map(RawClipboardImage::Dib))
        };

        let Some(raw) = raw else {
            return Err("No image found on clipboard".to_string());
        };

        let png_bytes = match raw {
            RawClipboardImage::Png(bytes) => bytes,
            RawClipboardImage::Dib(dib) => {
                let (rgba, width, height) = dib_to_rgba(&dib)?;
                encode_rgba_to_png(&rgba, width, height)?
            }
        };

        build_captured_screenshot(png_bytes, ScreenshotMode::Clipboard)
    }

    fn capture_region() -> Result<CapturedScreenshot, String> {
        let mut seq_before = unsafe { GetClipboardSequenceNumber() };

        let operation = to_wide_null("open");
        let target = to_wide_null("ms-screenclip:");
        let launched = unsafe {
            ShellExecuteW(
                ptr::null_mut(),
                operation.as_ptr(),
                target.as_ptr(),
                ptr::null(),
                ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if launched <= 32 {
            return Err(format!(
                "failed to launch Windows Snipping Tool via ms-screenclip: (code {launched})"
            ));
        }

        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            thread::sleep(Duration::from_millis(150));
            let seq_now = unsafe { GetClipboardSequenceNumber() };
            if seq_now != seq_before {
                // Allow Snipping Tool a brief moment to finish committing all clipboard formats.
                thread::sleep(Duration::from_millis(80));
                if let Ok(mut shot) = capture_clipboard() {
                    shot.mode = ScreenshotMode::Region;
                    return Ok(shot);
                }
                seq_before = unsafe { GetClipboardSequenceNumber() };
            }
        }

        Err("Screenshot cancelled".to_string())
    }

    pub fn capture_screenshot(mode: ScreenshotMode) -> Result<CapturedScreenshot, String> {
        match mode {
            ScreenshotMode::ActiveWindow | ScreenshotMode::StrictActiveWindow => {
                capture_active_window()
            }
            ScreenshotMode::CurrentMonitor => capture_current_monitor(),
            ScreenshotMode::FullDesktop => capture_full_desktop(),
            ScreenshotMode::Region => capture_region(),
            ScreenshotMode::Clipboard => capture_clipboard(),
        }
    }

    pub fn capture_x11_window_by_id(_window_id: &str) -> Result<CapturedScreenshot, String> {
        Err("X11 window-ID capture is only supported on Linux X11".to_string())
    }

    pub fn capture_x11_monitor_region(
        _x: i32,
        _y: i32,
        _width: u32,
        _height: u32,
    ) -> Result<CapturedScreenshot, String> {
        Err("X11 monitor region capture is only supported on Linux X11".to_string())
    }

    pub fn capture_grim_output(_output_name: &str) -> Result<CapturedScreenshot, String> {
        Err("grim output capture is only supported on Linux Wayland".to_string())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::temp_file::TempPngFile;
    use super::{CapturedScreenshot, ScreenshotMode, build_captured_screenshot, is_png};
    use std::process::{Command, Stdio};

    fn run_screencapture(args: &[&str]) -> Result<std::process::Output, String> {
        Command::new("screencapture")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("failed to execute screencapture: {e}"))
    }

    fn query_frontmost_window_id() -> Option<String> {
        let out = Command::new("osascript")
            .args([
                "-e",
                "tell application \"System Events\" to set frontApp to name of first application process whose frontmost is true",
                "-e",
                "tell application frontApp to id of front window",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if id.chars().all(|c| c.is_ascii_digit()) && !id.is_empty() {
            Some(id)
        } else {
            None
        }
    }

    fn capture_active_window() -> Result<CapturedScreenshot, String> {
        let tmp = TempPngFile::new();
        let path_str = tmp
            .path()
            .to_str()
            .ok_or_else(|| "temporary screenshot path is not valid UTF-8".to_string())?;

        if let Some(window_id) = query_frontmost_window_id() {
            let out = run_screencapture(&["-x", "-o", "-l", &window_id, path_str])?;
            if out.status.success()
                && let Some(bytes) = tmp.read_non_empty()
                && is_png(&bytes)
            {
                return build_captured_screenshot(bytes, ScreenshotMode::ActiveWindow);
            }
        }

        let out = run_screencapture(&["-x", path_str])?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(format!("screencapture failed: {stderr}"));
        }
        let bytes = tmp
            .read_non_empty()
            .ok_or_else(|| "screencapture exited without producing a screenshot".to_string())?;
        build_captured_screenshot(bytes, ScreenshotMode::ActiveWindow)
    }

    fn capture_current_monitor() -> Result<CapturedScreenshot, String> {
        let tmp = TempPngFile::new();
        let path_str = tmp
            .path()
            .to_str()
            .ok_or_else(|| "temporary screenshot path is not valid UTF-8".to_string())?;

        let out = run_screencapture(&["-x", "-m", path_str])?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(format!("screencapture failed: {stderr}"));
        }
        let bytes = tmp
            .read_non_empty()
            .ok_or_else(|| "screencapture exited without producing a screenshot".to_string())?;
        build_captured_screenshot(bytes, ScreenshotMode::CurrentMonitor)
    }

    fn capture_full_desktop() -> Result<CapturedScreenshot, String> {
        let tmp = TempPngFile::new();
        let path_str = tmp
            .path()
            .to_str()
            .ok_or_else(|| "temporary screenshot path is not valid UTF-8".to_string())?;

        let out = run_screencapture(&["-x", path_str])?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(format!("screencapture failed: {stderr}"));
        }
        let bytes = tmp
            .read_non_empty()
            .ok_or_else(|| "screencapture exited without producing a screenshot".to_string())?;
        build_captured_screenshot(bytes, ScreenshotMode::FullDesktop)
    }

    fn capture_region() -> Result<CapturedScreenshot, String> {
        let tmp = TempPngFile::new();
        let path_str = tmp
            .path()
            .to_str()
            .ok_or_else(|| "temporary screenshot path is not valid UTF-8".to_string())?;

        let _ = run_screencapture(&["-x", "-i", path_str])?;
        let Some(bytes) = tmp.read_non_empty() else {
            return Err("Screenshot cancelled".to_string());
        };
        build_captured_screenshot(bytes, ScreenshotMode::Region)
    }

    fn capture_clipboard() -> Result<CapturedScreenshot, String> {
        let tmp = TempPngFile::new();
        let path_str = tmp
            .path()
            .to_str()
            .ok_or_else(|| "temporary screenshot path is not valid UTF-8".to_string())?;

        let script = r#"on run argv
            set outPath to item 1 of argv
            set pngData to the clipboard as «class PNGf»
            set f to open for access POSIX file outPath with write permission
            try
                set eof f to 0
                write pngData to f
                close access f
            on error errMsg
                close access f
                error errMsg
            end try
        end run"#;

        let out = Command::new("osascript")
            .args(["-e", script, "--", path_str])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map_err(|e| format!("failed to read macOS clipboard via osascript: {e}"))?;

        if out.status.success()
            && let Some(bytes) = tmp.read_non_empty()
            && is_png(&bytes)
        {
            return build_captured_screenshot(bytes, ScreenshotMode::Clipboard);
        }

        Err("No image found on clipboard".to_string())
    }

    pub fn capture_screenshot(mode: ScreenshotMode) -> Result<CapturedScreenshot, String> {
        match mode {
            ScreenshotMode::ActiveWindow | ScreenshotMode::StrictActiveWindow => {
                capture_active_window()
            }
            ScreenshotMode::CurrentMonitor => capture_current_monitor(),
            ScreenshotMode::FullDesktop => capture_full_desktop(),
            ScreenshotMode::Region => capture_region(),
            ScreenshotMode::Clipboard => capture_clipboard(),
        }
    }

    pub fn capture_x11_window_by_id(_window_id: &str) -> Result<CapturedScreenshot, String> {
        Err("X11 window-ID capture is only supported on Linux X11".to_string())
    }

    pub fn capture_x11_monitor_region(
        _x: i32,
        _y: i32,
        _width: u32,
        _height: u32,
    ) -> Result<CapturedScreenshot, String> {
        Err("X11 monitor region capture is only supported on Linux X11".to_string())
    }

    pub fn capture_grim_output(_output_name: &str) -> Result<CapturedScreenshot, String> {
        Err("grim output capture is only supported on Linux Wayland".to_string())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
mod platform {
    use super::{CapturedScreenshot, ScreenshotMode};

    pub fn capture_screenshot(_mode: ScreenshotMode) -> Result<CapturedScreenshot, String> {
        Err("Desktop screenshot capture is not supported on this platform".to_string())
    }

    pub fn capture_x11_window_by_id(_window_id: &str) -> Result<CapturedScreenshot, String> {
        Err("X11 window-ID capture is only supported on Linux X11".to_string())
    }

    pub fn capture_x11_monitor_region(
        _x: i32,
        _y: i32,
        _width: u32,
        _height: u32,
    ) -> Result<CapturedScreenshot, String> {
        Err("X11 monitor region capture is only supported on Linux X11".to_string())
    }

    pub fn capture_grim_output(_output_name: &str) -> Result<CapturedScreenshot, String> {
        Err("grim output capture is only supported on Linux Wayland".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_screenshot_modes() {
        for (raw, expected) in [
            ("active_window", ScreenshotMode::ActiveWindow),
            ("  ACTIVE_WINDOW  ", ScreenshotMode::ActiveWindow),
            ("strict_active_window", ScreenshotMode::StrictActiveWindow),
            ("current_monitor", ScreenshotMode::CurrentMonitor),
            ("full_desktop", ScreenshotMode::FullDesktop),
            ("region", ScreenshotMode::Region),
            ("clipboard", ScreenshotMode::Clipboard),
        ] {
            let parsed = ScreenshotMode::from_str(raw).expect("valid mode");
            assert_eq!(parsed, expected);
            assert_eq!(
                ScreenshotMode::from_str(parsed.as_str()).unwrap(),
                expected
            );
            assert_eq!(parsed.to_string(), parsed.as_str());
        }

        for invalid in ["", "fullscreen", "window", "active-window"] {
            assert!(
                ScreenshotMode::from_str(invalid).is_err(),
                "expected mode {invalid:?} to be rejected"
            );
        }

        let json = serde_json::to_string(&ScreenshotMode::CurrentMonitor).unwrap();
        assert_eq!(json, "\"current_monitor\"");
        let roundtrip: ScreenshotMode = serde_json::from_str(&json).unwrap();
        assert_eq!(roundtrip, ScreenshotMode::CurrentMonitor);
    }

    #[test]
    fn encodes_png_and_parses_ihdr_dimensions() {
        // 3x2 RGBA image with distinct pixel values.
        let rgba: Vec<u8> = vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 10, 20, 30, 128, 40, 50, 60, 200, 70,
            80, 90, 255,
        ];
        let png = encode_rgba_to_png(&rgba, 3, 2).expect("PNG encode succeeds");
        assert!(is_png(&png));
        assert_eq!(parse_png_dimensions(&png), Some((3, 2)));

        // Trimming trailing padding preserves exact PNG bytes.
        let mut padded = png.clone();
        padded.extend_from_slice(&[0u8; 16]);
        assert_eq!(trim_png_after_iend(&padded), png.as_slice());

        // Invalid / truncated inputs return None.
        assert_eq!(parse_png_dimensions(&[]), None);
        assert_eq!(parse_png_dimensions(&png[..20]), None);
        assert_eq!(parse_png_dimensions(b"not a png image at all!!!!"), None);
    }

    #[test]
    fn converts_bottom_up_32bpp_and_24bpp_dib_to_rgba() {
        // 2x2 bottom-up 32bpp BI_RGB DIB with zero alpha bytes (typical GDI clipboard DIB).
        // Bottom row (y=1): Blue, Green
        // Top row (y=0):    Red,  White
        let mut dib32 = vec![0u8; 40];
        dib32[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib32[4..8].copy_from_slice(&2i32.to_le_bytes());
        dib32[8..12].copy_from_slice(&2i32.to_le_bytes()); // positive = bottom-up
        dib32[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib32[14..16].copy_from_slice(&32u16.to_le_bytes());
        dib32[16..20].copy_from_slice(&0u32.to_le_bytes()); // BI_RGB
        // Row 0 in DIB = bottom row (y=1): BGRA
        dib32.extend_from_slice(&[255, 0, 0, 0, 0, 255, 0, 0]);
        // Row 1 in DIB = top row (y=0): BGRA
        dib32.extend_from_slice(&[0, 0, 255, 0, 255, 255, 255, 0]);

        let (rgba, w, h) = dib_to_rgba(&dib32).expect("32bpp DIB converts");
        assert_eq!((w, h), (2, 2));
        assert_eq!(
            rgba,
            vec![
                255, 0, 0, 255, // top-left: red (opaque alpha repaired)
                255, 255, 255, 255, // top-right: white
                0, 0, 255, 255, // bottom-left: blue
                0, 255, 0, 255, // bottom-right: green
            ]
        );

        // 1x2 top-down 24bpp BI_RGB DIB (each row padded to 4-byte stride!).
        let mut dib24 = vec![0u8; 40];
        dib24[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib24[4..8].copy_from_slice(&1i32.to_le_bytes());
        dib24[8..12].copy_from_slice(&(-2i32).to_le_bytes()); // negative = top-down
        dib24[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib24[14..16].copy_from_slice(&24u16.to_le_bytes());
        dib24.extend_from_slice(&[10, 20, 30, 0]); // top pixel BGR + 1 pad byte
        dib24.extend_from_slice(&[40, 50, 60, 0]); // bottom pixel BGR + 1 pad byte

        let (rgba24, w24, h24) = dib_to_rgba(&dib24).expect("24bpp DIB converts");
        assert_eq!((w24, h24), (1, 2));
        assert_eq!(rgba24, vec![30, 20, 10, 255, 60, 50, 40, 255]);
    }

    #[test]
    fn converts_dibv5_bitfields_to_rgba() {
        // 1x1 BITMAPV5HEADER (124 bytes) with BI_BITFIELDS (3) and explicit ARGB masks.
        let mut dib = vec![0u8; 124];
        dib[0..4].copy_from_slice(&124u32.to_le_bytes());
        dib[4..8].copy_from_slice(&1i32.to_le_bytes());
        dib[8..12].copy_from_slice(&(-1i32).to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&32u16.to_le_bytes());
        dib[16..20].copy_from_slice(&3u32.to_le_bytes()); // BI_BITFIELDS
        dib[40..44].copy_from_slice(&0x00FF_0000u32.to_le_bytes()); // R
        dib[44..48].copy_from_slice(&0x0000_FF00u32.to_le_bytes()); // G
        dib[48..52].copy_from_slice(&0x0000_00FFu32.to_le_bytes()); // B
        dib[52..56].copy_from_slice(&0xFF00_0000u32.to_le_bytes()); // A
        // Pixel: A=0x80, R=0x12, G=0x34, B=0x56
        dib.extend_from_slice(&0x8012_3456u32.to_le_bytes());

        let (rgba, w, h) = dib_to_rgba(&dib).expect("DIBV5 converts");
        assert_eq!((w, h), (1, 1));
        assert_eq!(rgba, vec![0x12, 0x34, 0x56, 0x80]);
    }

    #[test]
    fn bgra_crop_and_all_black_helpers_work() {
        let bgra = [0u8, 0, 0, 0, 10, 20, 30, 0];
        let rgba = bgra_to_rgba(&bgra, true);
        assert_eq!(rgba, vec![0, 0, 0, 255, 30, 20, 10, 255]);
        assert!(!is_all_black_rgba(&rgba));
        assert!(is_all_black_rgba(&[0, 0, 0, 255, 0, 0, 0, 128]));

        let cropped = crop_rgba(&rgba, 2, 1, 1, 0, 1, 1).expect("valid crop");
        assert_eq!(cropped, vec![30, 20, 10, 255]);
        assert!(crop_rgba(&rgba, 2, 1, 2, 0, 1, 1).is_none());
    }

    #[test]
    fn encodes_rfc4648_base64_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foob"), "Zm9vYg==");
        assert_eq!(encode_base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(encode_base64(&PNG_SIGNATURE), "iVBORw0KGgo=");
    }

    #[test]
    fn parses_xprop_active_window_output() {
        assert_eq!(
            parse_xprop_active_window_id("_NET_ACTIVE_WINDOW(WINDOW): window id # 0x3a00004\n"),
            Some("0x3a00004".to_string())
        );
        assert_eq!(
            parse_xprop_active_window_id("_NET_ACTIVE_WINDOW(WINDOW): window id # 0x0\n"),
            None
        );
        assert_eq!(parse_xprop_active_window_id("not valid"), None);
    }

    #[test]
    fn linux_capture_tool_order_matches_desktop_environments() {
        use LinuxScreenshotTool::*;

        // KDE Plasma (Wayland & X11) -> spectacle first; never run X11-only import/scrot on Wayland.
        let kde_wayland = linux_capture_tool_order(Some("KDE"), true);
        assert_eq!(kde_wayland.first(), Some(&Spectacle));
        assert!(kde_wayland.contains(&XdgDesktopPortal));
        assert!(!kde_wayland.contains(&Import));
        assert!(!kde_wayland.contains(&Scrot));
        assert_eq!(
            linux_capture_tool_order(Some("plasma"), false).first(),
            Some(&Spectacle)
        );

        // GNOME (Ubuntu / Fedora) -> gnome-screenshot first, then D-Bus & portal fallbacks.
        let gnome_wayland = linux_capture_tool_order(Some("ubuntu:GNOME"), true);
        assert_eq!(
            &gnome_wayland[..3],
            &[GnomeScreenshot, GnomeShellDbus, XdgDesktopPortal]
        );
        assert_eq!(
            linux_capture_tool_order(Some("GNOME"), false).first(),
            Some(&GnomeScreenshot)
        );

        // wlroots (Hyprland / Sway / River) -> grim first, then portal fallback.
        for de in ["Hyprland", "sway", "river"] {
            let order = linux_capture_tool_order(Some(de), true);
            assert_eq!(order.first(), Some(&Grim), "expected grim first for {de}");
            assert_eq!(order.get(1), Some(&XdgDesktopPortal));
        }

        // XFCE -> xfce4-screenshooter first.
        let xfce_x11 = linux_capture_tool_order(Some("XFCE"), false);
        assert_eq!(xfce_x11.first(), Some(&Xfce4Screenshooter));
        assert!(xfce_x11.contains(&Import));
        assert!(xfce_x11.contains(&Scrot));

        // Unknown / unset desktop still falls back cleanly without duplicates.
        let fallback = linux_capture_tool_order(None, true);
        assert_eq!(fallback.first(), Some(&Spectacle));
        let mut unique = Vec::new();
        for tool in &fallback {
            assert!(!unique.contains(tool), "duplicate tool {tool:?}");
            unique.push(*tool);
        }
    }

    #[test]
    fn parses_hyprctl_and_sway_geometry() {
        let hypr_win = r#"{"address":"0x123","at":[120,80],"size":[1440,900],"class":"Alacritty"}"#;
        assert_eq!(
            parse_hyprctl_activewindow_geometry(hypr_win),
            Some("120,80 1440x900".to_string())
        );
        assert_eq!(parse_hyprctl_activewindow_geometry("{}"), None);
        assert_eq!(
            parse_hyprctl_activewindow_geometry(r#"{"at":[0,0],"size":[0,400]}"#),
            None
        );

        let hypr_mons = r#"[{"name":"HDMI-A-1","focused":false},{"name":"DP-2","focused":true}]"#;
        assert_eq!(
            parse_hyprctl_focused_monitor(hypr_mons),
            Some("DP-2".to_string())
        );

        let sway_tree = r#"{
            "focused": false,
            "nodes": [
                {
                    "focused": false,
                    "floating_nodes": [
                        {"focused": true, "rect": {"x": 50, "y": 60, "width": 800, "height": 600}}
                    ]
                }
            ]
        }"#;
        assert_eq!(
            parse_sway_focused_window_geometry(sway_tree),
            Some("50,60 800x600".to_string())
        );
    }

    #[test]
    fn parses_gdbus_area_and_portal_file_uris() {
        assert_eq!(
            parse_gdbus_area_tuple("(10, 20, 300, 400)\n"),
            Some((10, 20, 300, 400))
        );
        assert_eq!(parse_gdbus_area_tuple("(10, 20, 0, 400)"), None);
        assert_eq!(parse_gdbus_area_tuple("invalid"), None);

        assert_eq!(
            decode_file_uri("file:///tmp/Screenshot%20from%202026.png\n"),
            Some("/tmp/Screenshot from 2026.png".to_string())
        );
        assert_eq!(
            decode_file_uri("file://localhost/var/tmp/shot%2B1.png"),
            Some("/var/tmp/shot+1.png".to_string())
        );
        assert_eq!(decode_file_uri("https://example.com/a.png"), None);
    }

    #[test]
    fn spectacle_flag_fallback_sequence_matches_modes() {
        assert_eq!(
            spectacle_flag_sequence(ScreenshotMode::ActiveWindow),
            &["-a", "-m", "-f"]
        );
        assert_eq!(
            spectacle_flag_sequence(ScreenshotMode::StrictActiveWindow),
            &["-a"]
        );
        assert_eq!(
            spectacle_flag_sequence(ScreenshotMode::CurrentMonitor),
            &["-m", "-f"]
        );
        assert_eq!(
            spectacle_flag_sequence(ScreenshotMode::FullDesktop),
            &["-f"]
        );
        assert_eq!(spectacle_flag_sequence(ScreenshotMode::Region), &["-r"]);
        assert!(spectacle_flag_sequence(ScreenshotMode::Clipboard).is_empty());
    }

    #[test]
    fn decodes_qimage_raw_formats_and_handles_stride_and_bounds() {
        // Format 4 (RGB32): LE [B, G, R, _] -> [R, G, B, 255] with padded stride (12 bytes > 2*4)
        let rgb32_padded = vec![
            10, 20, 30, 0, 40, 50, 60, 0, 0xAA, 0xBB, 0xCC, 0xDD, // row 0 + 4 pad bytes
            70, 80, 90, 0, 100, 110, 120, 0, 0xEE, 0xFF, 0x11, 0x22, // row 1 + 4 pad bytes
        ];
        let rgba4 = decode_qimage_raw_to_rgba(&rgb32_padded, 2, 2, 12, 4).unwrap();
        assert_eq!(
            rgba4,
            vec![
                30, 20, 10, 255, 60, 50, 40, 255, // row 0
                90, 80, 70, 255, 120, 110, 100, 255, // row 1
            ]
        );

        // Format 5 (ARGB32): LE [B, G, R, A] -> [R, G, B, A]
        let argb32 = vec![10, 20, 30, 128];
        let rgba5 = decode_qimage_raw_to_rgba(&argb32, 1, 1, 4, 5).unwrap();
        assert_eq!(rgba5, vec![30, 20, 10, 128]);

        // Format 6 (ARGB32_Premultiplied): un-premultiply [B, G, R, A]
        // True (255, 128, 0, 128) premultiplied -> R=128, G=64, B=0, A=128 -> LE [0, 64, 128, 128]
        // Plus transparent pixel (A=0) -> [0, 0, 0, 0]
        let argb32_premul = vec![0, 64, 128, 128, 50, 50, 50, 0];
        let rgba6 = decode_qimage_raw_to_rgba(&argb32_premul, 2, 1, 8, 6).unwrap();
        assert_eq!(rgba6, vec![255, 128, 0, 128, 0, 0, 0, 0]);

        // Format 13 (RGB888): [R, G, B] -> [R, G, B, 255] with padded 4-byte stride
        let rgb888 = vec![12, 34, 56, 0xFF, 78, 90, 123, 0xFF];
        let rgba13 = decode_qimage_raw_to_rgba(&rgb888, 1, 2, 4, 13).unwrap();
        assert_eq!(rgba13, vec![12, 34, 56, 255, 78, 90, 123, 255]);

        // Format 16 (RGBX8888) and Format 17 (RGBA8888)
        let rgbx = vec![11, 22, 33, 0];
        assert_eq!(
            decode_qimage_raw_to_rgba(&rgbx, 1, 1, 4, 16).unwrap(),
            vec![11, 22, 33, 255]
        );
        let rgba_raw = vec![11, 22, 33, 44];
        assert_eq!(
            decode_qimage_raw_to_rgba(&rgba_raw, 1, 1, 4, 17).unwrap(),
            vec![11, 22, 33, 44]
        );

        // Format 18 (RGBA8888_Premultiplied)
        let rgba_premul = vec![128, 64, 0, 128];
        assert_eq!(
            decode_qimage_raw_to_rgba(&rgba_premul, 1, 1, 4, 18).unwrap(),
            vec![255, 128, 0, 128]
        );

        // Format 25 (A2BGR30_Premultiplied): a2=3 (opaque), B=1023, G=512, R=0 -> RGBA (0, 128, 255, 255)
        // Plus semi-transparent a2=1 (85/255), premul R=341 (true 1023 -> 255), G=0, B=0
        let px_opaque: u32 = (3 << 30) | (1023 << 20) | (512 << 10) | 0;
        let px_semi: u32 = (1 << 30) | 341;
        let mut bgr30 = Vec::new();
        bgr30.extend_from_slice(&px_opaque.to_le_bytes());
        bgr30.extend_from_slice(&px_semi.to_le_bytes());
        let rgba25 = decode_qimage_raw_to_rgba(&bgr30, 2, 1, 8, 25).unwrap();
        assert_eq!(rgba25, vec![0, 128, 255, 255, 255, 0, 0, 85]);

        // Format 24 (BGR30) ignores top 2 bits and forces alpha 255
        let px_bgr30: u32 = (0 << 30) | (0 << 20) | (1023 << 10) | 1023;
        assert_eq!(
            decode_qimage_raw_to_rgba(&px_bgr30.to_le_bytes(), 1, 1, 4, 24).unwrap(),
            vec![255, 255, 0, 255]
        );

        // Format 26 (RGB30) and 27 (A2RGB30_Premultiplied): R in bits 29..20, G in 19..10, B in 9..0
        let px_rgb30: u32 = (3 << 30) | (1023 << 20) | (0 << 10) | 512;
        assert_eq!(
            decode_qimage_raw_to_rgba(&px_rgb30.to_le_bytes(), 1, 1, 4, 26).unwrap(),
            vec![255, 0, 128, 255]
        );
        assert_eq!(
            decode_qimage_raw_to_rgba(&px_rgb30.to_le_bytes(), 1, 1, 4, 27).unwrap(),
            vec![255, 0, 128, 255]
        );

        // Bounds & validation errors
        assert!(decode_qimage_raw_to_rgba(&[], 0, 1, 4, 4).is_err());
        assert!(decode_qimage_raw_to_rgba(&[], 1, 0, 4, 4).is_err());
        assert!(decode_qimage_raw_to_rgba(&[0u8; 8], 2, 1, 4, 4).is_err()); // stride < width * 4
        assert!(decode_qimage_raw_to_rgba(&[0u8; 7], 2, 1, 8, 4).is_err()); // truncated raw
        assert!(decode_qimage_raw_to_rgba(&[0u8; 8], 1, 1, 4, 999).is_err()); // unsupported format
    }

    #[test]
    fn spectacle_multimonitor_active_guard_prefers_single_monitor_when_smaller() {
        // 4-monitor KDE plasmashell canvas vs 1 active monitor
        assert!(is_suspicious_multimonitor_active_capture(Some(8160), Some(4229)));
        assert!(should_prefer_single_monitor_over_active(
            Some((8160, 4229)),
            Some((2560, 1600))
        ));
        // Genuine single 5K window matches monitor area -> keep active capture
        assert!(!should_prefer_single_monitor_over_active(
            Some((5120, 2880)),
            Some((5120, 2880))
        ));
        // Normal window on 1440p/4K display does not trigger the multi-monitor check
        assert!(!is_suspicious_multimonitor_active_capture(Some(1920), Some(1080)));
        assert!(!is_suspicious_multimonitor_active_capture(Some(3840), Some(2160)));
    }
}
