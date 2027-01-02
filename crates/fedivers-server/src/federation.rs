use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{anyhow, bail, Context, Result};
use axum::http::HeaderMap;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use chrono::{DateTime, Utc};
use ed25519_dalek::VerifyingKey;
use http::StatusCode;
use rsa::RsaPrivateKey;
use serde_json::Value;
use sha2::{Digest, Sha256};
use url::Url;

use crate::{
    httpsig, keys,
    store::{AppState, CachedRemote, PublicKey, RemoteActor, ThreadProgress},
};

/// Clés de transport locales utilisables pour signer un fetch sortant.
/// Les comptes les plus actifs passent d'abord : leurs clés sont les plus
/// susceptibles d'être déjà connues du serveur distant.
async fn local_signers(state: &AppState) -> Vec<(String, Arc<RsaPrivateKey>)> {
    let actors: Vec<_> = state.actors.read().await.values().cloned().collect();
    let mut signers = Vec::new();
    for handle in actors {
        let actor = handle.lock().await;
        let score = actor.followers.len() + actor.outbox.len() + actor.inbox.len();
        signers.push((score, actor.id.clone(), actor.transport.clone()));
    }
    signers.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    signers
        .into_iter()
        .map(|(_, id, transport)| (id, transport))
        .collect()
}

/// Récupère (avec cache) le document d'un acteur distant.
pub async fn fetch_remote_actor(state: &AppState, actor_id: &str) -> Result<RemoteActor> {
    if let Some(cached) = state.remotes.read().await.get(actor_id) {
        if cached.at.elapsed() < Duration::from_secs(3600) {
            return Ok(cached.actor.clone());
        }
    }

    let url =
        Url::parse(actor_id).with_context(|| format!("URL d'acteur invalide : {actor_id}"))?;
    let bytes = signed_get(state, &url, "application/activity+json")
        .await
        .with_context(|| format!("acteur distant {actor_id}"))?;
    let value: Value = serde_json::from_slice(&bytes).context("acteur distant : JSON invalide")?;
    let remote = parse_remote_actor(&value)?;

    if remote.id != actor_id {
        bail!(
            "acteur distant : id incohérent (attendu {actor_id}, reçu {})",
            remote.id
        );
    }

    state.remotes.write().await.insert(
        actor_id.to_string(),
        CachedRemote {
            at: Instant::now(),
            actor: remote.clone(),
        },
    );

    Ok(remote)
}

/// GET signé (l'acteur distant peut exiger une signature HTTP), borné en taille.
async fn signed_get(state: &AppState, url: &Url, accept: &str) -> Result<Vec<u8>> {
    check_url(state, url).await?;

    // Mastodon (authorized fetch) exige une signature HTTP même pour les GET
    // publics. Si une clé locale est inconnue ou en cache négatif chez le
    // serveur distant, on essaie les autres comptes avant de renoncer.
    for (signer_id, transport) in local_signers(state).await.into_iter().take(4) {
        let mut headers = httpsig::sign_get_request(
            &transport,
            &format!("{signer_id}#main-key"),
            url,
            &httpsig::http_date_now(),
        )?;
        // Le client HTTP ajoute lui-même `Host`/`:authority` ; envoyer aussi
        // l'en-tête signé `host` provoque un doublon rejeté par certains nginx.
        headers.remove("host");
        let response = state
            .http
            .get(url.clone())
            .header(reqwest::header::ACCEPT, accept)
            .headers(headers)
            .send()
            .await
            .with_context(|| format!("GET {url}"))?;
        if response.status().is_success() {
            return read_limited(response).await;
        }
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        let snippet: String = body.chars().take(300).collect();
        // Seuls 401/403 dépendent de la clé choisie. Les autres refus sont
        // propres à la requête : inutile d'essayer les comptes suivants.
        if matches!(status.as_u16(), 401 | 403) {
            tracing::warn!(%url, %status, %snippet, signer = %signer_id, "GET signé refusé");
            continue;
        }
        break;
    }

    // Certaines ressources publiques restent accessibles sans signature.
    let response = state
        .http
        .get(url.clone())
        .header(reqwest::header::ACCEPT, accept)
        .send()
        .await
        .with_context(|| format!("GET {url} (sans signature)"))?;
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        let snippet: String = body.chars().take(300).collect();
        bail!("HTTP {status} — {snippet}");
    }
    read_limited(response).await
}

