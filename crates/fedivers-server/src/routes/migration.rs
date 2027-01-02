use super::*;

#[derive(Deserialize)]
pub(crate) struct AliasesRequest {
    #[serde(default)]
    pub(crate) aliases: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct MoveRequest {
    pub(crate) target: String,
}

fn normalized_actor_id(value: &str) -> String {
    value.trim().trim_end_matches('/').to_string()
}

pub(crate) async fn resolve_actor_fresh(
    state: &Arc<AppState>,
    target: &str,
) -> anyhow::Result<RemoteActor> {
    let normalized = normalized_actor_id(target);
    {
        let mut remotes = state.remotes.write().await;
        remotes.remove(target.trim());
        remotes.retain(|_, cached| cached.actor.id.trim_end_matches('/') != normalized);
    }
    federation::resolve_actor(state, target).await
}

async fn refresh_remote_alias(state: &Arc<AppState>, target: &str) -> anyhow::Result<RemoteActor> {
    let remote = resolve_actor_fresh(state, target).await?;
    Ok(remote)
}

pub(crate) async fn api_account_aliases(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(request): Json<AliasesRequest>,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    let local = state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;
    let local_id = local.lock().await.id.clone();

    if request.aliases.len() > 10 {
        return Err(AppError::bad("trop d'alias (10 maximum)"));
    }
    let mut aliases = Vec::new();
    for raw in request.aliases {
        let raw = raw.trim();
        if raw.is_empty() {
            continue;
        }
        let remote = tokio::time::timeout(
            Duration::from_secs(10),
            resolve_actor_fresh(&state, raw),
        )
        .await
        .map_err(|_| AppError::bad(format!("alias introuvable (délai dépassé) : {raw}")))?
        .map_err(|error| AppError::bad(format!("alias introuvable : {raw} ({error})")))?;
        let alias = normalized_actor_id(&remote.id);
        if alias == normalized_actor_id(&local_id) || aliases.contains(&alias) {
            continue;
        }
        aliases.push(alias);
        if aliases.len() >= 5 {
            break;
        }
    }

    {
        let mut actor = local.lock().await;
        actor.also_known_as = aliases.clone();
        if let Err(error) = state.db.upsert_actor(&actor) {
            return Err(AppError::internal(error));
        }
    }
    Ok(Json(json!({ "aliases": aliases })))
}

/// Migre un compte local vers un compte distant compatible Mastodon :
/// vérifie que le nouveau compte déclare l'ancien dans `alsoKnownAs`, met à
/// jour `movedTo`, signe et distribue l'activité `Move` aux abonnés.
pub(crate) async fn api_account_move(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(request): Json<MoveRequest>,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    let local = state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;
    let local_id = local.lock().await.id.clone();
    let target_raw = request.target.trim();
    if target_raw.is_empty() {
        return Err(AppError::bad("compte cible absent"));
    }
    let target = tokio::time::timeout(
        Duration::from_secs(10),
        refresh_remote_alias(&state, target_raw),
    )
    .await
    .map_err(|_| AppError::bad("résolution du compte cible trop lente"))?
    .map_err(|error| AppError::bad(format!("compte cible introuvable : {error}")))?;
    let target_id = normalized_actor_id(&target.id);
    if target_id == normalized_actor_id(&local_id) {
        return Err(AppError::bad("impossible de migrer vers soi-même"));
    }
    let old_norm = normalized_actor_id(&local_id);
    if !target
        .also_known_as
        .iter()
        .any(|alias| normalized_actor_id(alias) == old_norm)
    {
        return Err(AppError::bad(
            "le nouveau compte doit d'abord déclarer l'ancien compte dans son alsoKnownAs (alias)",
        ));
    }

    let (local_id, transport, followers, activity) = {
        let mut actor = local.lock().await;
        let signing = actor
            .signing
            .clone()
            .ok_or_else(|| AppError::internal("clé de signature serveur absente"))?;
        let identity_key_id = actor.identity_key_id();
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let activity_id = format!("{}/activities/{}", state.config.base_url, ulid::Ulid::new());
        let mut activity = json!({
            "@context": [
                "https://www.w3.org/ns/activitystreams",
                "https://w3id.org/security/data-integrity/v2"
            ],
            "id": activity_id,
            "type": "Move",
            "actor": actor.id,
            "object": actor.id,
            "target": target_id,
            "published": now,
            "to": [format!("{}/followers", actor.id)],
            "cc": [],
        });
        proof::sign_document(&mut activity, &signing, &identity_key_id)
            .map_err(AppError::internal)?;
        actor.moved_to = Some(target_id.clone());
        if let Err(error) = state.db.upsert_actor(&actor) {
            tracing::warn!(%error, "persistance du Move impossible");
        }
        let record = ActivityRecord {
            id: activity["id"].as_str().unwrap_or("").to_string(),
            at: Utc::now(),
            activity: activity.clone(),
        };
        actor.outbox.push(record.clone());
        if let Err(error) = state.db.insert_activity(&actor.id, "out", &record) {
            tracing::warn!(%error, "persistance de l'activité Move impossible");
        }
        (
            actor.id.clone(),
            actor.transport.clone(),
            actor.followers.values().cloned().collect::<Vec<_>>(),
            activity,
        )
    };

    let state_delivery = state.clone();
    let local_delivery = local_id.clone();
    let transport_delivery = transport.clone();
    let activity_delivery = activity.clone();
    tokio::spawn(async move {
        let targets = delivery_targets(
            &state_delivery,
            &local_delivery,
            &followers,
            &activity_delivery,
        )
        .await;
        for target in targets {
            let _ = federation::deliver(
                &state_delivery,
                &transport_delivery,
                &local_delivery,
                &target,
                &activity_delivery,
            )
            .await;
        }
    });

    let target_inbox = if state.actor_by_id(&target.id).await.is_some() {
        None
    } else {
        Some(target.preferred_inbox().to_string())
    };
    migrate_local_followers(&state, &local_id, &target_id, target_inbox.as_deref()).await;

    Ok(Json(json!({
        "ok": true,
        "movedTo": target_id,
        "queued": true,
    })))
}

/// Fait suivre le nouveau compte aux acteurs locaux qui suivaient l'ancien.
pub(crate) async fn migrate_local_followers(
    state: &Arc<AppState>,
    old_id: &str,
    new_id: &str,
    target_inbox: Option<&str>,
) {
    let old_norm = normalized_actor_id(old_id);
    let new_norm = normalized_actor_id(new_id);
    for handle in state.all_actors().await {
        let (local_id, transport, follow_activity) = {
            let mut actor = handle.lock().await;
            let actor_id_norm = normalized_actor_id(&actor.id);
            if actor_id_norm == old_norm || !actor.following.contains(old_id) {
                continue;
            }
            let already_follows = actor.following.contains(new_norm.as_str());
            actor.following.remove(old_id);
            if actor_id_norm != new_norm {
                actor.following.insert(new_norm.clone());
            }
            let _ = state.db.delete_following(&actor.id, old_id);
            if actor_id_norm != new_norm {
                let _ = state.db.upsert_following(&actor.id, &new_norm);
            }
            if already_follows || actor_id_norm == new_norm || target_inbox.is_none() {
                continue;
            }
            let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
            let follow_id = format!("{}/activities/{}", state.config.base_url, ulid::Ulid::new());
            let mut follow = json!({
                "@context": [
                    "https://www.w3.org/ns/activitystreams",
                    "https://w3id.org/security/data-integrity/v2"
                ],
                "id": follow_id,
                "type": "Follow",
                "actor": actor.id,
                "object": new_norm,
                "published": now,
                "to": [new_norm],
            });
            if let Some(signing) = actor.signing.clone() {
                if let Err(error) =
                    proof::sign_document(&mut follow, &signing, &actor.identity_key_id())
                {
                    tracing::debug!(%error, "preuve du Follow de migration impossible");
                    follow.as_object_mut().map(|map| map.remove("proof"));
                }
            }
            let record = ActivityRecord {
                id: follow["id"].as_str().unwrap_or("").to_string(),
                at: Utc::now(),
                activity: follow.clone(),
            };
            actor.outbox.push(record.clone());
            if let Err(error) = state.db.insert_activity(&actor.id, "out", &record) {
                tracing::debug!(%error, "persistance du Follow de migration impossible");
            }
            (actor.id.clone(), actor.transport.clone(), follow)
        };
        if let Some(inbox) = target_inbox {
            let state_bg = state.clone();
            let inbox = inbox.to_string();
            tokio::spawn(async move {
                let _ = federation::deliver(
                    &state_bg,
                    &transport,
                    &local_id,
                    &inbox,
                    &follow_activity,
                )
                .await;
            });
        }
    }
}
