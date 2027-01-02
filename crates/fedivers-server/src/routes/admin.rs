use super::*;

#[derive(Deserialize)]
pub(crate) struct InternalFollowingRequest {
    pub(crate) username: String,
    pub(crate) targets: Vec<String>,
}

/// Synchronise la liste des comptes suivis d'un acteur local (usage interne,
/// bloqué par nginx côté public). Les Follow sont livrés en arrière-plan avec
/// la clé RSA de transport de l'acteur.
pub(crate) async fn internal_following(
    State(state): State<Arc<AppState>>,
    Json(request): Json<InternalFollowingRequest>,
) -> ApiResult<Json<Value>> {
    let actor_handle = state
        .actor_by_name(&request.username)
        .await
        .ok_or_else(|| AppError::not_found("acteur"))?;
    let (local_id, transport) = {
        let mut actor = actor_handle.lock().await;
        let local_id = actor.id.clone();
        let mut targets = Vec::new();
        for target in request.targets {
            if !(target.starts_with("https://") || target.starts_with("http://")) {
                continue;
            }
            if target == local_id || targets.contains(&target) {
                continue;
            }
            actor.following.insert(target.clone());
            if let Err(error) = state.db.upsert_following(&local_id, &target) {
                tracing::warn!(%error, "persistance du following impossible");
            }
            targets.push(target);
        }
        (local_id, (actor.transport.clone(), targets))
    };
    let (transport, targets) = transport;
    let total = targets.len();
    let state_bg = state.clone();
    let local_id_bg = local_id.clone();
    tokio::spawn(async move {
        let semaphore = Arc::new(tokio::sync::Semaphore::new(6));
        let mut tasks = tokio::task::JoinSet::new();
        for target in targets {
            let state = state_bg.clone();
            let transport = transport.clone();
            let local_id = local_id_bg.clone();
            let semaphore = semaphore.clone();
            tasks.spawn(async move {
                let Ok(_permit) = semaphore.acquire_owned().await else {
                    return false;
                };
                let remote = match tokio::time::timeout(
                    Duration::from_secs(10),
                    federation::fetch_remote_actor(&state, &target),
                )
                .await
                {
                    Ok(Ok(remote)) => remote,
                    _ => return false,
                };
                let follow = json!({
                    "@context": ["https://www.w3.org/ns/activitystreams"],
                    "id": format!("{local_id}/activities/{}", ulid::Ulid::new()),
                    "type": "Follow",
                    "actor": local_id,
                    "object": target,
                    "to": [target],
                });
                match federation::deliver(
                    &state,
                    &transport,
                    &local_id,
                    remote.preferred_inbox(),
                    &follow,
                )
                .await
                {
                    Ok(status) if status.is_success() => true,
                    _ => false,
                }
            });
        }
        let mut delivered = 0usize;
        while let Some(result) = tasks.join_next().await {
            if matches!(result, Ok(true)) {
                delivered += 1;
            }
        }
        tracing::info!(delivered, total, actor = %local_id_bg, "following synchronisé");
    });
    Ok(Json(json!({
        "following": total,
        "queued": total,
    })))
}

pub(crate) fn handle_from_actor_id(actor_id: &str, username: Option<&str>) -> String {
    let Ok(url) = url::Url::parse(actor_id) else {
        return actor_id.to_string();
    };
    let name = username
        .map(str::to_string)
        .or_else(|| {
            url.path_segments()
                .and_then(|segments| segments.filter(|segment| !segment.is_empty()).last())
                .map(|segment| segment.trim_start_matches('@').to_string())
        })
        .unwrap_or_else(|| actor_id.to_string());
    match url.host_str() {
        Some(host) => format!("@{name}@{host}"),
        None => format!("@{name}"),
    }
}

#[derive(Deserialize)]
pub(crate) struct ResolveQuery {
    pub(crate) target: String,
}

/// Résout un handle, une URL profil ou un acteur vers son identifiant
/// canonique ActivityPub. Utilisé par la PWA avant d'envoyer un Follow.
pub(crate) async fn api_resolve(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<ResolveQuery>,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;

    if query.target.trim().is_empty() {
        return Err(AppError::bad("cible absente"));
    }

    let remote = federation::resolve_actor(&state, &query.target)
        .await
        .map_err(|error| AppError::bad(format!("résolution impossible : {error}")))?;

    Ok(Json(json!({
        "actor": remote.id,
        "inbox": remote.preferred_inbox(),
    })))
}

pub(crate) fn profile_image_url(value: Option<&Value>) -> Option<String> {
    fn extract(value: &Value) -> Option<String> {
        match value {
            Value::String(url) => Some(url.clone()),
            Value::Array(items) => items.iter().find_map(extract),
            Value::Object(map) => map
                .get("url")
                .and_then(extract)
                .or_else(|| map.get("href").and_then(Value::as_str).map(str::to_string)),
            _ => None,
        }
    }
    let raw = extract(value?)?;
    let url = url::Url::parse(&raw).ok()?;
    if url.scheme() == "http" || url.scheme() == "https" {
        Some(raw)
    } else {
        None
    }
}

