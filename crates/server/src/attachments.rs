use std::fs;
use std::path::{Path, PathBuf};
use voxloop_core::{
    AttachmentRef, attachment_local_ext, is_valid_attachment_ext, is_valid_attachment_id,
    sanitized_extension_from_filename,
};

/// Default maximum accepted raw attachment upload size (50 MiB).
pub const MAX_ATTACHMENT_UPLOAD_BYTES: usize = 50 * 1024 * 1024;

/// Maximum character length of a sanitized attachment filename.
pub const MAX_ATTACHMENT_FILENAME_CHARS: usize = 120;

/// Retention period for stored attachments (7 days in milliseconds).
pub const ATTACHMENT_RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1_000;

/// Resolve the effective max attachment upload size in bytes, honoring optional
/// `VOXLOOP_MAX_ATTACHMENT_MB` (clamped to 1..=512 MiB) when set.
pub fn max_attachment_upload_bytes() -> usize {
    std::env::var("VOXLOOP_MAX_ATTACHMENT_MB")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&mb| mb > 0)
        .map(|mb| mb.clamp(1, 512) * 1024 * 1024)
        .unwrap_or(MAX_ATTACHMENT_UPLOAD_BYTES)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectedAttachment {
    pub ext: String,
    pub mime: &'static str,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub filename: Option<String>,
}

/// Sanitize a user-supplied filename to a safe basename:
/// strips Unix/Windows directory components, drops control and unsafe characters
/// (keeping alphanumeric + `._- ` only), rejects `.`/`..`/empty, and clamps to 120 chars
/// while preserving a valid trailing extension when truncating.
pub fn sanitize_filename(raw: &str) -> Option<String> {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let filtered: String = base
        .chars()
        .filter(|c| !c.is_control() && (c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | ' ')))
        .collect();
    let trimmed = filtered.trim();
    if trimmed.is_empty() || trimmed.chars().all(|c| c == '.' || c == ' ') {
        return None;
    }

    let clamped = if trimmed.chars().count() > MAX_ATTACHMENT_FILENAME_CHARS {
        if let Some((stem, ext)) = trimmed.rsplit_once('.')
            && !stem.trim().is_empty()
            && !stem.chars().all(|c| c == '.')
            && is_valid_attachment_ext(&ext.trim().to_ascii_lowercase())
        {
            let suffix = format!(".{}", ext.trim());
            let suffix_len = suffix.chars().count();
            let max_stem = MAX_ATTACHMENT_FILENAME_CHARS.saturating_sub(suffix_len);
            let short_stem: String = stem.chars().take(max_stem).collect();
            let short_stem = short_stem.trim_end();
            if !short_stem.is_empty() && !short_stem.chars().all(|c| c == '.') {
                format!("{short_stem}{suffix}")
            } else {
                trimmed
                    .chars()
                    .take(MAX_ATTACHMENT_FILENAME_CHARS)
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            }
        } else {
            trimmed
                .chars()
                .take(MAX_ATTACHMENT_FILENAME_CHARS)
                .collect::<String>()
                .trim_end()
                .to_string()
        }
    } else {
        trimmed.to_string()
    };

    if clamped.is_empty() || clamped.chars().all(|c| c == '.' || c == ' ') {
        None
    } else {
        Some(clamped)
    }
}

fn is_binary_installer_ext(ext: &str) -> bool {
    matches!(
        ext,
        "exe"
            | "msi"
            | "dmg"
            | "appimage"
            | "bin"
            | "dll"
            | "so"
            | "dylib"
            | "wasm"
            | "deb"
            | "rpm"
            | "pkg"
            | "iso"
            | "img"
            | "apk"
            | "aab"
            | "ipa"
            | "jar"
            | "zip"
            | "gz"
            | "tar"
            | "tgz"
            | "7z"
            | "rar"
            | "bz2"
            | "xz"
            | "zst"
            | "cab"
            | "elf"
    )
}

