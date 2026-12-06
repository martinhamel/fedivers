use anyhow::{anyhow, bail, Context, Result};
use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::keys::IdentityKey;

pub const CRYPTOSUITE: &str = "eddsa-jcs-2022";
pub const PROOF_TYPE: &str = "DataIntegrityProof";

/// Ajoute une preuve FEP-8b32 (`eddsa-jcs-2022`) au document.
///
/// La preuve reprend le `@context` du document, comme l'exige l'algorithme
/// (étape 2 de la section 3.3.1) et comme l'implémente Mastodon.
pub fn sign_document(
    document: &mut Value,
    key: &IdentityKey,
    verification_method: &str,
) -> Result<()> {
    sign_document_at(document, key, verification_method, chrono::Utc::now())
}

/// Variante déterministe de [`sign_document`], utile pour les vecteurs de test.
pub fn sign_document_at(
    document: &mut Value,
    key: &IdentityKey,
    verification_method: &str,
    created: chrono::DateTime<chrono::Utc>,
) -> Result<()> {
    let mut unsecured = document
        .as_object()
        .ok_or_else(|| anyhow!("le document doit être un objet JSON"))?
        .clone();
    unsecured.remove("proof");

    let mut proof = json!({
        "type": PROOF_TYPE,
        "cryptosuite": CRYPTOSUITE,
        "verificationMethod": verification_method,
        "proofPurpose": "assertionMethod",
        "created": created.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    });
    if let Some(context) = unsecured.get("@context") {
        proof["@context"] = context.clone();
    }

    let data = signing_data(&proof, &Value::Object(unsecured.clone()))?;
    let signature = key.sign(&data);
    proof["proofValue"] = Value::String(format!(
        "z{}",
        bs58::encode(signature.to_bytes()).into_string()
    ));

    let map = document.as_object_mut().expect("objet vérifié");
    map.remove("proof");
    map.insert("proof".to_string(), proof);
    Ok(())
}

/// Vérifie une preuve FEP-8b32. `resolve` reçoit le `verificationMethod`.
pub fn verify_document<F>(document: &Value, resolve: F) -> Result<VerifiedProof>
where
    F: FnOnce(&str) -> Option<VerifyingKey>,
{
    let secured = document
        .as_object()
        .ok_or_else(|| anyhow!("le document doit être un objet JSON"))?;
    let proof = secured
        .get("proof")
        .and_then(Value::as_object)
        .ok_or_else(|| anyhow!("preuve absente"))?;

    if proof.get("type").and_then(Value::as_str) != Some(PROOF_TYPE) {
        bail!("type de preuve inattendu");
    }
    if proof.get("cryptosuite").and_then(Value::as_str) != Some(CRYPTOSUITE) {
        bail!("cryptosuite non supportée");
    }
    let purpose = proof
        .get("proofPurpose")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("proofPurpose absent"))?;
    let verification_method = proof
        .get("verificationMethod")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("verificationMethod absent"))?;
    let proof_value = proof
        .get("proofValue")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("proofValue absent"))?;

    let signature = decode_proof_value(proof_value)?;

    let mut unsecured = Value::Object(secured.clone());
    unsecured
        .as_object_mut()
        .expect("objet")
        .remove("proof");

    // Étape 4 de 3.3.2 : le contexte de la preuve doit préfixer celui du
    // document, puis le document est canonisé avec le contexte de la preuve.
    if let Some(context) = proof.get("@context") {
        let proof_context = context
            .as_array()
            .ok_or_else(|| anyhow!("le @context de la preuve doit être un tableau"))?;
        let document_context = unsecured
            .get("@context")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("le @context du document doit être un tableau"))?;
        if !document_context.starts_with(proof_context) {
            bail!("le @context du document ne commence pas par celui de la preuve");
        }
        unsecured["@context"] = context.clone();
    }

    let mut proof_config = proof.clone();
    proof_config.remove("proofValue");

    let data = signing_data(&Value::Object(proof_config), &unsecured)?;
    let verifier = resolve(verification_method)
        .ok_or_else(|| anyhow!("méthode de vérification inconnue : {verification_method}"))?;
    let signature = Signature::from_bytes(&signature);
    verifier
        .verify_strict(&data, &signature)
        .map_err(|e| anyhow!("preuve invalide : {e}"))?;

    Ok(VerifiedProof {
        verification_method: verification_method.to_string(),
        proof_purpose: purpose.to_string(),
    })
}

pub struct VerifiedProof {
    pub verification_method: String,
    pub proof_purpose: String,
}

fn signing_data(proof_config: &Value, unsecured_document: &Value) -> Result<[u8; 64]> {
    let proof_bytes = serde_jcs::to_vec(proof_config).context("canonicalisation de la preuve")?;
    let document_bytes =
        serde_jcs::to_vec(unsecured_document).context("canonicalisation du document")?;

    let mut data = [0u8; 64];
    data[..32].copy_from_slice(&Sha256::digest(&proof_bytes));
    data[32..].copy_from_slice(&Sha256::digest(&document_bytes));
    Ok(data)
}