pub(crate) fn apply_profile(actor: &mut crate::store::Actor, object: &Value) {
    actor.display_name = object
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string);
    actor.summary = object
        .get("summary")
        .and_then(Value::as_str)
        .map(|summary| summary.chars().take(5000).collect());
    actor.avatar_url = profile_image_url(object.get("icon"));
    actor.header_url = profile_image_url(object.get("image"));
}

pub(crate) fn image_format(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        return Some(("png", "image/png"));
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(("jpg", "image/jpeg"));
    }
    if bytes.starts_with(b"GIF8") {
        return Some(("gif", "image/gif"));
    }
    if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(("webp", "image/webp"));
    }
    None
}

/// Téléverse un avatar ou une bannière (2 Mo max).
pub(crate) async fn api_media(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;

    if body.is_empty() {
        return Err(AppError::bad("fichier vide"));
    }
    if body.len() > 10 * 1024 * 1024 {
        return Err(AppError::bad("image trop lourde : 10 Mo maximum"));
    }
    let (extension, _mime) =
        image_format(&body).ok_or_else(|| AppError::bad("format d'image non reconnu"))?;
    let id = format!("{}.{extension}", ulid::Ulid::new());
    let directory = state.config.data_dir.join("media");
    tokio::fs::create_dir_all(&directory)
        .await
        .map_err(|error| AppError::internal(format!("dossier média : {error}")))?;
    tokio::fs::write(directory.join(&id), &body)
        .await
        .map_err(|error| AppError::internal(format!("écriture média : {error}")))?;

    Ok(Json(json!({
        "url": format!("{}/media/{id}", state.config.base_url),
    })))
}

pub(crate) async fn media_document(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    if id.contains("..")
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return Err(AppError::not_found("média"));
    }
    let extension = id.rsplit('.').next().unwrap_or("");
    let mime = match extension {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return Err(AppError::not_found("média")),
    };
    let path = state.config.data_dir.join("media").join(&id);
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| AppError::not_found("média"))?;
    Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
        .body(Body::from(bytes))
        .map_err(|error| AppError::internal(error))
}

#[derive(Deserialize)]
pub(crate) struct PairOffer {
    #[serde(rename = "codeId")]
    pub(crate) code_id: String,
    pub(crate) salt: String,
    pub(crate) nonce: String,
    pub(crate) ciphertext: String,
}

const PAIRING_TTL_SECS: u64 = 600;

/// Dépose un blob d'identité chiffré, identifié par le SHA-256 du code
/// d'appairage. Le serveur ne voit jamais le code ni la clé en clair.
pub(crate) async fn api_pair_offer(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;
    let body: PairOffer = serde_json::from_slice(&body)?;

    if body.code_id.len() != 64
        || !body.code_id.chars().all(|c| c.is_ascii_hexdigit())
        || body.salt.is_empty()
        || body.salt.len() > 128
        || body.nonce.is_empty()
        || body.nonce.len() > 128
        || body.ciphertext.is_empty()
        || body.ciphertext.len() > 16 * 1024
    {
        return Err(AppError::bad("offre d'appairage invalide"));
    }

    let mut pairings = state.pairings.write().await;
    pairings.retain(|_, pairing| pairing.at.elapsed().as_secs() < PAIRING_TTL_SECS);
    pairings.insert(
        body.code_id.to_ascii_lowercase(),
        Pairing {
            at: Instant::now(),
            salt: body.salt,
            nonce: body.nonce,
            ciphertext: body.ciphertext,
        },
    );

    Ok(Json(json!({ "expiresIn": PAIRING_TTL_SECS })))
}

/// Récupère une offre une seule fois. Le code reste nécessaire pour déchiffrer.
pub(crate) async fn api_pair_get(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    if id.len() != 64 || !id.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(AppError::not_found("offre d'appairage"));
    }

    let pairing = state
        .pairings
        .write()
        .await
        .remove(&id.to_ascii_lowercase());
    let Some(pairing) = pairing else {
        return Err(AppError::not_found("offre d'appairage"));
    };
    if pairing.at.elapsed().as_secs() >= PAIRING_TTL_SECS {
        return Err(AppError::not_found("offre d'appairage"));
    }

    Ok(Json(json!({
        "salt": pairing.salt,
        "nonce": pairing.nonce,
        "ciphertext": pairing.ciphertext,
    })))
}

