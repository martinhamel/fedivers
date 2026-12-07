use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use chrono::{SecondsFormat, Utc};
use fedivers_core::{keys::IdentityKey, proof};
use serde_json::{json, Value};
use url::Url;

pub const PUBLIC: &str = "https://www.w3.org/ns/activitystreams#Public";

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    relay: String,
    actor: String,
    identity: IdentityKey,
    token: Option<String>,
}

impl Client {
    pub fn new(relay: &str, actor: &str, identity: IdentityKey) -> Result<Self> {
        let relay = relay.trim_end_matches('/').to_string();
        if !relay.starts_with("http://") && !relay.starts_with("https://") {
            bail!("URL de relais invalide : {relay}");
        }
        let actor = actor.trim_end_matches('/').to_string();
        if !actor.starts_with("http://") && !actor.starts_with("https://") {
            bail!("URL d'acteur invalide : {actor}");
        }
        Ok(Self {
            http: reqwest::Client::new(),
            relay,
            actor,
            identity,
            token: None,
        })
    }

    pub fn from_stored(relay: &str, actor: &str, identity_base64: &str) -> Result<Self> {
        let identity = IdentityKey::from_base64(identity_base64)?;
        Self::new(relay, actor, identity)
    }

    pub async fn register_async(
        relay: &str,
        username: &str,
        identity: IdentityKey,
    ) -> Result<Self> {
        let relay = relay.trim_end_matches('/').to_string();
        let actor = format!("{relay}/users/{username}");
        let mut request = json!({
            "username": username,
            "publicKeyMultibase": identity.multibase(),
            "alsoKnownAs": [],
        });
        proof::sign_document(&mut request, &identity, &format!("{actor}#identity"))?;

        let http = reqwest::Client::new();
        let response = http
            .post(format!("{relay}/api/accounts"))
            .header("content-type", "application/json")
            .body(serde_json::to_vec(&request)?)
            .send()
            .await
            .context("création du compte")?;
        let status = response.status();
        let text = response.text().await?;
        if !status.is_success() {
            bail!("création du compte : HTTP {status} — {text}");
        }

        Ok(Self {
            http,
            relay,
            actor,
            identity,
            token: None,
        })
    }

    pub fn relay(&self) -> &str {
        &self.relay
    }

    pub fn actor(&self) -> &str {
        &self.actor
    }

    pub fn identity_base64(&self) -> String {
        self.identity.secret_base64()
    }

    pub async fn auth(&mut self) -> Result<()> {
        let challenge: Value = self
            .post_json("/api/auth/challenge", &json!({ "actor": &self.actor }))
            .await?;
        let nonce = challenge["nonce"]
            .as_str()
            .ok_or_else(|| anyhow!("challenge sans nonce"))?;
        let message = format!("fedivers-auth:{}:{}", self.actor, nonce);
        let signature = STANDARD.encode(self.identity.sign(message.as_bytes()).to_bytes());
        let session: Value = self
            .post_json(
                "/api/auth/session",
                &json!({ "actor": &self.actor, "nonce": nonce, "signature": signature }),
            )
            .await?;
        self.token = Some(
            session["token"]
                .as_str()
                .ok_or_else(|| anyhow!("session sans jeton"))?
                .to_string(),
        );
        Ok(())
    }

    pub async fn post(&self, content: &str) -> Result<Value> {
        self.post_note(content, None, None).await
    }

    pub async fn reply(&self, content: &str, parent: &str, parent_actor: &str) -> Result<Value> {
        self.post_note(content, Some(parent), Some(parent_actor))
            .await
    }