async fn read_limited(response: reqwest::Response) -> Result<Vec<u8>> {
    let bytes = response.bytes().await.context("lecture de la réponse")?;
    if bytes.len() > 1_048_576 {
        bail!("réponse trop volumineuse");
    }
    Ok(bytes.to_vec())
}

fn parse_handle(target: &str) -> Option<(String, String)> {
    let without_at = target.trim().strip_prefix('@').unwrap_or(target.trim());
    if without_at.contains("://") || without_at.contains('/') {
        return None;
    }
    let (user, domain) = without_at.rsplit_once('@')?;
    if user.is_empty() || domain.is_empty() {
        return None;
    }
    Some((user.to_string(), domain.to_string()))
}

async fn webfinger_actor(state: &AppState, user: &str, domain: &str, scheme: &str) -> Result<Url> {
    let url = Url::parse(&format!(
        "{scheme}://{domain}/.well-known/webfinger?resource=acct:{user}@{domain}"
    ))
    .context("URL WebFinger invalide")?;
    check_url(state, &url).await?;

    let response = state
        .http
        .get(url.clone())
        .header(
            reqwest::header::ACCEPT,
            "application/jrd+json, application/json",
        )
        .send()
        .await
        .with_context(|| format!("WebFinger {url}"))?;
    if !response.status().is_success() {
        bail!("WebFinger {url} : HTTP {}", response.status());
    }
    let bytes = response.bytes().await.context("WebFinger : lecture")?;
    let value: Value = serde_json::from_slice(&bytes).context("WebFinger : JSON invalide")?;
    let links = value["links"]
        .as_array()
        .ok_or_else(|| anyhow!("WebFinger sans liens"))?;
    for link in links {
        if link["rel"].as_str() != Some("self") {
            continue;
        }
        let kind = link["type"].as_str().unwrap_or("");
        if !kind.contains("activity+json") && !kind.contains("ld+json") {
            continue;
        }
        if let Some(href) = link["href"].as_str() {
            return Url::parse(href).context("lien d'acteur WebFinger invalide");
        }
    }
    bail!("WebFinger sans lien ActivityPub")
}

/// Résout un handle (`@user@domaine`), une URL profil (`/@user`) ou une URL
/// d'acteur vers son identifiant canonique.
fn local_remote_actor(state: &AppState, actor: &crate::store::Actor) -> RemoteActor {
    RemoteActor {
        id: actor.id.clone(),
        inbox: format!("{}/inbox", actor.id),
        shared_inbox: Some(format!("{}/inbox", state.config.base_url)),
        public_key: None,
        ed25519_keys: HashMap::new(),
        also_known_as: actor.also_known_as.clone(),
        username: Some(actor.username.clone()),
        name: actor
            .display_name
            .clone()
            .or_else(|| Some(actor.username.clone())),
        icon: actor.avatar_url.clone(),
        summary: actor
            .summary
            .clone()
            .or_else(|| Some("Compte fedivers".to_string())),
        header: actor.header_url.clone(),
        outbox: Some(format!("{}/outbox", actor.id)),
        followers: Some(format!("{}/followers", actor.id)),
        following: Some(format!("{}/following", actor.id)),
    }
}