pub(crate) async fn api_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    if body.len() > 2 * 1024 * 1024 {
        return Err(AppError::bad("activité trop volumineuse"));
    }
    let mut activity: Value = serde_json::from_slice(&body)?;

    let actor_id = activity["actor"]
        .as_str()
        .ok_or_else(|| AppError::bad("actor manquant"))?
        .to_string();
    let session_actor_id = match bearer(&headers) {
        Some(token) => match state.session_actor(token).await {
            Some(handle) => Some(handle.lock().await.id.clone()),
            None => None,
        },
        None => None,
    };
    let actor_handle = state
        .actor_by_id(&actor_id)
        .await
        .ok_or_else(|| AppError::bad("actor inconnu ou non local"))?;

    let mut actor = actor_handle.lock().await;
    let identity_key_id = actor.identity_key_id();
    let identity = actor.identity;
    if session_actor_id.as_deref() == Some(actor.id.as_str()) {
        let signing = actor
            .signing
            .clone()
            .ok_or_else(|| AppError::internal("clé de signature serveur absente"))?;
        proof::sign_document(&mut activity, &signing, &identity_key_id)?;
        if matches!(activity["type"].as_str(), Some("Create") | Some("Update")) {
            if let Some(object) = activity.get_mut("object").filter(|value| value.is_object()) {
                proof::sign_document(object, &signing, &identity_key_id)?;
            }
        }
    } else {
        let verified = proof::verify_document(&activity, |method| {
            (method == identity_key_id).then_some(identity)
        })
        .map_err(|error| AppError::bad(format!("preuve invalide : {error}")))?;
        if verified.proof_purpose != "assertionMethod" {
            return Err(AppError::bad("proofPurpose inattendu"));
        }
    }

    if activity["type"].as_str() == Some("Create") {
        if let Some(object) = activity.get("object").filter(|value| value.is_object()) {
            if let Some(object_id) = object["id"].as_str() {
                ensure_local_id(&state, object_id)?;
            }
            if object.get("proof").is_some() {
                let object_verified = proof::verify_document(object, |method| {
                    (method == identity_key_id).then_some(identity)
                })
                .map_err(|error| AppError::bad(format!("preuve invalide sur l'objet : {error}")))?;
                if object_verified.proof_purpose != "assertionMethod" {
                    return Err(AppError::bad("proofPurpose inattendu sur l'objet"));
                }
            }
            if object["attributedTo"].as_str() != Some(actor.id.as_str()) {
                return Err(AppError::bad("attributedTo ne correspond pas à l'acteur"));
            }
        }
    }

    let activity_id = activity["id"]
        .as_str()
        .ok_or_else(|| AppError::bad("id d'activité manquant"))?
        .to_string();
    ensure_local_id(&state, &activity_id)?;

    if let Some(target) = activity["type"].as_str() {
        if target == "Follow" {
            if let Some(object) = activity["object"].as_str() {
                actor.following.insert(object.to_string());
                if let Err(error) = state.db.upsert_following(&actor.id, object) {
                    tracing::warn!(error = %error, "persistance du following impossible");
                }
                let backfill_state = state.clone();
                let local_for_backfill = actor.id.clone();
                let target_for_backfill = object.to_string();
                tokio::spawn(async move {
                    backfill_outbox_for(
                        &backfill_state,
                        &local_for_backfill,
                        &target_for_backfill,
                        false,
                    )
                    .await;
                });
            }
        }
        if target == "Undo" {
            let undo_object = activity.get("object");
            if undo_object.and_then(|value| value["type"].as_str()) == Some("Follow") {
                let unfollowed = undo_object.and_then(|follow| {
                    follow["object"]
                        .as_str()
                        .or_else(|| follow["object"]["id"].as_str())
                });
                if let Some(object) = unfollowed {
                    actor.following.remove(object);
                    if let Err(error) = state.db.delete_following(&actor.id, object) {
                        tracing::warn!(error = %error, "suppression du following impossible");
                    }
                }
            }
            if undo_object.and_then(|value| value["type"].as_str()) == Some("Like") {
                let like_id = undo_object
                    .and_then(|value| value["id"].as_str())
                    .or_else(|| undo_object.and_then(Value::as_str));
                if let Some(like_id) = like_id {
                    actor.outbox.retain(|record| record.id != like_id);
                    if let Err(error) = state.db.delete_activity(like_id) {
                        tracing::warn!(error = %error, "suppression du favori impossible");
                    }
                }
            }
            if undo_object.and_then(|value| value["type"].as_str()) == Some("Announce") {
                let announce_id = undo_object
                    .and_then(|value| value["id"].as_str())
                    .or_else(|| undo_object.and_then(Value::as_str));
                if let Some(announce_id) = announce_id {
                    actor.outbox.retain(|record| record.id != announce_id);
                    if let Err(error) = state.db.delete_activity(announce_id) {
                        tracing::warn!(error = %error, "suppression du partage impossible");
                    }
                }
            }
        }
        if target == "Delete" {
            let deleted_object = activity
                .get("object")
                .and_then(|value| {
                    value
                        .as_str()
                        .or_else(|| value["id"].as_str())
                })
                .map(str::to_string);
            if let Some(deleted_object) = deleted_object {
                let mut removed_ids = Vec::new();
                actor.outbox.retain(|record| {
                    let matches = record.activity["object"]["id"].as_str() == Some(deleted_object.as_str());
                    if matches {
                        removed_ids.push(record.id.clone());
                    }
                    !matches
                });
                for id in removed_ids {
                    if let Err(error) = state.db.delete_activity(&id) {
                        tracing::warn!(error = %error, "suppression du message impossible");
                    }
                }
            }
        }
        if target == "Move" {
            if let Some(moved_to) = activity["target"].as_str() {
                actor.moved_to = Some(moved_to.to_string());
                if let Err(error) = state.db.upsert_actor(&actor) {
                    tracing::warn!(error = %error, "persistance du Move impossible");
                }
            }
        }
        if target == "Update" {
            if let Some(object) = activity.get("object").filter(|value| value.is_object()) {
                if object["id"].as_str() == Some(actor.id.as_str()) {
                    apply_profile(&mut actor, object);
                    if let Err(error) = state.db.upsert_actor(&actor) {
                        tracing::warn!(error = %error, "persistance du profil impossible");
                    }
                } else if let Some(object_id) = object["id"].as_str().map(str::to_string) {
                    if let Some(content) = object["content"].as_str().map(str::to_string) {
                        let updated_at = object
                            .get("updated")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .unwrap_or_else(|| {
                                Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
                            });
                        let local_actor_id = actor.id.clone();
                        let mut found = false;
                        for record in actor.outbox.iter_mut() {
                            if record.activity["type"].as_str() == Some("Create")
                                && record.activity["object"]["id"].as_str()
                                    == Some(object_id.as_str())
                            {
                                record.activity["object"]["content"] = json!(content);
                                record.activity["object"]["updated"] = json!(updated_at);
                                if let Some(content_map) = object.get("contentMap") {
                                    record.activity["object"]["contentMap"] = content_map.clone();
                                } else if let Some(map) = record.activity["object"].as_object_mut() {
                                    map.remove("contentMap");
                                }
                                record.activity["object"]["proof"] = Value::Null;
                                if let Some(map) = record.activity["object"].as_object_mut() {
                                    map.remove("proof");
                                }
                                found = true;
                                if let Err(error) =
                                    state.db.insert_activity(&local_actor_id, "out", record)
                                {
                                    tracing::warn!(error = %error, "persistance du message modifié impossible");
                                }
                            }
                        }
                        if !found {
                            return Err(AppError::not_found("message à modifier"));
                        }
                    }
                }
            }
        }
    }

    if let Some(existing) = actor.outbox.iter().find(|record| record.id == activity_id) {
        if existing.activity != activity {
            return Err(AppError::conflict(
                "identifiant d'activité déjà utilisé avec un contenu différent",
            ));
        }
        drop(actor);
        return Ok(Json(json!({
            "id": activity_id,
            "delivered": 0,
            "failed": 0,
            "duplicate": true,
        })));
    }

    let outbox_record = ActivityRecord {
        id: activity_id.clone(),
        at: Utc::now(),
        activity: activity.clone(),
    };
    actor.outbox.push(outbox_record.clone());
    if let Err(error) = state.db.insert_activity(&actor.id, "out", &outbox_record) {
        tracing::warn!(error = %error, "persistance de l'outbox impossible");
    }

    if matches!(
        activity["type"].as_str(),
        Some("Create") | Some("Delete") | Some("Update") | Some("Undo") | Some("Like") | Some("Announce")
    ) {
        invalidate_thread_caches(&state, &activity).await;
    }
    let transport = actor.transport.clone();
    let local_id = actor.id.clone();
    let followers: Vec<Follower> = actor.followers.values().cloned().collect();
    drop(actor);
    state.timelines.write().await.remove(&local_id);

    // Notifications entre comptes locaux (mention ou réponse).
    let created_at = activity["published"]
        .as_str()
        .or_else(|| activity["object"]["published"].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true));
    for candidate in state.all_actors().await {
        let candidate_actor = candidate.lock().await;
        if candidate_actor.id == local_id {
            continue;
        }
        if let Some((kind, object_id)) =
            crate::routes::inbox::notification_for_activity(&candidate_actor, &activity)
        {
            if let Err(error) = state.db.insert_notification(
                &candidate_actor.id,
                &activity_id,
                &kind,
                &local_id,
                object_id.as_deref(),
                &activity,
                &created_at,
            ) {
                tracing::warn!(error = %error, "notification locale non persistée");
            }
        }
    }

    // Demande d'autorisation de citation (FEP-044f) auprès de l'auteur du
    // message cité : sans QuoteAuthorization, Mastodon affiche le message
    // comme un simple pouet détaché.
    let quote_request = if activity["type"].as_str() == Some("Create") {
        activity.get("object").and_then(|object| {
            let quote = object["quote"]
                .as_str()
                .or_else(|| object["quoteUri"].as_str())?
                .to_string();
            Some((object.clone(), quote))
        })
    } else {
        None
    };
    if let Some((note, quote_url)) = quote_request {
        let quote_state = state.clone();
        let quote_transport = transport.clone();
        let quote_actor = local_id.clone();
        tokio::spawn(async move {
            let object_id = note["id"].as_str().unwrap_or("").to_string();
            let request_id = format!("{object_id}/quote");
            match send_quote_request(
                &quote_state,
                &quote_transport,
                &quote_actor,
                &note,
                &quote_url,
            )
            .await
            {
                Ok(()) => tracing::info!(%object_id, %quote_url, "QuoteRequest envoyé"),
                Err(error) => {
                    let _ = quote_state.db.complete_quote_request(&request_id);
                    tracing::warn!(%object_id, %quote_url, %error, "QuoteRequest impossible");
                }
            }
        });
    }

    // La livraison aux abonnés se fait en arrière-plan : la PWA n'attend pas
    // que 500 inbox distantes répondent pour fermer le composeur.
    let delivery_state = state.clone();
    let delivery_activity = activity.clone();
    let delivery_id = activity_id.clone();
    tokio::spawn(async move {
        let targets =
            delivery_targets(&delivery_state, &local_id, &followers, &delivery_activity).await;
        let mut delivered = 0usize;
        let mut failed = 0usize;
        for target in targets {
            match federation::deliver(
                &delivery_state,
                &transport,
                &local_id,
                &target,
                &delivery_activity,
            )
            .await
            {
                Ok(status) if status.is_success() => delivered += 1,
                Ok(status) => {
                    failed += 1;
                    tracing::warn!(%status, "livraison refusée");
                }
                Err(error) => {
                    failed += 1;
                    tracing::warn!(error = %error, "échec de livraison");
                }
            }
        }
        tracing::info!(activity = %delivery_id, delivered, failed, "livraison terminée");
    });

    Ok(Json(json!({
        "id": activity_id,
        "delivered": 0,
        "failed": 0,
        "queued": true,
    })))
}

