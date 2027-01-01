use super::*;

#[derive(Deserialize)]
pub(crate) struct ListNameRequest {
    pub(crate) name: String,
}

#[derive(Deserialize)]
pub(crate) struct ListAccountRequest {
    pub(crate) actor: String,
}

fn clean_list_name(input: &str) -> ApiResult<String> {
    let name = input.trim().split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err(AppError::bad("nom de liste vide"));
    }
    if name.chars().count() > 60 {
        return Err(AppError::bad("nom de liste trop long (60 caractères max)"));
    }
    Ok(name)
}

async fn session_local(state: &Arc<AppState>, headers: &HeaderMap) -> ApiResult<String> {
    let token = bearer(headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    let handle = state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;
    let actor_id = handle.lock().await.id.clone();
    Ok(actor_id)
}

pub(crate) async fn api_lists(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    let handle = state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;
    let (local_id, following) = {
        let actor = handle.lock().await;
        (
            actor.id.clone(),
            actor.following.iter().cloned().collect::<HashSet<_>>(),
        )
    };
    let profiles = state.db.load_follower_profiles().unwrap_or_default();
    let mut local_actors = HashMap::new();
    for actor_handle in state.all_actors().await {
        let actor = actor_handle.lock().await;
        local_actors.insert(
            actor.id.clone(),
            (
                actor
                    .display_name
                    .clone()
                    .unwrap_or_else(|| actor.username.clone()),
                actor.avatar_url.clone(),
            ),
        );
    }
    let lists = state.db.load_lists(&local_id)?;
    let mut out = Vec::with_capacity(lists.len());
    for (id, name, created_at) in lists {
        let accounts = state.db.list_accounts(&local_id, id)?;
        let account_values: Vec<Value> = accounts
            .iter()
            .map(|actor_id| {
                let handle = actor_address(actor_id);
                let (name, icon, local) = if let Some((name, icon)) = local_actors.get(actor_id) {
                    (Some(name.clone()), icon.clone(), true)
                } else {
                    let profile = profiles.get(actor_id);
                    let meta = state.db.get_actor_meta(actor_id).ok().flatten();
                    let name = profile
                        .and_then(|profile| profile.display_name.clone())
                        .filter(|name| !name.trim().is_empty())
                        .or_else(|| {
                            meta.as_ref()
                                .and_then(|meta| meta["name"].as_str())
                                .map(str::to_string)
                        });
                    let icon = profile
                        .and_then(|profile| profile.avatar_url.clone())
                        .filter(|icon| !icon.trim().is_empty())
                        .or_else(|| {
                            meta.as_ref()
                                .and_then(|meta| meta["icon"].as_str())
                                .map(str::to_string)
                        });
                    (name, icon, false)
                };
                account_json(
                    actor_id,
                    name.as_deref(),
                    handle,
                    icon.as_deref(),
                    local,
                    following.contains(actor_id),
                )
            })
            .collect();
        out.push(json!({
            "id": id,
            "name": name,
            "createdAt": created_at,
            "count": accounts.len(),
            "accounts": account_values,
        }));
    }
    Ok(Json(json!({ "lists": out })))
}

pub(crate) async fn api_create_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(request): Json<ListNameRequest>,
) -> ApiResult<Json<Value>> {
    let local_id = session_local(&state, &headers).await?;
    let name = clean_list_name(&request.name)?;
    if state.db.list_name_exists(&local_id, &name, None)? {
        return Err(AppError::conflict("une liste porte déjà ce nom"));
    }
    let id = state.db.create_list(&local_id, &name)?;
    Ok(Json(json!({ "ok": true, "id": id, "name": name })))
}

pub(crate) async fn api_rename_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(request): Json<ListNameRequest>,
) -> ApiResult<Json<Value>> {
    let local_id = session_local(&state, &headers).await?;
    if !state.db.list_owned_by(&local_id, id)? {
        return Err(AppError::not_found("liste"));
    }
    let name = clean_list_name(&request.name)?;
    if state.db.list_name_exists(&local_id, &name, Some(id))? {
        return Err(AppError::conflict("une liste porte déjà ce nom"));
    }
    state.db.rename_list(&local_id, id, &name)?;
    Ok(Json(json!({ "ok": true, "id": id, "name": name })))
}

pub(crate) async fn api_delete_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let local_id = session_local(&state, &headers).await?;
    if !state.db.delete_list(&local_id, id)? {
        return Err(AppError::not_found("liste"));
    }
    Ok(Json(json!({ "ok": true })))
}

pub(crate) async fn api_add_list_account(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(request): Json<ListAccountRequest>,
) -> ApiResult<Json<Value>> {
    let local_id = session_local(&state, &headers).await?;
    if !state.db.list_owned_by(&local_id, id)? {
        return Err(AppError::not_found("liste"));
    }
    let raw = request.actor.trim().to_string();
    if raw.is_empty() {
        return Err(AppError::bad("compte absent"));
    }
    let is_url = raw.starts_with("http://") || raw.starts_with("https://");
    let actor_id = if is_url {
        raw
    } else {
        let remote = tokio::time::timeout(
            Duration::from_secs(10),
            federation::resolve_actor(&state, &raw),
        )
        .await
        .map_err(|_| AppError::bad("résolution du compte trop lente"))?
        .map_err(|error| AppError::bad(format!("compte introuvable : {error}")))?;
        let _ = state.db.upsert_actor_meta(
            &remote.id,
            &json!({ "name": remote.name, "icon": remote.icon }),
        );
        remote.id
    };
    if let Some(local) = state.actor_by_id(&actor_id).await {
        let local = local.lock().await;
        let _ = state.db.upsert_actor_meta(
            &actor_id,
            &json!({
                "name": local.display_name.clone().unwrap_or_else(|| local.username.clone()),
                "icon": local.avatar_url,
            }),
        );
    } else if state.db.get_actor_meta(&actor_id).ok().flatten().is_none() {
        if let Ok(Ok(remote)) = tokio::time::timeout(
            Duration::from_secs(8),
            federation::resolve_actor(&state, &actor_id),
        )
        .await
        {
            let _ = state.db.upsert_actor_meta(
                &remote.id,
                &json!({ "name": remote.name, "icon": remote.icon }),
            );
        }
    }
    let added = state.db.add_list_account(&local_id, id, &actor_id)?;
    let state_bg = state.clone();
    let local_bg = local_id.clone();
    let actor_bg = actor_id.clone();
    tokio::spawn(async move {
        backfill_outbox_for(&state_bg, &local_bg, &actor_bg, false).await;
    });
    Ok(Json(json!({ "ok": true, "actor": actor_id, "added": added })))
}

pub(crate) async fn api_remove_list_account(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(request): Json<ListAccountRequest>,
) -> ApiResult<Json<Value>> {
    let local_id = session_local(&state, &headers).await?;
    if !state.db.list_owned_by(&local_id, id)? {
        return Err(AppError::not_found("liste"));
    }
    let removed = state
        .db
        .remove_list_account(&local_id, id, request.actor.trim())?;
    Ok(Json(json!({ "ok": true, "removed": removed })))
}
