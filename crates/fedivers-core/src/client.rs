use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use chrono::{SecondsFormat, Utc};
use crate::{keys::IdentityKey, proof};
use serde_json::{json, Value};
use url::Url;

pub const PUBLIC: &str = "https://www.w3.org/ns/activitystreams#Public";

fn quote_context() -> Value {
    json!([
        "https://www.w3.org/ns/activitystreams",
        "https://w3id.org/security/data-integrity/v2",
        {
            "quote": { "@id": "https://w3id.org/fep/044f#quote", "@type": "@id" },
            "quoteAuthorization": {
                "@id": "https://w3id.org/fep/044f#quoteAuthorization",
                "@type": "@id"
            },
            "QuoteRequest": "https://w3id.org/fep/044f#QuoteRequest",
            "quoteUri": "http://fedibird.com/ns#quoteUri",
            "_misskey_quote": "https://misskey-hub.net/ns#_misskey_quote",
            "gts": "https://gotosocial.org/ns#",
            "interactionPolicy": { "@id": "gts:interactionPolicy", "@type": "@id" },
            "canQuote": { "@id": "gts:canQuote", "@type": "@id" },
            "automaticApproval": { "@id": "gts:automaticApproval", "@type": "@id" },
            "manualApproval": { "@id": "gts:manualApproval", "@type": "@id" }
        }
    ])
}

#[derive(Clone, Copy, Debug)]
pub struct MediaRef<'a> {
    pub url: &'a str,
    pub media_type: &'a str,
    pub alt: &'a str,
}