/// Inspect uploaded attachment bytes with magic-byte verification first, followed by
/// strict UTF-8 text/code/markup detection, and a safe general binary/installer fallback.
/// Rejects empty or oversized payloads.
pub fn inspect_attachment(
    bytes: &[u8],
    hint_mime: Option<&str>,
    hint_filename: Option<&str>,
) -> Result<InspectedAttachment, String> {
    if bytes.is_empty() {
        return Err("attachment payload must not be empty".to_string());
    }
    let max_bytes = max_attachment_upload_bytes();
    if bytes.len() > max_bytes {
        return Err(format!(
            "attachment exceeds {} MiB limit",
            max_bytes / (1024 * 1024)
        ));
    }

    let filename = hint_filename.and_then(sanitize_filename);
    let hint_ext = filename
        .as_deref()
        .and_then(sanitized_extension_from_filename);
    let normalized_mime = hint_mime
        .map(|m| {
            m.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        })
        .filter(|m| !m.is_empty());

    // 1. Magic-byte verified images (with pure-Rust pixel dimension parsing).
    if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        let (width, height) = parse_png_dimensions(bytes);
        return Ok(InspectedAttachment {
            ext: "png".to_string(),
            mime: "image/png",
            width,
            height,
            filename,
        });
    }

    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        let (width, height) = parse_jpeg_dimensions(bytes);
        return Ok(InspectedAttachment {
            ext: "jpg".to_string(),
            mime: "image/jpeg",
            width,
            height,
            filename,
        });
    }

    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        let (width, height) = parse_webp_dimensions(bytes);
        return Ok(InspectedAttachment {
            ext: "webp".to_string(),
            mime: "image/webp",
            width,
            height,
            filename,
        });
    }

    if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        let (width, height) = parse_gif_dimensions(bytes);
        return Ok(InspectedAttachment {
            ext: "gif".to_string(),
            mime: "image/gif",
            width,
            height,
            filename,
        });
    }

    // 2. Magic-byte verified documents, media, archives, and packages.
    if bytes.starts_with(b"%PDF-") {
        return Ok(InspectedAttachment {
            ext: "pdf".to_string(),
            mime: "application/pdf",
            width: None,
            height: None,
            filename,
        });
    }

    if bytes.len() >= 8 && &bytes[4..8] == b"ftyp" {
        let ext = if hint_ext.as_deref() == Some("mov") {
            "mov"
        } else {
            "mp4"
        };
        return Ok(InspectedAttachment {
            ext: ext.to_string(),
            mime: "video/mp4",
            width: None,
            height: None,
            filename,
        });
    }

    if bytes.len() >= 4 && &bytes[0..4] == b"\x1A\x45\xDF\xA3" {
        let ext = if hint_ext.as_deref() == Some("mkv") {
            "mkv"
        } else {
            "webm"
        };
        return Ok(InspectedAttachment {
            ext: ext.to_string(),
            mime: "video/webm",
            width: None,
            height: None,
            filename,
        });
    }

    if bytes.len() >= 4 && &bytes[0..4] == b"PK\x03\x04" {
        let (ext, mime) = match hint_ext.as_deref() {
            Some("apk") => ("apk", "application/vnd.android.package-archive"),
            Some("jar") => ("jar", "application/java-archive"),
            Some("docx") => (
                "docx",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            ),
            Some("xlsx") => (
                "xlsx",
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            ),
            _ => ("zip", "application/zip"),
        };
        return Ok(InspectedAttachment {
            ext: ext.to_string(),
            mime,
            width: None,
            height: None,
            filename,
        });
    }

    if bytes.len() >= 2 && bytes[0] == 0x1F && bytes[1] == 0x8B {
        return Ok(InspectedAttachment {
            ext: "gz".to_string(),
            mime: "application/gzip",
            width: None,
            height: None,
            filename,
        });
    }

    if bytes.starts_with(b"!<arch>\n") {
        if hint_ext.as_deref() == Some("deb")
            || normalized_mime.as_deref() == Some("application/vnd.debian.binary-package")
        {
            return Ok(InspectedAttachment {
                ext: "deb".to_string(),
                mime: "application/vnd.debian.binary-package",
                width: None,
                height: None,
                filename,
            });
        }
        return Ok(InspectedAttachment {
            ext: hint_ext.unwrap_or_else(|| "ar".to_string()),
            mime: "application/octet-stream",
            width: None,
            height: None,
            filename,
        });
    }

    if bytes.len() >= 262 && &bytes[257..262] == b"ustar" {
        return Ok(InspectedAttachment {
            ext: "tar".to_string(),
            mime: "application/x-tar",
            width: None,
            height: None,
            filename,
        });
    }

    if bytes.starts_with(b"OggS") {
        return Ok(InspectedAttachment {
            ext: "ogg".to_string(),
            mime: "audio/ogg",
            width: None,
            height: None,
            filename,
        });
    }

    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        return Ok(InspectedAttachment {
            ext: "wav".to_string(),
            mime: "audio/wav",
            width: None,
            height: None,
            filename,
        });
    }

    if bytes.starts_with(b"ID3")
        || (bytes.len() >= 2 && bytes[0] == 0xFF && matches!(bytes[1], 0xFB | 0xF3 | 0xF2))
    {
        return Ok(InspectedAttachment {
            ext: "mp3".to_string(),
            mime: "audio/mpeg",
            width: None,
            height: None,
            filename,
        });
    }

    // 3. UTF-8 text / code / markup (only when zero NUL bytes, valid UTF-8, and not a binary/installer ext).
    let ext_is_binary = hint_ext.as_deref().is_some_and(is_binary_installer_ext);
    if !ext_is_binary && !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok() {
        let (ext, mime) = if let Some(ref ext) = hint_ext {
            let mime = match ext.as_str() {
                "md" | "markdown" => "text/markdown",
                "html" | "htm" => "text/html",
                "svg" => "image/svg+xml",
                "json" => "application/json",
                "csv" => "text/csv",
                "xml" => "application/xml",
                _ => "text/plain",
            };
            (ext.clone(), mime)
        } else {
            match normalized_mime.as_deref() {
                Some("text/markdown" | "text/x-markdown") => ("md".to_string(), "text/markdown"),
                Some("text/html") => ("html".to_string(), "text/html"),
                Some("image/svg+xml") => ("svg".to_string(), "image/svg+xml"),
                Some("application/json" | "text/json") => ("json".to_string(), "application/json"),
                Some("text/csv") => ("csv".to_string(), "text/csv"),
                Some("application/xml" | "text/xml") => ("xml".to_string(), "application/xml"),
                _ => ("txt".to_string(), "text/plain"),
            }
        };
        return Ok(InspectedAttachment {
            ext,
            mime,
            width: None,
            height: None,
            filename,
        });
    }

    // 4. General binary / installer fallback (e.g. .exe, .msi, .dmg, .AppImage, unknown dev blobs).
    Ok(InspectedAttachment {
        ext: hint_ext.unwrap_or_else(|| "bin".to_string()),
        mime: "application/octet-stream",
        width: None,
        height: None,
        filename,
    })
}