pub async fn resolve_actor(state: &AppState, target: &str) -> Result<RemoteActor> {
    let target = target.trim();
    if let Some(handle) = state.actor_by_id(target).await {
        let actor = handle.lock().await;
        return Ok(local_remote_actor(state, &actor));
    }
    if let Some((user, domain)) = parse_handle(target) {
        let local_domain = state.config.domain.as_str();
        if domain == local_domain || domain.starts_with(&format!("{local_domain}:")) {
            if let Some(handle) = state.actor_by_name(&user).await {
                let actor = handle.lock().await;
                return Ok(local_remote_actor(state, &actor));
            }
        }
    }
    if let Some(cached) = state.remotes.read().await.get(target) {
        if cached.at.elapsed() < Duration::from_secs(3600) {
            return Ok(cached.actor.clone());
        }
    }

    let mut scheme = "https".to_string();
    let handle = parse_handle(target).or_else(|| {
        let url = Url::parse(target).ok()?;
        let first = url.path_segments()?.next()?;
        let name = first.strip_prefix('@')?;
        scheme = url.scheme().to_string();
        let host = match url.port() {
            Some(port) => format!("{}:{port}", url.host_str()?),
            None => url.host_str()?.to_string(),
        };
        Some((name.to_string(), host))
    });

    let url = match handle {
        Some((user, domain)) => {
            if scheme == "https" && state.config.allow_http && domain.contains(':') {
                scheme = "http".to_string();
            }
            webfinger_actor(state, &user, &domain, &scheme).await?
        }
        None => Url::parse(target).with_context(|| format!("URL d'acteur invalide : {target}"))?,
    };

    let bytes = signed_get(state, &url, "application/activity+json").await?;
    let value: Value = serde_json::from_slice(&bytes).context("acteur : JSON invalide")?;
    let remote = parse_remote_actor(&value)?;

    let now = Instant::now();
    let mut remotes = state.remotes.write().await;
    remotes.insert(
        remote.id.clone(),
        CachedRemote {
            at: now,
            actor: remote.clone(),
        },
    );
    remotes.insert(
        target.to_string(),
        CachedRemote {
            at: now,
            actor: remote.clone(),
        },
    );
    Ok(remote)
}

fn unwrap_create(value: Value) -> Value {
    if value["type"].as_str() == Some("Create") {
        value["object"].clone()
    } else {
        value
    }
}

async fn fetch_json_url(state: &AppState, url: &str) -> Result<Value> {
    let url = Url::parse(url).with_context(|| format!("URL invalide : {url}"))?;
    let bytes = signed_get(state, &url, "application/activity+json").await?;
    serde_json::from_slice(&bytes).context("réponse ActivityPub invalide")
}

/// Récupère un objet ActivityPub local ou distant (Note, Article…).
pub async fn fetch_object(state: &AppState, id: &str) -> Result<Value> {
    if id.starts_with(&format!("{}/", state.config.base_url)) {
        for actor in state.all_actors().await {
            let actor = actor.lock().await;
            for record in actor.outbox.iter().chain(actor.inbox.iter()) {
                if record.activity["id"].as_str() == Some(id) {
                    return Ok(unwrap_create(record.activity.clone()));
                }
                if record.activity["object"]["id"].as_str() == Some(id) {
                    return Ok(record.activity["object"].clone());
                }
            }
        }
        bail!("objet local introuvable : {id}");
    }
    if let Ok(Some(cached)) = state.db.get_remote_object(id) {
        return Ok(cached);
    }
    if let Ok(Some(cached)) = state.db.get_timeline_object(id) {
        let _ = state.db.upsert_remote_object(id, &cached);
        return Ok(cached);
    }
    let object = unwrap_create(fetch_json_url(state, id).await?);
    if let Err(error) = state.db.upsert_remote_object(id, &object) {
        tracing::warn!(%id, %error, "persistance de l'objet distant impossible");
    }
    Ok(object)
}

async fn local_replies(state: &AppState, parent_id: &str) -> Vec<Value> {
    let mut replies = Vec::new();
    for actor in state.all_actors().await {
        let actor = actor.lock().await;
        for record in actor.outbox.iter().chain(actor.inbox.iter()) {
            let object = &record.activity["object"];
            if object["inReplyTo"].as_str() == Some(parent_id) {
                replies.push(object.clone());
            }
        }
    }
    replies
}

