use std::collections::BTreeMap;
use std::io::Read;
use std::sync::OnceLock;

use aes::{Aes128, Aes256};
use aes_gcm::{Aes128Gcm, KeyInit as AeadKeyInit, Nonce, aead::Aead};
use base64::Engine as _;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit, block_padding::Pkcs7};
use flate2::read::GzDecoder;
use hmac::{Hmac, KeyInit as HmacKeyInit, Mac};
use md5::{Digest as _, Md5};
use num_bigint::BigUint;
use rand::RngExt;
use serde_json::{Map, Value, json};
use sha2::Sha256;

const IV: &[u8; 16] = b"0102030405060708";
const PRESET_KEY: &[u8; 16] = b"0CoJUm6Qyw8W8jud";
const EAPI_KEY: &[u8; 16] = b"e82ckenh8dichen8";
const BASE62: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
const ID_XOR_KEY: &[u8] = b"3go8&$8*3*3h0k(2)2";

// 1024-bit RSA public key modulus (128 bytes) & exponent (0x010001) matching PUBLIC_KEY_B64 in NeteaseCrypto.kt
const RSA_MODULUS_HEX: &str = "e0b509f6259df8642dbc35662901477df22677ec152b5ff68ace615bb7b72515\
     2b3ab17a876aea8a5aa76d2e417629ec4ee341f56135fccf695280104e0312ec\
     bda92557c93870114af6c9d05c4f7f0c3685b7a46bee255932575cce10b424d8\
     13cfe4875d3e82047b97ddef52741d546b8e289dc6935b3ece0462db0a22b8e7";
const RSA_EXPONENT: u32 = 65537;

const XEAPI_STATIC_KEY_HEX: &str =
    "ab1d5a430f6bb04a3f01e81ddd72bd916d5ce591248ac128714806d7f8fb1b84";
const XEAPI_SIGN_KEY: &[u8] =
    b"mUHCwVNWJbunMqAHf5MImuirT6plvs6VSFW62MGHstFQxhBGdEoIhLItH3djc4+FB/OKty3+lL2rGeoFBpVe5g==";

#[derive(Debug, Clone)]
pub struct XeapiPublicKey {
    pub version: String,
    pub public_key: String,
    pub sk: String,
}

#[derive(Debug, Clone)]
pub struct XeapiOptions {
    pub public_key_state: XeapiPublicKey,
    pub session_id: String,
    pub session_key: String,
    pub os: String,
    pub method: String,
    pub content_type: String,
}

#[derive(Debug, Clone)]
pub struct XeapiPayload {
    pub c: String,
    pub s: String,
    pub r: String,
}

fn rsa_modulus() -> &'static BigUint {
    static MOD: OnceLock<BigUint> = OnceLock::new();
    MOD.get_or_init(|| BigUint::from_bytes_be(&hex_to_bytes(RSA_MODULUS_HEX).unwrap()))
}

fn xeapi_static_key() -> [u8; 32] {
    let bytes = hex_to_bytes(XEAPI_STATIC_KEY_HEX).unwrap();
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    out
}

pub fn md5_hex(text: &str) -> String {
    let digest = Md5::digest(text.as_bytes());
    bytes_to_hex_lower(&digest)
}

pub fn encode_anonymous_username(device_id: &str) -> String {
    let raw = device_id.as_bytes();
    let mut xored = vec![0u8; raw.len()];
    for i in 0..raw.len() {
        xored[i] = raw[i] ^ ID_XOR_KEY[i % ID_XOR_KEY.len()];
    }
    let md5_digest = Md5::digest(&xored);
    let md5_b64 = base64::engine::general_purpose::STANDARD.encode(md5_digest);
    base64::engine::general_purpose::STANDARD.encode(format!("{device_id} {md5_b64}").as_bytes())
}

pub fn random_hex(byte_count: usize, upper: bool) -> String {
    let mut rng = rand::rng();
    let mut bytes = vec![0u8; byte_count];
    rng.fill(&mut bytes[..]);
    if upper {
        bytes_to_hex_upper(&bytes)
    } else {
        bytes_to_hex_lower(&bytes)
    }
}

pub fn random_digits(length: usize) -> String {
    let mut rng = rand::rng();
    let mut s = String::with_capacity(length);
    for _ in 0..length {
        let d: u8 = rng.random_range(0..10);
        s.push((b'0' + d) as char);
    }
    s
}

// ===== EAPI =====

