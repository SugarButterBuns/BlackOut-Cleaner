//! The RSA key this app uses to log in to the TV's own ADB daemon.
//!
//! adbd accepts a client in one of two ways:
//! 1. It sends a 20-byte random token and we sign it with a key it already trusts.
//! 2. Otherwise we send our public key, and the TV shows "Allow USB debugging?". If the
//!    user ticks "Always allow", adbd stores the key and route 1 works from then on.
//!
//! adbd only understands 2048-bit keys, sent in Android's own `RSAPublicKey` layout
//! (see AOSP `libcrypto_utils/android_pubkey.cpp`), base64-encoded.

use std::path::Path;

use anyhow::{Context, Result};
use base64::Engine as _;
use rsa::pkcs8::{DecodePrivateKey, EncodePrivateKey};
use rsa::traits::PublicKeyParts;
use rsa::PrivateKey;
use sha1::Sha1;

/// adbd's `ANDROID_PUBKEY_MODULUS_SIZE`: the key must be exactly 2048 bits.
const MODULUS_BYTES: usize = 256;
const MODULUS_WORDS: usize = MODULUS_BYTES / 4;

pub struct AdbKey {
    key: PrivateKey,
}

impl AdbKey {
    /// Loads the key from `path`, or creates and saves a new one.
    ///
    /// The key must stay the same between runs: it's what the TV remembered when the
    /// user chose "Always allow". A new key means a new prompt on the TV.
    pub fn load_or_create(path: &Path) -> Result<Self> {
        match std::fs::read(path) {
            Ok(der) => match PrivateKey::from_pkcs8_der(&der) {
                // adbd only takes 2048-bit keys; another size could never log in.
                Ok(key) if key.size() == MODULUS_BYTES => return Ok(Self { key }),
                _ => log::warn!("ADB key at {} is unusable; making a new one", path.display()),
            },
            // Only a missing file means "first run". Any other error (say, a permission
            // problem) must not replace the key the TV already trusts.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(e).with_context(|| format!("reading the ADB key at {}", path.display()));
            }
        }
        let key = Self::generate()?;
        let der = key.key.to_pkcs8_der().context("encoding the ADB key")?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).ok();
        }
        // Write a temporary file and rename it over the real one: a rename is atomic, so
        // a crash halfway through never leaves a half-written key behind.
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, der.as_bytes())
            .and_then(|()| std::fs::rename(&tmp, path))
            .with_context(|| format!("saving the ADB key to {}", path.display()))?;
        Ok(key)
    }

    pub fn generate() -> Result<Self> {
        // SysRng reads the OS's random source (getrandom(2) on Android).
        let key = PrivateKey::new(&mut getrandom::SysRng, MODULUS_BYTES * 8)
            .context("generating an RSA key")?;
        Ok(Self { key })
    }

    /// Signs adbd's 20-byte token.
    ///
    /// adbd checks it with `RSA_verify(NID_sha1, token, 20, ...)`: it treats the token as
    /// if it were already a SHA-1 digest. So we sign it as a pre-hashed SHA-1 value
    /// (PKCS#1 v1.5 with the SHA-1 DigestInfo prefix), without hashing it again.
    pub fn sign_token(&self, token: &[u8]) -> Result<Vec<u8>> {
        self.key
            .pkcs1v15_sign_prehash::<Sha1>(token)
            .context("signing the ADB token")
    }

    /// The public key as adbd wants it: base64 of the `RSAPublicKey` struct, a space,
    /// a name shown on the TV's prompt, and a trailing NUL.
    pub fn public_key_message(&self, name: &str) -> Vec<u8> {
        let public = self.key.as_public_key();
        let n_be = public.n_bytes();
        let e_be = public.e_bytes();
        let blob = android_pubkey(&n_be, &e_be);
        let mut out = base64::engine::general_purpose::STANDARD
            .encode(blob)
            .into_bytes();
        out.push(b' ');
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        out
    }
}

/// Builds Android's `RSAPublicKey` struct (all fields little-endian):
/// `u32 modulus_size_words; u32 n0inv; u8 modulus[256]; u8 rr[256]; u32 exponent;`
fn android_pubkey(n_be: &[u8], e_be: &[u8]) -> Vec<u8> {
    let n = words_le(n_be);
    let rr = r_squared_mod(&n);
    let n0inv = 0u32.wrapping_sub(inverse_mod_2_32(n[0]));
    let exponent = e_be.iter().fold(0u32, |acc, b| (acc << 8) | u32::from(*b));

    let mut out = Vec::with_capacity(4 + 4 + MODULUS_BYTES * 2 + 4);
    out.extend_from_slice(&(MODULUS_WORDS as u32).to_le_bytes());
    out.extend_from_slice(&n0inv.to_le_bytes());
    for w in &n {
        out.extend_from_slice(&w.to_le_bytes());
    }
    for w in &rr {
        out.extend_from_slice(&w.to_le_bytes());
    }
    out.extend_from_slice(&exponent.to_le_bytes());
    out
}

