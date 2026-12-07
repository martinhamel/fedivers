use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Path, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, SecondsFormat, Utc};
use ed25519_dalek::Signature;
use serde::Deserialize;
use serde_json::{json, Value};
use tower_http::{cors::CorsLayer, trace::TraceLayer};

use crate::{
    federation, keys, proof,
    store::{
        ActivityRecord, AppState, CachedPreview, CachedTimeline, Follower, Pairing, RemoteActor,
        Session,
    },
};

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/.well-known/webfinger", get(webfinger))
        .route("/.well-known/nodeinfo", get(nodeinfo_links))
        .route("/nodeinfo/2.1", get(nodeinfo))
        .route("/users/{name}", get(actor_document))
        .route("/users/{name}/outbox", get(outbox))
        .route("/users/{name}/followers", get(followers))
        .route("/users/{name}/following", get(following))
        .route("/users/{name}/inbox", post(inbox_personal))
        .route("/inbox", post(inbox_shared))
        .route("/objects/{id}", get(object_document))
        .route("/activities/{id}", get(activity_document))
        .route("/api/accounts", post(register))
        .route("/api/auth/challenge", post(auth_challenge))
        .route("/api/auth/session", post(auth_session))
        .route("/api/inbox", get(api_inbox))
        .route("/api/outbox", get(api_outbox).post(api_create))
        .route("/api/timeline", get(api_timeline))
        .route("/api/resolve", get(api_resolve))
        .route("/api/thread", get(api_thread))
        .route("/api/search", get(api_search))
        .route("/api/media", post(api_media))
        .route("/api/profile", get(api_profile))
        .route("/api/profile/posts", get(api_profile_posts))
        .route("/api/reactions", get(api_reactions))
        .route("/api/preview", get(api_preview))
        .route("/media/{id}", get(media_document))
        .route("/api/pair/offer", post(api_pair_offer))
        .route("/api/pair/{id}", get(api_pair_get))
        .layer(DefaultBodyLimit::max(12 * 1024 * 1024))
        .layer(CorsLayer::permissive())
        .layer(middleware::from_fn(no_store_api))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// Les réponses d'API changent à chaque action : on interdit leur mise en
/// cache par le navigateur, sinon un appareil peut garder une timeline
/// incomplète après un correctif fédéré.
async fn no_store_api(request: Request, next: Next) -> Response {
    let is_api = request.uri().path().starts_with("/api/");
    let mut response = next.run(request).await;
    if is_api {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

// ---------------------------------------------------------------------------
// Erreurs
// ---------------------------------------------------------------------------

pub struct AppError {
    status: StatusCode,
    message: String,
}

impl AppError {
    pub fn bad(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

    pub fn unauthorized(message: impl std::fmt::Display) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            message: format!("non autorisé : {message}"),
        }
    }

    pub fn not_found(what: &str) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: format!("{what} introuvable"),
        }
    }

    pub fn internal(error: impl std::fmt::Display) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: format!("erreur interne : {error}"),
        }
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: message.into(),
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

impl From<anyhow::Error> for AppError {
    fn from(error: anyhow::Error) -> Self {
        Self::internal(error)
    }
}

impl From<serde_json::Error> for AppError {
    fn from(error: serde_json::Error) -> Self {
        Self::bad(format!("JSON invalide : {error}"))
    }
}

pub type ApiResult<T> = Result<T, AppError>;

// ---------------------------------------------------------------------------
// Utilitaires
// ---------------------------------------------------------------------------

fn ap_json(value: Value) -> Response {
    let mut response = Json(value).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/activity+json"),
    );
    response
}

fn jrd_json(value: Value) -> Response {
    let mut response = Json(value).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/jrd+json"),
    );
    response
}

async fn actor_or_404(
    state: &Arc<AppState>,
    name: &str,
) -> ApiResult<Arc<tokio::sync::Mutex<crate::store::Actor>>> {
    state
        .actor_by_name(name)
        .await
        .ok_or_else(|| AppError::not_found("acteur"))
}

fn addresses(value: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for key in ["to", "cc"] {
        if let Some(items) = value.get(key).and_then(Value::as_array) {
            for item in items {
                if let Some(value) = item.as_str() {
                    out.push(value.to_string());
                } else if let Some(id) = item.get("id").and_then(Value::as_str) {
                    out.push(id.to_string());
                }
            }
        }
    }
    out
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
}

fn parse_since(value: Option<&str>) -> ApiResult<Option<DateTime<Utc>>> {
    match value {
        None => Ok(None),
        Some(value) => Ok(Some(
            DateTime::parse_from_rfc3339(value)
                .map_err(|_| AppError::bad("since : date RFC 3339 attendue"))?
                .with_timezone(&Utc),
        )),
    }
}

// ---------------------------------------------------------------------------
// Bien-être / découverte
// ---------------------------------------------------------------------------

async fn health() -> &'static str {
    "ok"
}

#[derive(Deserialize)]
struct WebfingerQuery {
    resource: String,
}

async fn webfinger(
    State(state): State<Arc<AppState>>,
    Query(query): Query<WebfingerQuery>,
) -> ApiResult<Response> {
    let username = if let Some(rest) = query.resource.strip_prefix("acct:") {
        let (user, host) = rest
            .split_once('@')
            .ok_or_else(|| AppError::bad("resource acct: invalide"))?;
        if host != state.config.domain {
            return Err(AppError::not_found("acteur"));
        }
        user.to_string()
    } else if let Some(user) = query
        .resource
        .strip_prefix(&format!("{}/users/", state.config.base_url))
    {
        user.to_string()
    } else {
        return Err(AppError::not_found("acteur"));
    };

    let actor = actor_or_404(&state, &username).await?;
    let id = actor.lock().await.id.clone();

    Ok(jrd_json(json!({
        "subject": format!("acct:{username}@{}", state.config.domain),
        "links": [
            {
                "rel": "self",
                "type": "application/activity+json",
                "href": id,
            },
            {
                "rel": "http://webfinger.net/rel/profile-page",
                "type": "text/html",
                "href": id,
            }
        ]
    })))
}