fn parse_png_dimensions(bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    // Standard PNG layout: 8-byte signature, 4-byte IHDR length, 4-byte "IHDR",
    // 4-byte big-endian width, 4-byte big-endian height.
    if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
        return (None, None);
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if w == 0 || h == 0 {
        (None, None)
    } else {
        (Some(w), Some(h))
    }
}

fn parse_jpeg_dimensions(bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    let mut pos = 2usize;
    while pos < bytes.len() {
        // Advance to next 0xFF marker prefix.
        while pos < bytes.len() && bytes[pos] != 0xFF {
            pos += 1;
        }
        // Skip padding 0xFF bytes.
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let marker = bytes[pos];
        pos += 1;

        // End of Image (0xD9) or Start of Scan (0xDA) ends header marker stream.
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        // Standalone markers with no length field (stuffed 0x00, TEM 0x01, RST0..7, SOI).
        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }

        if pos + 2 > bytes.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > bytes.len() {
            break;
        }

        // SOF0 (Baseline), SOF1 (Extended Sequential), SOF2 (Progressive).
        if matches!(marker, 0xC0..=0xC2) && seg_len >= 7 {
            let h = u16::from_be_bytes([bytes[pos + 3], bytes[pos + 4]]) as u32;
            let w = u16::from_be_bytes([bytes[pos + 5], bytes[pos + 6]]) as u32;
            if w > 0 && h > 0 {
                return (Some(w), Some(h));
            }
        }

        pos += seg_len;
    }
    (None, None)
}