pub(crate) fn ensure_local_id(state: &AppState, id: &str) -> ApiResult<()> {
    let prefix = format!("{}/", state.config.base_url);
    if !id.starts_with(&prefix) {
        return Err(AppError::bad("identifiant hors du domaine du serveur"));
    }
    url::Url::parse(id).map_err(|_| AppError::bad("identifiant invalide"))?;
    Ok(())
}

fn plain_mention_tokens(html: &str) -> Vec<(usize, usize, String)> {
    let mut tokens = Vec::new();
    let mut index = 0;
    let mut in_anchor = false;
    while index < html.len() {
        if html.as_bytes()[index] == b'<' {
            let Some(end) = html[index..].find('>') else {
                break;
            };
            let tag = &html[index..index + end + 1];
            let lower = tag.to_lowercase();
            if lower.starts_with("<a ") || lower.starts_with("<a>") {
                in_anchor = true;
            } else if lower.starts_with("</a") {
                in_anchor = false;
            }
            index += end + 1;
            continue;
        }
        if !in_anchor && html.as_bytes()[index] == b'@' {
            let start = index;
            let mut cursor = index + 1;
            let mut saw_at = false;
            while cursor < html.len() {
                let ch = html[cursor..].chars().next().unwrap();
                if ch.is_alphanumeric() || matches!(ch, '_' | '.' | '-' | ':' | '@') {
                    if ch == '@' {
                        saw_at = true;
                    }
                    cursor += ch.len_utf8();
                } else {
                    break;
                }
            }
            let mut end = cursor;
            while end > start + 1 && matches!(html[..end].chars().next_back(), Some('.' | '-' | ':')) {
                end -= 1;
            }
            let token = &html[start..end];
            let local_ok = token
                .strip_prefix('@')
                .and_then(|rest| rest.split_once('@'))
                .map(|(user, domain)| !user.is_empty() && domain.contains('.'))
                .unwrap_or(false);
            if saw_at && local_ok {
                tokens.push((start, end, token.to_string()));
                index = end;
                continue;
            }
        }
        let ch = html[index..].chars().next().unwrap();
        index += ch.len_utf8();
    }
    tokens
}