async fn nodeinfo_links(State(state): State<Arc<AppState>>) -> Response {
    jrd_json(json!({
        "links": [{
            "rel": "http://nodeinfo.diaspora.software/ns/schema/2.1",
            "href": format!("{}/nodeinfo/2.1", state.config.base_url),
        }]
    }))
}

async fn nodeinfo(State(state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    let users = state.actors.read().await.len();
    let mut posts = 0usize;
    for actor in state.all_actors().await {
        posts += actor.lock().await.outbox.len();
    }

    Ok(Json(json!({
        "version": "2.1",
        "software": {
            "name": "fedivers-m0",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "protocols": ["activitypub"],
        "usage": {
            "users": { "total": users, "activeMonth": users, "activeHalfyear": users },
            "localPosts": posts,
        },
        "openRegistrations": true,
    })))
}

// ---------------------------------------------------------------------------
// Documents ActivityPub
// ---------------------------------------------------------------------------

async fn actor_document(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> ApiResult<Response> {
    let actor = actor_or_404(&state, &name).await?;
    let json = actor.lock().await.to_actor_json(&state.config.base_url);
    Ok(ap_json(json))
}

async fn outbox(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> ApiResult<Response> {
    let actor = actor_or_404(&state, &name).await?;
    let actor = actor.lock().await;
    let items: Vec<Value> = actor
        .outbox
        .iter()
        .rev()
        .map(|record| record.activity.clone())
        .collect();

    Ok(ap_json(json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/outbox", actor.id),
        "type": "OrderedCollection",
        "totalItems": items.len(),
        "orderedItems": items,
    })))
}

async fn followers(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> ApiResult<Response> {
    let actor = actor_or_404(&state, &name).await?;
    let actor = actor.lock().await;
    let items: Vec<&str> = actor.followers.keys().map(String::as_str).collect();

    Ok(ap_json(json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/followers", actor.id),
        "type": "OrderedCollection",
        "totalItems": items.len(),
        "orderedItems": items,
    })))
}

async fn following(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> ApiResult<Response> {
    let actor = actor_or_404(&state, &name).await?;
    let actor = actor.lock().await;
    let items: Vec<&str> = actor.following.iter().map(String::as_str).collect();

    Ok(ap_json(json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/following", actor.id),
        "type": "OrderedCollection",
        "totalItems": items.len(),
        "orderedItems": items,
    })))
}

async fn object_document(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let wanted = format!("{}/objects/{id}", state.config.base_url);
    for actor in state.all_actors().await {
        let actor = actor.lock().await;
        for record in &actor.outbox {
            if record.activity["object"]["id"].as_str() == Some(wanted.as_str()) {
                return Ok(ap_json(record.activity["object"].clone()));
            }
        }
    }
    Err(AppError::not_found("objet"))
}

async fn activity_document(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let wanted = format!("{}/activities/{id}", state.config.base_url);
    for actor in state.all_actors().await {
        let actor = actor.lock().await;
        for record in &actor.outbox {
            if record.activity["id"].as_str() == Some(wanted.as_str()) {
                return Ok(ap_json(record.activity.clone()));
            }
        }
    }
    Err(AppError::not_found("activité"))
}

// ---------------------------------------------------------------------------
// Inbox (fédération entrante)
// ---------------------------------------------------------------------------