pub fn eapi(url: &str, data: &Value) -> BTreeMap<String, String> {
    let text = data.to_string();
    let message = format!("nobody{url}use{text}md5forencrypt");
    let digest = md5_hex(&message);
    let payload = format!("{url}-36cd479b6b5-{text}-36cd479b6b5-{digest}");
    let encrypted = aes128_ecb_encrypt(EAPI_KEY, payload.as_bytes());
    let mut map = BTreeMap::new();
    map.insert("params".to_string(), bytes_to_hex_upper(&encrypted));
    map
}

pub fn eapi_res_decrypt(raw_bytes: &[u8]) -> Result<Value, String> {
    let decrypted = aes128_ecb_decrypt(EAPI_KEY, raw_bytes)?;
    let plain = if is_gzip(&decrypted) {
        gunzip(&decrypted)?
    } else {
        decrypted
    };
    let text = String::from_utf8(plain).map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

// ===== WEAPI =====

pub fn weapi(data: &Value) -> BTreeMap<String, String> {
    let text = data.to_string();
    let mut rng = rand::rng();
    let mut secret_bytes = [0u8; 16];
    for b in &mut secret_bytes {
        *b = BASE62[rng.random_range(0..BASE62.len())];
    }
    let first_enc = aes128_cbc_encrypt(PRESET_KEY, IV, text.as_bytes());
    let first_b64 = base64::engine::general_purpose::STANDARD.encode(&first_enc);
    let second_enc = aes128_cbc_encrypt(&secret_bytes, IV, first_b64.as_bytes());
    let params = base64::engine::general_purpose::STANDARD.encode(&second_enc);

    let mut reversed = secret_bytes;
    reversed.reverse();
    let enc_sec_key = rsa_no_padding_encrypt(&reversed);

    let mut map = BTreeMap::new();
    map.insert("params".to_string(), params);
    map.insert("encSecKey".to_string(), enc_sec_key);
    map
}

fn rsa_no_padding_encrypt(data: &[u8]) -> String {
    let m = BigUint::from_bytes_be(data);
    let e = BigUint::from(RSA_EXPONENT);
    let c = m.modpow(&e, rsa_modulus());
    let raw = c.to_bytes_be();
    let mut out = [0u8; 128];
    if raw.len() >= 128 {
        out.copy_from_slice(&raw[raw.len() - 128..]);
    } else {
        out[128 - raw.len()..].copy_from_slice(&raw);
    }
    bytes_to_hex_lower(&out)
}

// ===== XEAPI =====

pub fn xeapi_sign(timestamp: &str, nonce: &str) -> String {
    type HmacSha256 = Hmac<Sha256>;
    let mut mac = <HmacSha256 as HmacKeyInit>::new_from_slice(XEAPI_SIGN_KEY).unwrap();
    mac.update(timestamp.as_bytes());
    mac.update(nonce.as_bytes());
    let digest = mac.finalize().into_bytes();
    base64::engine::general_purpose::STANDARD.encode(digest)
}

pub fn xeapi_decrypt_public_key(encrypted_b64: &str) -> Result<XeapiPublicKey, String> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(encrypted_b64)
        .map_err(|e| format!("Invalid xeapi key base64: {e}"))?;
    let decrypted = aes256_ecb_decrypt(&xeapi_static_key(), &raw)?;
    let text = String::from_utf8(decrypted).map_err(|e| e.to_string())?;
    let json: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    Ok(XeapiPublicKey {
        version: json
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        public_key: json
            .get("publicKey")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        sk: json
            .get("sk")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    })
}

pub fn xeapi(
    uri: &str,
    data: &[(String, String)],
    options: &XeapiOptions,
) -> Result<XeapiPayload, String> {
    let mut rng = rand::rng();
    let mut dynamic_key = [0u8; 16];
    let has_session_key = options.session_key.len() == 16;
    if has_session_key {
        dynamic_key.copy_from_slice(options.session_key.as_bytes());
    } else {
        rng.fill(&mut dynamic_key[..]);
    }
    let plaintext = build_xeapi_plaintext(uri, data, options);
    let layer1 = aes256_ecb_encrypt(&xeapi_static_key(), plaintext.as_bytes());
    let mid = xeapi_mid_transform(&layer1);
    let c_bytes = aes128_ecb_encrypt(&dynamic_key, &mid);
    let s_bytes = xeapi_encrypt_s(&dynamic_key, &options.public_key_state, &options.os)?;
    let meta = format!(
        "{}|{}",
        options.public_key_state.version,
        if has_session_key {
            options.session_id.as_str()
        } else {
            ""
        }
    );
    let r_bytes = aes256_ecb_encrypt(&xeapi_static_key(), meta.as_bytes());
    Ok(XeapiPayload {
        c: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&c_bytes),
        s: base64::engine::general_purpose::STANDARD.encode(&s_bytes),
        r: base64::engine::general_purpose::STANDARD.encode(&r_bytes),
    })
}

