use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use chrono::{SecondsFormat, Utc};
use clap::{Parser, Subcommand};
use fedivers_m0::{keys::IdentityKey, proof};
use serde_json::{json, Value};
use url::Url;

#[derive(Parser)]
#[command(name = "fedivers-m0-cli", about = "Client de test pour M0")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Génère une clé d'identité Ed25519.
    Keygen {
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        force: bool,
    },
    /// Déclare une identité sur un relais.
    Register {
        #[arg(long)]
        relay: String,
        #[arg(long)]
        username: String,
        #[arg(long)]
        key: PathBuf,
        #[arg(long = "also-known-as")]
        also_known_as: Vec<String>,
    },
    /// Publie une note signée.
    Post {
        #[arg(long)]
        relay: String,
        #[arg(long)]
        actor: String,
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        content: String,
        #[arg(long)]
        in_reply_to: Option<String>,
        /// URL d'une image à joindre (répétable).
        #[arg(long)]
        image: Vec<String>,
        /// Texte alternatif de l'image.
        #[arg(long)]
        alt: Option<String>,
        /// URL de l'objet cité (quote post).
        #[arg(long)]
        quote: Option<String>,
    },
    /// Envoie un Follow signé.
    Follow {
        #[arg(long)]
        relay: String,
        #[arg(long)]
        actor: String,
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        target: String,
    },
    /// Envoie un Move signé (l'acteur `--actor` est l'ancien compte).
    Move {
        #[arg(long)]
        relay: String,
        #[arg(long)]
        actor: String,
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        target: String,
    },
    /// Lit la file inbox via l'API client.
    Inbox {
        #[arg(long)]
        relay: String,
        #[arg(long)]
        actor: String,
        #[arg(long)]
        key: PathBuf,
    },
    /// Affiche la timeline (messages locaux et abonnements distants).
    Timeline {
        #[arg(long)]
        relay: String,
        #[arg(long)]
        actor: String,
        #[arg(long)]
        key: PathBuf,
    },
    /// Affiche l'aperçu OpenGraph d'une URL.
    Preview {
        #[arg(long)]
        relay: String,
        #[arg(long)]
        actor: String,
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        url: String,
    },
    /// Affiche le profil normalisé d'un acteur.
    Profile {
        #[arg(long)]
        relay: String,
        #[arg(long)]
        actor: String,
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        target: String,
    },
    /// Affiche le fil d'un objet ActivityPub.
    Thread {
        #[arg(long)]
        relay: String,
        #[arg(long)]
        actor: String,
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        id: String,
    },
    /// Résout un handle ou une URL vers l'acteur canonique.
    Resolve {
        #[arg(long)]
        relay: String,
        #[arg(long)]
        actor: String,
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        target: String,
    },
    /// Affiche le document d'acteur.
    Actor {
        #[arg(long)]
        relay: String,
        #[arg(long)]
        username: String,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Keygen { out, force } => keygen(&out, force),
        Command::Register {
            relay,
            username,
            key,
            also_known_as,
        } => register(relay, username, key, also_known_as).await,
        Command::Post {
            relay,
            actor,
            key,
            content,
            in_reply_to,
            image,
            alt,
            quote,
        } => post(relay, actor, key, content, in_reply_to, image, alt, quote).await,
        Command::Follow {
            relay,
            actor,
            key,
            target,
        } => follow(relay, actor, key, target).await,
        Command::Move {
            relay,
            actor,
            key,
            target,
        } => move_actor(relay, actor, key, target).await,
        Command::Inbox { relay, actor, key } => inbox(relay, actor, key).await,
        Command::Timeline { relay, actor, key } => timeline(relay, actor, key).await,
        Command::Preview {
            relay,
            actor,
            key,
            url,
        } => preview(relay, actor, key, url).await,
        Command::Profile {
            relay,
            actor,
            key,
            target,
        } => profile(relay, actor, key, target).await,
        Command::Thread {
            relay,
            actor,
            key,
            id,
        } => thread(relay, actor, key, id).await,
        Command::Resolve {
            relay,
            actor,
            key,
            target,
        } => resolve(relay, actor, key, target).await,
        Command::Actor { relay, username } => show_actor(relay, username).await,
    }
}

