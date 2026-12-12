use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::lyrics::parser::decode_smart_charset;

const MAX_LYRIC_BYTES: usize = 512 * 1024;

/// Lightweight zero-dependency reader for embedded lyrics inside local audio files:
/// - FLAC Vorbis Comment (`LYRICS` / `UNSYNCEDLYRICS` / `SYLT`)
/// - MP3 ID3v2.3 / ID3v2.4 (`USLT` frame)
/// - MP4 / M4A (`©lyr` atom inside `moov/udta/meta/ilst`)
pub fn read_embedded_lyrics_from_path(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let ext = path.extension().and_then(|s| s.to_str());
    read_embedded_lyrics(&mut file, ext)
}

pub fn read_embedded_lyrics<R: Read + Seek>(
    reader: &mut R,
    extension: Option<&str>,
) -> Option<String> {
    let len = reader.seek(SeekFrom::End(0)).ok()?;
    if len < 16 {
        return None;
    }
    let ext_lower = extension.map(|s| s.to_ascii_lowercase());
    let raw = match ext_lower.as_deref() {
        Some("flac") => read_flac_vorbis_lyrics(reader, len),
        Some("mp3") => read_id3v2_uslt(reader, len),
        Some("m4a" | "mp4" | "aac" | "alac") => read_mp4_lyrics_atom(reader, len),
        _ => read_id3v2_uslt(reader, len)
            .or_else(|| read_flac_vorbis_lyrics(reader, len))
            .or_else(|| read_mp4_lyrics_atom(reader, len)),
    }?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn read_flac_vorbis_lyrics<R: Read + Seek>(r: &mut R, total_len: u64) -> Option<String> {
    r.seek(SeekFrom::Start(0)).ok()?;
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic).ok()?;
    if &magic != b"fLaC" {
        return None;
    }
    let mut is_last = false;
    while !is_last {
        let pos = r.stream_position().ok()?;
        if pos + 4 > total_len {
            break;
        }
        let mut header = [0u8; 4];
        r.read_exact(&mut header).ok()?;
        is_last = (header[0] & 0x80) != 0;
        let block_type = header[0] & 0x7F;
        let block_len =
            ((header[1] as usize) << 16) | ((header[2] as usize) << 8) | (header[3] as usize);
        if block_type == 4 && (8..=MAX_LYRIC_BYTES).contains(&block_len) {
            let mut data = vec![0u8; block_len];
            r.read_exact(&mut data).ok()?;
            return parse_vorbis_comment_block(&data);
        } else {
            let next_pos = r.stream_position().ok()?.checked_add(block_len as u64)?;
            if next_pos > total_len {
                break;
            }
            r.seek(SeekFrom::Start(next_pos)).ok()?;
        }
    }
    None
}