pub fn xeapi_res_decrypt(raw_bytes: &[u8]) -> Result<Value, String> {
    eapi_res_decrypt(raw_bytes)
}

fn build_xeapi_plaintext(uri: &str, data: &[(String, String)], options: &XeapiOptions) -> String {
    let mut fields = Map::new();
    let media_type = options
        .content_type
        .split(';')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if media_type != "application/x-www-form-urlencoded" {
        fields.insert("contentType".to_string(), json!(options.content_type));
    }
    let method = options.method.to_ascii_uppercase();
    if method != "POST" {
        fields.insert("method".to_string(), json!(method));
    }
    let existing_query = uri.split_once('?').map(|(_, q)| q).unwrap_or("");
    let filtered: Vec<(String, String)> =
        data.iter().filter(|(k, _)| k != "e_r").cloned().collect();
    let encoded_body = form_encode(&filtered);
    if !encoded_body.is_empty() {
        if media_type == "application/x-www-form-urlencoded" {
            fields.insert("content".to_string(), json!(encoded_body));
        } else {
            fields.insert(
                "body".to_string(),
                json!(base64::engine::general_purpose::STANDARD.encode(encoded_body.as_bytes())),
            );
        }
    }
    let qs = if !existing_query.is_empty() {
        format!("{existing_query}&e_r=true")
    } else {
        "e_r=true".to_string()
    };
    fields.insert("queryString".to_string(), json!(qs));
    Value::Object(fields).to_string()
}

fn xeapi_mid_transform(ciphertext: &[u8]) -> Vec<u8> {
    let mut rng = rand::rng();
    let mut random = [0u8; 16];
    rng.fill(&mut random[..]);
    let mut xored = vec![0u8; ciphertext.len()];
    for i in 0..ciphertext.len() {
        xored[i] = ciphertext[i] ^ random[i & 0x0f];
    }
    let rot = if !xored.is_empty() {
        ((random[0] & 0x0f) as usize) % xored.len()
    } else {
        0
    };
    let mut out = Vec::with_capacity(16 + xored.len());
    out.extend_from_slice(&random);
    if !xored.is_empty() {
        out.extend_from_slice(&xored[rot..]);
        out.extend_from_slice(&xored[..rot]);
    }
    out
}

fn xeapi_encrypt_s(
    dynamic_key: &[u8; 16],
    public_key_state: &XeapiPublicKey,
    os: &str,
) -> Result<Vec<u8>, String> {
    let peer_pub_vec = base64::engine::general_purpose::STANDARD
        .decode(&public_key_state.public_key)
        .map_err(|e| format!("Invalid peer pubkey base64: {e}"))?;
    if peer_pub_vec.len() < 32 {
        return Err("Peer X25519 public key too short".to_string());
    }
    let mut peer_pub = [0u8; 32];
    peer_pub.copy_from_slice(&peer_pub_vec[..32]);

    let mut rng = rand::rng();
    let mut ephemeral_priv = [0u8; 32];
    rng.fill(&mut ephemeral_priv[..]);
    let ephemeral_pub = x25519_public_from_private(&ephemeral_priv);
    let shared_secret = x25519_scalar_mult(&ephemeral_priv, &peer_pub);
    let aes_key = derive_x25519_aes_key(&shared_secret, &ephemeral_pub);

    let mut iv = [0u8; 12];
    rng.fill(&mut iv[..]);
    let cipher = Aes128Gcm::new_from_slice(&aes_key).map_err(|e| e.to_string())?;
    let envelope = format!(
        "{}|{os}|{}",
        base64::engine::general_purpose::STANDARD.encode(dynamic_key),
        public_key_state.sk
    );
    let nonce = Nonce::from(iv);
    let encrypted_with_tag = cipher
        .encrypt(&nonce, envelope.as_bytes())
        .map_err(|e| format!("AES-GCM encrypt failed: {e}"))?;

    let mut out = Vec::with_capacity(32 + 12 + encrypted_with_tag.len());
    out.extend_from_slice(&ephemeral_pub);
    out.extend_from_slice(&iv);
    out.extend_from_slice(&encrypted_with_tag);
    Ok(out)
}

