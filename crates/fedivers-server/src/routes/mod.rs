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
        ActivityRecord, AppState, CachedPreview, Follower, Pairing, RemoteActor,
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
        .route("/tags/{tag}", get(tags_page))
        .route("/discussion", get(discussion_page))
        .route("/users/{name}/outbox", get(outbox))
        .route("/users/{name}/followers", get(followers))
        .route("/users/{name}/following", get(following))
        .route("/users/{name}/inbox", post(inbox_personal))
        .route("/inbox", post(inbox_shared))
        .route("/objects/{id}", get(object_document))
        .route("/activities/{id}", get(activity_document))
        .route("/api/accounts", post(register))
        .route("/api/account/aliases", post(api_account_aliases))
        .route("/api/account/move", post(api_account_move))
        .route("/api/auth/challenge", post(auth_challenge))
        .route("/api/auth/session", post(auth_session))
        .route("/api/auth/email/request", post(email_login_request))
        .route("/api/auth/email/confirm", post(email_confirm))
        .route("/api/email/link/request", post(email_link_request))
        .route("/api/inbox", get(api_inbox))
        .route("/api/outbox", get(api_outbox).post(api_create))
        .route("/api/timeline", get(api_timeline))
        .route("/api/timeline/refresh", post(api_timeline_refresh))
        .route("/api/accounts/search", get(api_search_known_accounts))
        .route("/api/lists", get(api_lists).post(api_create_list))
        .route("/api/lists/{id}/rename", post(api_rename_list))
        .route("/api/lists/{id}/delete", post(api_delete_list))
        .route("/api/lists/{id}/accounts/add", post(api_add_list_account))
        .route("/api/lists/{id}/accounts/remove", post(api_remove_list_account))
        .route("/api/resolve", get(api_resolve))
        .route("/api/thread", get(api_thread))
        .route("/api/thread/progress", get(api_thread_progress))
        .route("/api/public/thread", get(api_public_thread))
        .route("/api/public/followers", get(api_public_followers))
        .route("/api/public/following", get(api_public_following))
        .route("/api/public/preview", get(api_public_preview))
        .route("/internal/following", post(internal_following))
        .route("/api/search", get(api_search))
        .route("/api/suggest", get(api_suggest))
        .route("/api/media", post(api_media))
        .route("/api/profile", get(api_profile))
        .route("/api/emails", get(api_emails))
        .route("/api/accounts/linked", get(api_linked_accounts))
        .route("/api/accounts/switch", post(api_switch_account))
        .route("/api/profile/posts", get(api_profile_posts))
        .route("/api/reactions", get(api_reactions))
        .route("/api/notifications", get(api_notifications))
        .route("/api/notifications/count", get(api_notifications_count))
        .route("/api/notifications/read", post(api_notifications_read))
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

fn collect_related_ids(value: &Value, ids: &mut HashSet<String>) {
    match value {
        Value::Object(map) => {
            for key in ["id", "inReplyTo", "target"] {
                if let Some(id) = map.get(key).and_then(Value::as_str) {
                    if id.starts_with("http://") || id.starts_with("https://") {
                        ids.insert(id.to_string());
                    }
                }
            }
            if let Some(object) = map.get("object") {
                match object {
                    Value::String(id) => {
                        if id.starts_with("http://") || id.starts_with("https://") {
                            ids.insert(id.clone());
                        }
                    }
                    Value::Object(_) | Value::Array(_) => collect_related_ids(object, ids),
                    _ => {}
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_related_ids(item, ids);
            }
        }
        _ => {}
    }
}

/// Invalide uniquement les caches de fils concernés par une activité.
pub(crate) async fn invalidate_thread_caches(state: &Arc<AppState>, activity: &Value) {
    let mut related = HashSet::new();
    collect_related_ids(activity, &mut related);
    if related.is_empty() {
        return;
    }
    let ids: Vec<String> = related.iter().cloned().collect();
    if let Err(error) = state.db.clear_thread_cache_for(&ids) {
        tracing::warn!(%error, "invalidation ciblée du cache des fils impossible");
    }
    let mut progress = state.thread_progress.write().await;
    progress.retain(|focus_id, entry| {
        if related.contains(focus_id) {
            return false;
        }
        entry
            .try_read()
            .map(|guard| {
                !guard.items.iter().any(|item| {
                    item["id"]
                        .as_str()
                        .map(|id| related.contains(id))
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false)
    });
}

pub(crate) fn quote_context_definition() -> Value {
    json!({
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
    })
}

pub(crate) fn ensure_quote_context(context: &Value) -> (Value, bool) {
    let mut items = match context {
        Value::Array(items) => items.clone(),
        Value::Null => vec![json!("https://www.w3.org/ns/activitystreams")],
        other => vec![other.clone()],
    };
    let has_terms = items.iter().any(|item| item.get("quoteAuthorization").is_some());
    if has_terms {
        return (Value::Array(items), false);
    }
    items.push(quote_context_definition());
    (Value::Array(items), true)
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

mod discovery;
pub(crate) use discovery::*;
mod inbox;
pub(crate) use inbox::*;
mod accounts;
pub(crate) use accounts::*;
mod feed;
pub(crate) use feed::*;
mod social;
pub(crate) use social::*;
mod pages;
pub(crate) use pages::*;
mod admin;
pub(crate) use admin::*;
mod lists;
pub(crate) use lists::*;
mod migration;
pub(crate) use migration::*;
mod notifications;
pub(crate) use notifications::*;