    async fn post_note(
        &self,
        content: &str,
        parent: Option<&str>,
        parent_actor: Option<&str>,
    ) -> Result<Value> {
        let base = self.origin()?;
        let identity = format!("{}#identity", self.actor);
        let published = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let mention = parent_actor.map(actor_address);
        let body = match &mention {
            Some(handle) if !content.contains(handle.as_str()) => format!("{handle} {content}"),
            _ => content.to_string(),
        };
        let html = fedivers_core::markdown::to_html(&body);

        let mut cc = vec![format!("{}/followers", self.actor)];
        if let Some(parent_actor) = parent_actor {
            cc.push(parent_actor.to_string());
        }
        let mut note = json!({
            "@context": [
                "https://www.w3.org/ns/activitystreams",
                "https://w3id.org/security/data-integrity/v2"
            ],
            "id": format!("{base}/objects/{}", new_id()),
            "type": "Note",
            "attributedTo": &self.actor,
            "content": html,
            "published": &published,
            "to": [PUBLIC],
            "cc": cc,
        });
        if let (Some(parent), Some(parent_actor), Some(mention)) = (parent, parent_actor, mention) {
            note["inReplyTo"] = json!(parent);
            note["tag"] = json!([{
                "type": "Mention",
                "href": parent_actor,
                "name": mention,
            }]);
        }
        proof::sign_document(&mut note, &self.identity, &identity)?;

        let mut create = json!({
            "@context": [
                "https://www.w3.org/ns/activitystreams",
                "https://w3id.org/security/data-integrity/v2"
            ],
            "id": format!("{base}/activities/{}", new_id()),
            "type": "Create",
            "actor": &self.actor,
            "published": &published,
            "to": [PUBLIC],
            "cc": [format!("{}/followers", self.actor)],
            "object": note,
        });
        proof::sign_document(&mut create, &self.identity, &identity)?;

        self.post_activity(&create).await
    }

    pub async fn follow(&self, target: &str) -> Result<Value> {
        let base = self.origin()?;
        let identity = format!("{}#identity", self.actor);
        let mut follow = json!({
            "@context": [
                "https://www.w3.org/ns/activitystreams",
                "https://w3id.org/security/data-integrity/v2"
            ],
            "id": format!("{base}/activities/{}", new_id()),
            "type": "Follow",
            "actor": &self.actor,
            "object": target,
            "to": [target],
        });
        proof::sign_document(&mut follow, &self.identity, &identity)?;
        self.post_activity(&follow).await
    }

    pub async fn outbox(&mut self) -> Result<Vec<Value>> {
        self.ensure_token().await?;
        let value = self.get_json("/api/outbox", self.token.as_deref()).await?;
        Ok(value["items"].as_array().cloned().unwrap_or_default())
    }

    /// Dépose une identité chiffrée pour un autre appareil. Le relais ne
    /// connaît que `code_id` (SHA-256 du code) et le blob chiffré.
    pub async fn pair_offer(
        &mut self,
        code_id: &str,
        salt: &str,
        nonce: &str,
        ciphertext: &str,
    ) -> Result<Value> {
        self.ensure_token().await?;
        let token = self
            .token
            .as_deref()
            .ok_or_else(|| anyhow!("jeton absent"))?;
        self.post_json_auth(
            "/api/pair/offer",
            &json!({
                "codeId": code_id,
                "salt": salt,
                "nonce": nonce,
                "ciphertext": ciphertext,
            }),
            token,
        )
        .await
    }

    /// Récupère une offre d'appairage (une seule fois).
    pub async fn pair_fetch(relay: &str, code_id: &str) -> Result<Value> {
        let relay = relay.trim_end_matches('/');
        let http = reqwest::Client::new();
        let response = http
            .get(format!("{relay}/api/pair/{code_id}"))
            .send()
            .await
            .context("récupération de l'appairage")?;
        let status = response.status();
        let text = response.text().await?;
        if !status.is_success() {
            bail!("appairage : HTTP {status} — {text}");
        }
        serde_json::from_str(&text).context("réponse d'appairage invalide")
    }

    /// Résout un handle, une URL profil ou une URL d'acteur vers l'identifiant
    /// canonique ActivityPub.
    pub async fn resolve(&mut self, target: &str) -> Result<String> {
        self.ensure_token().await?;
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("target", target)
            .finish();
        let value = self
            .get_json(&format!("/api/resolve?{query}"), self.token.as_deref())
            .await?;
        value["actor"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| anyhow!("résolution sans acteur"))
    }