fn derive_x25519_aes_key(shared_secret: &[u8; 32], ephemeral_public: &[u8; 32]) -> [u8; 16] {
    type HmacSha256 = Hmac<Sha256>;
    let zero_key = [0u8; 32];
    let mut prk_mac = <HmacSha256 as HmacKeyInit>::new_from_slice(&zero_key).unwrap();
    prk_mac.update(shared_secret);
    let prk = prk_mac.finalize().into_bytes();

    let mut okm_mac = <HmacSha256 as HmacKeyInit>::new_from_slice(&prk).unwrap();
    okm_mac.update(ephemeral_public);
    okm_mac.update(&[1u8]);
    let okm = okm_mac.finalize().into_bytes();
    let mut out = [0u8; 16];
    out.copy_from_slice(&okm[..16]);
    out
}

// ===== Pure-Rust RFC 7748 X25519 Montgomery Ladder =====

fn x25519_prime() -> &'static BigUint {
    static P: OnceLock<BigUint> = OnceLock::new();
    P.get_or_init(|| (BigUint::from(1u32) << 255) - BigUint::from(19u32))
}

pub fn x25519_public_from_private(private_key: &[u8; 32]) -> [u8; 32] {
    let mut base = [0u8; 32];
    base[0] = 9;
    x25519_scalar_mult(private_key, &base)
}

pub fn x25519_scalar_mult(scalar: &[u8; 32], u_bytes: &[u8; 32]) -> [u8; 32] {
    let p = x25519_prime();
    let a24 = BigUint::from(121665u32);

    let mut clamped = *scalar;
    clamped[0] &= 248;
    clamped[31] = (clamped[31] & 127) | 64;
    let k = BigUint::from_bytes_le(&clamped);

    let mut u_copy = *u_bytes;
    u_copy[31] &= 127;
    let u = BigUint::from_bytes_le(&u_copy) % p;

    let x1 = u.clone();
    let mut x2 = BigUint::from(1u32);
    let mut z2 = BigUint::from(0u32);
    let mut x3 = u;
    let mut z3 = BigUint::from(1u32);
    let mut swap = 0u8;

    let sub_mod = |a: &BigUint, b: &BigUint| -> BigUint {
        if a >= b {
            (a - b) % p
        } else {
            (p + a - (b % p)) % p
        }
    };

    for t in (0..=254u64).rev() {
        let kt = if k.bit(t) { 1u8 } else { 0u8 };
        swap ^= kt;
        if swap != 0 {
            std::mem::swap(&mut x2, &mut x3);
            std::mem::swap(&mut z2, &mut z3);
        }
        swap = kt;

        let a = (&x2 + &z2) % p;
        let aa = (&a * &a) % p;
        let b = sub_mod(&x2, &z2);
        let bb = (&b * &b) % p;
        let e = sub_mod(&aa, &bb);
        let c = (&x3 + &z3) % p;
        let d = sub_mod(&x3, &z3);
        let da = (&d * &a) % p;
        let cb = (&c * &b) % p;

        let x3_sum = (&da + &cb) % p;
        x3 = (&x3_sum * &x3_sum) % p;
        let z3_diff = sub_mod(&da, &cb);
        z3 = (&x1 * ((&z3_diff * &z3_diff) % p)) % p;
        x2 = (&aa * &bb) % p;
        let a24_e = (&a24 * &e) % p;
        z2 = (&e * ((&aa + &a24_e) % p)) % p;
    }

    if swap != 0 {
        x2 = x3;
        z2 = z3;
    }
    let p_minus_2 = p - BigUint::from(2u32);
    let result = (&x2 * z2.modpow(&p_minus_2, p)) % p;
    let le = result.to_bytes_le();
    let mut out = [0u8; 32];
    let n = le.len().min(32);
    out[..n].copy_from_slice(&le[..n]);
    out
}

// ===== AES / Compression / Form Helpers =====

fn aes128_ecb_encrypt(key: &[u8; 16], plaintext: &[u8]) -> Vec<u8> {
    let enc = ecb::Encryptor::<Aes128>::new_from_slice(key).unwrap();
    let mut buf = vec![0u8; plaintext.len() + 16];
    buf[..plaintext.len()].copy_from_slice(plaintext);
    let len = enc
        .encrypt_padded::<Pkcs7>(&mut buf, plaintext.len())
        .unwrap()
        .len();
    buf.truncate(len);
    buf
}