fn parse_webp_dimensions(bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    if bytes.len() < 20 {
        return (None, None);
    }
    let chunk_id = &bytes[12..16];
    match chunk_id {
        b"VP8X" => {
            // Extended WebP: 4-byte flags + 3-byte (width - 1) LE + 3-byte (height - 1) LE.
            if bytes.len() < 30 {
                return (None, None);
            }
            let w = 1 + (u32::from(bytes[24])
                | (u32::from(bytes[25]) << 8)
                | (u32::from(bytes[26]) << 16));
            let h = 1 + (u32::from(bytes[27])
                | (u32::from(bytes[28]) << 8)
                | (u32::from(bytes[29]) << 16));
            (Some(w), Some(h))
        }
        b"VP8 " => {
            // Lossy WebP keyframe: 3-byte frame tag, 3-byte start code 0x9D 0x01 0x2A,
            // 2-byte LE width (14-bit), 2-byte LE height (14-bit).
            if bytes.len() < 30 {
                return (None, None);
            }
            if bytes[23] != 0x9D || bytes[24] != 0x01 || bytes[25] != 0x2A {
                return (None, None);
            }
            let w = u32::from(u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF);
            let h = u32::from(u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF);
            if w == 0 || h == 0 {
                (None, None)
            } else {
                (Some(w), Some(h))
            }
        }
        b"VP8L" => {
            // Lossless WebP: signature byte 0x2F, followed by 14-bit (width - 1) and 14-bit (height - 1).
            if bytes.len() < 25 || bytes[20] != 0x2F {
                return (None, None);
            }
            let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
            let w = (bits & 0x3FFF) + 1;
            let h = ((bits >> 14) & 0x3FFF) + 1;
            (Some(w), Some(h))
        }
        _ => (None, None),
    }
}

fn parse_gif_dimensions(bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    if bytes.len() < 10 {
        return (None, None);
    }
    let w = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
    let h = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    if w == 0 || h == 0 {
        (None, None)
    } else {
        (Some(w), Some(h))
    }
}

/// Validate attachment ID and extension strictly and return `<attachments_dir>/<id>.<ext>`.
pub fn attachment_file_path(
    attachments_dir: &Path,
    id: &str,
    ext: &str,
) -> Result<PathBuf, &'static str> {
    if !is_valid_attachment_id(id) {
        return Err("invalid attachment id");
    }
    if !is_valid_attachment_ext(ext) {
        return Err("invalid attachment extension");
    }
    Ok(attachments_dir.join(format!("{id}.{ext}")))
}

/// Atomically write attachment bytes into `<attachments_dir>/<id>.<ext>`.
pub fn save_attachment_file(
    attachments_dir: &Path,
    id: &str,
    ext: &str,
    bytes: &[u8],
) -> std::io::Result<PathBuf> {
    let target = attachment_file_path(attachments_dir, id, ext)
        .map_err(|msg| std::io::Error::new(std::io::ErrorKind::InvalidInput, msg))?;
    fs::create_dir_all(attachments_dir)?;
    let tmp = attachments_dir.join(format!("{id}.{ext}.part"));
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, &target)?;
    Ok(target)
}

