use std::io::Read;
use std::sync::OnceLock;

use flate2::read::ZlibDecoder;

/// The DES variant used by QQ Music cloud QRC, faithfully ported from `QrcDecoder.kt`.
const KEY: &[u8; 24] = b"!@#)(*$%123ZXC!@!@#)(NHL";

const SUBSTITUTIONS: [[u32; 64]; 8] = [
    [
        14, 4, 13, 1, 2, 15, 11, 8, 3, 10, 6, 12, 5, 9, 0, 7, 0, 15, 7, 4, 14, 2, 13, 1, 10, 6, 12,
        11, 9, 5, 3, 8, 4, 1, 14, 8, 13, 6, 2, 11, 15, 12, 9, 7, 3, 10, 5, 0, 15, 12, 8, 2, 4, 9,
        1, 7, 5, 11, 3, 14, 10, 0, 6, 13,
    ],
    [
        15, 1, 8, 14, 6, 11, 3, 4, 9, 7, 2, 13, 12, 0, 5, 10, 3, 13, 4, 7, 15, 2, 8, 15, 12, 0, 1,
        10, 6, 9, 11, 5, 0, 14, 7, 11, 10, 4, 13, 1, 5, 8, 12, 6, 9, 3, 2, 15, 13, 8, 10, 1, 3, 15,
        4, 2, 11, 6, 7, 12, 0, 5, 14, 9,
    ],
    [
        10, 0, 9, 14, 6, 3, 15, 5, 1, 13, 12, 7, 11, 4, 2, 8, 13, 7, 0, 9, 3, 4, 6, 10, 2, 8, 5,
        14, 12, 11, 15, 1, 13, 6, 4, 9, 8, 15, 3, 0, 11, 1, 2, 12, 5, 10, 14, 7, 1, 10, 13, 0, 6,
        9, 8, 7, 4, 15, 14, 3, 11, 5, 2, 12,
    ],
    [
        7, 13, 14, 3, 0, 6, 9, 10, 1, 2, 8, 5, 11, 12, 4, 15, 13, 8, 11, 5, 6, 15, 0, 3, 4, 7, 2,
        12, 1, 10, 14, 9, 10, 6, 9, 0, 12, 11, 7, 13, 15, 1, 3, 14, 5, 2, 8, 4, 3, 15, 0, 6, 10,
        10, 13, 8, 9, 4, 5, 11, 12, 7, 2, 14,
    ],
    [
        2, 12, 4, 1, 7, 10, 11, 6, 8, 5, 3, 15, 13, 0, 14, 9, 14, 11, 2, 12, 4, 7, 13, 1, 5, 0, 15,
        10, 3, 9, 8, 6, 4, 2, 1, 11, 10, 13, 7, 8, 15, 9, 12, 5, 6, 3, 0, 14, 11, 8, 12, 7, 1, 14,
        2, 13, 6, 15, 0, 9, 10, 4, 5, 3,
    ],
    [
        12, 1, 10, 15, 9, 2, 6, 8, 0, 13, 3, 4, 14, 7, 5, 11, 10, 15, 4, 2, 7, 12, 9, 5, 6, 1, 13,
        14, 0, 11, 3, 8, 9, 14, 15, 5, 2, 8, 12, 3, 7, 0, 4, 10, 1, 13, 11, 6, 4, 3, 2, 12, 9, 5,
        15, 10, 11, 14, 1, 7, 6, 0, 8, 13,
    ],
    [
        4, 11, 2, 14, 15, 0, 8, 13, 3, 12, 9, 7, 5, 10, 6, 1, 13, 0, 11, 7, 4, 9, 1, 10, 14, 3, 5,
        12, 2, 15, 8, 6, 1, 4, 11, 13, 12, 3, 7, 14, 10, 15, 6, 8, 0, 5, 9, 2, 6, 11, 13, 8, 1, 4,
        10, 7, 9, 5, 0, 15, 14, 2, 3, 12,
    ],
    [
        13, 2, 8, 4, 6, 15, 11, 1, 10, 9, 3, 14, 5, 0, 12, 7, 1, 15, 13, 8, 10, 3, 7, 4, 12, 5, 6,
        11, 0, 14, 9, 2, 7, 11, 4, 1, 9, 12, 14, 2, 0, 6, 10, 13, 15, 3, 5, 8, 2, 1, 14, 7, 4, 10,
        8, 13, 15, 12, 9, 0, 3, 5, 6, 11,
    ],
];