fn aes128_ecb_decrypt(key: &[u8; 16], ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    let dec = ecb::Decryptor::<Aes128>::new_from_slice(key).unwrap();
    let mut buf = ciphertext.to_vec();
    let len = dec
        .decrypt_padded::<Pkcs7>(&mut buf)
        .map_err(|_| "AES-128-ECB decrypt failed".to_string())?
        .len();
    buf.truncate(len);
    Ok(buf)
}

fn aes256_ecb_encrypt(key: &[u8; 32], plaintext: &[u8]) -> Vec<u8> {
    let enc = ecb::Encryptor::<Aes256>::new_from_slice(key).unwrap();
    let mut buf = vec![0u8; plaintext.len() + 16];
    buf[..plaintext.len()].copy_from_slice(plaintext);
    let len = enc
        .encrypt_padded::<Pkcs7>(&mut buf, plaintext.len())
        .unwrap()
        .len();
    buf.truncate(len);
    buf
}

fn aes256_ecb_decrypt(key: &[u8; 32], ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    let dec = ecb::Decryptor::<Aes256>::new_from_slice(key).unwrap();
    let mut buf = ciphertext.to_vec();
    let len = dec
        .decrypt_padded::<Pkcs7>(&mut buf)
        .map_err(|_| "AES-256-ECB decrypt failed".to_string())?
        .len();
    buf.truncate(len);
    Ok(buf)
}

fn aes128_cbc_encrypt(key: &[u8; 16], iv: &[u8; 16], plaintext: &[u8]) -> Vec<u8> {
    let enc = cbc::Encryptor::<Aes128>::new_from_slices(key, iv).unwrap();
    let mut buf = vec![0u8; plaintext.len() + 16];
    buf[..plaintext.len()].copy_from_slice(plaintext);
    let len = enc
        .encrypt_padded::<Pkcs7>(&mut buf, plaintext.len())
        .unwrap()
        .len();
    buf.truncate(len);
    buf
}

fn is_gzip(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b
}

fn gunzip(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut dec = GzDecoder::new(bytes);
    let mut out = Vec::new();
    dec.read_to_end(&mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => {
                out.push(b as char);
            }
            _ => {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

pub fn form_encode(params: &[(String, String)]) -> String {
    params
        .iter()
        .map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

pub fn bytes_to_hex_upper(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push_str(&format!("{b:02X}"));
    }
    out
}

pub fn bytes_to_hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub fn hex_to_bytes(hex: &str) -> Result<Vec<u8>, String> {
    if hex.len() % 2 != 0 {
        return Err("Invalid hex length".to_string());
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    let bytes = hex.as_bytes();
    for i in (0..bytes.len()).step_by(2) {
        let hi = (bytes[i] as char).to_digit(16).ok_or("Invalid hex")? as u8;
        let lo = (bytes[i + 1] as char).to_digit(16).ok_or("Invalid hex")? as u8;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x25519_matches_rfc_7748_test_vector() {
        // RFC 7748 Section 6.1 test vector
        let alice_priv: [u8; 32] =
            hex_to_bytes("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a")
                .unwrap()
                .try_into()
                .unwrap();
        let expected_pub = "8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a";
        let actual_pub = x25519_public_from_private(&alice_priv);
        assert_eq!(bytes_to_hex_lower(&actual_pub), expected_pub);
    }

    #[test]
    fn eapi_encrypt_and_decrypt_roundtrip() {
        let data = json!({"type": 3});
        let fields = eapi("/api/login/qrcode/unikey", &data);
        let hex_params = fields.get("params").unwrap();
        assert!(!hex_params.is_empty());
        let raw = hex_to_bytes(hex_params).unwrap();
        let plain = aes128_ecb_decrypt(EAPI_KEY, &raw).unwrap();
        let s = String::from_utf8(plain).unwrap();
        assert!(s.starts_with("/api/login/qrcode/unikey-36cd479b6b5-"));
    }

    #[test]
    fn weapi_produces_256_hex_rsa_key() {
        let fields = weapi(&json!({"csrf_token": ""}));
        assert!(!fields.get("params").unwrap().is_empty());
        assert_eq!(fields.get("encSecKey").unwrap().len(), 256);
    }
}
