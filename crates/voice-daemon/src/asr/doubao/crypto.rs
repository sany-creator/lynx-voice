//! Cryptographic and encoding helpers for Doubao device registration (`ttEncrypt`).

use flate2::write::GzEncoder;
use flate2::Compression;
use ring::digest::{digest, SHA512};
use ring::rand::{SecureRandom, SystemRandom};
use std::io::Write;

const TT_ENCRYPT_HEADER: [u8; 6] = [0x74, 0x63, 0x05, 0x10, 0x00, 0x00];
const TT_ENCRYPT_CONSTANT: [u8; 64] = [
    0x4d, 0xd4, 0xc2, 0xe6, 0xb8, 0x31, 0x62, 0x09, 0x0e, 0x52, 0xb3, 0xc7, 0xa6, 0x73, 0x3b, 0xa4,
    0x1c, 0xb2, 0x46, 0x2b, 0x82, 0x9a, 0xb5, 0x8a, 0x19, 0x6b, 0x39, 0xdb, 0x57, 0x17, 0x75, 0x24,
    0xf4, 0x9b, 0xaf, 0x7f, 0x08, 0xe8, 0xd6, 0x8d, 0x26, 0xa7, 0x2e, 0x37, 0xc1, 0xa9, 0x5a, 0x2f,
    0x1f, 0x05, 0xa5, 0x18, 0x92, 0xae, 0xf2, 0x94, 0x97, 0x32, 0xb6, 0x2a, 0x38, 0xaa, 0xdd, 0x58,
];

/// Fill `buf` with cryptographically secure random bytes.
pub fn random_bytes(buf: &mut [u8]) -> Result<(), &'static str> {
    SystemRandom::new()
        .fill(buf)
        .map_err(|_| "system RNG failure")
}

/// Generate a lowercase hex string of `byte_len` random bytes.
pub fn random_hex(byte_len: usize) -> Result<String, &'static str> {
    let mut buf = vec![0u8; byte_len];
    random_bytes(&mut buf)?;
    let mut out = String::with_capacity(byte_len * 2);
    for b in buf {
        out.push(hex_nibble(b >> 4));
        out.push(hex_nibble(b & 0x0f));
    }
    Ok(out)
}

/// Generate a random RFC 4122 version-4 UUID string.
pub fn random_uuid_v4() -> Result<String, &'static str> {
    let mut b = [0u8; 16];
    random_bytes(&mut b)?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    ))
}

#[inline]
fn hex_nibble(n: u8) -> char {
    match n & 0x0f {
        0..=9 => (b'0' + (n & 0x0f)) as char,
        v => (b'a' + (v - 10)) as char,
    }
}

/// Gzip-compress bytes with `mtime = 0`.
pub fn gzip_compress(data: &[u8]) -> Result<Vec<u8>, std::io::Error> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data)?;
    encoder.finish()
}

/// Encrypt gzipped registration payload using `ttEncrypt` (AES-128-CBC + SHA-512 KDF).
pub fn encode_tt_encrypt(gzip_bytes: &[u8]) -> Result<Vec<u8>, &'static str> {
    let mut salt = [0u8; 32];
    random_bytes(&mut salt)?;
    Ok(encode_tt_encrypt_with_salt(gzip_bytes, &salt))
}

fn encode_tt_encrypt_with_salt(gzip_bytes: &[u8], salt: &[u8; 32]) -> Vec<u8> {
    let salt_hash = digest(&SHA512, salt);
    let mut kdf_in = Vec::with_capacity(salt_hash.as_ref().len() + TT_ENCRYPT_CONSTANT.len());
    kdf_in.extend_from_slice(salt_hash.as_ref());
    kdf_in.extend_from_slice(&TT_ENCRYPT_CONSTANT);
    let derived = digest(&SHA512, &kdf_in);

    let key: [u8; 16] = derived.as_ref()[0..16].try_into().expect("slice len");
    let iv: [u8; 16] = derived.as_ref()[16..32].try_into().expect("slice len");

    let body_hash = digest(&SHA512, gzip_bytes);
    let mut payload = Vec::with_capacity(64 + gzip_bytes.len() + 16);
    payload.extend_from_slice(body_hash.as_ref());
    payload.extend_from_slice(gzip_bytes);
    let pad = 16 - (payload.len() % 16);
    payload.resize(payload.len() + pad, pad as u8);

    let ciphertext = aes128_cbc_encrypt(&payload, &key, &iv);
    let mut out = Vec::with_capacity(TT_ENCRYPT_HEADER.len() + salt.len() + ciphertext.len());
    out.extend_from_slice(&TT_ENCRYPT_HEADER);
    out.extend_from_slice(salt);
    out.extend_from_slice(&ciphertext);
    out
}

#[inline]
fn gf_mul(mut left: u8, mut right: u8) -> u8 {
    let mut result = 0u8;
    while right != 0 {
        if right & 1 != 0 {
            result ^= left;
        }
        let carry = left & 0x80 != 0;
        left <<= 1;
        if carry {
            left ^= 0x1b;
        }
        right >>= 1;
    }
    result
}

fn gf_pow(mut value: u8, mut exp: u8) -> u8 {
    let mut result = 1u8;
    while exp != 0 {
        if exp & 1 != 0 {
            result = gf_mul(result, value);
        }
        value = gf_mul(value, value);
        exp >>= 1;
    }
    result
}