fn keygen(path: &Path, force: bool) -> Result<()> {
    if path.exists() && !force {
        bail!(
            "{} existe déjà (utilise --force pour la remplacer)",
            path.display()
        );
    }
    let key = IdentityKey::generate();
    write_key(path, &key)?;
    println!("clé      : {}", path.display());
    println!("publique : {}", key.multibase());
    println!("ATTENTION : aucune récupération possible, sauvegardez ce fichier.");
    Ok(())
}

async fn register(
    relay: String,
    username: String,
    key_path: PathBuf,
    also_known_as: Vec<String>,
) -> Result<()> {
    let relay = normalize(&relay);
    let key = load_or_create_key(&key_path)?;
    let actor = format!("{relay}/users/{username}");

    let mut request = json!({
        "username": username,
        "publicKeyMultibase": key.multibase(),
        "alsoKnownAs": also_known_as,
    });
    proof::sign_document(&mut request, &key, &format!("{actor}#identity"))?;

    let response = post_json(&format!("{relay}/api/accounts"), &request).await?;
    println!("{}", serde_json::to_string_pretty(&response)?);
    eprintln!("acteur : {actor}");
    Ok(())
}

async fn post(
    relay: String,
    actor: String,
    key_path: PathBuf,
    content: String,
    in_reply_to: Option<String>,
    image: Vec<String>,
    alt: Option<String>,
    quote: Option<String>,
) -> Result<()> {
    let relay = normalize(&relay);
    let key = load_or_create_key(&key_path)?;
    let base = origin(&actor)?;
    let published = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    let identity = format!("{actor}#identity");

    let note_id = format!("{base}/objects/{}", ulid::Ulid::new());
    let html = fedivers_m0::markdown::to_html(&content);
    let mut note = json!({
        "@context": [
            "https://www.w3.org/ns/activitystreams",
            "https://w3id.org/security/data-integrity/v2"
        ],
        "id": note_id,
        "type": "Note",
        "attributedTo": &actor,
        "content": html,
        "published": &published,
        "to": ["https://www.w3.org/ns/activitystreams#Public"],
        "cc": [format!("{actor}/followers")],
    });
    if let Some(parent) = &in_reply_to {
        note["inReplyTo"] = json!(parent);
    }
    if let Some(quote) = quote {
        note["quote"] = json!(quote);
        note["quoteUri"] = json!(quote);
    }
    if !image.is_empty() {
        let name = alt.unwrap_or_default();
        note["attachment"] = json!(image
            .into_iter()
            .map(|url| json!({
                "type": "Document",
                "mediaType": "image/png",
                "url": url,
                "name": name,
            }))
            .collect::<Vec<_>>());
    }
    proof::sign_document(&mut note, &key, &identity)?;

    let mut create = json!({
        "@context": [
            "https://www.w3.org/ns/activitystreams",
            "https://w3id.org/security/data-integrity/v2"
        ],
        "id": format!("{base}/activities/{}", ulid::Ulid::new()),
        "type": "Create",
        "actor": &actor,
        "published": &published,
        "to": ["https://www.w3.org/ns/activitystreams#Public"],
        "cc": [format!("{actor}/followers")],
        "object": note,
    });
    proof::sign_document(&mut create, &key, &identity)?;

    let response = post_json(&format!("{relay}/api/outbox"), &create).await?;
    println!("{}", serde_json::to_string_pretty(&response)?);
    Ok(())
}

async fn follow(relay: String, actor: String, key_path: PathBuf, target: String) -> Result<()> {
    let relay = normalize(&relay);
    let key = load_or_create_key(&key_path)?;
    let base = origin(&actor)?;
    let identity = format!("{actor}#identity");

    let mut follow = json!({
        "@context": [
            "https://www.w3.org/ns/activitystreams",
            "https://w3id.org/security/data-integrity/v2"
        ],
        "id": format!("{base}/activities/{}", ulid::Ulid::new()),
        "type": "Follow",
        "actor": &actor,
        "object": &target,
        "to": [&target],
    });
    proof::sign_document(&mut follow, &key, &identity)?;

    let response = post_json(&format!("{relay}/api/outbox"), &follow).await?;
    println!("{}", serde_json::to_string_pretty(&response)?);
    Ok(())
}