/// Format a dispatch or notify-reply body for `agent-bus` delivery by appending one
/// structured line per attachment with both the absolute disk path and the remote fetch CLI command.
pub fn format_dispatch_body_for_agent_bus(
    attachments_dir: &Path,
    text: &str,
    attachments: &[AttachmentRef],
) -> String {
    if attachments.is_empty() {
        return text.to_string();
    }

    let mut out = text.to_string();
    for att in attachments {
        let ext = attachment_local_ext(att.filename.as_deref(), &att.mime);
        let raw_path = attachments_dir.join(format!("{}.{ext}", att.id));
        let abs_path = fs::canonicalize(&raw_path).unwrap_or_else(|_| {
            if raw_path.is_absolute() {
                raw_path
            } else if let Ok(cwd) = std::env::current_dir() {
                cwd.join(raw_path)
            } else {
                raw_path
            }
        });
        let is_raster_image = att.mime.starts_with("image/") && att.mime != "image/svg+xml";
        let line = if is_raster_image {
            let meta = match (att.filename.as_deref(), att.width, att.height) {
                (Some(name), Some(w), Some(h)) => format!("{name}, {w}x{h}, {}", att.mime),
                (None, Some(w), Some(h)) => format!("{w}x{h}, {}", att.mime),
                (Some(name), _, _) => format!("{name}, {}", att.mime),
                (None, _, _) => att.mime.clone(),
            };
            format!(
                "[Screenshot attachment: {} ({meta}) — or fetch remotely with: voxloop attachment {}]",
                abs_path.display(),
                att.id
            )
        } else {
            let meta = match att.filename.as_deref() {
                Some(name) => format!("{name}, {}, {} B", att.mime, att.bytes),
                None => format!("{}, {} B", att.mime, att.bytes),
            };
            format!(
                "[Attachment: {} ({meta}) — or fetch remotely with: voxloop attachment {}]",
                abs_path.display(),
                att.id
            )
        };
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxloop_core::API_PREFIX;

    fn make_png(width: u32, height: u32) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        buf.extend_from_slice(&13u32.to_be_bytes());
        buf.extend_from_slice(b"IHDR");
        buf.extend_from_slice(&width.to_be_bytes());
        buf.extend_from_slice(&height.to_be_bytes());
        buf.extend_from_slice(&[8, 6, 0, 0, 0]);
        buf.extend_from_slice(&[0, 0, 0, 0]); // dummy CRC
        buf
    }

    fn make_jpeg(marker: u8, width: u16, height: u16) -> Vec<u8> {
        let mut buf = vec![0xFF, 0xD8];
        // APP0 segment (length 6: 2 bytes len + 4 bytes payload)
        buf.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x06, b'J', b'F', b'I', b'F']);
        // SOF segment (length 11: 2 bytes len + 1 precision + 2 height + 2 width + 4 trailing)
        buf.push(0xFF);
        buf.push(marker);
        buf.extend_from_slice(&11u16.to_be_bytes());
        buf.push(8); // precision
        buf.extend_from_slice(&height.to_be_bytes());
        buf.extend_from_slice(&width.to_be_bytes());
        buf.extend_from_slice(&[1, 1, 0x11, 0]);
        buf.extend_from_slice(&[0xFF, 0xD9]);
        buf
    }

    fn make_webp_vp8x(width: u32, height: u32) -> Vec<u8> {
        let w = width - 1;
        let h = height - 1;
        let mut buf = Vec::new();
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&22u32.to_le_bytes());
        buf.extend_from_slice(b"WEBP");
        buf.extend_from_slice(b"VP8X");
        buf.extend_from_slice(&10u32.to_le_bytes());
        buf.extend_from_slice(&[0, 0, 0, 0]); // flags
        buf.extend_from_slice(&[(w & 0xFF) as u8, ((w >> 8) & 0xFF) as u8, ((w >> 16) & 0xFF) as u8]);
        buf.extend_from_slice(&[(h & 0xFF) as u8, ((h >> 8) & 0xFF) as u8, ((h >> 16) & 0xFF) as u8]);
        buf
    }

    fn make_webp_vp8(width: u16, height: u16) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&22u32.to_le_bytes());
        buf.extend_from_slice(b"WEBP");
        buf.extend_from_slice(b"VP8 ");
        buf.extend_from_slice(&10u32.to_le_bytes());
        buf.extend_from_slice(&[0x00, 0x00, 0x00]); // frame tag
        buf.extend_from_slice(&[0x9D, 0x01, 0x2A]); // start code
        buf.extend_from_slice(&width.to_le_bytes());
        buf.extend_from_slice(&height.to_le_bytes());
        buf
    }

    fn make_webp_vp8l(width: u32, height: u32) -> Vec<u8> {
        let bits = ((width - 1) & 0x3FFF) | (((height - 1) & 0x3FFF) << 14);
        let mut buf = Vec::new();
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&17u32.to_le_bytes());
        buf.extend_from_slice(b"WEBP");
        buf.extend_from_slice(b"VP8L");
        buf.extend_from_slice(&5u32.to_le_bytes());
        buf.push(0x2F);
        buf.extend_from_slice(&bits.to_le_bytes());
        buf
    }

    fn make_gif(width: u16, height: u16) -> Vec<u8> {
        let mut buf = b"GIF89a".to_vec();
        buf.extend_from_slice(&width.to_le_bytes());
        buf.extend_from_slice(&height.to_le_bytes());
        buf.extend_from_slice(&[0x00, 0x00, 0x00]);
        buf
    }

    #[test]
    fn inspects_png_jpeg_webp_and_gif_dimensions() {
        let png = inspect_attachment(&make_png(1920, 1080), None, Some("shot.png")).unwrap();
        assert_eq!(png.ext, "png");
        assert_eq!(png.mime, "image/png");
        assert_eq!(png.width, Some(1920));
        assert_eq!(png.height, Some(1080));
        assert_eq!(png.filename.as_deref(), Some("shot.png"));

        let jpg_baseline = inspect_attachment(&make_jpeg(0xC0, 800, 600), None, None).unwrap();
        assert_eq!(jpg_baseline.ext, "jpg");
        assert_eq!(jpg_baseline.mime, "image/jpeg");
        assert_eq!(jpg_baseline.width, Some(800));
        assert_eq!(jpg_baseline.height, Some(600));

        let jpg_prog = inspect_attachment(&make_jpeg(0xC2, 1024, 768), None, None).unwrap();
        assert_eq!(jpg_prog.width, Some(1024));
        assert_eq!(jpg_prog.height, Some(768));

        let webp_x = inspect_attachment(&make_webp_vp8x(1440, 900), None, None).unwrap();
        assert_eq!(webp_x.ext, "webp");
        assert_eq!(webp_x.mime, "image/webp");
        assert_eq!(webp_x.width, Some(1440));
        assert_eq!(webp_x.height, Some(900));

        let webp_lossy = inspect_attachment(&make_webp_vp8(640, 480), None, None).unwrap();
        assert_eq!(webp_lossy.width, Some(640));
        assert_eq!(webp_lossy.height, Some(480));

        let webp_lossless = inspect_attachment(&make_webp_vp8l(320, 240), None, None).unwrap();
        assert_eq!(webp_lossless.width, Some(320));
        assert_eq!(webp_lossless.height, Some(240));

        let gif = inspect_attachment(&make_gif(480, 270), None, Some("demo.gif")).unwrap();
        assert_eq!(gif.ext, "gif");
        assert_eq!(gif.mime, "image/gif");
        assert_eq!(gif.width, Some(480));
        assert_eq!(gif.height, Some(270));
    }

    #[test]
    fn inspects_pdf_media_archives_text_and_generic_binaries_and_rejects_empty() {
        assert!(inspect_attachment(b"", None, None).is_err());

        let pdf = inspect_attachment(
            b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\n%%EOF",
            Some("application/octet-stream"),
            Some("../../evil.pdf"),
        )
        .unwrap();
        assert_eq!(pdf.ext, "pdf");
        assert_eq!(pdf.mime, "application/pdf");
        assert_eq!(pdf.width, None);
        assert_eq!(pdf.height, None);
        assert_eq!(pdf.filename.as_deref(), Some("evil.pdf"));

        let mp4 = inspect_attachment(
            b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isommp41",
            None,
            Some("demo.mp4"),
        )
        .unwrap();
        assert_eq!(mp4.ext, "mp4");
        assert_eq!(mp4.mime, "video/mp4");

        let mov = inspect_attachment(
            b"\x00\x00\x00\x14ftypqt  \x00\x00\x00\x00qt  ",
            None,
            Some("clip.mov"),
        )
        .unwrap();
        assert_eq!(mov.ext, "mov");
        assert_eq!(mov.mime, "video/mp4");

        let webm = inspect_attachment(
            b"\x1A\x45\xDF\xA3\x93\x42\x82\x84webm",
            None,
            Some("screen.webm"),
        )
        .unwrap();
        assert_eq!(webm.ext, "webm");
        assert_eq!(webm.mime, "video/webm");

        let apk = inspect_attachment(
            b"PK\x03\x04\x14\x00\x00\x00\x08\x00AndroidManifest.xml",
            Some("application/zip"),
            Some("../../evil.apk"),
        )
        .unwrap();
        assert_eq!(apk.ext, "apk");
        assert_eq!(apk.mime, "application/vnd.android.package-archive");
        assert_eq!(apk.filename.as_deref(), Some("evil.apk"));

        let zip = inspect_attachment(b"PK\x03\x04\x14\x00\x00\x00", None, Some("logs.zip")).unwrap();
        assert_eq!(zip.ext, "zip");
        assert_eq!(zip.mime, "application/zip");

        let gz = inspect_attachment(b"\x1F\x8B\x08\x00\x00\x00\x00\x00", None, Some("dump.gz")).unwrap();
        assert_eq!(gz.ext, "gz");
        assert_eq!(gz.mime, "application/gzip");

        let deb = inspect_attachment(
            b"!<arch>\ndebian-binary   ",
            None,
            Some("app_1.0_amd64.deb"),
        )
        .unwrap();
        assert_eq!(deb.ext, "deb");
        assert_eq!(deb.mime, "application/vnd.debian.binary-package");

        let wav = inspect_attachment(b"RIFF\x24\x00\x00\x00WAVEfmt ", None, None).unwrap();
        assert_eq!(wav.ext, "wav");
        assert_eq!(wav.mime, "audio/wav");

        let ogg = inspect_attachment(b"OggS\x00\x02\x00\x00", None, None).unwrap();
        assert_eq!(ogg.ext, "ogg");
        assert_eq!(ogg.mime, "audio/ogg");

        let md = inspect_attachment(b"# Release Notes\nAll green.", None, Some("NOTES.md")).unwrap();
        assert_eq!(md.ext, "md");
        assert_eq!(md.mime, "text/markdown");
        assert_eq!(md.filename.as_deref(), Some("NOTES.md"));

        let json = inspect_attachment(
            br#"{"status":"ok"}"#,
            Some("application/json"),
            Some("config.json"),
        )
        .unwrap();
        assert_eq!(json.ext, "json");
        assert_eq!(json.mime, "application/json");

        let html = inspect_attachment(
            b"<html><script>alert(1)</script></html>",
            Some("text/html"),
            Some("index.html"),
        )
        .unwrap();
        assert_eq!(html.ext, "html");
        assert_eq!(html.mime, "text/html");

        let rust_src = inspect_attachment(b"fn main() {}\n", None, Some("src/main.rs")).unwrap();
        assert_eq!(rust_src.ext, "rs");
        assert_eq!(rust_src.mime, "text/plain");
        assert_eq!(rust_src.filename.as_deref(), Some("main.rs"));

        let exe = inspect_attachment(
            b"MZ\x90\x00\x03\x00\x00\x00PE\x00\x00",
            Some("application/octet-stream"),
            Some("C:\\builds\\installer.exe"),
        )
        .unwrap();
        assert_eq!(exe.ext, "exe");
        assert_eq!(exe.mime, "application/octet-stream");
        assert_eq!(exe.filename.as_deref(), Some("installer.exe"));

        let elf = inspect_attachment(
            b"\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00",
            None,
            Some("tool.AppImage"),
        )
        .unwrap();
        assert_eq!(elf.ext, "appimage");
        assert_eq!(elf.mime, "application/octet-stream");

        let unknown_bin = inspect_attachment(b"\x00\xFF\xFE\x01\x02", None, None).unwrap();
        assert_eq!(unknown_bin.ext, "bin");
        assert_eq!(unknown_bin.mime, "application/octet-stream");
    }

    #[test]
    fn sanitizes_filenames_against_traversal_and_control_chars() {
        assert_eq!(sanitize_filename("../../evil.pdf").as_deref(), Some("evil.pdf"));
        assert_eq!(
            sanitize_filename("C:\\Users\\dev\\..\\app-release.apk").as_deref(),
            Some("app-release.apk")
        );
        assert_eq!(
            sanitize_filename("bad\r\n\"name;<>?.txt").as_deref(),
            Some("badname.txt")
        );
        assert_eq!(sanitize_filename(".."), None);
        assert_eq!(sanitize_filename("."), None);
        assert_eq!(sanitize_filename("   "), None);

        let long_name = format!("{}.apk", "a".repeat(140));
        let sanitized = sanitize_filename(&long_name).unwrap();
        assert_eq!(sanitized.chars().count(), MAX_ATTACHMENT_FILENAME_CHARS);
        assert!(sanitized.ends_with(".apk"));
    }

    #[test]
    fn rejects_path_traversal_and_formats_agent_bus_attachment_lines() {
        let dir = Path::new("/tmp/voxloop-att-unit");
        assert!(attachment_file_path(dir, "att-01JABC", "png").is_ok());
        assert!(attachment_file_path(dir, "att-01JABC", "apk").is_ok());
        assert!(attachment_file_path(dir, "att-../evil", "png").is_err());
        assert!(attachment_file_path(dir, "att-01JABC", "../sh").is_err());
        assert!(attachment_file_path(dir, "att-01JABC", "UPPER").is_err());

        let img_att = AttachmentRef {
            id: "att-01JUNIT".to_string(),
            url: format!("{API_PREFIX}/attachments/att-01JUNIT"),
            mime: "image/png".to_string(),
            width: Some(1280),
            height: Some(720),
            bytes: 1234,
            filename: None,
            local_path: None,
        };
        let formatted_img =
            format_dispatch_body_for_agent_bus(dir, "Check this screenshot", &[img_att]);
        assert_eq!(
            formatted_img,
            "Check this screenshot\n[Screenshot attachment: /tmp/voxloop-att-unit/att-01JUNIT.png (1280x720, image/png) — or fetch remotely with: voxloop attachment att-01JUNIT]"
        );

        let pdf_att = AttachmentRef {
            id: "att-01JPDF".to_string(),
            url: format!("{API_PREFIX}/attachments/att-01JPDF"),
            mime: "application/pdf".to_string(),
            width: None,
            height: None,
            bytes: 2048,
            filename: Some("spec.pdf".to_string()),
            local_path: None,
        };
        let formatted_pdf = format_dispatch_body_for_agent_bus(dir, "Review spec", &[pdf_att]);
        assert_eq!(
            formatted_pdf,
            "Review spec\n[Attachment: /tmp/voxloop-att-unit/att-01JPDF.pdf (spec.pdf, application/pdf, 2048 B) — or fetch remotely with: voxloop attachment att-01JPDF]"
        );
    }
}
