use aes::cipher::{KeyIvInit, StreamCipher};
use aes::Aes128;
use ccm::aead::{Aead, KeyInit, Payload};
use ccm::consts::{U12, U4};
use ccm::Ccm;
use core::fmt;
use ctr::Ctr128BE;
use hmac::{Hmac, Mac};
use sha2::Sha256;

type Aes128Ctr = Ctr128BE<Aes128>;
type Aes128Ccm = Ccm<Aes128, U4, U12>;
type HmacSha256 = Hmac<Sha256>;

pub const AUTH_KEY_LEN: usize = 16;
pub const NONCE_LEN: usize = 16;
pub const SIGNATURE_LEN: usize = 32;
pub const CCM_NONCE_LEN: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CryptoError {
    InvalidAuthKeyLength(usize),
    InvalidAuthKeyHex,
    InvalidNonceLength(usize),
    InvalidCcmInput,
    CcmAuthenticationFailed,
}

impl fmt::Display for CryptoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidAuthKeyLength(len) => {
                write!(
                    f,
                    "AuthKey must be 16 bytes / 32 hex characters, got {len} bytes"
                )
            }
            Self::InvalidAuthKeyHex => write!(f, "AuthKey contains non-hex characters"),
            Self::InvalidNonceLength(len) => write!(f, "nonce must be 16 bytes, got {len}"),
            Self::InvalidCcmInput => write!(f, "invalid AES-CCM key or nonce length"),
            Self::CcmAuthenticationFailed => write!(f, "AES-CCM authentication failed"),
        }
    }
}

impl std::error::Error for CryptoError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MiWearKeys {
    pub dec_key: [u8; 16],
    pub enc_key: [u8; 16],
    pub dec_nonce: [u8; 4],
    pub enc_nonce: [u8; 4],
}

pub fn parse_auth_key_hex(value: &str) -> Result<[u8; AUTH_KEY_LEN], CryptoError> {
    let value = value.trim();
    let value = value.strip_prefix("0x").unwrap_or(value);
    if value.len() != AUTH_KEY_LEN * 2 {
        return Err(CryptoError::InvalidAuthKeyLength(value.len() / 2));
    }
    let mut out = [0u8; AUTH_KEY_LEN];
    for (index, pair) in value.as_bytes().chunks_exact(2).enumerate() {
        let high = hex_nibble(pair[0]).ok_or(CryptoError::InvalidAuthKeyHex)?;
        let low = hex_nibble(pair[1]).ok_or(CryptoError::InvalidAuthKeyHex)?;
        out[index] = (high << 4) | low;
    }
    Ok(out)
}

fn hex_nibble(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

pub fn hmac_sha256(key: &[u8], parts: &[&[u8]]) -> [u8; SIGNATURE_LEN] {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key).expect("HMAC accepts any key length");
    for part in parts {
        mac.update(part);
    }
    mac.finalize().into_bytes().into()
}

pub fn verify_hmac_sha256(key: &[u8], parts: &[&[u8]], expected: &[u8]) -> bool {
    if expected.len() != SIGNATURE_LEN {
        return false;
    }
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key).expect("HMAC accepts any key length");
    for part in parts {
        mac.update(part);
    }
    mac.verify_slice(expected).is_ok()
}

pub fn miwear_kdf(
    auth_key: &[u8; AUTH_KEY_LEN],
    phone_nonce: &[u8; NONCE_LEN],
    watch_nonce: &[u8; NONCE_LEN],
) -> [u8; 64] {
    let mut init_key = [0u8; 32];
    init_key[..16].copy_from_slice(phone_nonce);
    init_key[16..].copy_from_slice(watch_nonce);

    let hmac_key = hmac_sha256(&init_key, &[auth_key]);
    let mut previous: Vec<u8> = Vec::new();
    let mut output = [0u8; 64];
    for (index, counter) in (1u8..=3).enumerate() {
        let block = hmac_sha256(
            &hmac_key,
            &[previous.as_slice(), b"miwear-auth", &[counter]],
        );
        let start = index * SIGNATURE_LEN;
        let end = (start + SIGNATURE_LEN).min(output.len());
        output[start..end].copy_from_slice(&block[..end - start]);
        previous = block.to_vec();
    }
    output
}

pub fn derive_miwear_keys(
    auth_key: &[u8; AUTH_KEY_LEN],
    phone_nonce: &[u8; NONCE_LEN],
    watch_nonce: &[u8; NONCE_LEN],
) -> MiWearKeys {
    let material = miwear_kdf(auth_key, phone_nonce, watch_nonce);
    let mut dec_key = [0u8; 16];
    let mut enc_key = [0u8; 16];
    let mut dec_nonce = [0u8; 4];
    let mut enc_nonce = [0u8; 4];
    dec_key.copy_from_slice(&material[0..16]);
    enc_key.copy_from_slice(&material[16..32]);
    dec_nonce.copy_from_slice(&material[32..36]);
    enc_nonce.copy_from_slice(&material[36..40]);
    MiWearKeys {
        dec_key,
        enc_key,
        dec_nonce,
        enc_nonce,
    }
}