async fn move_actor(relay: String, actor: String, key_path: PathBuf, target: String) -> Result<()> {
    let relay = normalize(&relay);
    let key = load_or_create_key(&key_path)?;
    let base = origin(&actor)?;
    let identity = format!("{actor}#identity");

    let mut activity = json!({
        "@context": [
            "https://www.w3.org/ns/activitystreams",
            "https://w3id.org/security/data-integrity/v2"
        ],
        "id": format!("{base}/activities/{}", ulid::Ulid::new()),
        "type": "Move",
        "actor": &actor,
        "object": &actor,
        "target": &target,
        "to": [format!("{actor}/followers")],
    });
    proof::sign_document(&mut activity, &key, &identity)?;

    let response = post_json(&format!("{relay}/api/outbox"), &activity).await?;
    println!("{}", serde_json::to_string_pretty(&response)?);
    Ok(())
}

async fn timeline(relay: String, actor: String, key_path: PathBuf) -> Result<()> {
    let relay = normalize(&relay);
    let key = load_or_create_key(&key_path)?;
    let challenge = post_json(
        &format!("{relay}/api/auth/challenge"),
        &json!({ "actor": &actor }),
    )
    .await?;
    let nonce = challenge["nonce"]
        .as_str()
        .ok_or_else(|| anyhow!("challenge sans nonce"))?;
    let message = format!("fedivers-auth:{actor}:{nonce}");
    let signature = STANDARD.encode(key.sign(message.as_bytes()).to_bytes());
    let session = post_json(
        &format!("{relay}/api/auth/session"),
        &json!({ "actor": &actor, "nonce": nonce, "signature": signature }),
    )
    .await?;
    let token = session["token"]
        .as_str()
        .ok_or_else(|| anyhow!("session sans jeton"))?;
    let response = http_client()?
        .get(format!("{relay}/api/timeline"))
        .bearer_auth(token)
        .header("accept", "application/json")
        .send()
        .await
        .with_context(|| format!("GET {relay}/api/timeline"))?;
    let status = response.status();
    let text = response.text().await?;
    if !status.is_success() {
        bail!("timeline : HTTP {status} — {text}");
    }
    let value: Value = serde_json::from_str(&text).context("timeline : JSON invalide")?;
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

async fn inbox(relay: String, actor: String, key_path: PathBuf) -> Result<()> {
    let relay = normalize(&relay);
    let key = load_or_create_key(&key_path)?;

    let challenge = post_json(
        &format!("{relay}/api/auth/challenge"),
        &json!({ "actor": &actor }),
    )
    .await?;
    let nonce = challenge["nonce"]
        .as_str()
        .ok_or_else(|| anyhow!("challenge sans nonce"))?
        .to_string();

    let message = format!("fedivers-auth:{actor}:{nonce}");
    let signature = STANDARD.encode(key.sign(message.as_bytes()).to_bytes());
    let session = post_json(
        &format!("{relay}/api/auth/session"),
        &json!({ "actor": &actor, "nonce": nonce, "signature": signature }),
    )
    .await?;
    let token = session["token"]
        .as_str()
        .ok_or_else(|| anyhow!("session sans jeton"))?;

    let response = http_client()?
        .get(format!("{relay}/api/inbox"))
        .bearer_auth(token)
        .send()
        .await?;
    let status = response.status();
    let text = response.text().await?;
    if !status.is_success() {
        bail!("HTTP {status}: {text}");
    }
    let value: Value = serde_json::from_str(&text).context("réponse JSON invalide")?;
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

async fn preview(relay: String, actor: String, key_path: PathBuf, target: String) -> Result<()> {
    let relay = normalize(&relay);
    let key = load_or_create_key(&key_path)?;
    let challenge = post_json(
        &format!("{relay}/api/auth/challenge"),
        &json!({ "actor": &actor }),
    )
    .await?;
    let nonce = challenge["nonce"]
        .as_str()
        .ok_or_else(|| anyhow!("challenge sans nonce"))?
        .to_string();
    let message = format!("fedivers-auth:{actor}:{nonce}");
    let signature = STANDARD.encode(key.sign(message.as_bytes()).to_bytes());
    let session = post_json(
        &format!("{relay}/api/auth/session"),
        &json!({ "actor": &actor, "nonce": nonce, "signature": signature }),
    )
    .await?;
    let token = session["token"]
        .as_str()
        .ok_or_else(|| anyhow!("session sans jeton"))?;
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("url", &target)
        .finish();
    let response = http_client()?
        .get(format!("{relay}/api/preview?{query}"))
        .bearer_auth(token)
        .send()
        .await?;
    let status = response.status();
    let text = response.text().await?;
    if !status.is_success() {
        bail!("HTTP {status}: {text}");
    }
    let value: Value = serde_json::from_str(&text).context("réponse JSON invalide")?;
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

async fn profile(relay: String, actor: String, key_path: PathBuf, target: String) -> Result<()> {
    let relay = normalize(&relay);
    let key = load_or_create_key(&key_path)?;
    let challenge = post_json(
        &format!("{relay}/api/auth/challenge"),
        &json!({ "actor": &actor }),
    )
    .await?;
    let nonce = challenge["nonce"]
        .as_str()
        .ok_or_else(|| anyhow!("challenge sans nonce"))?
        .to_string();
    let message = format!("fedivers-auth:{actor}:{nonce}");
    let signature = STANDARD.encode(key.sign(message.as_bytes()).to_bytes());
    let session = post_json(
        &format!("{relay}/api/auth/session"),
        &json!({ "actor": &actor, "nonce": nonce, "signature": signature }),
    )
    .await?;
    let token = session["token"]
        .as_str()
        .ok_or_else(|| anyhow!("session sans jeton"))?;
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("actor", &target)
        .finish();
    let response = http_client()?
        .get(format!("{relay}/api/profile?{query}"))
        .bearer_auth(token)
        .send()
        .await?;
    let status = response.status();
    let text = response.text().await?;
    if !status.is_success() {
        bail!("HTTP {status}: {text}");
    }
    let value: Value = serde_json::from_str(&text).context("réponse JSON invalide")?;
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

async fn thread(relay: String, actor: String, key_path: PathBuf, id: String) -> Result<()> {
    let relay = normalize(&relay);
    let key = load_or_create_key(&key_path)?;

    let challenge = post_json(
        &format!("{relay}/api/auth/challenge"),
        &json!({ "actor": &actor }),
    )
    .await?;
    let nonce = challenge["nonce"]
        .as_str()
        .ok_or_else(|| anyhow!("challenge sans nonce"))?
        .to_string();
    let message = format!("fedivers-auth:{actor}:{nonce}");
    let signature = STANDARD.encode(key.sign(message.as_bytes()).to_bytes());
    let session = post_json(
        &format!("{relay}/api/auth/session"),
        &json!({ "actor": &actor, "nonce": nonce, "signature": signature }),
    )
    .await?;
    let token = session["token"]
        .as_str()
        .ok_or_else(|| anyhow!("session sans jeton"))?;

    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("id", &id)
        .finish();
    let response = http_client()?
        .get(format!("{relay}/api/thread?{query}"))
        .bearer_auth(token)
        .send()
        .await?;
    let status = response.status();
    let text = response.text().await?;
    if !status.is_success() {
        bail!("HTTP {status}: {text}");
    }
    let value: Value = serde_json::from_str(&text).context("réponse JSON invalide")?;
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

async fn resolve(relay: String, actor: String, key_path: PathBuf, target: String) -> Result<()> {
    let relay = normalize(&relay);
    let key = load_or_create_key(&key_path)?;

    let challenge = post_json(
        &format!("{relay}/api/auth/challenge"),
        &json!({ "actor": &actor }),
    )
    .await?;
    let nonce = challenge["nonce"]
        .as_str()
        .ok_or_else(|| anyhow!("challenge sans nonce"))?
        .to_string();
    let message = format!("fedivers-auth:{actor}:{nonce}");
    let signature = STANDARD.encode(key.sign(message.as_bytes()).to_bytes());
    let session = post_json(
        &format!("{relay}/api/auth/session"),
        &json!({ "actor": &actor, "nonce": nonce, "signature": signature }),
    )
    .await?;
    let token = session["token"]
        .as_str()
        .ok_or_else(|| anyhow!("session sans jeton"))?;

    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("target", &target)
        .finish();
    let response = http_client()?
        .get(format!("{relay}/api/resolve?{query}"))
        .bearer_auth(token)
        .send()
        .await?;
    let status = response.status();
    let text = response.text().await?;
    if !status.is_success() {
        bail!("HTTP {status}: {text}");
    }
    let value: Value = serde_json::from_str(&text).context("réponse JSON invalide")?;
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

async fn show_actor(relay: String, username: String) -> Result<()> {
    let relay = normalize(&relay);
    let response = http_client()?
        .get(format!("{relay}/users/{username}"))
        .header("accept", "application/activity+json")
        .send()
        .await?;
    let status = response.status();
    let text = response.text().await?;
    if !status.is_success() {
        bail!("HTTP {status}: {text}");
    }
    let value: Value = serde_json::from_str(&text).context("réponse JSON invalide")?;
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

fn normalize(relay: &str) -> String {
    relay.trim_end_matches('/').to_string()
}

fn origin(actor: &str) -> Result<String> {
    let url = Url::parse(actor).with_context(|| format!("acteur invalide : {actor}"))?;
    Ok(url.origin().ascii_serialization())
}

fn load_or_create_key(path: &Path) -> Result<IdentityKey> {
    if path.exists() {
        let value =
            fs::read_to_string(path).with_context(|| format!("lecture de {}", path.display()))?;
        IdentityKey::from_base64(&value)
    } else {
        let key = IdentityKey::generate();
        write_key(path, &key)?;
        eprintln!(
            "clé générée : {} — sauvegardez-la, aucune récupération n'est possible",
            path.display()
        );
        Ok(key)
    }
}

fn write_key(path: &Path, key: &IdentityKey) -> Result<()> {
    fs::write(path, key.secret_base64())
        .with_context(|| format!("écriture de {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(path)?.permissions();
        permissions.set_mode(0o600);
        fs::set_permissions(path, permissions)?;
    }
    Ok(())
}

async fn post_json(url: &str, body: &Value) -> Result<Value> {
    let response = http_client()?
        .post(url)
        .header("content-type", "application/json")
        .header("accept", "application/json")
        .body(serde_json::to_vec(body)?)
        .send()
        .await
        .with_context(|| format!("POST {url}"))?;
    let status = response.status();
    let text = response.text().await?;
    if !status.is_success() {
        bail!("POST {url} : HTTP {status} — {text}");
    }
    serde_json::from_str(&text).with_context(|| format!("réponse JSON invalide de {url}"))
}

fn http_client() -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder().timeout(std::time::Duration::from_secs(30));

    if let Ok(path) = std::env::var("M0_CA_FILE") {
        let pem = fs::read(&path).with_context(|| format!("lecture de la CA {path}"))?;
        builder = builder.add_root_certificate(reqwest::Certificate::from_pem(&pem)?);
    }

    if std::env::var("M0_TLS_INSECURE")
        .map(|value| matches!(value.as_str(), "1" | "true" | "TRUE" | "yes"))
        .unwrap_or(false)
    {
        builder = builder.danger_accept_invalid_certs(true);
    }

    // Permet de tester sans /etc/hosts : M0_RESOLVE="relay.test=127.0.0.1:8443".
    if let Ok(resolve) = std::env::var("M0_RESOLVE") {
        for entry in resolve.split(',') {
            let (host, address) = entry
                .split_once('=')
                .ok_or_else(|| anyhow!("M0_RESOLVE attend host=ip:port"))?;
            let address = address
                .parse()
                .with_context(|| format!("M0_RESOLVE invalide : {entry}"))?;
            builder = builder.resolve(host.trim(), address);
        }
    }

    builder.build().context("construction du client HTTP")
}