const INITIAL_BITS: [usize; 64] = [
    57, 49, 41, 33, 25, 17, 9, 1, 59, 51, 43, 35, 27, 19, 11, 3, 61, 53, 45, 37, 29, 21, 13, 5, 63,
    55, 47, 39, 31, 23, 15, 7, 56, 48, 40, 32, 24, 16, 8, 0, 58, 50, 42, 34, 26, 18, 10, 2, 60, 52,
    44, 36, 28, 20, 12, 4, 62, 54, 46, 38, 30, 22, 14, 6,
];

const FINAL_BITS: [usize; 64] = [
    36, 4, 44, 12, 52, 20, 60, 28, 37, 5, 45, 13, 53, 21, 61, 29, 38, 6, 46, 14, 54, 22, 62, 30,
    39, 7, 47, 15, 55, 23, 63, 31, 32, 0, 40, 8, 48, 16, 56, 24, 33, 1, 41, 9, 49, 17, 57, 25, 34,
    2, 42, 10, 50, 18, 58, 26, 35, 3, 43, 11, 51, 19, 59, 27,
];

const ROUND_BITS: [u32; 32] = [
    15, 6, 19, 20, 28, 11, 27, 16, 0, 14, 22, 25, 4, 17, 30, 9, 1, 7, 23, 13, 31, 26, 2, 8, 18, 12,
    29, 5, 21, 10, 3, 24,
];

const KEY_LEFT_BITS: [usize; 28] = [
    56, 48, 40, 32, 24, 16, 8, 0, 57, 49, 41, 33, 25, 17, 9, 1, 58, 50, 42, 34, 26, 18, 10, 2, 59,
    51, 43, 35,
];

const KEY_RIGHT_BITS: [usize; 28] = [
    62, 54, 46, 38, 30, 22, 14, 6, 61, 53, 45, 37, 29, 21, 13, 5, 60, 52, 44, 36, 28, 20, 12, 4,
    27, 19, 11, 3,
];

const KEY_BITS: [u32; 48] = [
    13, 16, 10, 23, 0, 4, 2, 27, 14, 5, 20, 9, 22, 18, 11, 3, 25, 7, 15, 6, 26, 19, 12, 1, 40, 51,
    30, 36, 46, 54, 29, 39, 50, 44, 32, 47, 43, 48, 38, 55, 33, 52, 45, 41, 49, 35, 28, 31,
];

const KEY_SHIFTS: [u32; 16] = [1, 1, 2, 2, 2, 2, 2, 2, 1, 2, 2, 2, 2, 2, 2, 1];

fn rounds() -> &'static [[u64; 16]; 3] {
    static ROUNDS: OnceLock<[[u64; 16]; 3]> = OnceLock::new();
    ROUNDS.get_or_init(|| {
        let mut r0 = schedule(16);
        r0.reverse();
        let r1 = schedule(8);
        let mut r2 = schedule(0);
        r2.reverse();
        [r0, r1, r2]
    })
}

pub fn decode_qrc(value: &str) -> Result<String, String> {
    let text = value.trim();
    if text.is_empty() || text.starts_with('[') || text.starts_with('<') {
        return Ok(text.to_string());
    }
    let mut bytes = hex_to_bytes(text)?;
    if bytes.len() % 8 != 0 {
        return Err("Invalid QRC block size".to_string());
    }
    let all_rounds = rounds();
    for offset in (0..bytes.len()).step_by(8) {
        for round_keys in all_rounds {
            decrypt_block(&mut bytes, offset, round_keys);
        }
    }
    let mut decoder = ZlibDecoder::new(&bytes[..]);
    let mut out = String::new();
    decoder
        .read_to_string(&mut out)
        .map_err(|e| format!("QRC zlib inflate failed: {e}"))?;
    Ok(out)
}

