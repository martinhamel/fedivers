use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use http::HeaderMap;
#[cfg(feature = "transport")]
use rsa::pkcs1v15::{Signature as RsaSignature, SigningKey, VerifyingKey};
#[cfg(feature = "transport")]
use rsa::signature::{SignatureEncoding, Signer, Verifier};
#[cfg(feature = "transport")]
use rsa::{RsaPrivateKey, RsaPublicKey};
use sha2::{Digest, Sha256};
use url::Url;

pub const SIGNATURE_ALGORITHM: &str = "rsa-sha256";
#[cfg(feature = "transport")]
pub const COVERED_HEADERS: &[&str] = &[
    "(request-target)",
    "host",
    "date",
    "digest",
    "content-type",
];

pub fn digest_header(body: &[u8]) -> String {
    format!("SHA-256={}", STANDARD.encode(Sha256::digest(body)))
}

pub fn http_date_now() -> String {
    chrono::Utc::now()
        .format("%a, %d %b %Y %H:%M:%S GMT")
        .to_string()
}

pub fn host_header(url: &Url) -> Result<String> {
    let host = url
        .host_str()
        .ok_or_else(|| anyhow!("URL sans hôte : {url}"))?;
    match url.port() {
        Some(port) => Ok(format!("{host}:{port}")),
        None => Ok(host.to_string()),
    }
}

pub fn path_and_query(url: &Url) -> String {
    match url.query() {
        Some(query) => format!("{}?{}", url.path(), query),
        None => url.path().to_string(),
    }
}

/// Construit l'en-tête `Signature` et les en-têtes signés pour une requête
/// sortante. La `Date` est fournie par l'appelant pour rester maître de l'horloge.
#[cfg(feature = "transport")]
pub fn sign_request(
    key: &RsaPrivateKey,
    key_id: &str,
    method: &str,
    url: &Url,
    body: &[u8],
    date: &str,
) -> Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    headers.insert("host", host_header(url)?.parse()?);
    headers.insert("date", date.parse()?);
    headers.insert("digest", digest_header(body).parse()?);
    headers.insert("content-type", "application/activity+json".parse()?);

    let signing_string = build_signing_string(
        method,
        &path_and_query(url),
        &headers,
        COVERED_HEADERS,
    )?;
    let signature = SigningKey::<Sha256>::new(key.clone()).sign(signing_string.as_bytes());

    let signature_header = format!(
        "keyId=\"{key_id}\",algorithm=\"{SIGNATURE_ALGORITHM}\",headers=\"{}\",signature=\"{}\"",
        COVERED_HEADERS.join(" "),
        STANDARD.encode(signature.to_bytes())
    );
    headers.insert("signature", signature_header.parse()?);
    Ok(headers)
}

/// Signe une requête GET (fetch d'acteur en mode authorized fetch).
#[cfg(feature = "transport")]
pub fn sign_get_request(
    key: &RsaPrivateKey,
    key_id: &str,
    url: &Url,
    date: &str,
) -> Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    headers.insert("host", host_header(url)?.parse()?);
    headers.insert("date", date.parse()?);

    let covered = ["(request-target)", "host", "date"];
    let signing_string = build_signing_string("GET", &path_and_query(url), &headers, &covered)?;
    let signature = SigningKey::<Sha256>::new(key.clone()).sign(signing_string.as_bytes());

    let signature_header = format!(
        "keyId=\"{key_id}\",algorithm=\"{SIGNATURE_ALGORITHM}\",headers=\"{}\",signature=\"{}\"",
        covered.join(" "),
        STANDARD.encode(signature.to_bytes())
    );
    headers.insert("signature", signature_header.parse()?);
    Ok(headers)
}

/// Vérifie une requête entrante à partir de l'en-tête `Signature`.
#[cfg(feature = "transport")]
pub fn verify_request(
    public_key: &RsaPublicKey,
    method: &str,
    path_and_query: &str,
    headers: &HeaderMap,
    signature: &ParsedSignature,
) -> Result<()> {
    let signing_string =
        build_signing_string(method, path_and_query, headers, &signature.headers)?;
    let raw = STANDARD
        .decode(&signature.signature)
        .context("signature HTTP : base64 invalide")?;
    let signature = RsaSignature::try_from(raw.as_slice())
        .map_err(|e| anyhow!("signature HTTP : format invalide ({e})"))?;
    VerifyingKey::<Sha256>::new(public_key.clone())
        .verify(signing_string.as_bytes(), &signature)
        .map_err(|e| anyhow!("signature HTTP invalide : {e}"))?;
    Ok(())
}

pub fn build_signing_string<S: AsRef<str>>(
    method: &str,
    path_and_query: &str,
    headers: &HeaderMap,
    covered: &[S],
) -> Result<String> {
    let mut lines = Vec::with_capacity(covered.len());
    for name in covered {
        let name = name.as_ref();
        let line = match name {
            "(request-target)" => format!(
                "(request-target): {} {}",
                method.to_ascii_lowercase(),
                path_and_query
            ),
            "(created)" | "(expires)" => {
                bail!("les pseudo-en-têtes (created)/(expires) ne sont pas supportés")
            }
            other => {
                let value = headers
                    .get(other)
                    .ok_or_else(|| anyhow!("en-tête signé manquant : {other}"))?
                    .to_str()
                    .context("en-tête non UTF-8")?;
                format!("{other}: {}", value.trim())
            }
        };
        lines.push(line);
    }
    Ok(lines.join("\n"))
}