fn add_attachments(note: &mut Value, media: &[MediaRef<'_>]) {
    if media.is_empty() {
        return;
    }
    note["attachment"] = Value::Array(
        media
            .iter()
            .map(|media| {
                json!({
                    "type": "Document",
                    "mediaType": media.media_type,
                    "url": media.url,
                    "name": media.alt,
                })
            })
            .collect(),
    );
}

fn set_content_language(note: &mut Value, html: &str, language: Option<&str>) {
    let Some(language) = language.map(str::trim).filter(|language| !language.is_empty()) else {
        return;
    };
    let mut map = serde_json::Map::new();
    map.insert(language.to_string(), Value::String(html.to_string()));
    note["contentMap"] = Value::Object(map);
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    relay: String,
    actor: String,
    identity: Option<IdentityKey>,
    token: Option<String>,
}

impl Client {
    pub fn new(relay: &str, actor: &str, identity: IdentityKey) -> Result<Self> {
        let relay = relay.trim_end_matches('/').to_string();
        if !relay.starts_with("http://") && !relay.starts_with("https://") {
            bail!("URL de serveur invalide : {relay}");
        }
        let actor = actor.trim_end_matches('/').to_string();
        if !actor.starts_with("http://") && !actor.starts_with("https://") {
            bail!("URL d'acteur invalide : {actor}");
        }
        Ok(Self {
            http: reqwest::Client::new(),
            relay,
            actor,
            identity: Some(identity),
            token: None,
        })
    }

    pub fn from_stored(relay: &str, actor: &str, identity_base64: &str) -> Result<Self> {
        let identity = IdentityKey::from_base64(identity_base64)?;
        Self::new(relay, actor, identity)
    }

    pub fn from_session(relay: &str, actor: &str, token: &str) -> Result<Self> {
        let relay = relay.trim_end_matches('/').to_string();
        if !relay.starts_with("http://") && !relay.starts_with("https://") {
            bail!("URL de serveur invalide : {relay}");
        }
        let actor = actor.trim_end_matches('/').to_string();
        if !actor.starts_with("http://") && !actor.starts_with("https://") {
            bail!("URL d'acteur invalide : {actor}");
        }
        if token.trim().is_empty() {
            bail!("jeton de session absent");
        }
        Ok(Self {
            http: reqwest::Client::new(),
            relay,
            actor,
            identity: None,
            token: Some(token.trim().to_string()),
        })
    }

    pub fn session_token(&self) -> String {
        self.token.clone().unwrap_or_default()
    }

    /// Crée un compte directement côté serveur : la clé de signature reste
    /// sur le serveur et le client reçoit une session.
    pub async fn register_server(relay: &str, username: &str) -> Result<Self> {
        let relay = relay.trim_end_matches('/').to_string();
        let http = reqwest::Client::new();
        let response = http
            .post(format!("{relay}/api/accounts"))
            .header("content-type", "application/json")
            .body(serde_json::to_vec(&json!({
                "username": username,
                "alsoKnownAs": [],
            }))?)
            .send()
            .await
            .context("création du compte")?;
        let status = response.status();
        let text = response.text().await?;
        if !status.is_success() {
            bail!("création du compte : HTTP {status} — {text}");
        }
        let value: Value = serde_json::from_str(&text).context("réponse de création invalide")?;
        let token = value["token"]
            .as_str()
            .ok_or_else(|| anyhow!("session absente de la réponse"))?
            .to_string();
        let actor = value["actor"]["id"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("{relay}/users/{username}"));
        Ok(Self {
            http,
            relay,
            actor,
            identity: None,
            token: Some(token),
        })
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
            identity: Some(identity),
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
        self.identity
            .as_ref()
            .map(IdentityKey::secret_base64)
            .unwrap_or_default()
    }

    pub async fn auth(&mut self) -> Result<()> {
        if self.token.is_some() {
            return Ok(());
        }
        let identity = self
            .identity
            .as_ref()
            .ok_or_else(|| anyhow!("session absente"))?;
        let challenge: Value = self
            .post_json("/api/auth/challenge", &json!({ "actor": &self.actor }))
            .await?;
        let nonce = challenge["nonce"]
            .as_str()
            .ok_or_else(|| anyhow!("challenge sans nonce"))?;
        let message = format!("fedivers-auth:{}:{}", self.actor, nonce);
        let signature = STANDARD.encode(identity.sign(message.as_bytes()).to_bytes());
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

    pub async fn post(&mut self, content: &str) -> Result<Value> {
        self.post_with_attachments(content, &[]).await
    }

    pub async fn post_with_media(
        &mut self,
        content: &str,
        media: Option<MediaRef<'_>>,
    ) -> Result<Value> {
        match media {
            Some(media) => self.post_with_attachments(content, &[media]).await,
            None => self.post_with_attachments(content, &[]).await,
        }
    }

    pub async fn post_with_attachments(
        &mut self,
        content: &str,
        media: &[MediaRef<'_>],
    ) -> Result<Value> {
        self.post_note(content, None, None, media, "public", None)
            .await
    }

    pub async fn post_with_attachments_visibility(
        &mut self,
        content: &str,
        media: &[MediaRef<'_>],
        visibility: &str,
    ) -> Result<Value> {
        self.post_with_attachments_visibility_language(content, media, visibility, None)
            .await
    }

    pub async fn post_with_attachments_visibility_language(
        &mut self,
        content: &str,
        media: &[MediaRef<'_>],
        visibility: &str,
        language: Option<&str>,
    ) -> Result<Value> {
        self.post_note(content, None, None, media, visibility, language)
            .await
    }

    pub async fn reply(&mut self, content: &str, parent: &str, parent_actor: &str) -> Result<Value> {
        self.reply_with_attachments(content, parent, parent_actor, &[])
            .await
    }

    pub async fn reply_with_media(
        &mut self,
        content: &str,
        parent: &str,
        parent_actor: &str,
        media: Option<MediaRef<'_>>,
    ) -> Result<Value> {
        match media {
            Some(media) => {
                self.reply_with_attachments(content, parent, parent_actor, &[media])
                    .await
            }
            None => {
                self.reply_with_attachments(content, parent, parent_actor, &[])
                    .await
            }
        }
    }

    pub async fn reply_with_attachments(
        &mut self,
        content: &str,
        parent: &str,
        parent_actor: &str,
        media: &[MediaRef<'_>],
    ) -> Result<Value> {
        self.post_note(content, Some(parent), Some(parent_actor), media, "public", None)
            .await
    }

    pub async fn reply_with_attachments_visibility(
        &mut self,
        content: &str,
        parent: &str,
        parent_actor: &str,
        media: &[MediaRef<'_>],
        visibility: &str,
    ) -> Result<Value> {
        self.reply_with_attachments_visibility_language(
            content,
            parent,
            parent_actor,
            media,
            visibility,
            None,
        )
        .await
    }

    pub async fn reply_with_attachments_visibility_language(
        &mut self,
        content: &str,
        parent: &str,
        parent_actor: &str,
        media: &[MediaRef<'_>],
        visibility: &str,
        language: Option<&str>,
    ) -> Result<Value> {
        self.post_note(
            content,
            Some(parent),
            Some(parent_actor),
            media,
            visibility,
            language,
        )
        .await
    }

    fn visibility_addresses(
        &self,
        visibility: &str,
        mentions: &[String],
    ) -> (Vec<Value>, Vec<Value>) {
        let followers = format!("{}/followers", self.actor);
        let mut mention_values: Vec<Value> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for mention in mentions {
            if mention == &self.actor || !seen.insert(mention.clone()) {
                continue;
            }
            mention_values.push(json!(mention));
        }
        match visibility {
            "unlisted" => (
                vec![json!(followers)],
                std::iter::once(json!(PUBLIC))
                    .chain(mention_values.into_iter())
                    .collect(),
            ),
            "followers" => (vec![json!(followers)], mention_values),
            "direct" => (mention_values, Vec::new()),
            _ => (
                vec![json!(PUBLIC)],
                std::iter::once(json!(followers))
                    .chain(mention_values.into_iter())
                    .collect(),
            ),
        }
    }

    async fn post_note(
        &mut self,
        content: &str,
        parent: Option<&str>,
        parent_actor: Option<&str>,
        media: &[MediaRef<'_>],
        visibility: &str,
        language: Option<&str>,
    ) -> Result<Value> {
        let base = self.origin()?;
        let identity = format!("{}#identity", self.actor);
        let published = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let mention = parent_actor.map(actor_address);
        let body = match &mention {
            Some(handle) if !content.contains(handle.as_str()) => format!("{handle} {content}"),
            _ => content.to_string(),
        };
        let (body, mut tags, cc_mentions) = self
            .prepare_note_content(&body, parent.zip(parent_actor))
            .await;
        let html = crate::markdown::to_html(&body);

        let mut mentions = cc_mentions;
        if let Some(parent_actor) = parent_actor {
            if !mentions.iter().any(|id| id == parent_actor) {
                mentions.push(parent_actor.to_string());
            }
        }
        let (to, cc) = self.visibility_addresses(visibility, &mentions);
        if let (Some(parent_actor), Some(handle)) = (parent_actor, mention) {
            if !tags.iter().any(|tag| {
                tag["type"].as_str() == Some("Mention") && tag["href"].as_str() == Some(parent_actor)
            }) {
                tags.push(json!({
                    "type": "Mention",
                    "href": parent_actor,
                    "name": handle,
                }));
            }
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
            "to": to,
            "cc": cc,
        });
        if let Some(parent) = parent {
            note["inReplyTo"] = json!(parent);
        }
        if !tags.is_empty() {
            note["tag"] = Value::Array(tags);
        }
        set_content_language(&mut note, &html, language);
        add_attachments(&mut note, media);
        self.sign(&mut note, &identity)?;
        self.finish_create(note, &base, &identity, &published, to, cc)
            .await
    }

    async fn finish_create(
        &self,
        note: Value,
        base: &str,
        identity: &str,
        published: &str,
        to: Vec<Value>,
        cc: Vec<Value>,
    ) -> Result<Value> {
        let mut create = json!({
            "@context": [
                "https://www.w3.org/ns/activitystreams",
                "https://w3id.org/security/data-integrity/v2"
            ],
            "id": format!("{base}/activities/{}", new_id()),
            "type": "Create",
            "actor": &self.actor,
            "published": &published,
            "to": to,
            "cc": cc,
            "object": note,
        });
        self.sign(&mut create, &identity)?;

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
        self.sign(&mut follow, &identity)?;
        self.post_activity(&follow).await
    }

    pub async fn unfollow(&self, target: &str) -> Result<Value> {
        let base = self.origin()?;
        let identity = format!("{}#identity", self.actor);
        let mut undo = json!({
            "@context": [
                "https://www.w3.org/ns/activitystreams",
                "https://w3id.org/security/data-integrity/v2"
            ],
            "id": format!("{base}/activities/{}", new_id()),
            "type": "Undo",
            "actor": &self.actor,
            "object": {
                "id": format!("{base}/activities/{}", new_id()),
                "type": "Follow",
                "actor": &self.actor,
                "object": target,
            },
            "to": [target],
        });
        self.sign(&mut undo, &identity)?;
        self.post_activity(&undo).await
    }

    pub async fn request_email_login(relay: &str, address: &str) -> Result<Value> {
        let relay = relay.trim_end_matches('/');
        let http = reqwest::Client::new();
        let response = http
            .post(format!("{relay}/api/auth/email/request"))
            .header("content-type", "application/json")
            .body(serde_json::to_vec(&json!({ "address": address }))?)
            .send()
            .await
            .context("demande de lien par courriel")?;
        let status = response.status();
        let text = response.text().await?;
        if !status.is_success() {
            bail!("lien par courriel : HTTP {status} — {text}");
        }
        serde_json::from_str(&text).context("réponse de lien invalide")
    }

    pub async fn confirm_email(
        relay: &str,
        token: &str,
        code: Option<&str>,
        browser_token: Option<&str>,
    ) -> Result<Value> {
        let relay = relay.trim_end_matches('/');
        let http = reqwest::Client::new();
        let response = http
            .post(format!("{relay}/api/auth/email/confirm"))
            .header("content-type", "application/json")
            .body(serde_json::to_vec(&json!({
                "token": token,
                "code": code,
                "browser_token": browser_token,
            }))?)
            .send()
            .await
            .context("confirmation du lien")?;
        let status = response.status();
        let text = response.text().await?;
        if !status.is_success() {
            bail!("{text}");
        }
        serde_json::from_str(&text).context("réponse de confirmation invalide")
    }

    pub async fn request_email_link(&mut self, address: &str) -> Result<Value> {
        self.ensure_token().await?;
        let token = self
            .token
            .as_deref()
            .ok_or_else(|| anyhow!("jeton absent"))?;
        self.post_json_auth(
            "/api/email/link/request",
            &json!({ "address": address }),
            token,
        )
        .await
    }

    pub async fn outbox(&mut self) -> Result<Vec<Value>> {
        self.ensure_token().await?;
        let value = self.get_json("/api/outbox", self.token.as_deref()).await?;
        Ok(value["items"].as_array().cloned().unwrap_or_default())
    }

    /// Dépose une identité chiffrée pour un autre appareil. Le serveur ne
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

    /// Transforme les `@compte@domaine` en liens Markdown et construit les
    /// balises `Mention`/`Hashtag` ActivityPub correspondantes.
    async fn prepare_note_content(
        &mut self,
        source: &str,
        parent: Option<(&str, &str)>,
    ) -> (String, Vec<Value>, Vec<String>) {
        let base = self.origin().unwrap_or_default();
        let mentions = scan_mentions(source);
        let hashtags = scan_hashtags(source);
        let mut resolved: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        if let Some((_, parent_actor)) = parent {
            let handle = actor_address(parent_actor);
            resolved.insert(handle.to_lowercase(), parent_actor.to_string());
        }
        for (_, _, handle) in &mentions {
            let key = handle.to_lowercase();
            if resolved.contains_key(&key) {
                continue;
            }
            if let Ok(actor_id) = self.resolve(handle).await {
                resolved.insert(key, actor_id);
            }
        }
        let mut replacements: Vec<(usize, usize, String)> = Vec::new();
        let mut tags: Vec<Value> = Vec::new();
        let mut seen_tags: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut cc: Vec<String> = Vec::new();
        for (start, end, handle) in &mentions {
            let Some(actor_id) = resolved.get(&handle.to_lowercase()) else {
                continue;
            };
            replacements.push((*start, *end, format!("[{handle}]({actor_id})")));
            if seen_tags.insert(actor_id.clone()) {
                tags.push(json!({
                    "type": "Mention",
                    "href": actor_id,
                    "name": handle,
                }));
            }
            if !cc.contains(actor_id) {
                cc.push(actor_id.clone());
            }
        }
        for (start, end, tag) in &hashtags {
            let encoded: String =
                url::form_urlencoded::byte_serialize(tag.to_lowercase().as_bytes()).collect();
            let href = format!("{}/tags/{encoded}", base.trim_end_matches('/'));
            replacements.push((*start, *end, format!("[#{tag}]({href})")));
            if seen_tags.insert(format!("hashtag:{encoded}")) {
                tags.push(json!({
                    "type": "Hashtag",
                    "href": href,
                    "name": format!("#{tag}"),
                }));
            }
        }
        replacements.sort_by_key(|(start, _, _)| *start);
        let mut out = String::with_capacity(source.len());
        let mut position = 0;
        for (start, end, replacement) in replacements {
            if start < position || end > source.len() {
                continue;
            }
            out.push_str(&source[position..start]);
            out.push_str(&replacement);
            position = end;
        }
        out.push_str(&source[position..]);
        (out, tags, cc)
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
        self.sign(&mut person, &identity)?;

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
        self.sign(&mut update, &identity)?;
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
        self.sign(&mut like, &identity)?;
        self.post_activity(&like).await
    }

    pub async fn unlike(&self, like_id: &str, object: &str, author: &str) -> Result<Value> {
        let base = self.origin()?;
        let identity = format!("{}#identity", self.actor);
        let mut undo = json!({
            "@context": [
                "https://www.w3.org/ns/activitystreams",
                "https://w3id.org/security/data-integrity/v2"
            ],
            "id": format!("{base}/activities/{}", new_id()),
            "type": "Undo",
            "actor": &self.actor,
            "object": {
                "id": like_id,
                "type": "Like",
                "actor": &self.actor,
                "object": object,
            },
            "to": [PUBLIC],
            "cc": [format!("{}/followers", self.actor), author],
        });
        self.sign(&mut undo, &identity)?;
        self.post_activity(&undo).await
    }

    pub async fn unboost(&self, announce_id: &str, object: &str, author: &str) -> Result<Value> {
        let base = self.origin()?;
        let identity = format!("{}#identity", self.actor);
        let mut undo = json!({
            "@context": [
                "https://www.w3.org/ns/activitystreams",
                "https://w3id.org/security/data-integrity/v2"
            ],
            "id": format!("{base}/activities/{}", new_id()),
            "type": "Undo",
            "actor": &self.actor,
            "object": {
                "id": announce_id,
                "type": "Announce",
                "actor": &self.actor,
                "object": object,
            },
            "to": [PUBLIC],
            "cc": [format!("{}/followers", self.actor), author],
        });
        self.sign(&mut undo, &identity)?;
        self.post_activity(&undo).await
    }

    pub async fn edit(&self, object: &str, content: &str) -> Result<Value> {
        self.edit_with_attachments(object, content, &[]).await
    }

    pub async fn edit_with_media(
        &self,
        object: &str,
        content: &str,
        media: Option<MediaRef<'_>>,
    ) -> Result<Value> {
        match media {
            Some(media) => self.edit_with_attachments(object, content, &[media]).await,
            None => self.edit_with_attachments(object, content, &[]).await,
        }
    }

    pub async fn edit_with_attachments(
        &self,
        object: &str,
        content: &str,
        media: &[MediaRef<'_>],
    ) -> Result<Value> {
        self.edit_with_attachments_language(object, content, media, None)
            .await
    }

    pub async fn edit_with_attachments_language(
        &self,
        object: &str,
        content: &str,
        media: &[MediaRef<'_>],
        language: Option<&str>,
    ) -> Result<Value> {
        let base = self.origin()?;
        let identity = format!("{}#identity", self.actor);
        let updated = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let html = crate::markdown::to_html(content);
        let mut note = json!({
            "@context": [
                "https://www.w3.org/ns/activitystreams",
                "https://w3id.org/security/data-integrity/v2"
            ],
            "id": object,
            "type": "Note",
            "attributedTo": &self.actor,
            "content": html,
            "updated": updated,
            "to": [PUBLIC],
            "cc": [format!("{}/followers", self.actor)],
        });
        set_content_language(&mut note, &html, language);
        add_attachments(&mut note, media);
        self.sign(&mut note, &identity)?;
        let mut update = json!({
            "@context": [
                "https://www.w3.org/ns/activitystreams",
                "https://w3id.org/security/data-integrity/v2"
            ],
            "id": format!("{base}/activities/{}", new_id()),
            "type": "Update",
            "actor": &self.actor,
            "object": note,
            "published": updated,
            "to": [PUBLIC],
            "cc": [format!("{}/followers", self.actor)],
        });
        self.sign(&mut update, &identity)?;
        self.post_activity(&update).await
    }

    pub async fn delete(&self, object: &str) -> Result<Value> {
        let base = self.origin()?;
        let identity = format!("{}#identity", self.actor);
        let mut delete = json!({
            "@context": [
                "https://www.w3.org/ns/activitystreams",
                "https://w3id.org/security/data-integrity/v2"
            ],
            "id": format!("{base}/activities/{}", new_id()),
            "type": "Delete",
            "actor": &self.actor,
            "object": { "id": object, "type": "Tombstone" },
            "to": [PUBLIC],
            "cc": [format!("{}/followers", self.actor)],
        });
        self.sign(&mut delete, &identity)?;
        self.post_activity(&delete).await
    }

    pub async fn quote(
        &mut self,
        object: &str,
        author: &str,
        content: &str,
    ) -> Result<Value> {
        self.quote_with_attachments(object, author, content, &[])
            .await
    }

    pub async fn quote_with_media(
        &mut self,
        object: &str,
        author: &str,
        content: &str,
        media: Option<MediaRef<'_>>,
    ) -> Result<Value> {
        match media {
            Some(media) => {
                self.quote_with_attachments(object, author, content, &[media])
                    .await
            }
            None => {
                self.quote_with_attachments(object, author, content, &[])
                    .await
            }
        }
    }

    pub async fn quote_with_attachments(
        &mut self,
        object: &str,
        author: &str,
        content: &str,
        media: &[MediaRef<'_>],
    ) -> Result<Value> {
        self.quote_with_attachments_visibility(object, author, content, media, "public")
            .await
    }

    pub async fn quote_with_attachments_visibility(
        &mut self,
        object: &str,
        author: &str,
        content: &str,
        media: &[MediaRef<'_>],
        visibility: &str,
    ) -> Result<Value> {
        self.quote_with_attachments_visibility_language(
            object, author, content, media, visibility, None,
        )
        .await
    }

    pub async fn quote_with_attachments_visibility_language(
        &mut self,
        object: &str,
        author: &str,
        content: &str,
        media: &[MediaRef<'_>],
        visibility: &str,
        language: Option<&str>,
    ) -> Result<Value> {
        let base = self.origin()?;
        let identity = format!("{}#identity", self.actor);
        let published = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let (body, tags, cc_mentions) = self.prepare_note_content(content, None).await;
        let html = crate::markdown::to_html(&body);
        let mut mentions = cc_mentions;
        if !mentions.iter().any(|id| id == author) {
            mentions.push(author.to_string());
        }
        let (to, cc) = self.visibility_addresses(visibility, &mentions);
        let mut note = json!({
            "@context": quote_context(),
            "id": format!("{base}/objects/{}", new_id()),
            "type": "Note",
            "attributedTo": &self.actor,
            "content": html,
            "published": &published,
            "to": to,
            "cc": cc,
            "quote": object,
            "quoteUri": object,
        });
        if !tags.is_empty() {
            note["tag"] = Value::Array(tags);
        }
        set_content_language(&mut note, &html, language);
        add_attachments(&mut note, media);
        self.sign(&mut note, &identity)?;
        let mut create = json!({
            "@context": quote_context(),
            "id": format!("{base}/activities/{}", new_id()),
            "type": "Create",
            "actor": &self.actor,
            "published": &published,
            "to": to,
            "cc": cc,
            "object": note,
        });
        self.sign(&mut create, &identity)?;
        self.post_activity(&create).await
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
        self.sign(&mut announce, &identity)?;
        self.post_activity(&announce).await
    }

    pub async fn notifications(&mut self) -> Result<Value> {
        self.ensure_token().await?;
        self.get_json("/api/notifications", self.token.as_deref())
            .await
    }

    pub async fn notifications_unread(&mut self) -> Result<u64> {
        self.ensure_token().await?;
        let value = self
            .get_json("/api/notifications/count", self.token.as_deref())
            .await?;
        Ok(value["unread"].as_u64().unwrap_or(0))
    }

    pub async fn mark_notifications_read(&mut self, id: Option<&str>) -> Result<Value> {
        self.ensure_token().await?;
        let token = self.token.clone().ok_or_else(|| anyhow!("jeton absent"))?;
        let body = match id {
            Some(id) => json!({ "id": id }),
            None => json!({ "all": true }),
        };
        self.post_json_auth("/api/notifications/read", &body, &token)
            .await
    }

    pub async fn preview(&mut self, url: &str) -> Result<Value> {
        self.ensure_token().await?;
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("url", url)
            .finish();
        let value = self
            .get_json(&format!("/api/preview?{query}"), self.token.as_deref())
            .await?;
        Ok(value.get("preview").cloned().unwrap_or(Value::Null))
    }

    pub async fn linked_accounts(&mut self) -> Result<Vec<Value>> {
        self.ensure_token().await?;
        let value = self
            .get_json("/api/accounts/linked", self.token.as_deref())
            .await?;
        Ok(value["items"].as_array().cloned().unwrap_or_default())
    }

    pub async fn switch_account(&mut self, actor: &str) -> Result<Value> {
        self.ensure_token().await?;
        let token = self.token.clone().ok_or_else(|| anyhow!("jeton absent"))?;
        self.post_json_auth(
            "/api/accounts/switch",
            &json!({ "actor": actor }),
            &token,
        )
        .await
    }

    pub async fn linked_emails(&mut self) -> Result<Vec<Value>> {
        self.ensure_token().await?;
        let value = self.get_json("/api/emails", self.token.as_deref()).await?;
        Ok(value["items"].as_array().cloned().unwrap_or_default())
    }

    pub async fn profile(&mut self, actor: &str) -> Result<Value> {
        self.ensure_token().await?;
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("actor", actor)
            .finish();
        self.get_json(&format!("/api/profile?{query}"), self.token.as_deref())
            .await
    }

    pub async fn update_account_aliases(&mut self, aliases: &[String]) -> Result<Value> {
        self.ensure_token().await?;
        let token = self.token.clone().unwrap_or_default();
        self.post_json_auth(
            "/api/account/aliases",
            &json!({ "aliases": aliases }),
            &token,
        )
        .await
    }

    pub async fn move_account(&mut self, target: &str) -> Result<Value> {
        self.ensure_token().await?;
        let token = self.token.clone().unwrap_or_default();
        self.post_json_auth(
            "/api/account/move",
            &json!({ "target": target }),
            &token,
        )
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

    pub async fn followers(&self, actor: &str) -> Result<Vec<Value>> {
        self.public_account_list("followers", actor).await
    }

    pub async fn following(&self, actor: &str) -> Result<Vec<Value>> {
        self.public_account_list("following", actor).await
    }

    async fn public_account_list(&self, kind: &str, actor: &str) -> Result<Vec<Value>> {
        if actor.trim().is_empty() {
            bail!("acteur invalide");
        }
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("actor", actor)
            .finish();
        let value = self
            .get_public_json(&format!("{}/api/public/{kind}?{query}", self.relay))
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
        let value = self.search_all(query).await?;
        Ok(value["items"].as_array().cloned().unwrap_or_default())
    }

    pub async fn search_all(&mut self, query: &str) -> Result<Value> {
        self.ensure_token().await?;
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("q", query)
            .finish();
        self.get_json(&format!("/api/search?{query}"), self.token.as_deref())
            .await
    }

    pub async fn search_known_accounts(&mut self, query: &str) -> Result<Vec<Value>> {
        self.ensure_token().await?;
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("q", query)
            .finish();
        let value = self
            .get_json(&format!("/api/accounts/search?{query}"), self.token.as_deref())
            .await?;
        Ok(value["items"].as_array().cloned().unwrap_or_default())
    }

    pub async fn suggest(&mut self, query: &str) -> Result<Value> {
        self.ensure_token().await?;
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("q", query)
            .finish();
        self.get_json(&format!("/api/suggest?{query}"), self.token.as_deref())
            .await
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

    pub async fn thread_progress(&mut self, id: &str) -> Result<Value> {
        self.ensure_token().await?;
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("id", id)
            .finish();
        self.get_json(&format!("/api/thread/progress?{query}"), self.token.as_deref())
            .await
    }

    pub async fn timeline(&mut self) -> Result<Vec<Value>> {
        self.timeline_for_list(None).await
    }

    pub async fn timeline_for_list(&mut self, list_id: Option<i64>) -> Result<Vec<Value>> {
        self.ensure_token().await?;
        let stamp = Utc::now().timestamp_millis();
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        query.append_pair("ts", &stamp.to_string());
        if let Some(list_id) = list_id {
            query.append_pair("list", &list_id.to_string());
        }
        let query = query.finish();
        let value = self
            .get_json(&format!("/api/timeline?{query}"), self.token.as_deref())
            .await?;
        Ok(value["items"].as_array().cloned().unwrap_or_default())
    }

    pub async fn lists(&mut self) -> Result<Vec<Value>> {
        self.ensure_token().await?;
        let value = self.get_json("/api/lists", self.token.as_deref()).await?;
        Ok(value["lists"].as_array().cloned().unwrap_or_default())
    }

    pub async fn create_list(&mut self, name: &str) -> Result<Value> {
        self.ensure_token().await?;
        let token = self.token.clone().unwrap_or_default();
        self.post_json_auth("/api/lists", &json!({ "name": name }), &token)
            .await
    }

    pub async fn rename_list(&mut self, id: i64, name: &str) -> Result<Value> {
        self.ensure_token().await?;
        let token = self.token.clone().unwrap_or_default();
        self.post_json_auth(
            &format!("/api/lists/{id}/rename"),
            &json!({ "name": name }),
            &token,
        )
        .await
    }

    pub async fn delete_list(&mut self, id: i64) -> Result<Value> {
        self.ensure_token().await?;
        let token = self.token.clone().unwrap_or_default();
        self.post_json_auth(&format!("/api/lists/{id}/delete"), &json!({}), &token)
            .await
    }

    pub async fn add_list_account(&mut self, id: i64, actor: &str) -> Result<Value> {
        self.ensure_token().await?;
        let token = self.token.clone().unwrap_or_default();
        self.post_json_auth(
            &format!("/api/lists/{id}/accounts/add"),
            &json!({ "actor": actor }),
            &token,
        )
        .await
    }

    pub async fn remove_list_account(&mut self, id: i64, actor: &str) -> Result<Value> {
        self.ensure_token().await?;
        let token = self.token.clone().unwrap_or_default();
        self.post_json_auth(
            &format!("/api/lists/{id}/accounts/remove"),
            &json!({ "actor": actor }),
            &token,
        )
        .await
    }

    pub async fn refresh_timeline(&mut self, list_id: Option<i64>) -> Result<Value> {
        self.ensure_token().await?;
        let token = self.token.clone().unwrap_or_default();
        let mut body = serde_json::Map::new();
        if let Some(list_id) = list_id {
            body.insert("list_id".to_string(), json!(list_id));
        }
        self.post_json_auth("/api/timeline/refresh", &Value::Object(body), &token)
            .await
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

    fn sign(&self, document: &mut Value, verification_method: &str) -> Result<()> {
        if let Some(identity) = self.identity.as_ref() {
            proof::sign_document(document, identity, verification_method)?;
        }
        Ok(())
    }

    async fn ensure_token(&mut self) -> Result<()> {
        if self.token.is_none() {
            self.auth().await?;
        }
        Ok(())
    }

    async fn post_activity(&self, activity: &Value) -> Result<Value> {
        let mut request = self
            .http
            .post(format!("{}/api/outbox", self.relay))
            .header("content-type", "application/activity+json")
            .body(serde_json::to_vec(activity)?);
        if let Some(token) = self.token.as_deref() {
            request = request.bearer_auth(token);
        }
        let response = request.send().await.context("publication")?;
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

fn scan_mentions(source: &str) -> Vec<(usize, usize, String)> {
    let chars: Vec<(usize, char)> = source.char_indices().collect();
    let mut out = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if chars[index].1 != '@' {
            index += 1;
            continue;
        }
        let previous = index.checked_sub(1).map(|i| chars[i].1);
        if previous
            .map(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '/' | ':' | '.'))
            .unwrap_or(false)
        {
            index += 1;
            continue;
        }
        let mut cursor = index + 1;
        let local_start = cursor;
        while cursor < chars.len()
            && (chars[cursor].1.is_alphanumeric() || matches!(chars[cursor].1, '_' | '.' | '-'))
        {
            cursor += 1;
        }
        if cursor == local_start || cursor >= chars.len() || chars[cursor].1 != '@' {
            index += 1;
            continue;
        }
        cursor += 1;
        let domain_start = cursor;
        while cursor < chars.len() {
            let ch = chars[cursor].1;
            if ch.is_alphanumeric() || matches!(ch, '.' | '-') {
                cursor += 1;
            } else if ch == ':' {
                cursor += 1;
                while cursor < chars.len() && chars[cursor].1.is_ascii_digit() {
                    cursor += 1;
                }
                break;
            } else {
                break;
            }
        }
        let mut end_index = cursor;
        while end_index > domain_start && matches!(chars[end_index - 1].1, '.' | '-') {
            end_index -= 1;
        }
        let has_domain = chars[domain_start..end_index]
            .iter()
            .any(|(_, ch)| *ch == '.' || *ch == ':');
        if end_index == domain_start || !has_domain {
            index += 1;
            continue;
        }
        let start = chars[index].0;
        let last = chars[end_index - 1];
        let end = last.0 + last.1.len_utf8();
        out.push((start, end, source[start..end].to_string()));
        index = end_index;
    }
    out
}

fn scan_hashtags(source: &str) -> Vec<(usize, usize, String)> {
    let chars: Vec<(usize, char)> = source.char_indices().collect();
    let mut out = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if chars[index].1 != '#' {
            index += 1;
            continue;
        }
        let previous = index.checked_sub(1).map(|i| chars[i].1);
        if previous
            .map(|ch| ch.is_alphanumeric() || matches!(ch, '/' | '&' | '#' | '_'))
            .unwrap_or(false)
        {
            index += 1;
            continue;
        }
        let mut cursor = index + 1;
        while cursor < chars.len()
            && (chars[cursor].1.is_alphanumeric() || matches!(chars[cursor].1, '_' | '-'))
        {
            cursor += 1;
        }
        if cursor == index + 1 {
            index += 1;
            continue;
        }
        let start = chars[index].0;
        let last = chars[cursor - 1];
        let end = last.0 + last.1.len_utf8();
        out.push((start, end, source[start + 1..end].to_string()));
        index = cursor;
    }
    out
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