/// Suit la collection `replies` d'un objet distant. Les serveurs ActivityPub
/// la présentent soit inline, soit via `first`/`next`.
async fn remote_replies(state: &AppState, object: &Value) -> Vec<Value> {
    let Some(replies) = object.get("replies") else {
        return Vec::new();
    };

    let mut page = match replies {
        Value::String(url) => match fetch_json_url(state, url).await {
            Ok(value) => value,
            Err(_) => return Vec::new(),
        },
        Value::Object(map) => {
            if map.contains_key("orderedItems") || map.contains_key("items") {
                replies.clone()
            } else if let Some(first) = map.get("first") {
                match first {
                    Value::String(url) => match fetch_json_url(state, url).await {
                        Ok(value) => value,
                        Err(_) => return Vec::new(),
                    },
                    _ => first.clone(),
                }
            } else {
                return Vec::new();
            }
        }
        _ => return Vec::new(),
    };

    let mut result = Vec::new();
    for _ in 0..20 {
        let items = page
            .get("orderedItems")
            .or_else(|| page.get("items"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for item in items {
            let object = match item {
                Value::String(url) => match fetch_object(state, &url).await {
                    Ok(value) => value,
                    Err(_) => continue,
                },
                value => unwrap_create(value),
            };
            if object["id"].is_string() {
                result.push(object);
            }
        }
        if let Some(next) = page.get("next").and_then(Value::as_str) {
            match fetch_json_url(state, next).await {
                Ok(value) => page = value,
                Err(_) => break,
            }
        } else {
            break;
        }
    }
    result.truncate(500);
    result
}

/// Nombre d'éléments d'une collection ActivityPub (sans charger les pages).
pub async fn collection_total(state: &AppState, value: &Value) -> Option<u64> {
    if let Some(total) = value.get("totalItems").and_then(Value::as_u64) {
        return Some(total);
    }
    let url = value.as_str()?;
    let page = fetch_json_url(state, url).await.ok()?;
    if let Some(total) = page.get("totalItems").and_then(Value::as_u64) {
        return Some(total);
    }
    page.get("first")
        .and_then(|first| first.get("totalItems"))
        .and_then(Value::as_u64)
}

/// Première(s) page(s) d'une collection ActivityPub (likes, shares…).
pub async fn fetch_collection(state: &AppState, value: &Value) -> Result<Vec<Value>> {
    let mut page = match value {
        Value::String(url) => fetch_json_url(state, url).await?,
        Value::Object(map) => {
            if map.contains_key("orderedItems") || map.contains_key("items") {
                value.clone()
            } else if let Some(first) = map.get("first") {
                match first {
                    Value::String(url) => fetch_json_url(state, url).await?,
                    _ => first.clone(),
                }
            } else {
                return Ok(Vec::new());
            }
        }
        _ => return Ok(Vec::new()),
    };

    let mut items = Vec::new();
    for _ in 0..10 {
        let batch = page
            .get("orderedItems")
            .or_else(|| page.get("items"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        items.extend(batch);
        if items.len() >= 200 {
            break;
        }
        if let Some(next) = page.get("next").and_then(Value::as_str) {
            page = fetch_json_url(state, next).await?;
        } else {
            break;
        }
    }
    items.truncate(200);
    Ok(items)
}

/// Construit un fil : ancêtres, objet demandé, puis réponses descendantes.
pub async fn fetch_thread(state: &Arc<AppState>, id: &str) -> Result<Vec<Value>> {
    fetch_thread_with_progress(state, id, None).await
}

pub async fn fetch_thread_with_progress(
    state: &Arc<AppState>,
    id: &str,
    progress: Option<Arc<tokio::sync::RwLock<ThreadProgress>>>,
) -> Result<Vec<Value>> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(14);
    let mut focus = match tokio::time::timeout(
        std::time::Duration::from_secs(10),
        fetch_object(state, id),
    )
    .await
    {
        Ok(result) => result?,
        Err(_) => anyhow::bail!("délai de récupération du message dépassé"),
    };
    let enrich = progress.is_some();
    let mut enrichment_actors: HashMap<String, Value> = HashMap::new();
    if enrich {
        crate::routes::enrich_object(state, &mut focus, &mut enrichment_actors).await;
    }
    if let Some(progress) = &progress {
        progress.write().await.items = vec![focus.clone()];
    }
    let mut seen = HashSet::new();
    let mut items = Vec::new();

    let mut ancestors = Vec::new();
    let mut visited = HashSet::new();
    let mut current = focus.clone();
    while let Some(parent_id) = current["inReplyTo"].as_str() {
        if ancestors.len() >= 30 || !visited.insert(parent_id.to_string()) {
            break;
        }
        if deadline.saturating_duration_since(tokio::time::Instant::now())
            < std::time::Duration::from_millis(500)
        {
            break;
        }
        match tokio::time::timeout(
            std::time::Duration::from_secs(4),
            fetch_object(state, parent_id),
        )
        .await
        {
            Ok(Ok(mut parent)) => {
                if enrich {
                    crate::routes::enrich_object(state, &mut parent, &mut enrichment_actors)
                        .await;
                }
                ancestors.push(parent.clone());
                if let Some(progress) = &progress {
                    progress.write().await.items.push(parent.clone());
                }
                current = parent;
            }
            Ok(Err(error)) => {
                tracing::warn!(%parent_id, %error, "fil : message parent introuvable");
                ancestors.push(serde_json::json!({
                    "id": parent_id,
                    "type": "Tombstone",
                    "_missing": true,
                    "content": "<p>Message parent introuvable ou supprimé.</p>",
                }));
                break;
            }
            Err(_) => break,
        }
    }
    ancestors.reverse();
    for ancestor in ancestors {
        if let Some(ancestor_id) = ancestor["id"].as_str() {
            if seen.insert(ancestor_id.to_string()) {
                items.push(ancestor);
            }
        }
    }
    if let Some(focus_id) = focus["id"].as_str() {
        seen.insert(focus_id.to_string());
    }
    items.push(focus.clone());
    if let Some(progress) = &progress {
        progress.write().await.items = items.clone();
    }

    // On parcourt les réponses de tous les messages connus du fil, pas
    // seulement celles du message cliqué : sinon les branches sœurs
    // (réponses à un ancêtre) sont oubliées.
    let mut queue = VecDeque::from(items.clone());
    while let Some(parent) = queue.pop_front() {
        if items.len() >= 500
            || deadline.saturating_duration_since(tokio::time::Instant::now())
                < std::time::Duration::from_millis(300)
        {
            break;
        }
        let parent_id = parent["id"].as_str().unwrap_or("").to_string();
        let mut replies = local_replies(state, &parent_id).await;
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if !remaining.is_zero() {
            let budget = remaining.min(std::time::Duration::from_secs(4));
            if let Ok(remote) =
                tokio::time::timeout(budget, remote_replies(state, &parent)).await
            {
                replies.extend(remote);
            }
        }
        for mut reply in replies {
            let Some(reply_id) = reply["id"].as_str().map(str::to_string) else {
                continue;
            };
            if !seen.insert(reply_id) {
                continue;
            }
            if enrich {
                crate::routes::enrich_object(state, &mut reply, &mut enrichment_actors).await;
            }
            items.push(reply.clone());
            queue.push_back(reply);
            if items.len() >= 500 {
                break;
            }
        }
        if let Some(progress) = &progress {
            progress.write().await.items = items.clone();
        }
    }

    items.sort_by(|left, right| published_key(left).cmp(published_key(right)));
    if let Some(progress) = &progress {
        progress.write().await.items = items.clone();
    }
    Ok(items)
}

fn published_key(object: &Value) -> &str {
    object
        .get("published")
        .and_then(Value::as_str)
        .unwrap_or("")
}

/// Récupère les identifiants d'une collection ActivityPub (abonnés/abonnements)
/// sur quelques pages, pour les profils distants dont les listes ne sont pas
/// stockées localement.
pub async fn fetch_account_collection(
    state: &AppState,
    collection_url: &str,
    max_pages: usize,
) -> Result<(u64, Vec<String>)> {
    fn extract_ids(value: &Value) -> Vec<String> {
        let array = value["orderedItems"]
            .as_array()
            .or_else(|| value["items"].as_array());
        array
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| match item {
                        Value::String(id) => Some(id.clone()),
                        Value::Object(map) => map
                            .get("id")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        _ => None,
                    })
                    .filter(|id| id.starts_with("http://") || id.starts_with("https://"))
                    .collect()
            })
            .unwrap_or_default()
    }

    let url = Url::parse(collection_url).context("URL de collection invalide")?;
    let value: Value =
        serde_json::from_slice(&signed_get(state, &url, "application/activity+json").await?)
            .context("collection ActivityPub invalide")?;
    let total = value["totalItems"].as_u64().unwrap_or(0);
    let mut ids = extract_ids(&value);
    let mut next_url = value["next"].as_str().map(str::to_string);
    if ids.is_empty() {
        if let Some(first) = value["first"].as_str() {
            let first_url = Url::parse(first).context("URL de première page invalide")?;
            let page: Value = serde_json::from_slice(
                &signed_get(state, &first_url, "application/activity+json").await?,
            )
            .context("page de collection invalide")?;
            ids.extend(extract_ids(&page));
            next_url = page["next"].as_str().map(str::to_string);
        }
    }
    let mut pages = 1;
    while let Some(next) = next_url {
        if pages >= max_pages.max(1) {
            break;
        }
        pages += 1;
        let Ok(next_parsed) = Url::parse(&next) else {
            break;
        };
        let Ok(bytes) = signed_get(state, &next_parsed, "application/activity+json").await else {
            break;
        };
        let Ok(page) = serde_json::from_slice::<Value>(&bytes) else {
            break;
        };
        ids.extend(extract_ids(&page));
        next_url = page["next"].as_str().map(str::to_string);
    }
    let mut seen = HashSet::new();
    ids.retain(|id| seen.insert(id.clone()));
    Ok((total, ids))
}