pub fn aes128_ctr_crypt(key: &[u8; 16], iv: &[u8; 16], data: &[u8]) -> Vec<u8> {
    let mut output = data.to_vec();
    let mut cipher = Aes128Ctr::new(key.into(), iv.into());
    cipher.apply_keystream(&mut output);
    output
}

pub fn aes128_ccm_encrypt(
    key: &[u8; 16],
    nonce: &[u8; CCM_NONCE_LEN],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    let cipher = Aes128Ccm::new_from_slice(key).map_err(|_| CryptoError::InvalidCcmInput)?;
    cipher
        .encrypt(
            nonce.into(),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| CryptoError::CcmAuthenticationFailed)
}

pub fn aes128_ccm_decrypt(
    key: &[u8; 16],
    nonce: &[u8; CCM_NONCE_LEN],
    aad: &[u8],
    ciphertext: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    let cipher = Aes128Ccm::new_from_slice(key).map_err(|_| CryptoError::InvalidCcmInput)?;
    cipher
        .decrypt(
            nonce.into(),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| CryptoError::CcmAuthenticationFailed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(value: &str) -> Vec<u8> {
        (0..value.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&value[index..index + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn parses_auth_key_and_rejects_bad_lengths() {
        assert_eq!(
            parse_auth_key_hex("00112233445566778899AABBCCDDEEFF").unwrap(),
            [
                0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
                0xee, 0xff
            ]
        );
        assert_eq!(
            parse_auth_key_hex("abcd"),
            Err(CryptoError::InvalidAuthKeyLength(2))
        );
        assert_eq!(
            parse_auth_key_hex("zz112233445566778899aabbccddeeff"),
            Err(CryptoError::InvalidAuthKeyHex)
        );
    }

    #[test]
    fn kdf_is_deterministic_and_matches_independent_vector() {
        let auth_key = [0x42; 16];
        let phone_nonce = [0x11; 16];
        let watch_nonce = [0x22; 16];
        let first = miwear_kdf(&auth_key, &phone_nonce, &watch_nonce);
        let second = miwear_kdf(&auth_key, &phone_nonce, &watch_nonce);
        assert_eq!(first, second);
        assert_eq!(
            first.to_vec(),
            hex(
                "664bb443c0440e2da8d0571a34334b9c2cd8d8afe6d0678f6fe2095963acc14c\
                 596408b72e0deb0634d8a11f1196d4a3281a28448ea0c28b0cff75ec1ed8c6e1"
            )
        );

        let init_key = [&phone_nonce[..], &watch_nonce[..]].concat();
        let hmac_key = hmac_sha256(&init_key, &[&auth_key]);
        let block1 = hmac_sha256(&hmac_key, &[&[], b"miwear-auth", &[1]]);
        assert_eq!(&first[..32], &block1);
        let block2 = hmac_sha256(&hmac_key, &[&block1, b"miwear-auth", &[2]]);
        assert_eq!(&first[32..64], &block2[..32]);
    }

    #[test]
    fn hmac_verification_accepts_only_matching_signature() {
        let signature = hmac_sha256(b"key", &[b"one", b"two"]);
        assert!(verify_hmac_sha256(b"key", &[b"one", b"two"], &signature));
        assert!(!verify_hmac_sha256(b"key", &[b"one", b"three"], &signature));
    }

    #[test]
    fn aes_ctr_matches_nist_sp_800_38a_vector() {
        let key: [u8; 16] = hex("2b7e151628aed2a6abf7158809cf4f3c").try_into().unwrap();
        let iv: [u8; 16] = hex("f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff").try_into().unwrap();
        let plaintext = hex("6bc1bee22e409f96e93d7e117393172a");
        let expected = hex("874d6191b620e3261bef6864990db6ce");
        assert_eq!(aes128_ctr_crypt(&key, &iv, &plaintext), expected);
    }

    #[test]
    fn aes_ccm_roundtrips_with_four_byte_tag() {
        let key = [0x33; 16];
        let nonce = [0x44; 12];
        let plaintext = b"kairo-node companion device";
        let encrypted = aes128_ccm_encrypt(&key, &nonce, &[], plaintext).unwrap();
        assert_eq!(encrypted.len(), plaintext.len() + 4);
        assert_eq!(
            aes128_ccm_decrypt(&key, &nonce, &[], &encrypted).unwrap(),
            plaintext
        );
        let mut tampered = encrypted;
        tampered[0] ^= 1;
        assert_eq!(
            aes128_ccm_decrypt(&key, &nonce, &[], &tampered),
            Err(CryptoError::CcmAuthenticationFailed)
        );
    }
}