/// Répare les anciennes citations dont le texte contenait des mentions
/// `@compte@domaine` en texte brut (sans lien, balise Mention ni cc).
#[allow(dead_code)]
pub(crate) async fn repair_quote_mentions(state: Arc<AppState>) {
    for actor_handle in state.all_actors().await {
        let (local_id, transport, followers, notes) = {
            let actor = actor_handle.lock().await;
            let notes: Vec<Value> = actor
                .outbox
                .iter()
                .filter_map(|record| {
                    if record.activity["type"].as_str() != Some("Create") {
                        return None;
                    }
                    let note = record.activity.get("object")?;
                    let quote = note["quote"]
                        .as_str()
                        .or_else(|| note["quoteUri"].as_str())?;
                    if quote.is_empty() {
                        return None;
                    }
                    let content = note["content"].as_str()?;
                    if plain_mention_tokens(content).is_empty() {
                        return None;
                    }
                    Some(note.clone())
                })
                .collect();
            (
                actor.id.clone(),
                actor.transport.clone(),
                actor.followers.values().cloned().collect::<Vec<Follower>>(),
                notes,
            )
        };
        for note in notes {
            let Some(content) = note["content"].as_str().map(str::to_string) else {
                continue;
            };
            let tokens = plain_mention_tokens(&content);
            let mut resolved: Vec<(usize, usize, String, String)> = Vec::new();
            for (start, end, token) in tokens {
                if let Ok(remote) = federation::resolve_actor(&state, &token).await {
                    resolved.push((start, end, token, remote.id));
                }
            }
            if resolved.is_empty() {
                continue;
            }
            let mut new_content = String::with_capacity(content.len());
            let mut position = 0;
            let mut tags = note["tag"].as_array().cloned().unwrap_or_default();
            let mut cc = note["cc"].as_array().cloned().unwrap_or_default();
            let mut seen_mentions = std::collections::HashSet::new();
            for (start, end, token, actor_id) in resolved {
                if start < position {
                    continue;
                }
                new_content.push_str(&content[position..start]);
                new_content.push_str(&format!(
                    "<a href=\"{}\">{}</a>",
                    escape_html(&actor_id),
                    escape_html(&token)
                ));
                position = end;
                if seen_mentions.insert(actor_id.clone()) {
                    if !tags.iter().any(|tag| {
                        tag["type"].as_str() == Some("Mention")
                            && tag["href"].as_str() == Some(actor_id.as_str())
                    }) {
                        tags.push(json!({
                            "type": "Mention",
                            "href": actor_id,
                            "name": token,
                        }));
                    }
                    if !cc.iter().any(|value| value.as_str() == Some(actor_id.as_str())) {
                        cc.push(json!(actor_id));
                    }
                }
            }
            new_content.push_str(&content[position..]);

            let (record, update) = {
                let mut actor = actor_handle.lock().await;
                let Some(index) = actor.outbox.iter().position(|record| {
                    record.activity["type"].as_str() == Some("Create")
                        && record.activity["object"]["id"].as_str()
                            == note["id"].as_str()
                }) else {
                    continue;
                };
                let Some(signing) = actor.signing.clone() else {
                    continue;
                };
                let key_id = actor.identity_key_id();
                let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
                let mut updated_object = actor.outbox[index].activity["object"].clone();
                updated_object["content"] = json!(new_content);
                updated_object["tag"] = Value::Array(tags);
                updated_object["cc"] = Value::Array(cc);
                updated_object["updated"] = json!(now);
                let (context, _) = ensure_quote_context(&updated_object["@context"]);
                updated_object["@context"] = context;
                if let Some(map) = updated_object.as_object_mut() {
                    map.remove("proof");
                }
                if proof::sign_document(&mut updated_object, &signing, &key_id).is_err() {
                    continue;
                }
                let mut updated_activity = actor.outbox[index].activity.clone();
                updated_activity["object"] = updated_object.clone();
                if let Some(map) = updated_activity.as_object_mut() {
                    map.remove("proof");
                }
                if proof::sign_document(&mut updated_activity, &signing, &key_id).is_err() {
                    continue;
                }
                let mut update = json!({
                    "@context": updated_object["@context"].clone(),
                    "id": format!("{}/activities/quote-{}", state.config.base_url, uuid::Uuid::new_v4()),
                    "type": "Update",
                    "actor": actor.id,
                    "published": now,
                    "to": updated_object["to"].clone(),
                    "cc": updated_object["cc"].clone(),
                    "object": updated_object,
                });
                if let Some(map) = update.as_object_mut() {
                    map.remove("proof");
                }
                if proof::sign_document(&mut update, &signing, &key_id).is_err() {
                    continue;
                }
                actor.outbox[index].activity = updated_activity;
                (actor.outbox[index].clone(), update)
            };
            if let Err(error) = state.db.insert_activity(&local_id, "out", &record) {
                tracing::warn!(%error, "persistance de la mention de citation impossible");
            }
            state.timelines.write().await.remove(&local_id);
            invalidate_thread_caches(&state, &update).await;
            let state_delivery = state.clone();
            let local_id = local_id.clone();
            let transport = transport.clone();
            let followers = followers.clone();
            tokio::spawn(async move {
                let targets =
                    delivery_targets(&state_delivery, &local_id, &followers, &update).await;
                for target in targets {
                    let _ = federation::deliver(
                        &state_delivery,
                        &transport,
                        &local_id,
                        &target,
                        &update,
                    )
                    .await;
                }
            });
        }
    }
}