/// Première page de l'outbox d'un acteur (local ou distant), limitée à 20 items.
pub async fn fetch_outbox(state: &AppState, actor_id: &str) -> Result<Vec<Value>> {
    if let Some(handle) = state.actor_by_id(actor_id).await {
        let actor = handle.lock().await;
        return Ok(actor
            .outbox
            .iter()
            .rev()
            .take(20)
            .map(|record| record.activity.clone())
            .collect());
    }

    let cached_outbox = state
        .remotes
        .read()
        .await
        .get(actor_id)
        .and_then(|cached| cached.actor.outbox.clone());
    let outbox_url = cached_outbox
        .unwrap_or_else(|| format!("{}/outbox", actor_id.trim_end_matches('/')));
    let url = Url::parse(&outbox_url)
        .with_context(|| format!("URL d'outbox invalide : {outbox_url}"))?;
    let bytes = signed_get(state, &url, "application/activity+json").await?;
    let mut value: Value = serde_json::from_slice(&bytes).context("outbox : JSON invalide")?;

    let mut items = value["orderedItems"]
        .as_array()
        .cloned()
        .unwrap_or_default();

    // Mastodon renvoie `first` comme URL de page, pas la page elle-même.
    if items.is_empty() {
        if let Some(first) = value["first"].as_str() {
            let first = Url::parse(first).context("URL de première page invalide")?;
            let page: Value = serde_json::from_slice(
                &signed_get(state, &first, "application/activity+json").await?,
            )
            .context("page d'outbox : JSON invalide")?;
            value = page;
            items = value["orderedItems"]
                .as_array()
                .cloned()
                .unwrap_or_default();
        }
    }

    items.truncate(20);
    Ok(items)
}

