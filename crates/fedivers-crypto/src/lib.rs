use anyhow::{anyhow, bail, Context, Result};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use chacha20poly1305::{
    aead::{Aead, KeyInit},
    Key, XChaCha20Poly1305, XNonce,
};
use zeroize::Zeroizing;

/// Paramètres Argon2id : 32 MiB, 3 passes, 1 thread.
const MEMORY_KIB: u32 = 32 * 1024;
const TIME_COST: u32 = 3;
const PARALLELISM: u32 = 1;
const KEY_LEN: usize = 32;
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 24;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sealed {
    pub salt: String,
    pub nonce: String,
    pub ciphertext: String,
}

pub fn seal(password: &str, plaintext: &[u8]) -> Result<Sealed> {
    let salt: [u8; SALT_LEN] = rand::random();
    let key = derive_key(password, &salt)?;
    let cipher = XChaCha20Poly1305::new(Key::from_slice(&*key));
    let nonce_bytes: [u8; NONCE_LEN] = rand::random();
    let nonce = XNonce::from_slice(&nonce_bytes);
    let ciphertext = cipher
        .encrypt(nonce, plaintext)
        .map_err(|_| anyhow!("chiffrement impossible"))?;

    Ok(Sealed {
        salt: STANDARD.encode(salt),
        nonce: STANDARD.encode(nonce_bytes),
        ciphertext: STANDARD.encode(ciphertext),
    })
}

pub fn open(
    password: &str,
    salt: &str,
    nonce: &str,
    ciphertext: &str,
) -> Result<Zeroizing<Vec<u8>>> {
    let salt = STANDARD.decode(salt).context("sel invalide")?;
    let nonce = STANDARD.decode(nonce).context("nonce invalide")?;
    let ciphertext = STANDARD.decode(ciphertext).context("chiffré invalide")?;
    if salt.len() != SALT_LEN || nonce.len() != NONCE_LEN {
        bail!("coffre invalide");
    }

    let key = derive_key(password, &salt)?;
    let cipher = XChaCha20Poly1305::new(Key::from_slice(&*key));
    let plaintext = cipher
        .decrypt(XNonce::from_slice(&nonce), ciphertext.as_ref())
        .map_err(|_| anyhow!("phrase secrète incorrecte"))?;
    Ok(Zeroizing::new(plaintext))
}

fn derive_key(password: &str, salt: &[u8]) -> Result<Zeroizing<[u8; KEY_LEN]>> {
    let params = Params::new(MEMORY_KIB, TIME_COST, PARALLELISM, Some(KEY_LEN))
        .map_err(|error| anyhow!("paramètres Argon2 invalides : {error}"))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    argon
        .hash_password_into(password.as_bytes(), salt, &mut *key)
        .map_err(|error| anyhow!("dérivation Argon2 : {error}"))?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_and_open_roundtrip() {
        let sealed = seal("phrase secrète", b"contenu confidentiel").unwrap();
        let opened = open(
            "phrase secrète",
            &sealed.salt,
            &sealed.nonce,
            &sealed.ciphertext,
        )
        .unwrap();
        assert_eq!(&*opened, b"contenu confidentiel");
    }

    #[test]
    fn wrong_password_is_rejected() {
        let sealed = seal("bonne phrase", b"secret").unwrap();
        assert!(open("mauvaise", &sealed.salt, &sealed.nonce, &sealed.ciphertext).is_err());
    }

    #[test]
    fn tampered_ciphertext_is_rejected() {
        let sealed = seal("phrase", b"secret").unwrap();
        let mut bytes = STANDARD.decode(&sealed.ciphertext).unwrap();
        bytes[0] ^= 0xff;
        let tampered = STANDARD.encode(bytes);
        assert!(open("phrase", &sealed.salt, &sealed.nonce, &tampered).is_err());
    }
}