fn decode_proof_value(value: &str) -> Result<[u8; 64]> {
    let raw = value
        .strip_prefix('z')
        .ok_or_else(|| anyhow!("proofValue : préfixe base58btc 'z' attendu"))?;
    let bytes = bs58::decode(raw)
        .into_vec()
        .context("proofValue : base58 invalide")?;
    bytes
        .try_into()
        .map_err(|_| anyhow!("proofValue : signature de 64 octets attendue"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> (IdentityKey, String) {
        let key = IdentityKey::generate();
        let vm = "https://relay.test/users/alice#identity".to_string();
        (key, vm)
    }

    fn note() -> Value {
        json!({
            "@context": ["https://www.w3.org/ns/activitystreams"],
            "id": "https://relay.test/objects/01HX",
            "type": "Note",
            "attributedTo": "https://relay.test/users/alice",
            "content": "Bonjour",
        })
    }

    #[test]
    fn sign_and_verify() {
        let (key, vm) = key();
        let mut document = note();
        sign_document(&mut document, &key, &vm).unwrap();

        let verifier = key.verifying();
        let vm_clone = vm.clone();
        let verified =
            verify_document(&document, |method| (method == vm_clone).then_some(verifier)).unwrap();
        assert_eq!(verified.verification_method, vm);
        assert_eq!(verified.proof_purpose, "assertionMethod");
    }

    #[test]
    fn rejects_tampering() {
        let (key, vm) = key();
        let mut document = note();
        sign_document(&mut document, &key, &vm).unwrap();
        document["content"] = json!("Message modifié");

        let verifier = key.verifying();
        assert!(
            verify_document(&document, |method| (method == vm).then_some(verifier)).is_err()
        );
    }

    #[test]
    fn rejects_wrong_key() {
        let (key, vm) = key();
        let mut document = note();
        sign_document(&mut document, &key, &vm).unwrap();

        let other = IdentityKey::generate().verifying();
        assert!(verify_document(&document, |_| Some(other)).is_err());
    }

    #[test]
    fn verifies_fep_8b32_test_vector() {
        // Vecteur officiel FEP-8b32 (signé avec ed25519-jcs-2022).
        let document: Value = serde_json::from_str(
            r#"{
                "@context": [
                    "https://www.w3.org/ns/activitystreams",
                    "https://w3id.org/security/data-integrity/v2"
                ],
                "id": "https://server.example/activities/1",
                "type": "Create",
                "actor": "https://server.example/users/alice",
                "object": {
                    "id": "https://server.example/objects/1",
                    "type": "Note",
                    "attributedTo": "https://server.example/users/alice",
                    "content": "Hello world",
                    "location": {
                        "type": "Place",
                        "longitude": -71.184902,
                        "latitude": 25.273962
                    }
                },
                "proof": {
                    "@context": [
                        "https://www.w3.org/ns/activitystreams",
                        "https://w3id.org/security/data-integrity/v2"
                    ],
                    "type": "DataIntegrityProof",
                    "cryptosuite": "eddsa-jcs-2022",
                    "verificationMethod": "https://server.example/users/alice#ed25519-key",
                    "proofPurpose": "assertionMethod",
                    "proofValue": "z42ffGu6AUKPCFcFPiabmUvnGLPJzC7e4DGWC52NUasSSH37UMa9c58tdgVszUcZfytxa4fQ5TYHaJENCxUDe9SdL",
                    "created": "2023-02-24T23:36:38Z"
                }
            }"#,
        )
        .unwrap();

        let key = crate::keys::parse_ed25519_multibase(
            "z6MkrJVnaZkeFzdQyMZu1cgjg7k1pZZ6pvBQ7XJPt4swbTQ2",
        )
        .unwrap();
        let verified = verify_document(&document, |method| {
            (method == "https://server.example/users/alice#ed25519-key").then_some(key)
        })
        .expect("le vecteur FEP-8b32 doit être accepté");
        assert_eq!(
            verified.verification_method,
            "https://server.example/users/alice#ed25519-key"
        );
    }

    #[test]
    fn signs_fep_8b32_test_vector() {
        // Clé secrète Multikey du vecteur officiel : 0x8026 (ed25519-priv) + 32 octets.
        let secret = bs58::decode("3u2en7t5LR2WtQH5PfFqMqwVHBeXouLzo6haApm8XHqvjxq")
            .into_vec()
            .unwrap();
        assert_eq!(secret.len(), 34);
        assert_eq!(&secret[..2], &[0x80, 0x26]);

        let key = IdentityKey::from_secret_bytes(secret[2..].try_into().unwrap());
        assert_eq!(
            key.multibase(),
            "z6MkrJVnaZkeFzdQyMZu1cgjg7k1pZZ6pvBQ7XJPt4swbTQ2"
        );

        let created = chrono::DateTime::parse_from_rfc3339("2023-02-24T23:36:38Z")
            .unwrap()
            .with_timezone(&chrono::Utc);

        let mut document = json!({
            "@context": [
                "https://www.w3.org/ns/activitystreams",
                "https://w3id.org/security/data-integrity/v2"
            ],
            "id": "https://server.example/activities/1",
            "type": "Create",
            "actor": "https://server.example/users/alice",
            "object": {
                "id": "https://server.example/objects/1",
                "type": "Note",
                "attributedTo": "https://server.example/users/alice",
                "content": "Hello world",
                "location": {
                    "type": "Place",
                    "longitude": -71.184902,
                    "latitude": 25.273962
                }
            }
        });

        sign_document_at(
            &mut document,
            &key,
            "https://server.example/users/alice#ed25519-key",
            created,
        )
        .unwrap();

        assert_eq!(
            document["proof"]["proofValue"],
            "z42ffGu6AUKPCFcFPiabmUvnGLPJzC7e4DGWC52NUasSSH37UMa9c58tdgVszUcZfytxa4fQ5TYHaJENCxUDe9SdL"
        );
    }

    #[test]
    fn rejects_string_context_in_proof() {
        let (key, vm) = key();
        let mut document = note();
        document["@context"] = json!("https://www.w3.org/ns/activitystreams");
        sign_document(&mut document, &key, &vm).unwrap();

        let verifier = key.verifying();
        assert!(
            verify_document(&document, |method| (method == vm).then_some(verifier)).is_err()
        );
    }
}
