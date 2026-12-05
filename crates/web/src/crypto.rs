//! Chiffrement de la clé OpenRouter et hachage des mots de passe.

use aes_gcm::aead::{Aead, Generate, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use anyhow::{Context, anyhow};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;

const NONCE_LEN: usize = 12;

pub fn parse_master_key(encoded: &str) -> anyhow::Result<[u8; 32]> {
    let bytes = STANDARD
        .decode(encoded.trim())
        .context("MASTER_KEY n'est pas du base64")?;
    bytes
        .try_into()
        .map_err(|_| anyhow!("MASTER_KEY doit faire 32 octets (openssl rand -base64 32)"))
}

/// Renvoie `nonce || chiffré`. `owner` lie le chiffré à son utilisateur.
pub fn encrypt(key: &[u8; 32], owner: &[u8], plain: &str) -> anyhow::Result<Vec<u8>> {
    let cipher = Aes256Gcm::new(key.into());
    let nonce = Nonce::generate();
    let payload = Payload {
        msg: plain.as_bytes(),
        aad: owner,
    };
    let sealed = cipher
        .encrypt(&nonce, payload)
        .map_err(|_| anyhow!("chiffrement impossible"))?;
    Ok([nonce.as_slice(), &sealed].concat())
}

pub fn decrypt(key: &[u8; 32], owner: &[u8], data: &[u8]) -> anyhow::Result<String> {
    let (nonce, sealed) = data
        .split_at_checked(NONCE_LEN)
        .context("donnée chiffrée tronquée")?;
    let nonce = Nonce::try_from(nonce).map_err(|_| anyhow!("nonce invalide"))?;
    let payload = Payload {
        msg: sealed,
        aad: owner,
    };
    let plain = Aes256Gcm::new(key.into())
        .decrypt(&nonce, payload)
        .map_err(|_| anyhow!("déchiffrement impossible (MASTER_KEY changée ?)"))?;
    Ok(String::from_utf8(plain)?)
}

pub fn hash_password(password: &str) -> anyhow::Result<String> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| anyhow!("hachage impossible : {e}"))
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| {
        Argon2::default()
            .verify_password(password.as_bytes(), &h)
            .is_ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encryption_round_trip_is_bound_to_key_and_owner() {
        let key = [7; 32];
        let sealed = encrypt(&key, b"alice", "sk-secret").unwrap();
        assert!(!sealed.windows(9).any(|w| w == b"sk-secret"));
        assert_ne!(sealed, encrypt(&key, b"alice", "sk-secret").unwrap());
        assert_eq!(decrypt(&key, b"alice", &sealed).unwrap(), "sk-secret");
        assert!(decrypt(&key, b"bob", &sealed).is_err());
        assert!(decrypt(&[8; 32], b"alice", &sealed).is_err());
        assert!(decrypt(&key, b"alice", &sealed[..5]).is_err());
    }

    #[test]
    fn passwords() {
        let hash = hash_password("correct horse").unwrap();
        assert!(verify_password("correct horse", &hash));
        assert!(!verify_password("wrong", &hash));
    }
}
