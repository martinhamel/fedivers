use std::{
    collections::HashSet,
    sync::{Mutex, OnceLock},
};

use super::*;

static NOTIFICATION_BACKFILL: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

async fn ensure_backfilled(state: &Arc<AppState>, actor: &Arc<tokio::sync::Mutex<crate::store::Actor>>, local_id: &str) {
    let backfilled = NOTIFICATION_BACKFILL.get_or_init(|| Mutex::new(HashSet::new()));
    let needed = backfilled
        .lock()
        .map(|set| !set.contains(local_id))
        .unwrap_or(false);
    if !needed {
        return;
    }
    let profile_dates = state.db.follower_profile_dates().unwrap_or_default();
    let actor_guard = actor.lock().await;
    for record in &actor_guard.inbox {
        let Some((kind, object_id)) =
            crate::routes::inbox::notification_for_activity(&actor_guard, &record.activity)
        else {
            continue;
        };
        let created_at = record
            .activity["published"]
            .as_str()
            .or_else(|| record.activity["object"]["published"].as_str())
            .map(str::to_string)
            .unwrap_or_else(|| record.at.to_rfc3339_opts(SecondsFormat::Secs, true));
        let actor_id = record.activity["actor"]
            .as_str()
            .unwrap_or("")
            .to_string();
        if let Err(error) = state.db.insert_notification(
            local_id,
            &record.id,
            &kind,
            &actor_id,
            object_id.as_deref(),
            &record.activity,
            &created_at,
        ) {
            tracing::debug!(%error, "backfill notification impossible");
        }
    }
    for follower in actor_guard.followers.values() {
        let id = follower
            .follow_id
            .clone()
            .unwrap_or_else(|| format!("follow:{}:{}", local_id, follower.actor_id));
        let created_at = profile_dates
            .get(&follower.actor_id)
            .cloned()
            .unwrap_or_else(|| Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true));
        let activity = json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": id,
            "type": "Follow",
            "actor": follower.actor_id,
            "object": local_id,
        });
        if let Err(error) = state.db.insert_notification(
            local_id,
            &id,
            "follow",
            &follower.actor_id,
            None,
            &activity,
            &created_at,
        ) {
            tracing::debug!(%error, "backfill abonnement impossible");
        } else {
            // Les abonnements historiques ne doivent pas gonfler le badge
            // « non lues » ; les nouveaux abonnements restent non lus.
            let _ = state.db.mark_notification_read(local_id, &id);
        }
    }
    drop(actor_guard);
    if let Ok(mut set) = backfilled.lock() {
        set.insert(local_id.to_string());
    }
}

#[derive(Deserialize)]
pub(crate) struct ReadNotificationsRequest {
    #[serde(default)]
    pub(crate) id: Option<String>,
    #[serde(default)]
    pub(crate) all: bool,
}

pub(crate) async fn api_notifications_count(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    let actor = state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;
    let local_id = actor.lock().await.id.clone();
    ensure_backfilled(&state, &actor, &local_id).await;
    let unread = state
        .db
        .unread_notifications(&local_id)
        .map_err(AppError::internal)?;
    Ok(Json(json!({ "unread": unread })))
}

pub(crate) async fn api_notifications(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    let actor = state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;
    let local_id = actor.lock().await.id.clone();
    ensure_backfilled(&state, &actor, &local_id).await;

    let records = state
        .db
        .list_notifications(&local_id, 2000)
        .map_err(AppError::internal)?;
    let unread = state
        .db
        .unread_notifications(&local_id)
        .map_err(AppError::internal)?;
    let profiles = state.db.load_follower_profiles().unwrap_or_default();

    let mut items = Vec::with_capacity(records.len());
    for record in records {
        let handle = handle_from_actor_id(&record.actor, None);
        let meta = if let Some(local) = state.actor_by_id(&record.actor).await {
            let local = local.lock().await;
            json!({
                "name": local.display_name.clone().unwrap_or_else(|| local.username.clone()),
                "icon": local.avatar_url.clone(),
            })
        } else if let Some(profile) = profiles.get(&record.actor) {
            json!({
                "name": profile.display_name,
                "icon": profile.avatar_url,
            })
        } else if let Some(cached) = state.db.get_actor_meta(&record.actor).ok().flatten() {
            cached
        } else {
            json!({})
        };
        let name = meta["name"]
            .as_str()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| handle.clone());
        let preview = match record.kind.as_str() {
            "reply" | "mention" => record.activity["object"]["content"]
                .as_str()
                .map(|html| {
                    html_text_lines(html)
                        .join(" ")
                        .chars()
                        .take(180)
                        .collect::<String>()
                })
                .unwrap_or_default(),
            _ => String::new(),
        };
        items.push(json!({
            "id": record.id,
            "kind": record.kind,
            "actor": record.actor,
            "actorName": name,
            "actorHandle": handle,
            "actorIcon": meta["icon"].as_str(),
            "objectId": record.object_id,
            "preview": preview,
            "createdAt": record.created_at,
            "read": record.read,
        }));
    }

    Ok(Json(json!({ "items": items, "unread": unread })))
}

pub(crate) async fn api_notifications_read(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(request): Json<ReadNotificationsRequest>,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    let actor = state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;
    let local_id = actor.lock().await.id.clone();

    if request.all || request.id.is_none() {
        state
            .db
            .mark_all_notifications_read(&local_id)
            .map_err(AppError::internal)?;
    } else if let Some(id) = request.id.as_deref() {
        state
            .db
            .mark_notification_read(&local_id, id)
            .map_err(AppError::internal)?;
    }
    let unread = state
        .db
        .unread_notifications(&local_id)
        .map_err(AppError::internal)?;
    Ok(Json(json!({ "unread": unread })))
}
