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
        "Move" => receive_move(state, &activity, remote).await?,
        "Accept" => {
            if !receive_quote_accept(state, &activity, remote).await? {
                queue_for_locals(state, local_name, &remote.id, &activity).await?;
            }
        }
        _ => queue_for_locals(state, local_name, &remote.id, &activity).await?,
    }
    Ok(())
}

pub(crate) async fn receive_move(
    state: &Arc<AppState>,
    activity: &Value,
    remote: &RemoteActor,
) -> ApiResult<()> {
    let Some(target_id) = activity["target"]
        .as_str()
        .or_else(|| activity["target"]["id"].as_str())
    else {
        return Ok(());
    };
    if target_id.trim_end_matches('/') == remote.id.trim_end_matches('/') {
        return Ok(());
    }
    let target = match tokio::time::timeout(
        std::time::Duration::from_secs(10),
        resolve_actor_fresh(state, target_id),
    )
    .await
    {
        Ok(Ok(target)) => target,
        Ok(Err(error)) => {
            tracing::warn!(target = %target_id, %error, "Move : compte cible introuvable");
            return Ok(());
        }
        Err(_) => {
            tracing::warn!(target = %target_id, "Move : résolution du compte cible trop lente");
            return Ok(());
        }
    };
    let old_norm = remote.id.trim_end_matches('/');
    if !target
        .also_known_as
        .iter()
        .any(|alias| alias.trim_end_matches('/') == old_norm)
    {
        tracing::warn!(
            from = %remote.id,
            to = %target.id,
            "Move ignoré : le compte cible ne déclare pas l'ancien compte dans alsoKnownAs"
        );
        return Ok(());
    }
    if let Err(error) = state.db.upsert_actor_meta(
        &target.id,
        &json!({ "name": target.name, "icon": target.icon }),
    ) {
        tracing::debug!(actor = %target.id, %error, "métadonnées du compte cible non persistées");
    }
    let target_inbox = if state.actor_by_id(&target.id).await.is_some() {
        None
    } else {
        Some(target.preferred_inbox().to_string())
    };
    migrate_local_followers(state, &remote.id, &target.id, target_inbox.as_deref()).await;
    tracing::info!(from = %remote.id, to = %target.id, "abonnés locaux migrés");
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

async fn receive_quote_accept(
    state: &Arc<AppState>,
    activity: &Value,
    remote: &RemoteActor,
) -> ApiResult<bool> {
    let Some(stamp) = activity["result"]
        .as_str()
        .or_else(|| activity["result"]["id"].as_str())
        .map(str::to_string)
    else {
        return Ok(false);
    };
    let Some(request) = activity.get("object").filter(|value| value.is_object()) else {
        return Ok(false);
    };
    let Some(instrument) = request["instrument"]
        .as_str()
        .or_else(|| request["instrument"]["id"].as_str())
        .map(str::to_string)
    else {
        return Ok(false);
    };
    if !instrument.starts_with(&format!("{}/", state.config.base_url)) {
        return Ok(false);
    }
    let request_id = request["id"].as_str().map(str::to_string);

    for actor_handle in state.all_actors().await {
        let (index, quoted_url, already_authorized) = {
            let actor = actor_handle.lock().await;
            let Some(index) = actor.outbox.iter().position(|record| {
                record.activity["type"].as_str() == Some("Create")
                    && record.activity["object"]["id"].as_str() == Some(instrument.as_str())
            }) else {
                continue;
            };
            let Some(quoted_url) = actor.outbox[index].activity["object"]["quote"]
                .as_str()
                .or_else(|| actor.outbox[index].activity["object"]["quoteUri"].as_str())
                .map(str::to_string)
            else {
                return Ok(false);
            };
            let already_authorized = actor.outbox[index].activity["object"]
                .get("quoteAuthorization")
                .and_then(Value::as_str)
                == Some(stamp.as_str());
            (index, quoted_url, already_authorized)
        };
        if already_authorized {
            return Ok(true);
        }
        let Ok(quoted) = federation::fetch_object(state, &quoted_url).await else {
            return Ok(false);
        };
        if quoted["attributedTo"].as_str() != Some(remote.id.as_str()) {
            tracing::warn!(
                %quoted_url,
                remote_actor = %remote.id,
                "Accept de citation d'un auteur non correspondant"
            );
            return Ok(false);
        }

        let (record, update, local_id, transport, followers) = {
            let mut actor = actor_handle.lock().await;
            let signing = actor.signing.clone();
            let key_id = actor.identity_key_id();
            let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
            let mut updated_object = actor.outbox[index].activity["object"].clone();
            let (context, _) = ensure_quote_context(&updated_object["@context"]);
            updated_object["@context"] = context;
            updated_object["quoteAuthorization"] = json!(stamp);
            updated_object["updated"] = json!(now);
            if let Some(map) = updated_object.as_object_mut() {
                map.remove("proof");
            }
            if let Some(signing_key) = &signing {
                if let Err(error) =
                    proof::sign_document(&mut updated_object, signing_key, &key_id)
                {
                    tracing::warn!(%error, "signature de l'objet cité impossible");
                    return Ok(false);
                }
            }
            let mut updated_activity = actor.outbox[index].activity.clone();
            updated_activity["object"] = updated_object.clone();
            if let Some(map) = updated_activity.as_object_mut() {
                map.remove("proof");
            }
            if let Some(signing_key) = &signing {
                if let Err(error) =
                    proof::sign_document(&mut updated_activity, signing_key, &key_id)
                {
                    tracing::warn!(%error, "signature de l'activité citée impossible");
                    return Ok(false);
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
                if let Err(error) = proof::sign_document(&mut update, signing_key, &key_id) {
                    tracing::warn!(%error, "signature de la mise à jour de citation impossible");
                    return Ok(false);
                }
            }
            actor.outbox[index].activity = updated_activity;
            let record = actor.outbox[index].clone();
            let local_id = actor.id.clone();
            let transport = actor.transport.clone();
            let followers: Vec<Follower> = actor.followers.values().cloned().collect();
            (record, update, local_id, transport, followers)
        };
        if let Err(error) = state.db.insert_activity(&local_id, "out", &record) {
            tracing::warn!(%error, "persistance de la citation autorisée impossible");
        }
        if let Some(request_id) = &request_id {
            let _ = state.db.complete_quote_request(request_id);
        }
        state.timelines.write().await.remove(&local_id);
        invalidate_thread_caches(state, &update).await;
        let state_delivery = state.clone();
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
        return Ok(true);
    }
    Ok(false)
}

pub(crate) async fn queue_for_locals(
    state: &Arc<AppState>,
    local_name: Option<&str>,
    remote_id: &str,
    activity: &Value,
) -> ApiResult<()> {
    if matches!(
        activity["type"].as_str(),
        Some("Create") | Some("Delete") | Some("Update") | Some("Undo") | Some("Like") | Some("Announce")
    ) {
        invalidate_thread_caches(state, activity).await;
    }
    match activity["type"].as_str() {
        Some("Delete") => {
            if let Some(object_id) = activity.get("object").and_then(|value| {
                value
                    .as_str()
                    .or_else(|| value.get("id").and_then(Value::as_str))
            }) {
                if let Err(error) = state.db.delete_timeline_object(object_id) {
                    tracing::debug!(%object_id, %error, "cache timeline : suppression impossible");
                }
            }
        }
        Some("Update") => {
            if let Some(object) = activity.get("object").filter(|value| value.is_object()) {
                if let Err(error) = state.db.update_timeline_object(object) {
                    tracing::debug!(%error, "cache timeline : mise à jour impossible");
                }
            }
        }
        _ => {}
    }
    // Les Update/View/Download/Play/Listen/Read ne servent pas de fil inbox :
    // les Update ont déjà mis à jour le cache timeline ci-dessus, et les
    // activités de lecture Peertube représentaient l'essentiel de la mémoire.
    if matches!(
        activity["type"].as_str(),
        Some("Update")
            | Some("View")
            | Some("Download")
            | Some("Play")
            | Some("Listen")
            | Some("Read")
    ) {
        return Ok(());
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

    let mut activity_addresses = addresses(activity);
    if let Some(object) = activity.get("object") {
        activity_addresses.extend(addresses(object));
    }
    // Un post public ou réservé aux abonnés livré à l'inbox partagée n'adresse
    // pas nommément chaque abonné : il faut le distribuer aux acteurs locaux
    // qui suivent l'auteur.
    let timeline_shared = is_public(activity)
        || activity_addresses
            .iter()
            .any(|address| address.ends_with("/followers"));
    if timeline_shared {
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

    let cacheable = timeline_shared
        && matches!(
            activity["type"].as_str(),
            Some("Create") | Some("Announce")
        );
    let timeline_object_id = if cacheable {
        activity_timeline_object_id(activity)
    } else {
        None
    };
    let timeline_published = activity["published"]
        .as_str()
        .or_else(|| activity["object"]["published"].as_str())
        .unwrap_or("")
        .to_string();
    for recipient in recipients {
        let mut actor = recipient.lock().await;
        let actor_id = actor.id.clone();
        let follows_remote = actor.following.contains(remote_id);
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
        if follows_remote {
            if let Some(object_id) = &timeline_object_id {
                if let Err(error) = state.db.insert_timeline_item(
                    &actor_id,
                    object_id,
                    &timeline_published,
                    activity,
                ) {
                    tracing::debug!(%error, "timeline : push non mis en cache");
                }
            }
        }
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