pub fn parse_remote_actor(value: &Value) -> Result<RemoteActor> {
    let id = value["id"]
        .as_str()
        .ok_or_else(|| anyhow!("acteur distant sans id"))?
        .to_string();
    let inbox = value["inbox"]
        .as_str()
        .ok_or_else(|| anyhow!("acteur distant sans inbox"))?
        .to_string();
    let shared_inbox = value
        .pointer("/endpoints/sharedInbox")
        .and_then(Value::as_str)
        .map(str::to_string);

    let mut public_key = None;
    if let Some(key) = value.get("publicKey") {
        let key_id = key
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if let Some(pem) = key.get("publicKeyPem").and_then(Value::as_str) {
            match keys::transport_from_public_pem(pem) {
                Ok(parsed) => {
                    public_key = Some(PublicKey {
                        id: key_id,
                        key: parsed,
                    })
                }
                Err(error) => {
                    tracing::warn!(%id, %error, "clé publique distante illisible");
                }
            }
        }
    }

    let mut ed25519_keys = HashMap::new();
    if let Some(methods) = value.get("assertionMethod") {
        collect_multikeys(methods, &mut ed25519_keys);
    }
    if let Some(key) = value.get("publicKey") {
        collect_multikeys(key, &mut ed25519_keys);
    }

    let also_known_as = value["alsoKnownAs"]
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    let username = value
        .get("preferredUsername")
        .and_then(Value::as_str)
        .map(str::to_string);
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
        .or_else(|| value.get("preferredUsername").and_then(Value::as_str))
        .map(str::to_string);
    let icon = media_url(value.get("icon"));
    let header = media_url(value.get("image"));
    let summary = value["summary"].as_str().map(str::to_string);
    let outbox = value["outbox"].as_str().map(str::to_string);
    let followers = value["followers"].as_str().map(str::to_string);
    let following = value["following"].as_str().map(str::to_string);

    Ok(RemoteActor {
        id,
        inbox,
        shared_inbox,
        public_key,
        ed25519_keys,
        also_known_as,
        username,
        name,
        icon,
        summary,
        header,
        outbox,
        followers,
        following,
    })
}