fn hex_to_bytes(hex: &str) -> Result<Vec<u8>, String> {
    if hex.len() % 2 != 0 {
        return Err("Invalid hex length".to_string());
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    let raw = hex.as_bytes();
    for i in (0..raw.len()).step_by(2) {
        let hi = from_hex_digit(raw[i])?;
        let lo = from_hex_digit(raw[i + 1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn from_hex_digit(b: u8) -> Result<u8, String> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(format!("Invalid hex char: {}", b as char)),
    }
}

fn read_bit(bytes: &[u8], offset: usize, bit: usize) -> u32 {
    let byte = offset + (bit / 32) * 4 + 3 - (bit % 32) / 8;
    ((bytes[byte] as u32) >> (7 - bit % 8)) & 1
}

fn schedule(offset: usize) -> [u64; 16] {
    let mut left: u32 = 0;
    for &bit in &KEY_LEFT_BITS {
        left = (left << 1) | read_bit(KEY, offset, bit);
    }
    let mut right: u32 = 0;
    for &bit in &KEY_RIGHT_BITS {
        right = (right << 1) | read_bit(KEY, offset, bit);
    }
    let mut keys = [0u64; 16];
    for (index, &shift) in KEY_SHIFTS.iter().enumerate() {
        left = ((left << shift) | (left >> (28 - shift))) & 0x0fff_ffff;
        right = ((right << shift) | (right >> (28 - shift))) & 0x0fff_ffff;
        let mut value = 0u64;
        for (i, &bit) in KEY_BITS.iter().enumerate() {
            let next = if i < 24 {
                left.wrapping_shr((27i32 - bit as i32) as u32) & 1
            } else {
                right.wrapping_shr((54i32 - bit as i32) as u32) & 1
            };
            value = (value << 1) | (next as u64);
        }
        keys[index] = value;
    }
    keys
}

fn decrypt_block(bytes: &mut [u8], offset: usize, round_keys: &[u64; 16]) {
    let mut left: u32 = 0;
    let mut right: u32 = 0;
    for i in 0..32 {
        left = (left << 1) | read_bit(bytes, offset, INITIAL_BITS[i]);
        right = (right << 1) | read_bit(bytes, offset, INITIAL_BITS[i + 32]);
    }
    for &round_key in round_keys {
        let next = left ^ round(right, round_key);
        left = right;
        right = next;
    }
    for byte in 0..8 {
        let mut value: u8 = 0;
        for i in (byte * 8)..(byte * 8 + 8) {
            let bit = FINAL_BITS[i];
            let chosen = if bit < 32 { right } else { left };
            value = (value << 1) | (((chosen >> (31 - (bit % 32))) & 1) as u8);
        }
        bytes[offset + byte] = value;
    }
}

fn round(state: u32, round_key: u64) -> u32 {
    let mut substituted: u32 = 0;
    for box_idx in 0..8 {
        let mut expanded: u32 = 0;
        for position in 0..6 {
            let shift = (32i32 - (box_idx * 4 + position) as i32).rem_euclid(32) as u32;
            expanded = (expanded << 1) | ((state >> shift) & 1);
        }
        let input = expanded ^ (((round_key >> ((7 - box_idx) * 6)) as u32) & 63);
        let row_column = (input & 32) | ((input & 31) >> 1) | ((input & 1) << 4);
        substituted = (substituted << 4) | SUBSTITUTIONS[box_idx][row_column as usize];
    }
    let mut out = 0u32;
    for &bit in &ROUND_BITS {
        out = (out << 1) | ((substituted >> (31 - bit)) & 1);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decrypts_encrypted_cloud_qrc() {
        let ciphertext =
            "d6a2be95d6447372846d5b9db9f7e78fb2c64c07079b6fa634ba44bfbfa0f5ebf8e00a48ee265cd5";
        let qrc = decode_qrc(ciphertext).unwrap();
        assert_eq!(qrc, "[1000,900]He(1000,300)llo(1300,600)");
    }
}
