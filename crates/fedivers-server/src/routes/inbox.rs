use super::*;

// ---------------------------------------------------------------------------
// Inbox (fédération entrante)
// ---------------------------------------------------------------------------

pub(crate) async fn inbox_personal(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<StatusCode> {
    receive_request(state, Some(name), method, uri, headers, body).await
}

pub(crate) async fn inbox_shared(
    State(state): State<Arc<AppState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<StatusCode> {
    receive_request(state, None, method, uri, headers, body).await
}

pub(crate) async fn receive_request(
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

pub(crate) async fn receive_activity(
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
    if let Err(error) = state.db.upsert_actor_meta(
        &remote.id,
        &json!({ "name": remote.name, "icon": remote.icon }),
    ) {
        tracing::debug!(actor = %remote.id, %error, "métadonnées d'acteur non persistées");
    }

    match activity["type"].as_str().unwrap_or("") {
        "Follow" => receive_follow(state, &activity, remote).await?,
        "Undo" => receive_undo(state, &activity, remote).await?,
        _ => queue_for_locals(state, local_name, &remote.id, &activity).await?,
    }
    Ok(())
}

pub(crate) async fn receive_follow(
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
    let (transport, local_id, already_following) = {
        let mut local = local.lock().await;
        let already_following = local.followers.contains_key(&remote.id);
        local.followers.insert(remote.id.clone(), follower.clone());
        (local.transport.clone(), local.id.clone(), already_following)
    };
    if let Err(error) = state.db.upsert_follower(&local_id, &follower) {
        tracing::warn!(error = %error, "persistance du follower impossible");
    }
    let handle = handle_from_actor_id(&remote.id, remote.username.as_deref());
    if let Err(error) = state.db.upsert_follower_profile(
        &remote.id,
        Some(&handle),
        remote.name.as_deref(),
        remote.icon.as_deref(),
    ) {
        tracing::warn!(error = %error, "persistance du profil du follower impossible");
    }
    if !already_following {
        let notification_id = activity["id"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("follow:{}:{}", local_id, remote.id));
        let created_at = activity["published"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| {
                chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
            });
        if let Err(error) = state.db.insert_notification(
            &local_id,
            &notification_id,
            "follow",
            &remote.id,
            None,
            activity,
            &created_at,
        ) {
            tracing::warn!(error = %error, "persistance de la notification d'abonnement impossible");
        }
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

pub(crate) async fn receive_undo(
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
                    if let Err(error) = state
                        .db
                        .delete_follow_notifications(&local_id, remote.id.as_str())
                    {
                        tracing::warn!(error = %error, "suppression de la notification d'abonnement impossible");
                    }
                }
            }
        }
    }
    Ok(())
}

pub(crate) async fn queue_for_locals(
    state: &Arc<AppState>,
    local_name: Option<&str>,
    remote_id: &str,
    activity: &Value,
) -> ApiResult<()> {
    if matches!(
        activity["type"].as_str(),
        Some("Create") | Some("Delete") | Some("Update") | Some("Undo")
    ) {
        let _ = state.db.clear_thread_cache();
    }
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
        let notification = notification_for_activity(&actor, activity);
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
        drop(actor);
        if let Some((kind, object_id)) = notification {
            let created_at = activity["published"]
                .as_str()
                .or_else(|| activity["object"]["published"].as_str())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                });
            if let Err(error) = state.db.insert_notification(
                &actor_id,
                &id,
                &kind,
                remote_id,
                object_id.as_deref(),
                activity,
                &created_at,
            ) {
                tracing::warn!(error = %error, "persistance de notification impossible");
            }
        }
    }

    Ok(())
}

fn first_target_id(value: &Value) -> Option<String> {
    match value {
        Value::String(id) => Some(id.clone()),
        Value::Array(items) => items.iter().find_map(first_target_id),
        Value::Object(map) => map.get("id").and_then(Value::as_str).map(str::to_string),
        _ => None,
    }
}

/// Détermine si une activité entrante doit créer une notification pour le
/// destinataire local (réponse, mention, favori ou partage d'une de ses
/// publications).
pub(crate) fn notification_for_activity(
    actor: &crate::store::Actor,
    activity: &Value,
) -> Option<(String, Option<String>)> {
    match activity["type"].as_str()? {
        "Like" | "Announce" => {
            let target = activity.get("object").and_then(first_target_id)?;
            let owned = actor.outbox.iter().any(|record| {
                record.activity["type"].as_str() == Some("Create")
                    && record.activity["object"]["id"].as_str() == Some(target.as_str())
            });
            if !owned {
                return None;
            }
            let kind = if activity["type"].as_str() == Some("Like") {
                "like"
            } else {
                "boost"
            };
            Some((kind.to_string(), Some(target)))
        }
        "Create" => {
            let object = activity.get("object").filter(|value| value.is_object())?;
            let object_id = object["id"].as_str()?.to_string();
            if let Some(parent) = object.get("inReplyTo").and_then(first_target_id) {
                let owns_parent = actor.outbox.iter().any(|record| {
                    record.activity["type"].as_str() == Some("Create")
                        && record.activity["object"]["id"].as_str() == Some(parent.as_str())
                });
                if owns_parent {
                    return Some(("reply".to_string(), Some(object_id)));
                }
            }
            let tagged = object
                .get("tag")
                .and_then(Value::as_array)
                .map(|tags| {
                    tags.iter().any(|tag| {
                        tag["type"].as_str() == Some("Mention")
                            && tag["href"].as_str() == Some(actor.id.as_str())
                    })
                })
                .unwrap_or(false);
            let addressed = addresses(activity)
                .iter()
                .chain(addresses(object).iter())
                .any(|address| address == &actor.id);
            // Un message public qui cite simplement le destinataire dans `cc`
            // sans balise Mention n'est pas une mention (certains logiciels de
            // blog ajoutent les abonnés en cc à chaque article public).
            let public = is_public(activity) || is_public(object);
            if tagged || (!public && addressed) {
                return Some(("mention".to_string(), Some(object_id)));
            }
            None
        }
        _ => None,
    }
}

pub(crate) fn is_public(activity: &Value) -> bool {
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