fn parse_vorbis_comment_block(data: &[u8]) -> Option<String> {
    let mut pos = 0usize;
    if pos + 4 > data.len() {
        return None;
    }
    let vendor_len = read_u32_le(data, pos) as usize;
    pos = pos.checked_add(4)?.checked_add(vendor_len)?;
    if pos + 4 > data.len() {
        return None;
    }
    let count = read_u32_le(data, pos) as usize;
    pos += 4;
    if count == 0 || count > 10_000 {
        return None;
    }
    for _ in 0..count {
        if pos + 4 > data.len() {
            break;
        }
        let comment_len = read_u32_le(data, pos) as usize;
        pos += 4;
        if pos
            .checked_add(comment_len)
            .is_none_or(|end| end > data.len())
        {
            break;
        }
        let comment = String::from_utf8_lossy(&data[pos..pos + comment_len]);
        pos += comment_len;
        if let Some((k, v)) = comment.split_once('=') {
            let key = k.trim().to_ascii_uppercase();
            if key == "LYRICS" || key == "UNSYNCEDLYRICS" || key == "SYLT" {
                let val = v.trim();
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

fn read_id3v2_uslt<R: Read + Seek>(r: &mut R, total_len: u64) -> Option<String> {
    r.seek(SeekFrom::Start(0)).ok()?;
    let mut header = [0u8; 10];
    r.read_exact(&mut header).ok()?;
    if &header[0..3] != b"ID3" {
        return None;
    }
    let major = header[3];
    if major != 3 && major != 4 {
        return None;
    }
    let flags = header[5];
    let tag_size = read_syncsafe_u32(&header, 6) as u64;
    let tag_end = (10 + tag_size).min(total_len);

    if (flags & 0x40) != 0 && r.stream_position().ok()? + 4 <= tag_end {
        let mut ext = [0u8; 4];
        r.read_exact(&mut ext).ok()?;
        let ext_size = if major == 4 {
            read_syncsafe_u32(&ext, 0) as u64
        } else {
            read_u32_be(&ext, 0) as u64
        };
        let skip = if major == 4 {
            ext_size.saturating_sub(4)
        } else {
            ext_size
        };
        let next = (r.stream_position().ok()? + skip).min(tag_end);
        r.seek(SeekFrom::Start(next)).ok()?;
    }

    while r.stream_position().ok()? + 10 <= tag_end {
        let mut fh = [0u8; 10];
        r.read_exact(&mut fh).ok()?;
        if fh[0] == 0 {
            break;
        }
        let frame_size = if major == 4 {
            read_syncsafe_u32(&fh, 4) as usize
        } else {
            read_u32_be(&fh, 4) as usize
        };
        let cur = r.stream_position().ok()?;
        if frame_size == 0 || cur + (frame_size as u64) > tag_end {
            break;
        }
        if &fh[0..4] == b"USLT" && frame_size <= MAX_LYRIC_BYTES {
            let mut frame_data = vec![0u8; frame_size];
            r.read_exact(&mut frame_data).ok()?;
            if let Some(decoded) = decode_uslt_frame(&frame_data) {
                return Some(decoded);
            }
        } else {
            r.seek(SeekFrom::Start(cur + frame_size as u64)).ok()?;
        }
    }
    None
}

fn decode_uslt_frame(data: &[u8]) -> Option<String> {
    if data.len() < 5 {
        return None;
    }
    let encoding = data[0];
    let mut idx = 4usize;
    match encoding {
        0 => {
            while idx < data.len() && data[idx] != 0 {
                idx += 1;
            }
            idx += 1;
            if idx >= data.len() {
                return None;
            }
            Some(decode_smart_charset(&data[idx..]))
        }
        1 => {
            while idx + 1 < data.len() && !(data[idx] == 0 && data[idx + 1] == 0) {
                idx += 2;
            }
            idx += 2;
            if idx >= data.len() {
                return None;
            }
            Some(decode_smart_charset(&data[idx..]))
        }
        2 => {
            while idx + 1 < data.len() && !(data[idx] == 0 && data[idx + 1] == 0) {
                idx += 2;
            }
            idx += 2;
            if idx >= data.len() {
                return None;
            }
            let (s, _, _) = encoding_rs::UTF_16BE.decode(&data[idx..]);
            Some(s.into_owned())
        }
        3 => {
            while idx < data.len() && data[idx] != 0 {
                idx += 1;
            }
            idx += 1;
            if idx >= data.len() {
                return None;
            }
            Some(String::from_utf8_lossy(&data[idx..]).into_owned())
        }
        _ => None,
    }
}

fn read_mp4_lyrics_atom<R: Read + Seek>(r: &mut R, total_len: u64) -> Option<String> {
    scan_mp4_container(r, 0, total_len, 0)
}

fn scan_mp4_container<R: Read + Seek>(
    r: &mut R,
    start: u64,
    end: u64,
    depth: usize,
) -> Option<String> {
    if depth > 8 {
        return None;
    }
    let mut pos = start;
    let mut header = [0u8; 8];
    while pos + 8 <= end {
        r.seek(SeekFrom::Start(pos)).ok()?;
        if r.read_exact(&mut header).is_err() {
            break;
        }
        let mut size = read_u32_be(&header, 0) as u64;
        let mut header_len = 8u64;
        if size == 1 && pos + 16 <= end {
            let mut ext = [0u8; 8];
            r.read_exact(&mut ext).ok()?;
            size = u64::from_be_bytes(ext);
            header_len = 16;
        } else if size == 0 {
            size = end - pos;
        }
        if size < header_len || pos + size > end {
            break;
        }
        let typ = &header[4..8];
        let body_start = pos + header_len;
        let box_end = pos + size;

        if typ == [0xA9, b'l', b'y', b'r'] {
            let mut p = body_start;
            while p + 16 <= box_end {
                r.seek(SeekFrom::Start(p)).ok()?;
                let mut dh = [0u8; 8];
                if r.read_exact(&mut dh).is_err() {
                    break;
                }
                let d_size = read_u32_be(&dh, 0) as u64;
                if d_size < 16 || p + d_size > box_end {
                    break;
                }
                if &dh[4..8] == b"data" {
                    let payload_len = (d_size - 16) as usize;
                    if (1..=MAX_LYRIC_BYTES).contains(&payload_len) {
                        r.seek(SeekFrom::Start(p + 16)).ok()?;
                        let mut payload = vec![0u8; payload_len];
                        r.read_exact(&mut payload).ok()?;
                        return Some(decode_smart_charset(&payload));
                    }
                }
                p += d_size;
            }
        } else if typ == b"moov" || typ == b"udta" || typ == b"ilst" {
            if let Some(found) = scan_mp4_container(r, body_start, box_end, depth + 1) {
                return Some(found);
            }
        } else if typ == b"meta" && body_start + 4 < box_end {
            if let Some(found) = scan_mp4_container(r, body_start + 4, box_end, depth + 1) {
                return Some(found);
            }
        }
        pos = box_end;
    }
    None
}

fn read_u32_le(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

fn read_u32_be(buf: &[u8], off: usize) -> u32 {
    u32::from_be_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

fn read_syncsafe_u32(buf: &[u8], off: usize) -> u32 {
    (((buf[off] & 0x7F) as u32) << 21)
        | (((buf[off + 1] & 0x7F) as u32) << 14)
        | (((buf[off + 2] & 0x7F) as u32) << 7)
        | ((buf[off + 3] & 0x7F) as u32)
}