fn media_url(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(url) => Some(url.clone()),
        Value::Array(items) => items.iter().find_map(|item| media_url(Some(item))),
        Value::Object(map) => map
            .get("url")
            .and_then(|url| media_url(Some(url)))
            .or_else(|| map.get("href").and_then(Value::as_str).map(str::to_string)),
        _ => None,
    }
}

fn collect_multikeys(value: &Value, out: &mut HashMap<String, VerifyingKey>) {
    match value {
        Value::Array(items) => {
            for item in items {
                collect_multikeys(item, out);
            }
        }
        Value::Object(map) => {
            if let (Some(id), Some(multibase)) = (
                map.get("id").and_then(Value::as_str),
                map.get("publicKeyMultibase").and_then(Value::as_str),
            ) {
                if let Ok(key) = keys::parse_ed25519_multibase(multibase) {
                    out.insert(id.to_string(), key);
                }
            }
        }
        _ => {}
    }
}

pub struct VerifiedRequest {
    pub actor: RemoteActor,
    pub key_id: String,
}

/// Vérifie une requête entrante : HTTP Signature, Digest, Date et anti-rejeu.
pub async fn verify_inbound(
    state: &AppState,
    method: &str,
    path_and_query: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<VerifiedRequest> {
    let signature_header = headers
        .get("signature")
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| anyhow!("en-tête Signature absent"))?;
    let signature = httpsig::parse_signature_header(signature_header)?;

    // Les en-têtes critiques doivent être couverts par la signature, sinon un
    // intermédiaire pourrait changer le corps et le Digest ensemble.
    for required in ["(request-target)", "host", "date", "digest"] {
        if !signature.headers.iter().any(|header| header == required) {
            bail!("en-tête {required} non couvert par la signature");
        }
    }

    let date_header = headers
        .get("date")
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| anyhow!("en-tête Date absent"))?;
    let date = parse_http_date(date_header)?;
    if (Utc::now() - date).num_seconds().abs() > 3600 {
        bail!("Date hors tolérance");
    }

    let digest_header = headers
        .get("digest")
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| anyhow!("en-tête Digest absent"))?;
    let expected = httpsig::digest_header(body);
    if digest_header != expected {
        bail!("Digest invalide");
    }

    let actor_id = signature
        .key_id
        .split('#')
        .next()
        .unwrap_or(&signature.key_id)
        .to_string();
    let remote = fetch_remote_actor(state, &actor_id).await?;

    let public_key = remote
        .public_key
        .as_ref()
        .filter(|key| key.id == signature.key_id)
        .or(remote.public_key.as_ref())
        .ok_or_else(|| anyhow!("acteur distant sans clé publique"))?;

    httpsig::verify_request(&public_key.key, method, path_and_query, headers, &signature)?;

    let fingerprint = {
        let mut hasher = Sha256::new();
        hasher.update(signature.signature.as_bytes());
        STANDARD.encode(hasher.finalize())
    };
    {
        let mut replays = state.replays.write().await;
        if replays.contains_key(&fingerprint) {
            bail!("rejeu détecté");
        }
        replays.insert(fingerprint, Instant::now());
    }

    Ok(VerifiedRequest {
        actor: remote,
        key_id: signature.key_id,
    })
}

fn parse_http_date(value: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc2822(value)
        .or_else(|_| DateTime::parse_from_str(value, "%a, %d %b %Y %H:%M:%S GMT"))
        .map(|date| date.with_timezone(&Utc))
        .context("Date HTTP invalide")
}