async fn inbox_personal(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<StatusCode> {
    receive_request(state, Some(name), method, uri, headers, body).await
}

async fn inbox_shared(
    State(state): State<Arc<AppState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<StatusCode> {
    receive_request(state, None, method, uri, headers, body).await
}

async fn receive_request(
    state: Arc<AppState>,
    local_name: Option<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let path_and_query = uri
        .path_and_query()
        .map(|value| value.as_str())
        .unwrap_or("/");

    let verified =
        match federation::verify_inbound(&state, method.as_str(), path_and_query, &headers, &body)
            .await
        {
            Ok(verified) => verified,
            Err(error) => {
                tracing::warn!(error = %error, "signature HTTP entrante refusée");
                return Err(AppError::unauthorized(error));
            }
        };

    let activity: Value = serde_json::from_slice(&body)?;
    receive_activity(&state, local_name.as_deref(), activity, &verified.actor).await?;
    Ok(StatusCode::ACCEPTED)
}

async fn receive_activity(
    state: &Arc<AppState>,
    local_name: Option<&str>,
    activity: Value,
    remote: &RemoteActor,
) -> ApiResult<()> {
    if let Some(actor_id) = activity["actor"].as_str() {
        if actor_id != remote.id {
            return Err(AppError::unauthorized(
                "l'acteur de l'activité ne correspond pas au signataire",
            ));
        }
    }

    tracing::info!(
        kind = activity["type"].as_str().unwrap_or("?"),
        actor = %remote.id,
        "activité reçue"
    );

    match activity["type"].as_str().unwrap_or("") {
        "Follow" => receive_follow(state, &activity, remote).await?,
        "Undo" => receive_undo(state, &activity, remote).await?,
        _ => queue_for_locals(state, local_name, &remote.id, &activity).await?,
    }
    Ok(())
}

async fn receive_follow(
    state: &Arc<AppState>,
    activity: &Value,
    remote: &RemoteActor,
) -> ApiResult<()> {
    let Some(target_id) = activity["object"]
        .as_str()
        .or_else(|| activity["object"]["id"].as_str())
    else {
        return Ok(());
    };
    let Some(local) = state.actor_by_id(target_id).await else {
        return Ok(());
    };

    let follower = Follower {
        actor_id: remote.id.clone(),
        inbox: remote.inbox.clone(),
        shared_inbox: remote.shared_inbox.clone(),
        follow_id: activity["id"].as_str().map(str::to_string),
    };
    let (transport, local_id) = {
        let mut local = local.lock().await;
        local.followers.insert(remote.id.clone(), follower.clone());
        (local.transport.clone(), local.id.clone())
    };
    if let Err(error) = state.db.upsert_follower(&local_id, &follower) {
        tracing::warn!(error = %error, "persistance du follower impossible");
    }
    tracing::info!(follower = %remote.id, local = %local_id, "nouvel abonné");

    let accept = json!({
        "@context": ["https://www.w3.org/ns/activitystreams"],
        "id": format!("{local_id}/activities/{}", ulid::Ulid::new()),
        "type": "Accept",
        "actor": local_id,
        "object": activity,
        "to": [remote.id],
    });

    if let Err(error) = federation::deliver(
        state,
        &transport,
        &local_id,
        remote.preferred_inbox(),
        &accept,
    )
    .await
    {
        tracing::warn!(error = %error, "échec de l'envoi de l'Accept");
    }

    Ok(())
}

async fn receive_undo(
    state: &Arc<AppState>,
    activity: &Value,
    remote: &RemoteActor,
) -> ApiResult<()> {
    let inner = &activity["object"];
    if inner["type"].as_str() == Some("Follow") {
        if let Some(target_id) = inner["object"].as_str() {
            if let Some(local) = state.actor_by_id(target_id).await {
                let (local_id, removed) = {
                    let mut local = local.lock().await;
                    // N'enlever l'abonné que si l'Undo concerne le Follow courant :
                    // un Undo d'une ancienne demande peut arriver après un nouveau
                    // Follow et ne doit pas le supprimer.
                    let should_remove = match (
                        inner["id"].as_str(),
                        local.followers.get(remote.id.as_str()),
                    ) {
                        (Some(undo_id), Some(follower)) => follower
                            .follow_id
                            .as_deref()
                            .map_or(true, |current| current == undo_id),
                        _ => true,
                    };
                    if should_remove {
                        local.followers.remove(remote.id.as_str());
                    }
                    (local.id.clone(), should_remove)
                };
                if removed {
                    if let Err(error) = state.db.delete_follower(&local_id, remote.id.as_str()) {
                        tracing::warn!(error = %error, "suppression du follower impossible");
                    }
                }
            }
        }
    }
    Ok(())
}

async fn queue_for_locals(
    state: &Arc<AppState>,
    local_name: Option<&str>,
    remote_id: &str,
    activity: &Value,
) -> ApiResult<()> {
    let mut recipients = Vec::new();

    if let Some(name) = local_name {
        if let Some(actor) = state.actor_by_name(name).await {
            recipients.push(actor);
        }
    }

    let mut addressed = addresses(activity);
    if let Some(object) = activity.get("object") {
        addressed.extend(addresses(object));
    }
    for address in addressed {
        if let Some(actor) = state.actor_by_id(&address).await {
            if !recipients
                .iter()
                .any(|candidate| Arc::ptr_eq(candidate, &actor))
            {
                recipients.push(actor);
            }
        }
    }

    // Un post public livré à l'inbox partagée n'adresse pas nommément chaque
    // abonné : il faut le distribuer aux acteurs locaux qui suivent l'auteur.
    if is_public(activity) {
        for candidate in state.all_actors().await {
            let follows_author = candidate.lock().await.following.contains(remote_id);
            if follows_author
                && !recipients
                    .iter()
                    .any(|actor| Arc::ptr_eq(actor, &candidate))
            {
                recipients.push(candidate);
            }
        }
    }

    let id = activity["id"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| format!("urn:uuid:{}", uuid::Uuid::new_v4()));

    for recipient in recipients {
        let mut actor = recipient.lock().await;
        let actor_id = actor.id.clone();
        if !actor.inbox.iter().any(|record| record.id == id) {
            let record = ActivityRecord {
                id: id.clone(),
                at: Utc::now(),
                activity: activity.clone(),
            };
            actor.inbox.push(record.clone());
            if let Err(error) = state.db.insert_activity(&actor_id, "in", &record) {
                tracing::warn!(error = %error, "persistance de l'inbox impossible");
            }
        }
    }

    Ok(())
}

fn is_public(activity: &Value) -> bool {
    fn addresses_public(value: &Value) -> bool {
        ["to", "cc"].iter().any(|key| {
            value
                .get(*key)
                .and_then(Value::as_array)
                .map(|items| {
                    items.iter().any(|item| {
                        item.as_str() == Some("https://www.w3.org/ns/activitystreams#Public")
                    })
                })
                .unwrap_or(false)
        })
    }

    addresses_public(activity)
        || activity
            .get("object")
            .map(addresses_public)
            .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// Comptes et authentification client
// ---------------------------------------------------------------------------

async fn register(State(state): State<Arc<AppState>>, body: Bytes) -> ApiResult<Response> {
    let request: Value = serde_json::from_slice(&body)?;

    let username = request["username"]
        .as_str()
        .ok_or_else(|| AppError::bad("username manquant"))?
        .to_string();
    let multibase = request["publicKeyMultibase"]
        .as_str()
        .ok_or_else(|| AppError::bad("publicKeyMultibase manquant"))?;
    let identity = keys::parse_ed25519_multibase(multibase)?;
    let also_known_as: Vec<String> = request["alsoKnownAs"]
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    crate::store::validate_username(&username).map_err(|error| AppError::bad(error.to_string()))?;

    let actor_id = format!("{}/users/{username}", state.config.base_url);
    let key_id = format!("{actor_id}#identity");
    let verified =
        proof::verify_document(&request, |method| (method == key_id).then_some(identity))
            .map_err(|error| AppError::bad(format!("preuve invalide : {error}")))?;
    if verified.proof_purpose != "assertionMethod" {
        return Err(AppError::bad("proofPurpose inattendu"));
    }

    let actor = state
        .register(&username, identity, also_known_as)
        .await
        .map_err(|error| {
            let message = error.to_string();
            if message.contains("déjà pris") {
                AppError::conflict(message)
            } else {
                AppError::internal(error)
            }
        })?;
    let json = actor.lock().await.to_actor_json(&state.config.base_url);
    Ok((StatusCode::CREATED, ap_json(json)).into_response())
}

#[derive(Deserialize)]
struct ChallengeRequest {
    actor: String,
}

async fn auth_challenge(
    State(state): State<Arc<AppState>>,
    Json(request): Json<ChallengeRequest>,
) -> ApiResult<Json<Value>> {
    let actor = state
        .actor_by_id(&request.actor)
        .await
        .ok_or_else(|| AppError::not_found("acteur"))?;
    let actor_id = actor.lock().await.id.clone();

    let nonce = uuid::Uuid::new_v4().to_string();
    let expires = Utc::now() + chrono::Duration::minutes(5);
    state.challenges.write().await.insert(
        nonce.clone(),
        crate::store::Challenge {
            actor_id,
            nonce: nonce.clone(),
            expires,
        },
    );

    Ok(Json(json!({
        "nonce": nonce,
        "expiresAt": expires.to_rfc3339_opts(SecondsFormat::Secs, true),
    })))
}

#[derive(Deserialize)]
struct SessionRequest {
    actor: String,
    nonce: String,
    signature: String,
}

async fn auth_session(
    State(state): State<Arc<AppState>>,
    Json(request): Json<SessionRequest>,
) -> ApiResult<Json<Value>> {
    let actor = state
        .actor_by_id(&request.actor)
        .await
        .ok_or_else(|| AppError::not_found("acteur"))?;

    let challenge = state
        .challenges
        .read()
        .await
        .get(&request.nonce)
        .cloned()
        .ok_or_else(|| AppError::unauthorized("challenge absent"))?;
    if challenge.actor_id != request.actor
        || challenge.nonce != request.nonce
        || challenge.expires <= Utc::now()
    {
        return Err(AppError::unauthorized("challenge invalide ou expiré"));
    }
    state.challenges.write().await.remove(&request.nonce);

    let signature_bytes = base64_decode(&request.signature)?;
    let signature: [u8; 64] = signature_bytes
        .try_into()
        .map_err(|_| AppError::bad("signature : 64 octets attendus"))?;
    let signature = Signature::from_bytes(&signature);

    let message = format!("fedivers-auth:{}:{}", request.actor, request.nonce);
    actor
        .lock()
        .await
        .identity
        .verify_strict(message.as_bytes(), &signature)
        .map_err(|_| AppError::unauthorized("signature invalide"))?;

    let token = uuid::Uuid::new_v4().to_string();
    let expires = Utc::now() + chrono::Duration::hours(24);
    state.sessions.write().await.insert(
        token.clone(),
        Session {
            actor_id: request.actor,
            expires,
        },
    );

    Ok(Json(json!({
        "token": token,
        "expiresAt": expires.to_rfc3339_opts(SecondsFormat::Secs, true),
    })))
}

fn base64_decode(value: &str) -> ApiResult<Vec<u8>> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    STANDARD
        .decode(value)
        .map_err(|_| AppError::bad("base64 invalide"))
}

// ---------------------------------------------------------------------------
// API client
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct FeedQuery {
    since: Option<String>,
    limit: Option<usize>,
}

async fn api_inbox(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<FeedQuery>,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    let actor = state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;
    let since = parse_since(query.since.as_deref())?;

    let mut records = actor.lock().await.inbox.clone();
    feed_response(records.drain(..), since, query.limit)
}

async fn api_outbox(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<FeedQuery>,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    let actor = state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;
    let since = parse_since(query.since.as_deref())?;

    let mut records = actor.lock().await.outbox.clone();
    feed_response(records.drain(..), since, query.limit)
}

fn feed_response(
    records: impl Iterator<Item = ActivityRecord>,
    since: Option<DateTime<Utc>>,
    limit: Option<usize>,
) -> ApiResult<Json<Value>> {
    let mut records: Vec<ActivityRecord> = records
        .filter(|record| since.is_none_or(|since| record.at > since))
        .collect();
    records.sort_by_key(|record| record.at);
    if let Some(limit) = limit {
        records.truncate(limit);
    }

    let next = records
        .last()
        .map(|record| record.at.to_rfc3339_opts(SecondsFormat::Secs, true));
    let items: Vec<Value> = records.into_iter().map(|record| record.activity).collect();

    Ok(Json(json!({ "items": items, "next": next })))
}

async fn actor_metadata(
    state: &Arc<AppState>,
    author: &str,
    cache: &mut HashMap<String, Value>,
) -> Option<Value> {
    if let Some(meta) = cache.get(author) {
        return Some(meta.clone());
    }
    let meta = if let Some(local) = state.actor_by_id(author).await {
        let local = local.lock().await;
        json!({
            "name": local.display_name.clone().unwrap_or_else(|| local.username.clone()),
            "icon": local.avatar_url,
        })
    } else if let Ok(remote) = federation::resolve_actor(state, author).await {
        json!({ "name": remote.name, "icon": remote.icon })
    } else {
        return None;
    };
    cache.insert(author.to_string(), meta.clone());
    Some(meta)
}

fn strip_quote_inline(html: &str) -> String {
    const OPEN: &str = "<p class=\"quote-inline\">";
    if let Some(start) = html.find(OPEN) {
        if let Some(end) = html[start..].find("</p>") {
            return format!("{}{}", &html[..start], &html[start + end + 4..]);
        }
    }
    html.to_string()
}

fn meta_attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_lowercase();
    let needle = format!("{name}=");
    let position = lower.find(&needle)?;
    let rest = tag[position + needle.len()..].trim_start();
    let quote = rest.chars().next()?;
    if quote != '"' && quote != '\'' {
        let end = rest
            .find(|character: char| character.is_whitespace() || character == '>')
            .unwrap_or(rest.len());
        return Some(rest[..end].to_string());
    }
    let rest = &rest[quote.len_utf8()..];
    let end = rest.find(quote)?;
    Some(rest[..end].to_string())
}

fn meta_tag(html: &str, property: &str) -> Option<String> {
    for chunk in html.split("<meta").skip(1) {
        let tag = chunk.split('>').next().unwrap_or("");
        for key in ["property", "name"] {
            if let Some(value) = meta_attribute(tag, key) {
                if value.eq_ignore_ascii_case(property) {
                    return meta_attribute(tag, "content");
                }
            }
        }
    }
    None
}

fn html_unescape(value: &str) -> String {
    value
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

fn extract_href(content: &str) -> Option<String> {
    let position = content.find("href=\"")?;
    let rest = &content[position + 6..];
    let end = rest.find('"')?;
    let href = &rest[..end];
    (href.starts_with("http://") || href.starts_with("https://")).then(|| href.to_string())
}

fn has_media(object: &Value) -> bool {
    object
        .get("attachment")
        .and_then(Value::as_array)
        .map(|items| {
            items.iter().any(|item| {
                item["type"].as_str() == Some("Image")
                    || item["mediaType"]
                        .as_str()
                        .map(|kind| kind.starts_with("image/"))
                        .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

async fn fetch_preview(state: &AppState, link: &str) -> Option<Value> {
    let url = url::Url::parse(link).ok()?;
    federation::check_url(state, &url).await.ok()?;
    let request = state
        .http
        .get(url.clone())
        .header(reqwest::header::ACCEPT, "text/html,application/xhtml+xml");
    let response = tokio::time::timeout(Duration::from_secs(6), request.send())
        .await
        .ok()?
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    if !response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.contains("html"))
        .unwrap_or(false)
    {
        return None;
    }
    let bytes = tokio::time::timeout(Duration::from_secs(6), response.bytes())
        .await
        .ok()?
        .ok()?;
    if bytes.len() > 524_288 {
        return None;
    }
    let html = String::from_utf8_lossy(&bytes);
    let title = meta_tag(&html, "og:title")
        .or_else(|| meta_tag(&html, "twitter:title"))
        .or_else(|| {
            let start = html.find("<title")?;
            let text = &html[start..];
            let start = text.find('>')? + 1;
            let end = text[start..].find("</title>")?;
            Some(text[start..start + end].trim().to_string())
        })
        .map(|value| html_unescape(value.trim()))
        .filter(|value| !value.is_empty());
    let description = meta_tag(&html, "og:description")
        .or_else(|| meta_tag(&html, "twitter:description"))
        .or_else(|| meta_tag(&html, "description"))
        .map(|value| html_unescape(value.trim()))
        .filter(|value| !value.is_empty())
        .map(|value| value.chars().take(300).collect::<String>());
    let image = meta_tag(&html, "og:image")
        .or_else(|| meta_tag(&html, "twitter:image"))
        .and_then(|value| {
            let image = url.join(&value).ok()?;
            (image.scheme() == "http" || image.scheme() == "https").then(|| image.to_string())
        });
    let site = meta_tag(&html, "og:site_name")
        .or_else(|| url.host_str().map(str::to_string))
        .map(|value| html_unescape(value.trim()));

    (title.is_some() || description.is_some() || image.is_some()).then(|| {
        json!({
            "url": link,
            "title": title,
            "description": description,
            "image": image,
            "site": site,
        })
    })
}

async fn enrich_preview(state: &AppState, object: &mut Value) {
    if object.get("_quote").is_some() || has_media(object) {
        return;
    }
    let link = object
        .get("attachment")
        .and_then(Value::as_array)
        .and_then(|items| {
            items.iter().find_map(|item| {
                (item["type"].as_str() == Some("Link"))
                    .then(|| item["href"].as_str().map(str::to_string))
                    .flatten()
            })
        })
        .or_else(|| {
            object
                .get("content")
                .and_then(Value::as_str)
                .and_then(extract_href)
        });
    let Some(link) = link else {
        return;
    };
    if let Some(cached) = state.previews.read().await.get(&link).cloned() {
        if cached.at.elapsed() < Duration::from_secs(3600) {
            if let Some(value) = cached.value {
                object["_preview"] = value;
            }
            return;
        }
    }
    let preview = fetch_preview(state, &link).await;
    state.previews.write().await.insert(
        link,
        CachedPreview {
            at: Instant::now(),
            value: preview.clone(),
        },
    );
    if let Some(preview) = preview {
        object["_preview"] = preview;
    }
}

/// Compte les `Like`, `Announce` et réponses connus du relais pour un objet.
async fn engagement_totals(state: &Arc<AppState>, object_id: &str) -> (u64, u64, u64) {
    let mut likes = 0;
    let mut shares = 0;
    let mut replies = 0;
    for actor in state.all_actors().await {
        let actor = actor.lock().await;
        for record in actor.outbox.iter().chain(actor.inbox.iter()) {
            let activity = &record.activity;
            let target = activity["object"]
                .as_str()
                .or_else(|| activity["object"]["id"].as_str());
            if target == Some(object_id) {
                match activity["type"].as_str() {
                    Some("Like") => likes += 1,
                    Some("Announce") => shares += 1,
                    _ => {}
                }
            }
            if activity["object"]["inReplyTo"].as_str() == Some(object_id) {
                replies += 1;
            }
        }
    }
    (likes, shares, replies)
}

/// Conserve le total distant s'il est plus complet que le décompte local.
fn merge_total(object: &mut Value, field: &str, count: u64) {
    if count == 0 {
        return;
    }
    let current = object
        .pointer(&format!("/{field}/totalItems"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if count > current {
        object[field] = json!({ "totalItems": count });
    }
}

async fn enrich_object(
    state: &Arc<AppState>,
    object: &mut Value,
    actors: &mut HashMap<String, Value>,
) {
    if let Some(author) = object["attributedTo"].as_str().map(str::to_string) {
        if let Some(meta) = actor_metadata(state, &author, actors).await {
            object["_actor"] = meta;
        }
    }

    // Les objets locaux ne portent pas de collections `likes`/`shares` : on
    // recompte les activités reçues et envoyées pour que l'affichage et le
    // tri par popularité disposent des mêmes totaux que sur Mastodon.
    if let Some(object_id) = object["id"].as_str().map(str::to_string) {
        let (likes, shares, replies) = engagement_totals(state, &object_id).await;
        merge_total(object, "likes", likes);
        merge_total(object, "shares", shares);
        merge_total(object, "replies", replies);
    }

    let quote = object["quote"]
        .as_str()
        .or_else(|| object["quoteUri"].as_str())
        .map(str::to_string);
    let Some(quote_url) = quote else {
        enrich_preview(state, object).await;
        return;
    };
    let Ok(mut quoted) = federation::fetch_object(state, &quote_url).await else {
        return;
    };
    if let Some(author) = quoted["attributedTo"].as_str().map(str::to_string) {
        if let Some(meta) = actor_metadata(state, &author, actors).await {
            quoted["_actor"] = meta;
        }
    }
    enrich_preview(state, &mut quoted).await;
    if let Some(content) = object["content"].as_str() {
        object["content"] = json!(strip_quote_inline(content));
    }
    object["_quote"] = quoted;
    enrich_preview(state, object).await;
}

async fn api_timeline(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    let handle = state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;

    let (local_id, following, mut items) = {
        let actor = handle.lock().await;
        (
            actor.id.clone(),
            actor.following.iter().cloned().collect::<Vec<_>>(),
            actor
                .outbox
                .iter()
                .map(|record| record.activity.clone())
                .collect::<Vec<_>>(),
        )
    };

    let cached = {
        let timelines = state.timelines.read().await;
        timelines
            .get(&local_id)
            .filter(|cached| cached.at.elapsed() < Duration::from_secs(60))
            .map(|cached| cached.items.clone())
    };

    let remote = match cached {
        Some(items) => items,
        None => {
            let targets: Vec<String> = following
                .iter()
                .filter(|target| *target != &local_id)
                .take(24)
                .cloned()
                .collect();

            // Les outbox distantes sont indépendantes : on les récupère en
            // parallèle, avec une borne globale pour ne pas bloquer la PWA.
            let mut tasks = tokio::task::JoinSet::new();
            for target in targets {
                let state = state.clone();
                tasks.spawn(async move {
                    // Une vieille entrée `following` peut viser une URL profil
                    // (`/@user`) : on la résout vers l'acteur canonique.
                    let result = async {
                        let remote = federation::resolve_actor(&state, &target).await?;
                        federation::fetch_outbox(&state, &remote.id).await
                    }
                    .await;
                    (target, result)
                });
            }

            let mut remote = Vec::new();
            let mut complete = true;
            let collected = tokio::time::timeout(Duration::from_secs(20), async {
                while let Some(result) = tasks.join_next().await {
                    match result {
                        Ok((_target, Ok(mut fetched))) => remote.append(&mut fetched),
                        Ok((target, Err(error))) => {
                            complete = false;
                            tracing::warn!(%target, %error, "timeline : outbox distante illisible");
                        }
                        Err(error) => {
                            complete = false;
                            tracing::warn!(%error, "timeline : tâche de récupération interrompue");
                        }
                    }
                }
            })
            .await;
            if collected.is_err() {
                complete = false;
                tasks.abort_all();
                tracing::warn!("timeline : délai de récupération dépassé");
            }

            // Ne pas figer pendant 60 s une timeline incomplète : un compte
            // dont l'outbox a échoué doit être retenté au prochain rafraîchissement.
            if complete {
                state.timelines.write().await.insert(
                    local_id.clone(),
                    CachedTimeline {
                        at: Instant::now(),
                        items: remote.clone(),
                    },
                );
            }
            remote
        }
    };
    items.extend(remote);

    // Une activité peut apparaître dans l'outbox locale et chez un abonné.
    let mut seen = HashSet::new();
    items.retain(|item| {
        item.get("id")
            .and_then(Value::as_str)
            .map(|id| seen.insert(id.to_string()))
            .unwrap_or(true)
    });
    items.sort_by(|left, right| published_key(right).cmp(published_key(left)));
    items.truncate(60);

    // Enrichit les posts avec l'avatar de leur auteur et, le cas échéant,
    // la carte de citation (`quote` / `quoteUri`).
    let mut actors: HashMap<String, Value> = HashMap::new();
    for item in &mut items {
        if item["type"].as_str() == Some("Announce") {
            if let Some(actor) = item["actor"].as_str().map(str::to_string) {
                if let Some(meta) = actor_metadata(&state, &actor, &mut actors).await {
                    item["_actor"] = meta;
                }
            }
            let target = item["object"].as_str().map(str::to_string);
            if let Some(target) = target {
                if let Ok(mut boosted) = federation::fetch_object(&state, &target).await {
                    enrich_object(&state, &mut boosted, &mut actors).await;
                    item["_object"] = boosted;
                }
            } else if item["object"].is_object() {
                let mut boosted = item["object"].clone();
                enrich_object(&state, &mut boosted, &mut actors).await;
                item["_object"] = boosted;
            }
            continue;
        }
        let meta = if let Some(object) = item.get_mut("object") {
            enrich_object(&state, object, &mut actors).await;
            object.get("_actor").cloned()
        } else {
            None
        };
        if let Some(meta) = meta {
            item["_actor"] = meta;
        }
    }

    Ok(Json(json!({ "items": items })))
}

fn published_key(activity: &Value) -> &str {
    activity
        .get("published")
        .and_then(Value::as_str)
        .or_else(|| {
            activity
                .pointer("/object/published")
                .and_then(Value::as_str)
        })
        .unwrap_or("")
}

#[derive(Deserialize)]
struct PreviewQuery {
    url: String,
}

async fn api_preview(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<PreviewQuery>,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;
    let preview = fetch_preview(&state, &query.url).await;
    Ok(Json(json!({ "preview": preview })))
}

#[derive(Deserialize)]
struct ReactionsQuery {
    object: String,
    kind: String,
}

/// Mastodon n'expose pas les éléments de ses collections AP `likes`/`shares`
/// (seulement `totalItems`). On utilise son API REST publique quand c'est un
/// statut Mastodon.
async fn mastodon_reactions(state: &AppState, object: &Value, kind: &str) -> Option<Vec<Value>> {
    let url = object["url"].as_str().or_else(|| object["id"].as_str())?;
    let parsed = url::Url::parse(url).ok()?;
    let origin = parsed.origin().ascii_serialization();
    let status_id = parsed.path_segments()?.next_back()?.to_string();
    if status_id.is_empty() || !status_id.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let endpoint = if kind == "likes" {
        "favourited_by"
    } else {
        "reblogged_by"
    };
    let api = url::Url::parse(&format!(
        "{origin}/api/v1/statuses/{status_id}/{endpoint}?limit=80"
    ))
    .ok()?;
    federation::check_url(state, &api).await.ok()?;
    let response = state
        .http
        .get(api)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let bytes = response.bytes().await.ok()?;
    let accounts: Vec<Value> = serde_json::from_slice(&bytes).ok()?;
    let host = parsed.host_str().unwrap_or("");
    Some(
        accounts
            .iter()
            .filter_map(|account| {
                let actor = account["url"].as_str()?.to_string();
                let acct = account["acct"].as_str().unwrap_or("");
                let handle = if acct.contains('@') {
                    format!("@{acct}")
                } else if host.is_empty() {
                    format!("@{acct}")
                } else {
                    format!("@{acct}@{host}")
                };
                Some(json!({
                    "actor": actor,
                    "handle": handle,
                    "name": account["display_name"].as_str(),
                    "icon": account["avatar"].as_str(),
                }))
            })
            .collect(),
    )
}

/// Liste les comptes ayant aimé (`likes`) ou partagé (`shares`) un objet.
async fn api_reactions(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<ReactionsQuery>,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;

    if query.kind != "likes" && query.kind != "shares" {
        return Err(AppError::bad("type de réaction invalide"));
    }

    let object = federation::fetch_object(&state, &query.object)
        .await
        .map_err(|error| AppError::bad(format!("objet indisponible : {error}")))?;

    if let Some(items) = mastodon_reactions(&state, &object, &query.kind).await {
        return Ok(Json(json!({ "items": items })));
    }

    let local_prefix = format!("{}/", state.config.base_url);
    let mut actors = Vec::new();
    if query.object.starts_with(&local_prefix) {
        for actor in state.all_actors().await {
            let actor = actor.lock().await;
            for record in actor.outbox.iter().chain(actor.inbox.iter()) {
                let activity = &record.activity;
                let matches = if query.kind == "likes" {
                    activity["type"].as_str() == Some("Like")
                } else {
                    activity["type"].as_str() == Some("Announce")
                };
                if matches && activity["object"].as_str() == Some(query.object.as_str()) {
                    if let Some(actor_id) = activity["actor"].as_str() {
                        actors.push(actor_id.to_string());
                    }
                }
            }
        }
    } else {
        let key = if query.kind == "likes" {
            "likes"
        } else {
            "shares"
        };
        if let Some(collection) = object.get(key) {
            for item in federation::fetch_collection(&state, collection).await? {
                let actor_id = item
                    .as_str()
                    .or_else(|| item["actor"].as_str())
                    .or_else(|| item["id"].as_str())
                    .map(str::to_string);
                if let Some(actor_id) = actor_id {
                    actors.push(actor_id);
                }
            }
        }
    }

    actors.sort();
    actors.dedup();
    actors.truncate(100);

    let mut cache: HashMap<String, Value> = HashMap::new();
    let mut items = Vec::new();
    for actor_id in actors {
        let meta = actor_metadata(&state, &actor_id, &mut cache).await;
        items.push(json!({
            "actor": actor_id,
            "handle": actor_address(&actor_id),
            "name": meta.as_ref().and_then(|meta| meta.get("name")).cloned(),
            "icon": meta.as_ref().and_then(|meta| meta.get("icon")).cloned(),
        }));
    }

    Ok(Json(json!({ "items": items })))
}

#[derive(Deserialize)]
struct ProfileQuery {
    actor: String,
}

/// Profil normalisé d'un acteur local ou distant, pour l'écran de profil PWA.
async fn api_profile(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<ProfileQuery>,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    let local = state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;

    if query.actor.trim().is_empty() {
        return Err(AppError::bad("acteur absent"));
    }

    let remote = federation::resolve_actor(&state, &query.actor)
        .await
        .map_err(|error| AppError::bad(format!("profil indisponible : {error}")))?;
    let following = local.lock().await.following.contains(&remote.id);

    let (posts, followers, following_count) =
        if let Some(handle) = state.actor_by_id(&remote.id).await {
            let handle = handle.lock().await;
            let posts = handle
                .outbox
                .iter()
                .filter(|record| record.activity["type"].as_str() == Some("Create"))
                .count() as u64;
            (
                posts,
                handle.followers.len() as u64,
                handle.following.len() as u64,
            )
        } else {
            let posts = match remote.outbox.as_ref() {
                Some(url) => federation::collection_total(&state, &json!(url))
                    .await
                    .unwrap_or(0),
                None => 0,
            };
            let followers = match remote.followers.as_ref() {
                Some(url) => federation::collection_total(&state, &json!(url))
                    .await
                    .unwrap_or(0),
                None => 0,
            };
            let following_count = match remote.following.as_ref() {
                Some(url) => federation::collection_total(&state, &json!(url))
                    .await
                    .unwrap_or(0),
                None => 0,
            };
            (posts, followers, following_count)
        };

    Ok(Json(json!({
        "actor": remote.id,
        "name": remote.name,
        "handle": actor_address(&remote.id),
        "summary": remote.summary,
        "icon": remote.icon,
        "image": remote.header,
        "following": following,
        "counts": {
            "posts": posts,
            "followers": followers,
            "following": following_count,
        },
    })))
}

async fn api_profile_posts(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<ProfileQuery>,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;

    let remote = federation::resolve_actor(&state, &query.actor)
        .await
        .map_err(|error| AppError::bad(format!("profil indisponible : {error}")))?;
    let mut items = federation::fetch_outbox(&state, &remote.id)
        .await
        .map_err(|error| AppError::bad(format!("publications indisponibles : {error}")))?;

    let mut actors: HashMap<String, Value> = HashMap::new();
    for item in &mut items {
        if item["type"].as_str() == Some("Announce") {
            if let Some(actor) = item["actor"].as_str().map(str::to_string) {
                if let Some(meta) = actor_metadata(&state, &actor, &mut actors).await {
                    item["_actor"] = meta;
                }
            }
            let target = item["object"].as_str().map(str::to_string);
            if let Some(target) = target {
                if let Ok(mut boosted) = federation::fetch_object(&state, &target).await {
                    enrich_object(&state, &mut boosted, &mut actors).await;
                    item["_object"] = boosted;
                }
            }
            continue;
        }
        if item["type"].as_str() == Some("Create") {
            if let Some(object) = item.get_mut("object") {
                enrich_object(&state, object, &mut actors).await;
            }
        }
    }

    Ok(Json(json!({ "items": items })))
}

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
}

fn actor_address(actor_id: &str) -> String {
    let Ok(url) = url::Url::parse(actor_id) else {
        return actor_id.to_string();
    };
    let user = url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .unwrap_or(actor_id);
    match url.host_str() {
        Some(host) => format!("@{user}@{host}"),
        None => format!("@{user}"),
    }
}

/// Recherche un compte : handle/URL exact, ou nom d'utilisateur local.
async fn api_search(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<SearchQuery>,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    let local = state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;
    let following = local.lock().await.following.clone();

    let q = query.q.trim();
    if q.is_empty() || q.chars().count() > 200 {
        return Err(AppError::bad("recherche vide ou trop longue"));
    }

    let mut items: Vec<Value> = Vec::new();
    let mut seen = HashSet::new();
    let looks_like_actor = q.starts_with('@')
        || q.contains("://")
        || (q.contains('@') && !q.contains(char::is_whitespace));

    if looks_like_actor {
        if let Ok(remote) = federation::resolve_actor(&state, q).await {
            if seen.insert(remote.id.clone()) {
                items.push(json!({
                    "actor": remote.id,
                    "name": remote.name,
                    "handle": actor_address(&remote.id),
                    "icon": remote.icon,
                    "local": false,
                    "following": following.contains(&remote.id),
                }));
            }
        }
    }

    let needle = q.trim_start_matches('@').to_lowercase().replace(' ', "_");
    for actor in state.all_actors().await {
        let actor = actor.lock().await;
        if !actor.username.to_lowercase().contains(&needle) {
            continue;
        }
        if !seen.insert(actor.id.clone()) {
            continue;
        }
        items.push(json!({
            "actor": actor.id,
            "name": actor.display_name.clone().unwrap_or_else(|| actor.username.clone()),
            "handle": actor_address(&actor.id),
            "icon": actor.avatar_url.clone(),
            "local": true,
            "following": following.contains(&actor.id),
        }));
    }

    Ok(Json(json!({ "items": items })))
}

#[derive(Deserialize)]
struct ThreadQuery {
    id: String,
}

/// Renvoie le fil complet autour d'un objet ActivityPub : ancêtres, objet
/// demandé et réponses descendantes.
async fn api_thread(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<ThreadQuery>,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;

    if query.id.trim().is_empty() {
        return Err(AppError::bad("identifiant d'objet absent"));
    }

    let mut items = federation::fetch_thread(&state, &query.id)
        .await
        .map_err(|error| AppError::bad(format!("fil indisponible : {error}")))?;

    let mut actors: HashMap<String, Value> = HashMap::new();
    for item in &mut items {
        enrich_object(&state, item, &mut actors).await;
    }

    Ok(Json(json!({
        "items": items,
        "focus": query.id,
    })))
}

#[derive(Deserialize)]
struct ResolveQuery {
    target: String,
}

/// Résout un handle, une URL profil ou un acteur vers son identifiant
/// canonique ActivityPub. Utilisé par la PWA avant d'envoyer un Follow.
async fn api_resolve(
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

fn profile_image_url(value: Option<&Value>) -> Option<String> {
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

fn apply_profile(actor: &mut crate::store::Actor, object: &Value) {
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

fn image_format(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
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
async fn api_media(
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

async fn media_document(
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
struct PairOffer {
    #[serde(rename = "codeId")]
    code_id: String,
    salt: String,
    nonce: String,
    ciphertext: String,
}

const PAIRING_TTL_SECS: u64 = 600;

/// Dépose un blob d'identité chiffré, identifié par le SHA-256 du code
/// d'appairage. Le relais ne voit jamais le code ni la clé en clair.
async fn api_pair_offer(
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
async fn api_pair_get(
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

async fn api_create(State(state): State<Arc<AppState>>, body: Bytes) -> ApiResult<Json<Value>> {
    if body.len() > 2 * 1024 * 1024 {
        return Err(AppError::bad("activité trop volumineuse"));
    }
    let activity: Value = serde_json::from_slice(&body)?;

    let actor_id = activity["actor"]
        .as_str()
        .ok_or_else(|| AppError::bad("actor manquant"))?
        .to_string();
    let actor_handle = state
        .actor_by_id(&actor_id)
        .await
        .ok_or_else(|| AppError::bad("actor inconnu ou non local"))?;

    let mut actor = actor_handle.lock().await;
    let identity_key_id = actor.identity_key_id();
    let identity = actor.identity;
    let verified = proof::verify_document(&activity, |method| {
        (method == identity_key_id).then_some(identity)
    })
    .map_err(|error| AppError::bad(format!("preuve invalide : {error}")))?;
    if verified.proof_purpose != "assertionMethod" {
        return Err(AppError::bad("proofPurpose inattendu"));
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

    let transport = actor.transport.clone();
    let local_id = actor.id.clone();
    let followers: Vec<Follower> = actor.followers.values().cloned().collect();
    drop(actor);
    state.timelines.write().await.remove(&local_id);

    let targets = delivery_targets(&state, &local_id, &followers, &activity).await;

    let mut delivered = 0usize;
    let mut failed = 0usize;
    for target in targets {
        match federation::deliver(&state, &transport, &local_id, &target, &activity).await {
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

    Ok(Json(json!({
        "id": activity_id,
        "delivered": delivered,
        "failed": failed,
    })))
}

fn ensure_local_id(state: &AppState, id: &str) -> ApiResult<()> {
    let prefix = format!("{}/", state.config.base_url);
    if !id.starts_with(&prefix) {
        return Err(AppError::bad("identifiant hors du domaine du relais"));
    }
    url::Url::parse(id).map_err(|_| AppError::bad("identifiant invalide"))?;
    Ok(())
}

async fn delivery_targets(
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
        "Accept" | "Reject" => {
            for address in addresses(activity) {
                if let Ok(remote) = federation::fetch_remote_actor(state, &address).await {
                    targets.push(remote.preferred_inbox().to_string());
                }
            }
        }
        _ => {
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

    targets.sort();
    targets.dedup();
    targets
}