    /// Téléverse un avatar ou une bannière et renvoie son URL publique.
    pub async fn upload_media(&mut self, bytes: Vec<u8>, content_type: &str) -> Result<String> {
        self.ensure_token().await?;
        let token = self
            .token
            .as_deref()
            .ok_or_else(|| anyhow!("jeton absent"))?;
        let response = self
            .http
            .post(format!("{}/api/media", self.relay))
            .bearer_auth(token)
            .header("content-type", content_type)
            .body(bytes)
            .send()
            .await
            .context("téléversement du média")?;
        let status = response.status();
        let text = response.text().await?;
        if !status.is_success() {
            bail!("téléversement : HTTP {status} — {text}");
        }
        let value: Value = serde_json::from_str(&text).context("réponse média invalide")?;
        value["url"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| anyhow!("réponse média sans URL"))
    }

    /// Publie un `Update` du profil (nom, bio, avatar, bannière).
    pub async fn update_profile(
        &self,
        display_name: &str,
        summary: &str,
        avatar_url: Option<&str>,
        header_url: Option<&str>,
    ) -> Result<Value> {
        let base = self.origin()?;
        let username = self.username()?;
        let identity = format!("{}#identity", self.actor);
        let published = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let mut person = json!({
            "@context": [
                "https://www.w3.org/ns/activitystreams",
                "https://w3id.org/security/data-integrity/v2"
            ],
            "id": &self.actor,
            "type": "Person",
            "preferredUsername": username,
            "name": display_name,
            "summary": summary,
            "url": &self.actor,
            "inbox": format!("{}/inbox", self.actor),
            "outbox": format!("{}/outbox", self.actor),
            "followers": format!("{}/followers", self.actor),
            "following": format!("{}/following", self.actor),
            "discoverable": true,
            "manuallyApprovesFollowers": false,
            "endpoints": {
                "sharedInbox": format!("{base}/inbox"),
            },
            "icon": avatar_url.map(|url| json!({ "type": "Image", "url": url })),
            "image": header_url.map(|url| json!({ "type": "Image", "url": url })),
        });
        proof::sign_document(&mut person, &self.identity, &identity)?;

        let mut update = json!({
            "@context": [
                "https://www.w3.org/ns/activitystreams",
                "https://w3id.org/security/data-integrity/v2"
            ],
            "id": format!("{base}/activities/{}", new_id()),
            "type": "Update",
            "actor": &self.actor,
            "object": person,
            "published": published,
            "to": [PUBLIC],
            "cc": [format!("{}/followers", self.actor)],
        });
        proof::sign_document(&mut update, &self.identity, &identity)?;
        self.post_activity(&update).await
    }

    pub async fn like(&self, object: &str, author: &str) -> Result<Value> {
        let base = self.origin()?;
        let identity = format!("{}#identity", self.actor);
        let mut like = json!({
            "@context": [
                "https://www.w3.org/ns/activitystreams",
                "https://w3id.org/security/data-integrity/v2"
            ],
            "id": format!("{base}/activities/{}", new_id()),
            "type": "Like",
            "actor": &self.actor,
            "object": object,
            "to": [author],
            "cc": [format!("{}/followers", self.actor)],
        });
        proof::sign_document(&mut like, &self.identity, &identity)?;
        self.post_activity(&like).await
    }

    pub async fn boost(&self, object: &str, author: &str) -> Result<Value> {
        let base = self.origin()?;
        let identity = format!("{}#identity", self.actor);
        let mut announce = json!({
            "@context": [
                "https://www.w3.org/ns/activitystreams",
                "https://w3id.org/security/data-integrity/v2"
            ],
            "id": format!("{base}/activities/{}", new_id()),
            "type": "Announce",
            "actor": &self.actor,
            "object": object,
            "to": [PUBLIC],
            "cc": [format!("{}/followers", self.actor), author],
        });
        proof::sign_document(&mut announce, &self.identity, &identity)?;
        self.post_activity(&announce).await
    }

    pub async fn profile(&mut self, actor: &str) -> Result<Value> {
        self.ensure_token().await?;
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("actor", actor)
            .finish();
        self.get_json(&format!("/api/profile?{query}"), self.token.as_deref())
            .await
    }

    pub async fn profile_posts(&mut self, actor: &str) -> Result<Vec<Value>> {
        self.ensure_token().await?;
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("actor", actor)
            .finish();
        let value = self
            .get_json(
                &format!("/api/profile/posts?{query}"),
                self.token.as_deref(),
            )
            .await?;
        Ok(value["items"].as_array().cloned().unwrap_or_default())
    }