/// Livre une activité à une inbox distante, avec quelques tentatives.
pub async fn deliver(
    state: &AppState,
    transport: &RsaPrivateKey,
    sender_id: &str,
    target: &str,
    activity: &Value,
) -> Result<StatusCode> {
    let body = serde_json::to_vec(activity).context("sérialisation de l'activité")?;
    let url = Url::parse(target).with_context(|| format!("inbox invalide : {target}"))?;
    check_url(state, &url).await?;

    let date = httpsig::http_date_now();
    let mut headers = httpsig::sign_request(
        transport,
        &format!("{sender_id}#main-key"),
        "POST",
        &url,
        &body,
        &date,
    )?;
    headers.remove("host");

    let attempts = state.config.delivery_attempts.max(1);
    let mut last_error = None;

    for attempt in 1..=attempts {
        let result = state
            .http
            .post(url.clone())
            .headers(headers.clone())
            .body(body.clone())
            .timeout(Duration::from_secs(state.config.delivery_timeout_secs))
            .send()
            .await;

        match result {
            Ok(response) => {
                let status = response.status();
                if status.is_success() {
                    return Ok(status);
                }
                let retryable = status.is_server_error()
                    || status == StatusCode::TOO_MANY_REQUESTS
                    || status == StatusCode::REQUEST_TIMEOUT;
                if !retryable {
                    return Ok(status);
                }
                last_error = Some(anyhow!("HTTP {status}"));
            }
            Err(error) => last_error = Some(error.into()),
        }

        if attempt < attempts {
            tokio::time::sleep(Duration::from_millis(300 * u64::from(attempt))).await;
        }
    }

    Err(last_error.unwrap_or_else(|| anyhow!("livraison échouée")))
}

pub async fn check_url(state: &AppState, url: &Url) -> Result<()> {
    match url.scheme() {
        "https" => {}
        "http" if state.config.allow_http => {}
        other => bail!("schéma non autorisé : {other}"),
    }

    if state.config.allow_private_network {
        return Ok(());
    }

    let host = url.host_str().ok_or_else(|| anyhow!("URL sans hôte"))?;
    let port = url
        .port_or_known_default()
        .ok_or_else(|| anyhow!("URL sans port"))?;
    let addresses = tokio::net::lookup_host((host, port))
        .await
        .with_context(|| format!("résolution DNS de {host}"))?;

    for address in addresses {
        if is_private_ip(address.ip()) {
            bail!("adresse privée refusée : {}", address.ip());
        }
    }
    Ok(())
}

pub fn is_private_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(ip) => {
            ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_broadcast()
                || ip.is_documentation()
                || ip.is_unspecified()
                || ip.is_multicast()
        }
        std::net::IpAddr::V6(ip) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || ip.is_multicast()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_mastodon_like_actor() {
        let value = json!({
            "id": "https://mastodon.test/users/bob",
            "inbox": "https://mastodon.test/users/bob/inbox",
            "endpoints": { "sharedInbox": "https://mastodon.test/inbox" },
            "publicKey": {
                "id": "https://mastodon.test/users/bob#main-key",
                "owner": "https://mastodon.test/users/bob",
                "publicKeyPem": "-----BEGIN PUBLIC KEY-----\nMIIB\n-----END PUBLIC KEY-----\n"
            },
            "assertionMethod": [{
                "id": "https://mastodon.test/users/bob#identity",
                "type": "Multikey",
                "controller": "https://mastodon.test/users/bob",
                "publicKeyMultibase": "z6Mkf5rGMoatrSj1f4CyvuHBeXJELe9RPdzo2PKGNCKVtZxP"
            }]
        });

        // La PEM n'est pas valide ici, mais le parseur doit conserver l'inbox
        // et la clé Ed25519.
        let remote = parse_remote_actor(&value).unwrap();
        assert_eq!(remote.inbox, "https://mastodon.test/users/bob/inbox");
        assert_eq!(
            remote.shared_inbox.as_deref(),
            Some("https://mastodon.test/inbox")
        );
        assert!(remote
            .ed25519_keys
            .contains_key("https://mastodon.test/users/bob#identity"));
    }

    #[test]
    fn private_ranges_are_rejected() {
        assert!(is_private_ip("127.0.0.1".parse().unwrap()));
        assert!(is_private_ip("10.0.0.1".parse().unwrap()));
        assert!(is_private_ip("192.168.1.1".parse().unwrap()));
        assert!(is_private_ip("::1".parse().unwrap()));
        assert!(!is_private_ip("1.1.1.1".parse().unwrap()));
    }
}