/// Big-endian bytes -> 64 little-endian u32 words (left-padded with zeros).
fn words_le(be: &[u8]) -> [u32; MODULUS_WORDS] {
    let be = if be.len() > MODULUS_BYTES { &be[be.len() - MODULUS_BYTES..] } else { be };
    let mut padded = [0u8; MODULUS_BYTES];
    padded[MODULUS_BYTES - be.len()..].copy_from_slice(be);
    let mut words = [0u32; MODULUS_WORDS];
    for (i, chunk) in padded.rchunks(4).enumerate() {
        words[i] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
    }
    words
}

/// x such that a * x == 1 (mod 2^32), for odd a. Newton's iteration doubles the number
/// of correct low bits each round: 1 -> 2 -> 4 -> ... -> 32 bits after 5 rounds.
fn inverse_mod_2_32(a: u32) -> u32 {
    let mut x: u32 = 1;
    for _ in 0..5 {
        x = x.wrapping_mul(2u32.wrapping_sub(a.wrapping_mul(x)));
    }
    x
}

/// R^2 mod n with R = 2^(32 * words), i.e. 2^4096 mod n for a 2048-bit n.
///
/// Computed by starting at 1 and doubling 4096 times, subtracting n whenever the value
/// reaches n. Slow by bignum standards (a few ms) but it runs once per connection and
/// needs no bignum library.
fn r_squared_mod(n: &[u32; MODULUS_WORDS]) -> [u32; MODULUS_WORDS] {
    // One spare word holds the bit shifted out of the top during doubling.
    let mut r = [0u32; MODULUS_WORDS + 1];
    r[0] = 1;
    for _ in 0..(MODULUS_WORDS * 32 * 2) {
        let mut carry = 0u32;
        for w in r.iter_mut() {
            let next = *w >> 31;
            *w = (*w << 1) | carry;
            carry = next;
        }
        if !less_than(&r, n) {
            subtract(&mut r, n);
        }
    }
    let mut out = [0u32; MODULUS_WORDS];
    out.copy_from_slice(&r[..MODULUS_WORDS]);
    out
}

fn less_than(r: &[u32; MODULUS_WORDS + 1], n: &[u32; MODULUS_WORDS]) -> bool {
    if r[MODULUS_WORDS] != 0 {
        return false;
    }
    for i in (0..MODULUS_WORDS).rev() {
        if r[i] != n[i] {
            return r[i] < n[i];
        }
    }
    false // equal
}

fn subtract(r: &mut [u32; MODULUS_WORDS + 1], n: &[u32; MODULUS_WORDS]) {
    let mut borrow = 0u64;
    for (i, word) in r.iter_mut().enumerate() {
        let rhs = u64::from(n.get(i).copied().unwrap_or(0)) + borrow;
        let lhs = u64::from(*word);
        if lhs >= rhs {
            *word = (lhs - rhs) as u32;
            borrow = 0;
        } else {
            *word = ((1u64 << 32) + lhs - rhs) as u32;
            borrow = 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverse_is_correct() {
        for a in [1u32, 3, 65537, 0xffff_ffff, 0x1234_5679] {
            assert_eq!(a.wrapping_mul(inverse_mod_2_32(a)), 1);
        }
    }

    #[test]
    fn r_squared_matches_slow_math() {
        // n = an odd 96-bit number; check against u128 arithmetic word by word.
        let n_val: u128 = 0x0000_0000_dead_beef_1234_5678_9abc_def1;
        let mut n = [0u32; MODULUS_WORDS];
        n[0] = n_val as u32;
        n[1] = (n_val >> 32) as u32;
        n[2] = (n_val >> 64) as u32;
        let rr = r_squared_mod(&n);
        // 2^4096 mod n, by repeated doubling in u128 (n < 2^96, so no overflow).
        let mut expect: u128 = 1;
        for _ in 0..4096 {
            expect = (expect * 2) % n_val;
        }
        let got = u128::from(rr[0]) | (u128::from(rr[1]) << 32) | (u128::from(rr[2]) << 64);
        assert_eq!(got, expect);
        assert!(rr[3..].iter().all(|w| *w == 0));
    }

    #[test]
    fn public_key_has_adb_layout_and_signature_verifies() {
        let key = AdbKey::generate().unwrap();
        let msg = key.public_key_message("test@host");
        assert_eq!(msg.last(), Some(&0));
        let text = std::str::from_utf8(&msg[..msg.len() - 1]).unwrap();
        let (b64, name) = text.split_once(' ').unwrap();
        assert_eq!(name, "test@host");
        let blob = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
        assert_eq!(blob.len(), 524);
        assert_eq!(u32::from_le_bytes(blob[0..4].try_into().unwrap()), 64);
        assert_eq!(u32::from_le_bytes(blob[520..524].try_into().unwrap()), 65537);
        // n0inv * n0 == -1 mod 2^32
        let n0inv = u32::from_le_bytes(blob[4..8].try_into().unwrap());
        let n0 = u32::from_le_bytes(blob[8..12].try_into().unwrap());
        assert_eq!(n0.wrapping_mul(n0inv), u32::MAX);

        let token = [7u8; 20];
        let sig = key.sign_token(&token).unwrap();
        assert_eq!(sig.len(), 256);
        key.key
            .as_public_key()
            .pkcs1v15_verify_prehash::<Sha1>(&token, &sig)
            .unwrap();
    }
}