    pub async fn reactions(&mut self, object: &str, kind: &str) -> Result<Vec<Value>> {
        self.ensure_token().await?;
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("object", object)
            .append_pair("kind", kind)
            .finish();
        let value = self
            .get_json(&format!("/api/reactions?{query}"), self.token.as_deref())
            .await?;
        Ok(value["items"].as_array().cloned().unwrap_or_default())
    }

    pub async fn search(&mut self, query: &str) -> Result<Vec<Value>> {
        self.ensure_token().await?;
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("q", query)
            .finish();
        let value = self
            .get_json(&format!("/api/search?{query}"), self.token.as_deref())
            .await?;
        Ok(value["items"].as_array().cloned().unwrap_or_default())
    }

    pub async fn thread(&mut self, id: &str) -> Result<Vec<Value>> {
        self.ensure_token().await?;
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("id", id)
            .finish();
        let value = self
            .get_json(&format!("/api/thread?{query}"), self.token.as_deref())
            .await?;
        Ok(value["items"].as_array().cloned().unwrap_or_default())
    }

    pub async fn timeline(&mut self) -> Result<Vec<Value>> {
        self.ensure_token().await?;
        let stamp = Utc::now().timestamp_millis();
        let value = self
            .get_json(&format!("/api/timeline?ts={stamp}"), self.token.as_deref())
            .await?;
        Ok(value["items"].as_array().cloned().unwrap_or_default())
    }

    pub async fn inbox(&mut self) -> Result<Vec<Value>> {
        self.ensure_token().await?;
        let value = self.get_json("/api/inbox", self.token.as_deref()).await?;
        Ok(value["items"].as_array().cloned().unwrap_or_default())
    }

    pub async fn actor_json(&self) -> Result<Value> {
        let url = format!("{}/users/{}", self.relay, self.username()?);
        self.get_public_json(&url).await
    }

    async fn ensure_token(&mut self) -> Result<()> {
        if self.token.is_none() {
            self.auth().await?;
        }
        Ok(())
    }

    async fn post_activity(&self, activity: &Value) -> Result<Value> {
        let response = self
            .http
            .post(format!("{}/api/outbox", self.relay))
            .header("content-type", "application/activity+json")
            .body(serde_json::to_vec(activity)?)
            .send()
            .await
            .context("publication")?;
        let status = response.status();
        let text = response.text().await?;
        if !status.is_success() {
            bail!("publication : HTTP {status} — {text}");
        }
        Ok(serde_json::from_str(&text).context("réponse de publication invalide")?)
    }

    async fn post_json(&self, path: &str, body: &Value) -> Result<Value> {
        self.post_json_auth(path, body, "").await
    }

    async fn post_json_auth(&self, path: &str, body: &Value, token: &str) -> Result<Value> {
        let mut request = self
            .http
            .post(format!("{}{}", self.relay, path))
            .header("content-type", "application/json")
            .body(serde_json::to_vec(body)?);
        if !token.is_empty() {
            request = request.bearer_auth(token);
        }
        let response = request
            .send()
            .await
            .with_context(|| format!("POST {path}"))?;
        let status = response.status();
        let text = response.text().await?;
        if !status.is_success() {
            bail!("POST {path} : HTTP {status} — {text}");
        }
        serde_json::from_str(&text).with_context(|| format!("réponse JSON invalide pour {path}"))
    }

    async fn get_json(&self, path: &str, token: Option<&str>) -> Result<Value> {
        let mut request = self.http.get(format!("{}{}", self.relay, path));
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        let response = request
            .send()
            .await
            .with_context(|| format!("GET {path}"))?;
        let status = response.status();
        let text = response.text().await?;
        if !status.is_success() {
            bail!("GET {path} : HTTP {status} — {text}");
        }
        serde_json::from_str(&text).with_context(|| format!("réponse JSON invalide pour {path}"))
    }

    async fn get_public_json(&self, url: &str) -> Result<Value> {
        let response = self
            .http
            .get(url)
            .header("accept", "application/activity+json")
            .send()
            .await
            .with_context(|| format!("GET {url}"))?;
        let status = response.status();
        let text = response.text().await?;
        if !status.is_success() {
            bail!("GET {url} : HTTP {status} — {text}");
        }
        serde_json::from_str(&text).with_context(|| format!("réponse JSON invalide pour {url}"))
    }