fn quote_request_context() -> Value {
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

async fn send_quote_request(
    state: &Arc<AppState>,
    transport: &rsa::RsaPrivateKey,
    actor_id: &str,
    note: &Value,
    quote_url: &str,
) -> anyhow::Result<()> {
    let object_id = note["id"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("objet cité sans id"))?;
    if !object_id.contains("/objects/") {
        return Ok(());
    }
    let request_id = format!("{object_id}/quote");
    if !state
        .db
        .claim_quote_request(&request_id, actor_id, object_id)?
    {
        return Ok(());
    }
    let quoted = federation::fetch_object(state, quote_url).await?;
    let author = quoted["attributedTo"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("objet cité sans auteur"))?;
    if author == actor_id
        || author.starts_with(&format!("{}/", state.config.base_url))
    {
        let _ = state.db.complete_quote_request(&request_id);
        return Ok(());
    }
    let remote = federation::fetch_remote_actor(state, author).await?;
    let inbox = remote.preferred_inbox().to_string();
    let request = json!({
        "@context": quote_request_context(),
        "id": request_id,
        "type": "QuoteRequest",
        "actor": actor_id,
        "object": quote_url,
        "instrument": note,
        "to": [author],
    });
    federation::deliver(state, transport, actor_id, &inbox, &request)
        .await
        .map_err(|error| anyhow::anyhow!("livraison QuoteRequest : {error}"))?;
    Ok(())
}

/// Réessaie les demandes d'autorisation de citation pour les messages locaux
/// qui n'ont pas encore reçu de `QuoteAuthorization` (ex. citations publiées
/// avant l'ajout du flux FEP-044f).
#[allow(dead_code)]
pub(crate) async fn retry_pending_quote_requests(state: Arc<AppState>) {
    for actor_handle in state.all_actors().await {
        let (local_id, transport, notes) = {
            let actor = actor_handle.lock().await;
            let local_id = actor.id.clone();
            let transport = actor.transport.clone();
            let notes: Vec<Value> = actor
                .outbox
                .iter()
                .filter_map(|record| {
                    if record.activity["type"].as_str() != Some("Create") {
                        return None;
                    }
                    let note = record.activity.get("object")?;
                    if note.get("quoteAuthorization").is_some() {
                        return None;
                    }
                    let quote = note["quote"]
                        .as_str()
                        .or_else(|| note["quoteUri"].as_str())?;
                    if quote.is_empty() || note["id"].as_str().is_none() {
                        return None;
                    }
                    Some(note.clone())
                })
                .collect();
            (local_id, transport, notes)
        };
        for note in notes {
            let quote_url = note["quote"]
                .as_str()
                .or_else(|| note["quoteUri"].as_str())
                .unwrap_or("")
                .to_string();
            let object_id = note["id"].as_str().unwrap_or("").to_string();
            let request_id = format!("{object_id}/quote");
            if let Err(error) =
                send_quote_request(&state, &transport, &local_id, &note, &quote_url).await
            {
                let _ = state.db.complete_quote_request(&request_id);
                tracing::debug!(%object_id, %quote_url, %error, "QuoteRequest différé");
            }
        }

        // Complète le contexte JSON-LD des citations déjà autorisées avant
        // l'ajout des termes FEP-044f, puis rediffuse la mise à jour.
        let (local_id, transport, followers, upgrades) = {
            let mut actor = actor_handle.lock().await;
            let local_id = actor.id.clone();
            let transport = actor.transport.clone();
            let followers: Vec<Follower> = actor.followers.values().cloned().collect();
            let signing = actor.signing.clone();
            let key_id = actor.identity_key_id();
            let mut upgrades = Vec::new();
            for index in 0..actor.outbox.len() {
                if actor.outbox[index].activity["type"].as_str() != Some("Create") {
                    continue;
                }
                let Some(object) = actor.outbox[index].activity.get("object") else {
                    continue;
                };
                if object.get("quoteAuthorization").is_none() {
                    continue;
                }
                let (context, changed) = ensure_quote_context(&object["@context"]);
                if !changed {
                    continue;
                }
                let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
                let mut updated_object = object.clone();
                updated_object["@context"] = context;
                updated_object["updated"] = json!(now);
                if let Some(map) = updated_object.as_object_mut() {
                    map.remove("proof");
                }
                if let Some(signing_key) = &signing {
                    if proof::sign_document(&mut updated_object, signing_key, &key_id).is_err() {
                        continue;
                    }
                }
                let mut updated_activity = actor.outbox[index].activity.clone();
                updated_activity["object"] = updated_object.clone();
                if let Some(map) = updated_activity.as_object_mut() {
                    map.remove("proof");
                }
                if let Some(signing_key) = &signing {
                    if proof::sign_document(&mut updated_activity, signing_key, &key_id).is_err() {
                        continue;
                    }
                }
                let mut update = json!({
                    "@context": updated_object["@context"].clone(),
                    "id": format!("{}/activities/quote-{}", state.config.base_url, uuid::Uuid::new_v4()),
                    "type": "Update",
                    "actor": actor.id,
                    "published": now,
                    "to": updated_object["to"].clone(),
                    "cc": updated_object["cc"].clone(),
                    "object": updated_object,
                });
                if let Some(map) = update.as_object_mut() {
                    map.remove("proof");
                }
                if let Some(signing_key) = &signing {
                    if proof::sign_document(&mut update, signing_key, &key_id).is_err() {
                        continue;
                    }
                }
                actor.outbox[index].activity = updated_activity;
                upgrades.push((actor.outbox[index].clone(), update));
            }
            (local_id, transport, followers, upgrades)
        };
        for (record, update) in upgrades {
            if let Err(error) = state.db.insert_activity(&local_id, "out", &record) {
                tracing::warn!(%error, "persistance du contexte de citation impossible");
            }
            let state_delivery = state.clone();
            let local_id = local_id.clone();
            let transport = transport.clone();
            let followers = followers.clone();
            tokio::spawn(async move {
                let targets =
                    delivery_targets(&state_delivery, &local_id, &followers, &update).await;
                for target in targets {
                    let _ = federation::deliver(
                        &state_delivery,
                        &transport,
                        &local_id,
                        &target,
                        &update,
                    )
                    .await;
                }
            });
        }
    }
}

pub(crate) async fn delivery_targets(
    state: &Arc<AppState>,
    actor_id: &str,
    followers: &[Follower],
    activity: &Value,
) -> Vec<String> {
    let mut targets = Vec::new();

    match activity["type"].as_str().unwrap_or("") {
        "Follow" => {
            if let Some(target) = activity["object"].as_str() {
                if let Ok(remote) = federation::fetch_remote_actor(state, target).await {
                    targets.push(remote.preferred_inbox().to_string());
                }
            }
        }
        "Undo" => {
            let undo_object = activity.get("object");
            if undo_object.and_then(|value| value["type"].as_str()) == Some("Follow") {
                let target = undo_object.and_then(|follow| follow["object"].as_str());
                if let Some(target) = target {
                    if let Ok(remote) = federation::fetch_remote_actor(state, target).await {
                        targets.push(remote.preferred_inbox().to_string());
                    }
                }
            } else {
                for follower in followers {
                    targets.push(follower.preferred_inbox().to_string());
                }
                let mut addressed = addresses(activity);
                if let Some(object) = activity.get("object") {
                    addressed.extend(addresses(object));
                }
                for address in addressed {
                    if address == actor_id
                        || address.ends_with("/followers")
                        || address == "https://www.w3.org/ns/activitystreams#Public"
                    {
                        continue;
                    }
                    if let Ok(remote) = federation::fetch_remote_actor(state, &address).await {
                        targets.push(remote.preferred_inbox().to_string());
                    }
                }
            }
        }
        "Accept" | "Reject" => {
            for address in addresses(activity) {
                if let Ok(remote) = federation::fetch_remote_actor(state, &address).await {
                    targets.push(remote.preferred_inbox().to_string());
                }
            }
        }
        _ => {
            let direct_note = matches!(activity["type"].as_str(), Some("Create") | Some("Update"))
                && activity
                    .get("object")
                    .filter(|value| value.is_object())
                    .map(|object| {
                        let mut object_addresses = addresses(object);
                        object_addresses.extend(addresses(activity));
                        !object_addresses.is_empty()
                            && !object_addresses.iter().any(|address| {
                                address == "https://www.w3.org/ns/activitystreams#Public"
                                    || address.ends_with("/followers")
                            })
                    })
                    .unwrap_or(false);
            if !direct_note {
                for follower in followers {
                    targets.push(follower.preferred_inbox().to_string());
                }
            }

            let mut addressed = addresses(activity);
            if let Some(object) = activity.get("object") {
                addressed.extend(addresses(object));
            }
            for address in addressed {
                if address == actor_id
                    || address.ends_with("/followers")
                    || address == "https://www.w3.org/ns/activitystreams#Public"
                {
                    continue;
                }
                if let Ok(remote) = federation::fetch_remote_actor(state, &address).await {
                    targets.push(remote.preferred_inbox().to_string());
                }
            }
        }
    }

    targets.sort();
    targets.dedup();
    targets
}
