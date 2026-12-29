//! Hex encoding and Ed25519 signing and verification domains for vault bundles and revocations.

use ring::digest::{SHA256, digest};
use ring::rand::SystemRandom;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};

use crate::vault::error::{VaultError, VaultErrorKind};

pub const BUNDLE_DOMAIN: &[u8] = b"nearnet-bundle-v1\0";
pub const REVOCATION_DOMAIN: &[u8] = b"nearnet-revocation-v1\0";

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn hex_decode(s: &str) -> Result<Vec<u8>, VaultError> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) {
        return Err(VaultError::new(VaultErrorKind::Operation, "odd hex length"));
    }
    let bytes = s.as_bytes();
    let val = |c: u8| -> Result<u8, VaultError> {
        match c {
            b'0'..=b'9' => Ok(c - b'0'),
            b'a'..=b'f' => Ok(c - b'a' + 10),
            b'A'..=b'F' => Ok(c - b'A' + 10),
            _ => Err(VaultError::new(
                VaultErrorKind::Operation,
                format!("invalid hex byte: {}", c as char),
            )),
        }
    };
    let mut out = Vec::with_capacity(s.len() / 2);
    for i in (0..s.len()).step_by(2) {
        out.push((val(bytes[i])? << 4) | val(bytes[i + 1])?);
    }
    Ok(out)
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex_encode(digest(&SHA256, data).as_ref())
}

pub fn generate_keypair_hex() -> Result<(String, String), VaultError> {
    let rng = SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng)
        .map_err(|_| VaultError::new(VaultErrorKind::Operation, "ed25519 keygen failed"))?;
    let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
        .map_err(|_| VaultError::new(VaultErrorKind::Operation, "ed25519 parse failed"))?;
    Ok((hex_encode(pkcs8.as_ref()), hex_encode(kp.public_key().as_ref())))
}

pub fn sign_domain(pkcs8_hex: &str, domain: &[u8], body: &[u8]) -> Result<String, VaultError> {
    let pkcs8 = hex_decode(pkcs8_hex)?;
    let kp = Ed25519KeyPair::from_pkcs8(&pkcs8)
        .map_err(|_| VaultError::new(VaultErrorKind::Operation, "invalid pkcs8 key"))?;
    let mut msg = Vec::with_capacity(domain.len() + body.len());
    msg.extend_from_slice(domain);
    msg.extend_from_slice(body);
    Ok(hex_encode(kp.sign(&msg).as_ref()))
}

pub fn verify_domain(
    public_key_hex: &str,
    domain: &[u8],
    body: &[u8],
    signature_hex: &str,
) -> Result<(), VaultError> {
    let pub_bytes = hex_decode(public_key_hex)?;
    let sig_bytes = hex_decode(signature_hex)?;
    let mut msg = Vec::with_capacity(domain.len() + body.len());
    msg.extend_from_slice(domain);
    msg.extend_from_slice(body);
    let pk = UnparsedPublicKey::new(&ED25519, &pub_bytes);
    pk.verify(&msg, &sig_bytes).map_err(|_| {
        VaultError::new(VaultErrorKind::InvalidSignature, "signature verification failed")
    })
}