#[derive(Debug, Clone)]
pub struct ParsedSignature {
    pub key_id: String,
    pub algorithm: String,
    pub headers: Vec<String>,
    pub signature: String,
}

pub fn parse_signature_header(value: &str) -> Result<ParsedSignature> {
    let mut key_id = None;
    let mut algorithm = None;
    let mut headers = None;
    let mut signature = None;

    for part in value.split(',') {
        let (name, raw) = part
            .split_once('=')
            .ok_or_else(|| anyhow!("en-tête Signature malformé"))?;
        let name = name.trim();
        let raw = raw.trim().trim_matches('"');
        match name {
            "keyId" => key_id = Some(raw.to_string()),
            "algorithm" => algorithm = Some(raw.to_string()),
            "headers" => headers = Some(raw.to_string()),
            "signature" => signature = Some(raw.to_string()),
            _ => {}
        }
    }

    let headers = headers
        .unwrap_or_else(|| "(request-target) host date".to_string())
        .split_whitespace()
        .map(ToString::to_string)
        .collect();

    Ok(ParsedSignature {
        key_id: key_id.ok_or_else(|| anyhow!("Signature : keyId absent"))?,
        algorithm: algorithm.unwrap_or_else(|| SIGNATURE_ALGORITHM.to_string()),
        headers,
        signature: signature.ok_or_else(|| anyhow!("Signature : signature absente"))?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "transport")]
    use crate::keys::{generate_transport_key, transport_from_public_pem, transport_public_pem};

    #[test]
    fn signature_header_roundtrip() {
        let header = parse_signature_header(
            r#"keyId="https://relay.test/users/alice#main-key",algorithm="rsa-sha256",headers="(request-target) host date digest",signature="abc=="#,
        )
        .unwrap();
        assert_eq!(header.key_id, "https://relay.test/users/alice#main-key");
        assert_eq!(header.algorithm, "rsa-sha256");
        assert_eq!(
            header.headers,
            vec!["(request-target)", "host", "date", "digest"]
        );
        assert_eq!(header.signature, "abc==");
    }

    #[cfg(feature = "transport")]
    #[test]
    fn sign_and_verify_request() {
        let private = generate_transport_key().unwrap();
        let public_pem = transport_public_pem(&private).unwrap();
        let public = transport_from_public_pem(&public_pem).unwrap();

        let url = Url::parse("https://mastodon.test/users/bob/inbox").unwrap();
        let body = br#"{"type":"Create"}"#;
        let date = http_date_now();
        let headers = sign_request(
            &private,
            "https://relay.test/users/alice#main-key",
            "POST",
            &url,
            body,
            &date,
        )
        .unwrap();

        let parsed = parse_signature_header(
            headers.get("signature").unwrap().to_str().unwrap(),
        )
        .unwrap();
        verify_request(
            &public,
            "POST",
            &path_and_query(&url),
            &headers,
            &parsed,
        )
        .unwrap();
    }

    #[cfg(feature = "transport")]
    #[test]
    fn verify_rejects_tampered_body() {
        let private = generate_transport_key().unwrap();
        let public_pem = transport_public_pem(&private).unwrap();
        let public = transport_from_public_pem(&public_pem).unwrap();

        let url = Url::parse("https://mastodon.test/users/bob/inbox").unwrap();
        let headers = sign_request(
            &private,
            "https://relay.test/users/alice#main-key",
            "POST",
            &url,
            b"body",
            &http_date_now(),
        )
        .unwrap();

        // Le digest signé ne correspond plus au corps.
        let mut tampered = headers.clone();
        tampered.insert("digest", digest_header(b"other body").parse().unwrap());
        let parsed =
            parse_signature_header(tampered.get("signature").unwrap().to_str().unwrap()).unwrap();
        assert!(verify_request(
            &public,
            "POST",
            &path_and_query(&url),
            &tampered,
            &parsed
        )
        .is_err());
    }
    #[cfg(feature = "transport")]
    #[test]
    fn sign_and_verify_get() {
        let private = generate_transport_key().unwrap();
        let public_pem = transport_public_pem(&private).unwrap();
        let public = transport_from_public_pem(&public_pem).unwrap();

        let url = Url::parse("https://mastodon.social/users/Gargron").unwrap();
        let headers = sign_get_request(
            &private,
            "https://relay.test/users/alice#main-key",
            &url,
            &http_date_now(),
        )
        .unwrap();

        let parsed =
            parse_signature_header(headers.get("signature").unwrap().to_str().unwrap()).unwrap();
        verify_request(&public, "GET", &path_and_query(&url), &headers, &parsed).unwrap();
    }

}