#[inline]
fn sbox(value: u8) -> u8 {
    let inv = if value == 0 { 0 } else { gf_pow(value, 254) };
    inv ^ inv.rotate_left(1) ^ inv.rotate_left(2) ^ inv.rotate_left(3) ^ inv.rotate_left(4) ^ 0x63
}

fn expand_key_128(key: &[u8; 16]) -> [[u8; 16]; 11] {
    let mut words = [[0u8; 4]; 44];
    for i in 0..4 {
        words[i].copy_from_slice(&key[i * 4..i * 4 + 4]);
    }
    let mut rcon = 1u8;
    for i in 4..44 {
        let mut w = words[i - 1];
        if i % 4 == 0 {
            w = [sbox(w[1]) ^ rcon, sbox(w[2]), sbox(w[3]), sbox(w[0])];
            rcon = gf_mul(rcon, 2);
        }
        for j in 0..4 {
            words[i][j] = w[j] ^ words[i - 4][j];
        }
    }
    let mut round_keys = [[0u8; 16]; 11];
    for r in 0..11 {
        for c in 0..4 {
            round_keys[r][c * 4..c * 4 + 4].copy_from_slice(&words[r * 4 + c]);
        }
    }
    round_keys
}

fn aes128_encrypt_block(mut state: [u8; 16], round_keys: &[[u8; 16]; 11]) -> [u8; 16] {
    for (s, k) in state.iter_mut().zip(&round_keys[0]) {
        *s ^= *k;
    }
    for rk in &round_keys[1..10] {
        for s in &mut state {
            *s = sbox(*s);
        }
        let orig = state;
        for row in 0..4 {
            for col in 0..4 {
                state[4 * col + row] = orig[4 * ((col + row) % 4) + row];
            }
        }
        for col in 0..4 {
            let o = col * 4;
            let a = [state[o], state[o + 1], state[o + 2], state[o + 3]];
            state[o] = gf_mul(a[0], 2) ^ gf_mul(a[1], 3) ^ a[2] ^ a[3];
            state[o + 1] = a[0] ^ gf_mul(a[1], 2) ^ gf_mul(a[2], 3) ^ a[3];
            state[o + 2] = a[0] ^ a[1] ^ gf_mul(a[2], 2) ^ gf_mul(a[3], 3);
            state[o + 3] = gf_mul(a[0], 3) ^ a[1] ^ a[2] ^ gf_mul(a[3], 2);
        }
        for (s, k) in state.iter_mut().zip(rk) {
            *s ^= *k;
        }
    }
    for s in &mut state {
        *s = sbox(*s);
    }
    let orig = state;
    for row in 0..4 {
        for col in 0..4 {
            state[4 * col + row] = orig[4 * ((col + row) % 4) + row];
        }
    }
    for (s, k) in state.iter_mut().zip(&round_keys[10]) {
        *s ^= *k;
    }
    state
}

fn aes128_cbc_encrypt(data: &[u8], key: &[u8; 16], iv: &[u8; 16]) -> Vec<u8> {
    let round_keys = expand_key_128(key);
    let mut out = Vec::with_capacity(data.len());
    let mut prev = *iv;
    for chunk in data.as_chunks::<16>().0 {
        let mut block = [0u8; 16];
        for i in 0..16 {
            block[i] = chunk[i] ^ prev[i];
        }
        prev = aes128_encrypt_block(block, &round_keys);
        out.extend_from_slice(&prev);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_encode(bytes: &[u8]) -> String {
        let mut s = String::with_capacity(bytes.len() * 2);
        for &b in bytes {
            s.push(hex_nibble(b >> 4));
            s.push(hex_nibble(b & 0x0f));
        }
        s
    }

    #[test]
    fn tt_encrypt_matches_golden_vector() {
        let mut salt = [0u8; 32];
        for (i, b) in salt.iter_mut().enumerate() {
            *b = i as u8;
        }
        let gz = [
            0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x03, 0xab, 0x56, 0xca, 0x48,
            0xcd, 0xc9, 0xc9, 0x57, 0xb2, 0x52, 0x2a, 0xcf, 0x2f, 0xca, 0x49, 0x51, 0xaa, 0x05,
            0x00, 0xd1, 0x41, 0x09, 0xd8, 0x11, 0x00, 0x00, 0x00,
        ];
        let out = encode_tt_encrypt_with_salt(&gz, &salt);
        assert_eq!(out.len(), 150);
        assert_eq!(
            hex_encode(&out),
            "746305100000000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f49ee49a3df4ecdc0abdb5dcc1ee9b6b8ddae54e93701dfc93a09363509cb7184887c8ebbdb9ad60244c267b2ba3b74cb01e1dded91180a42e2bcde47077cf535793582d69d2aafd6b978987c3cc03b0ead70bd31ab22c2b8a9ac2492b501d51b1178d23668342f99cb5014e388f32d4e"
        );
    }

    #[test]
    fn uuid_v4_has_valid_shape() {
        let u = random_uuid_v4().expect("uuid");
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "4");
        assert!(matches!(&u[19..20], "8" | "9" | "a" | "b"));
    }
}
