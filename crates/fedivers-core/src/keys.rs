use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use rand::rngs::OsRng;
#[cfg(feature = "transport")]
use rsa::pkcs1v15::SigningKey as RsaSigningKey;
#[cfg(feature = "transport")]
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePrivateKey, EncodePublicKey, LineEnding};
#[cfg(feature = "transport")]
use rsa::signature::SignatureEncoding;
#[cfg(feature = "transport")]
use rsa::{RsaPrivateKey, RsaPublicKey};
#[cfg(feature = "transport")]
use sha2::Sha256;

/// Clé d'identité de l'utilisateur. Elle vit dans le client.
#[derive(Clone)]
pub struct IdentityKey {
    signing: SigningKey,
}

impl IdentityKey {
    pub fn generate() -> Self {
        Self {
            signing: SigningKey::generate(&mut OsRng),
        }
    }

    pub fn from_secret_bytes(bytes: [u8; 32]) -> Self {
        Self {
            signing: SigningKey::from_bytes(&bytes),
        }
    }

    pub fn from_base64(value: &str) -> Result<Self> {
        let decoded = STANDARD
            .decode(value.trim())
            .context("clé d'identité : base64 invalide")?;
        let bytes: [u8; 32] = decoded
            .try_into()
            .map_err(|_| anyhow!("clé d'identité : 32 octets attendus"))?;
        Ok(Self::from_secret_bytes(bytes))
    }

    pub fn secret_bytes(&self) -> [u8; 32] {
        self.signing.to_bytes()
    }

    pub fn secret_base64(&self) -> String {
        STANDARD.encode(self.secret_bytes())
    }

    pub fn verifying(&self) -> VerifyingKey {
        self.signing.verifying_key()
    }

    pub fn multibase(&self) -> String {
        ed25519_multibase(&self.verifying())
    }

    pub fn sign(&self, message: &[u8]) -> Signature {
        self.signing.sign(message)
    }
}

/// Encodage Multikey (FEP-521a) : multicodec `0xed01` + clé, base58btc.
pub fn ed25519_multibase(key: &VerifyingKey) -> String {
    let mut bytes = Vec::with_capacity(34);
    bytes.extend_from_slice(&[0xed, 0x01]);
    bytes.extend_from_slice(key.as_bytes());
    format!("z{}", bs58::encode(bytes).into_string())
}

pub fn parse_ed25519_multibase(value: &str) -> Result<VerifyingKey> {
    let raw = value
        .strip_prefix('z')
        .ok_or_else(|| anyhow!("multikey : préfixe base58btc 'z' attendu"))?;
    let bytes = bs58::decode(raw)
        .into_vec()
        .context("multikey : base58 invalide")?;
    if bytes.len() != 34 || bytes[0] != 0xed || bytes[1] != 0x01 {
        bail!("multikey : préfixe Ed25519 0xed01 attendu");
    }
    let key: [u8; 32] = bytes[2..]
        .try_into()
        .map_err(|_| anyhow!("multikey : clé de 32 octets attendue"))?;
    VerifyingKey::from_bytes(&key).map_err(|e| anyhow!("multikey : clé invalide ({e})"))
}

#[cfg(feature = "transport")]
pub fn generate_transport_key() -> Result<RsaPrivateKey> {
    RsaPrivateKey::new(&mut OsRng, 2048).context("génération de la clé RSA")
}

#[cfg(feature = "transport")]
pub fn transport_public_pem(key: &RsaPrivateKey) -> Result<String> {
    Ok(key
        .to_public_key()
        .to_public_key_pem(LineEnding::LF)
        .context("encodage PEM de la clé publique RSA")?)
}

#[cfg(feature = "transport")]
pub fn transport_private_pem(key: &RsaPrivateKey) -> Result<String> {
    Ok(key
        .to_pkcs8_pem(LineEnding::LF)
        .context("encodage PEM de la clé privée RSA")?
        .to_string())
}

#[cfg(feature = "transport")]
pub fn transport_from_private_pem(pem: &str) -> Result<RsaPrivateKey> {
    RsaPrivateKey::from_pkcs8_pem(pem).context("lecture de la clé privée RSA")
}

#[cfg(feature = "transport")]
pub fn transport_from_public_pem(pem: &str) -> Result<RsaPublicKey> {
    RsaPublicKey::from_public_key_pem(pem).context("lecture de la clé publique RSA")
}

#[cfg(feature = "transport")]
pub fn rsa_sign(key: &RsaPrivateKey, message: &[u8]) -> Vec<u8> {
    RsaSigningKey::<Sha256>::new(key.clone())
        .sign(message)
        .to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multibase_roundtrip() {
        let key = IdentityKey::generate();
        let encoded = key.multibase();
        assert!(encoded.starts_with("z6Mk"));
        let decoded = parse_ed25519_multibase(&encoded).unwrap();
        assert_eq!(decoded, key.verifying());
    }

    #[test]
    fn multibase_rejects_wrong_prefix() {
        assert!(parse_ed25519_multibase("z1111").is_err());
        assert!(parse_ed25519_multibase("6Mk").is_err());
    }

    #[test]
    fn identity_base64_roundtrip() {
        let key = IdentityKey::generate();
        let restored = IdentityKey::from_base64(&key.secret_base64()).unwrap();
        assert_eq!(restored.verifying(), key.verifying());
    }
}