    fn origin(&self) -> Result<String> {
        let url = Url::parse(&self.actor).context("acteur invalide")?;
        Ok(url.origin().ascii_serialization())
    }

    fn username(&self) -> Result<String> {
        let url = Url::parse(&self.actor).context("acteur invalide")?;
        let segments: Vec<_> = url.path_segments().map(|s| s.collect()).unwrap_or_default();
        let index = segments
            .iter()
            .position(|segment| *segment == "users")
            .ok_or_else(|| anyhow!("acteur sans /users/"))?;
        segments
            .get(index + 1)
            .map(|value| value.to_string())
            .ok_or_else(|| anyhow!("nom d'utilisateur absent de l'acteur"))
    }
}

fn actor_address(actor: &str) -> String {
    let Ok(url) = Url::parse(actor) else {
        return actor.to_string();
    };
    let user = url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .unwrap_or(actor);
    match url.host_str() {
        Some(host) => format!("@{user}@{host}"),
        None => format!("@{user}"),
    }
}

fn new_id() -> String {
    let nanos = chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default();
    let random: u64 = rand::random();
    format!("{nanos:x}{random:016x}")
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use super::*;
    use fedivers_m0::{config::Config, routes, store::AppState};

    async fn spawn_relay() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let base = format!("http://{address}");
        let state = AppState::new(Config::for_test(&base)).unwrap();
        let app = routes::router(state);
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        base
    }

    #[tokio::test]
    async fn searches_local_actors() {
        let relay = spawn_relay().await;
        let identity = IdentityKey::generate();
        let mut client = Client::register_async(&relay, "alice", identity)
            .await
            .unwrap();

        let results = client.search("ali").await.unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0]["actor"], format!("{relay}/users/alice"));
        assert_eq!(results[0]["handle"], "@alice@127.0.0.1");
    }

    #[tokio::test]
    async fn resolves_canonical_actor() {
        let relay = spawn_relay().await;
        let identity = IdentityKey::generate();
        let mut client = Client::register_async(&relay, "alice", identity)
            .await
            .unwrap();

        let actor = format!("{relay}/users/alice");
        let resolved = client.resolve(&actor).await.unwrap();
        assert_eq!(resolved, actor);
    }

    #[tokio::test]
    async fn pairing_offer_is_claimed_once() {
        let relay = spawn_relay().await;
        let identity = IdentityKey::generate();
        let mut client = Client::register_async(&relay, "alice", identity)
            .await
            .unwrap();

        let code_id = "a".repeat(64);
        client
            .pair_offer(&code_id, "sel", "nonce", "chiffre")
            .await
            .unwrap();

        let blob = Client::pair_fetch(&relay, &code_id).await.unwrap();
        assert_eq!(blob["salt"], "sel");
        assert_eq!(blob["nonce"], "nonce");
        assert_eq!(blob["ciphertext"], "chiffre");
        assert!(Client::pair_fetch(&relay, &code_id).await.is_err());
    }

    #[tokio::test]
    async fn register_post_and_read_outbox() {
        let relay = spawn_relay().await;
        let identity = IdentityKey::generate();
        let mut client = Client::register_async(&relay, "alice", identity)
            .await
            .unwrap();
        assert_eq!(client.actor(), format!("{relay}/users/alice"));

        let result = client.post("Bonjour depuis le client").await.unwrap();
        assert_eq!(result["delivered"], 0);

        let outbox = client.outbox().await.unwrap();
        assert_eq!(outbox.len(), 1);
        assert_eq!(outbox[0]["type"], "Create");
        assert!(outbox[0]["object"]["content"]
            .as_str()
            .unwrap()
            .contains("Bonjour depuis le client"));
    }

    #[tokio::test]
    async fn follow_builds_signed_activity() {
        let relay = spawn_relay().await;
        let identity = IdentityKey::generate();
        let client = Client::register_async(&relay, "alice", identity)
            .await
            .unwrap();
        let result = client
            .follow("https://mastodon.example/users/bob")
            .await
            .unwrap();
        // Aucun abonné : la livraison ne peut pas aboutir, mais l'activité
        // est acceptée et stockée dans l'outbox.
        assert!(result["id"].as_str().is_some());
    }
}
