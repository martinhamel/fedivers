use super::*;

const PROFILE_POSTS_CACHE_TTL_SECS: i64 = 15 * 60;
const REACTIONS_CACHE_TTL_SECS: i64 = 15 * 60;

#[derive(Deserialize)]
pub(crate) struct PreviewQuery {
    pub(crate) url: String,
}

pub(crate) async fn api_preview(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<PreviewQuery>,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;
    if is_actor_profile_url(&query.url) || is_hashtag_url(&query.url) {
        return Ok(Json(json!({ "preview": Value::Null })));
    }
    if let Ok(Some(cached)) = state.db.get_link_preview(&query.url) {
        if !cached.is_null() {
            return Ok(Json(json!({ "preview": cached })));
        }
    }
    let mut preview = fetch_preview(&state, &query.url).await;
    if preview.is_none() {
        if let Ok(Some(item)) = state.db.find_timeline_item_containing(&query.url) {
            let object = item.get("object").unwrap_or(&item);
            preview = mastodon_card_preview(&state, object, &query.url).await;
            if preview.is_none() {
                preview = content_card_preview(object, &query.url);
            }
        }
    }
    if let Some(value) = preview.as_ref() {
        if let Err(error) = state.db.upsert_link_preview(&query.url, value) {
            tracing::debug!(url = %query.url, %error, "aperçu non persisté");
        }
    }
    Ok(Json(json!({ "preview": preview })))
}

#[derive(Deserialize)]
pub(crate) struct ReactionsQuery {
    pub(crate) object: String,
    pub(crate) kind: String,
}

/// Mastodon n'expose pas les éléments de ses collections AP `likes`/`shares`
/// (seulement `totalItems`). On utilise son API REST publique quand c'est un
/// statut Mastodon.
pub(crate) async fn mastodon_reactions(state: &AppState, object: &Value, kind: &str) -> Option<Vec<Value>> {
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
pub(crate) async fn api_reactions(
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
    let local_prefix = format!("{}/", state.config.base_url);
    let is_local = query.object.starts_with(&local_prefix);
    if !is_local {
        if let Ok(Some(items)) = state.db.get_fresh_reactions(
            &query.object,
            &query.kind,
            REACTIONS_CACHE_TTL_SECS,
        ) {
            return Ok(Json(json!({ "items": items })));
        }
    }

    let object = federation::fetch_object(&state, &query.object)
        .await
        .map_err(|error| AppError::bad(format!("objet indisponible : {error}")))?;

    if let Some(items) = mastodon_reactions(&state, &object, &query.kind).await {
        if !items.is_empty() {
            let _ = state.db.update_reaction_total(
                &query.object,
                &query.kind,
                items.len() as u64,
            );
        }
        if !is_local {
            let _ = state.db.upsert_reactions(&query.object, &query.kind, &items);
        }
        return Ok(Json(json!({ "items": items })));
    }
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

    if !items.is_empty() {
        let _ = state.db.update_reaction_total(
            &query.object,
            &query.kind,
            items.len() as u64,
        );
    }
    if !is_local {
        let _ = state.db.upsert_reactions(&query.object, &query.kind, &items);
    }
    Ok(Json(json!({ "items": items })))
}

#[derive(Deserialize)]
pub(crate) struct ProfileQuery {
    pub(crate) actor: String,
}

pub(crate) async fn api_linked_accounts(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    let actor = state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;
    let actor_id = actor.lock().await.id.clone();
    let ids = state
        .db
        .linked_actors_for_actor(&actor_id)
        .map_err(AppError::internal)?;
    let mut items = Vec::new();
    for id in ids {
        let username = id.rsplit('/').next().unwrap_or("").to_string();
        let name = if let Some(handle) = state.actor_by_id(&id).await {
            let actor = handle.lock().await;
            actor
                .display_name
                .clone()
                .unwrap_or_else(|| actor.username.clone())
        } else {
            username.clone()
        };
        items.push(json!({ "actor": id, "username": username, "name": name }));
    }
    Ok(Json(json!({ "items": items })))
}

#[derive(Deserialize)]
pub(crate) struct SwitchAccountRequest {
    pub(crate) actor: String,
}

pub(crate) async fn api_switch_account(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(request): Json<SwitchAccountRequest>,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    let actor = state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;
    let actor_id = actor.lock().await.id.clone();
    let target = request.actor.trim().to_string();
    let linked = state
        .db
        .linked_actors_for_actor(&actor_id)
        .map_err(AppError::internal)?;
    if !linked.iter().any(|id| id == &target) {
        return Err(AppError::bad("compte non lié à cette adresse"));
    }
    let (session_token, expires) = create_session(&state, &target).await;
    Ok(Json(json!({
        "actor": target,
        "token": session_token,
        "expiresAt": expires.to_rfc3339_opts(SecondsFormat::Secs, true),
    })))
}

pub(crate) async fn api_emails(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    let actor = state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;
    let actor_id = actor.lock().await.id.clone();
    let items: Vec<Value> = state
        .db
        .emails_for_actor(&actor_id)
        .map_err(AppError::internal)?
        .into_iter()
        .map(|(email, verified_at)| {
            let domain = email
                .rsplit('@')
                .next()
                .unwrap_or("")
                .to_lowercase();
            let delta_chat = state
                .config
                .delta_chat_domains
                .iter()
                .any(|candidate| candidate == &domain);
            json!({
                "email": email,
                "verifiedAt": verified_at,
                "deltaChat": delta_chat,
            })
        })
        .collect();
    Ok(Json(json!({ "items": items })))
}

/// Profil normalisé d'un acteur local ou distant, pour l'écran de profil PWA.
pub(crate) async fn api_profile(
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
            let fetch_total = |url: Option<&String>| {
                let state = state.clone();
                let url = url.cloned();
                async move {
                    let Some(url) = url else {
                        return 0;
                    };
                    tokio::time::timeout(
                        Duration::from_secs(2),
                        federation::collection_total(&state, &json!(url)),
                    )
                    .await
                    .ok()
                    .flatten()
                    .unwrap_or(0)
                }
            };
            tokio::join!(
                fetch_total(remote.outbox.as_ref()),
                fetch_total(remote.followers.as_ref()),
                fetch_total(remote.following.as_ref()),
            )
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

pub(crate) async fn api_profile_posts(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<ProfileQuery>,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;

    let local_prefix = format!("{}/", state.config.base_url);
    let actor_id = if query.actor.starts_with(&local_prefix) {
        query.actor.trim().trim_end_matches('/').to_string()
    } else {
        federation::resolve_actor(&state, &query.actor)
            .await
            .map_err(|error| AppError::bad(format!("profil indisponible : {error}")))?
            .id
    };
    let is_local = actor_id.starts_with(&local_prefix);
    if !is_local {
        if let Ok(Some(items)) = state
            .db
            .get_fresh_profile_posts(&actor_id, PROFILE_POSTS_CACHE_TTL_SECS)
        {
            return Ok(Json(json!({ "items": items })));
        }
    }
    let mut items = federation::fetch_outbox(&state, &actor_id)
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

    // Récupère les parents manquants pour afficher le contexte de discussion
    // des réponses du profil, comme dans la timeline.
    let mut parent_ids: Vec<String> = items
        .iter()
        .filter_map(|item| {
            item.get("object")?
                .get("inReplyTo")?
                .as_str()
                .map(str::to_string)
        })
        .collect();
    parent_ids.sort();
    parent_ids.dedup();
    let mut tasks = tokio::task::JoinSet::new();
    for parent_id in parent_ids {
        let cached = state
            .db
            .get_remote_object(&parent_id)
            .ok()
            .flatten()
            .is_some()
            || state
                .db
                .get_timeline_object(&parent_id)
                .ok()
                .flatten()
                .is_some();
        if cached {
            continue;
        }
        let state = state.clone();
        tasks.spawn(async move {
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(3),
                federation::fetch_object(&state, &parent_id),
            )
            .await;
        });
    }
    if !tasks.is_empty() {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while tasks.join_next().await.is_some() {}
        })
        .await;
    }
    attach_thread_summaries(&state, &mut items);
    if !is_local {
        let _ = state.db.upsert_profile_posts(&actor_id, &items);
    }

    Ok(Json(json!({ "items": items })))
}

#[derive(Deserialize)]
pub(crate) struct SearchQuery {
    pub(crate) q: String,
}

#[derive(Deserialize)]
pub(crate) struct SuggestQuery {
    #[serde(default)]
    pub(crate) q: String,
}

/// Suggestions légères pour l'autocomplétion du composeur : comptes déjà
/// connus (suivis, abonnés, locaux, cache distant) et hashtags indexés.
pub(crate) async fn api_suggest(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<SuggestQuery>,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    let local = state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;
    let (local_id, following, follower_ids) = {
        let actor = local.lock().await;
        (
            actor.id.clone(),
            actor.following.clone(),
            actor.followers.keys().cloned().collect::<Vec<_>>(),
        )
    };
    let raw = query.q.trim();
    if raw.chars().count() > 120 {
        return Err(AppError::bad("suggestion trop longue"));
    }
    let Some(sigil) = raw.chars().next() else {
        return Ok(Json(json!({ "accounts": [], "hashtags": [] })));
    };
    if sigil != '@' && sigil != '#' {
        return Ok(Json(json!({ "accounts": [], "hashtags": [] })));
    }
    let needle = if sigil == '#' {
        raw[1..].to_lowercase()
    } else {
        raw[1..]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    if sigil == '#' {
        let tags = state
            .db
            .hashtag_suggestions(&needle, 10)
            .unwrap_or_default();
        let hashtags: Vec<Value> = tags
            .into_iter()
            .map(|(tag, count)| json!({ "tag": tag, "count": count }))
            .collect();
        return Ok(Json(json!({ "accounts": [], "hashtags": hashtags })));
    }

    let profiles = state.db.load_follower_profiles().unwrap_or_default();
    let mut items: Vec<Value> = Vec::new();
    let mut seen_handles: HashSet<String> = HashSet::new();
    let mut push = |item: Value| {
        let key = item["handle"]
            .as_str()
            .unwrap_or("")
            .trim()
            .trim_start_matches('@')
            .trim_end_matches('/')
            .to_lowercase();
        let key = if key.is_empty() {
            item["actor"]
                .as_str()
                .unwrap_or("")
                .trim_end_matches('/')
                .to_lowercase()
        } else {
            key
        };
        if seen_handles.insert(key) {
            items.push(item);
        }
    };

    let matches = |handle: &str, name: Option<&str>| {
        let handle = handle.to_lowercase();
        let name = name.unwrap_or("").to_lowercase();
        needle.is_empty()
            || handle
                .trim_start_matches('@')
                .contains(needle.as_str())
            || name.contains(needle.as_str())
    };

    // Comptes suivis (prioritaires dans les suggestions).
    for actor_id in &following {
        if actor_id == &local_id {
            continue;
        }
        let handle = handle_from_actor_id(actor_id, None);
        let profile = profiles.get(actor_id);
        let meta = state.db.get_actor_meta(actor_id).ok().flatten();
        let name = profile
            .and_then(|profile| profile.display_name.clone())
            .filter(|name| !name.trim().is_empty())
            .or_else(|| meta.as_ref().and_then(|meta| meta["name"].as_str()).map(str::to_string));
        if !matches(&handle, name.as_deref()) {
            continue;
        }
        let icon = profile
            .and_then(|profile| profile.avatar_url.clone())
            .filter(|icon| !icon.trim().is_empty())
            .or_else(|| meta.as_ref().and_then(|meta| meta["icon"].as_str()).map(str::to_string));
        push(account_json(
            actor_id,
            name.as_deref(),
            handle,
            icon.as_deref(),
            false,
            true,
        ));
    }

    // Comptes locaux.
    for actor in state.all_actors().await {
        let actor = actor.lock().await;
        if actor.id == local_id {
            continue;
        }
        let handle = actor_address(&actor.id);
        let name = actor.display_name.as_deref().unwrap_or(actor.username.as_str());
        if !matches(&handle, Some(name)) {
            continue;
        }
        push(account_json(
            &actor.id,
            Some(name),
            handle,
            actor.avatar_url.as_deref(),
            true,
            following.contains(&actor.id),
        ));
    }

    // Abonnés et profils persistés.
    for actor_id in follower_ids {
        if actor_id == local_id {
            continue;
        }
        let handle = handle_from_actor_id(&actor_id, None);
        let profile = profiles.get(&actor_id);
        let meta = state.db.get_actor_meta(&actor_id).ok().flatten();
        let name = profile
            .and_then(|profile| profile.display_name.clone())
            .filter(|name| !name.trim().is_empty())
            .or_else(|| meta.as_ref().and_then(|meta| meta["name"].as_str()).map(str::to_string));
        if !matches(&handle, name.as_deref()) {
            continue;
        }
        let icon = profile
            .and_then(|profile| profile.avatar_url.clone())
            .filter(|icon| !icon.trim().is_empty())
            .or_else(|| meta.as_ref().and_then(|meta| meta["icon"].as_str()).map(str::to_string));
        push(account_json(
            &actor_id,
            name.as_deref(),
            handle,
            icon.as_deref(),
            false,
            false,
        ));
    }

    // Comptes distants déjà en cache.
    let cached: Vec<_> = state
        .remotes
        .read()
        .await
        .values()
        .map(|cached| cached.actor.clone())
        .collect();
    for remote in cached {
        if remote.id == local_id {
            continue;
        }
        let handle = handle_from_actor_id(&remote.id, remote.username.as_deref());
        if !matches(&handle, remote.name.as_deref()) {
            continue;
        }
        push(account_json(
            &remote.id,
            remote.name.as_deref(),
            handle,
            remote.icon.as_deref(),
            false,
            following.contains(&remote.id),
        ));
    }

    if !needle.is_empty() {
        for known in state
            .db
            .search_known_actors(&needle, 40)
            .unwrap_or_default()
        {
            let handle = known
                .handle
                .unwrap_or_else(|| handle_from_actor_id(&known.actor_id, None));
            if !matches(&handle, known.name.as_deref()) {
                continue;
            }
            push(account_json(
                &known.actor_id,
                known.name.as_deref(),
                handle,
                known.icon.as_deref(),
                false,
                following.contains(&known.actor_id),
            ));
        }
    }

    items.sort_by(|a, b| {
        let priority = |item: &Value| {
            let handle = item["handle"]
                .as_str()
                .unwrap_or("")
                .trim_start_matches('@')
                .to_lowercase();
            let name = item["name"].as_str().unwrap_or("").to_lowercase();
            let follow = if item["following"].as_bool().unwrap_or(false) { 0 } else { 1 };
            let rank = if handle.starts_with(&needle) {
                0
            } else if handle.contains(&needle) {
                1
            } else if name.starts_with(&needle) {
                2
            } else {
                3
            };
            (rank, follow)
        };
        priority(a).cmp(&priority(b)).then_with(|| {
            a["handle"]
                .as_str()
                .unwrap_or("")
                .to_lowercase()
                .cmp(&b["handle"].as_str().unwrap_or("").to_lowercase())
        })
    });
    items.truncate(8);
    Ok(Json(json!({ "accounts": items, "hashtags": [] })))
}

pub(crate) fn actor_address(actor_id: &str) -> String {
    handle_from_actor_id(actor_id, None)
}

pub(crate) fn account_json(
    actor_id: &str,
    name: Option<&str>,
    handle: String,
    icon: Option<&str>,
    local: bool,
    following: bool,
) -> Value {
    json!({
        "actor": actor_id,
        "name": name.map(str::trim).filter(|name| !name.is_empty()).unwrap_or(&handle),
        "handle": handle,
        "icon": icon,
        "local": local,
        "following": following,
    })
}

/// Métadonnées d'un acteur déjà connues localement, sans aucune requête
/// webfinger/ActivityPub sortante (recherche locale uniquement).
async fn local_actor_metadata(
    state: &Arc<AppState>,
    actor_id: &str,
    profiles: &HashMap<String, crate::db::FollowerProfile>,
    cache: &mut HashMap<String, Value>,
) -> Option<Value> {
    if let Some(meta) = cache.get(actor_id) {
        return Some(meta.clone());
    }
    let meta = if let Some(local) = state.actor_by_id(actor_id).await {
        let local = local.lock().await;
        Some(json!({
            "name": local.display_name.clone().unwrap_or_else(|| local.username.clone()),
            "icon": local.avatar_url,
        }))
    } else {
        let profile = profiles.get(actor_id);
        let db_meta = state.db.get_actor_meta(actor_id).ok().flatten();
        let name = profile
            .and_then(|profile| profile.display_name.clone())
            .filter(|name| !name.trim().is_empty())
            .or_else(|| {
                db_meta
                    .as_ref()
                    .and_then(|meta| meta["name"].as_str())
                    .map(str::to_string)
            });
        let icon = profile
            .and_then(|profile| profile.avatar_url.clone())
            .filter(|icon| !icon.trim().is_empty())
            .or_else(|| {
                db_meta
                    .as_ref()
                    .and_then(|meta| meta["icon"].as_str())
                    .map(str::to_string)
            });
        if name.is_some() || icon.is_some() {
            Some(json!({ "name": name, "icon": icon }))
        } else {
            None
        }
    };
    if let Some(meta) = &meta {
        cache.insert(actor_id.to_string(), meta.clone());
    }
    meta
}

async fn remote_account_item(
    state: &Arc<AppState>,
    actor_id: &str,
    following: &std::collections::BTreeSet<String>,
    profiles: &HashMap<String, crate::db::FollowerProfile>,
    cache: &mut HashMap<String, Value>,
) -> Value {
    let handle = handle_from_actor_id(actor_id, None);
    let meta = local_actor_metadata(state, actor_id, profiles, cache).await;
    let name = meta.as_ref().and_then(|meta| meta["name"].as_str());
    let icon = meta.as_ref().and_then(|meta| meta["icon"].as_str());
    account_json(
        actor_id,
        name,
        handle,
        icon,
        false,
        following.contains(actor_id),
    )
}

/// Recherche un compte : handle/URL exact, ou nom d'utilisateur local.
pub(crate) async fn api_search(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<SearchQuery>,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    let local = state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;
    let (following, follower_ids) = {
        let actor = local.lock().await;
        (
            actor.following.clone(),
            actor.followers.keys().cloned().collect::<Vec<_>>(),
        )
    };
    let profiles = state.db.load_follower_profiles().unwrap_or_default();

    let q = query.q.trim();
    if q.is_empty() || q.chars().count() > 200 {
        return Err(AppError::bad("recherche vide ou trop longue"));
    }

    let mut items: Vec<Value> = Vec::new();
    let mut seen = HashSet::new();

    let needle = q.trim_start_matches('@').to_lowercase().replace(' ', "_");
    for actor in state.all_actors().await {
        let actor = actor.lock().await;
        let matches_username = actor.username.to_lowercase().contains(&needle);
        let matches_name = actor
            .display_name
            .as_deref()
            .map(|name| name.to_lowercase().contains(&needle.trim_start_matches('@')))
            .unwrap_or(false);
        if !matches_username && !matches_name {
            continue;
        }
        if !seen.insert(actor.id.clone()) {
            continue;
        }
        items.push(account_json(
            &actor.id,
            actor.display_name.as_deref().or(Some(actor.username.as_str())),
            actor_address(&actor.id),
            actor.avatar_url.as_deref(),
            true,
            following.contains(&actor.id),
        ));
    }

    let needle_text = q.trim().trim_start_matches('@').to_lowercase();
    let base_needle = needle_text.trim_start_matches('#').to_string();
    let indexed_messages = if q.starts_with('#') {
        state.db.search_tagged_posts(&base_needle, 200)
    } else {
        state.db.search_messages(q, 200)
    }
    .unwrap_or_default();

    // Comptes distants déjà connus : abonnements, abonnés, cache et profils
    // persistés (mentions, auteurs de messages, enrichissements).
    let mut remote_meta_cache: HashMap<String, Value> = HashMap::new();
    let mut remote_candidates: Vec<String> = following.iter().cloned().collect();
    remote_candidates.extend(follower_ids);
    for actor_id in remote_candidates {
        let handle = handle_from_actor_id(&actor_id, None);
        if !actor_id.to_lowercase().contains(&needle)
            && !handle.to_lowercase().contains(&needle)
        {
            continue;
        }
        if !seen.insert(actor_id.clone()) {
            continue;
        }
        items.push(
            remote_account_item(
                &state,
                &actor_id,
                &following,
                &profiles,
                &mut remote_meta_cache,
            )
            .await,
        );
    }

    let cached_remotes: Vec<_> = state
        .remotes
        .read()
        .await
        .values()
        .map(|cached| cached.actor.clone())
        .collect();
    for remote in cached_remotes {
        let handle = handle_from_actor_id(&remote.id, remote.username.as_deref());
        let matches = remote.id.to_lowercase().contains(&needle)
            || handle.to_lowercase().contains(&needle)
            || remote
                .name
                .as_deref()
                .map(|name| name.to_lowercase().contains(&needle_text))
                .unwrap_or(false);
        if !matches || !seen.insert(remote.id.clone()) {
            continue;
        }
        items.push(account_json(
            &remote.id,
            remote.name.as_deref(),
            handle,
            remote.icon.as_deref(),
            false,
            following.contains(&remote.id),
        ));
    }

    for known in state
        .db
        .search_known_actors(&needle_text, 50)
        .unwrap_or_default()
    {
        if !seen.insert(known.actor_id.clone()) {
            continue;
        }
        let handle = known
            .handle
            .unwrap_or_else(|| handle_from_actor_id(&known.actor_id, None));
        items.push(account_json(
            &known.actor_id,
            known.name.as_deref(),
            handle,
            known.icon.as_deref(),
            false,
            following.contains(&known.actor_id),
        ));
    }

    for message in &indexed_messages {
        let handle = handle_from_actor_id(&message.actor, None);
        let matches_author = message.actor.to_lowercase().contains(&needle)
            || handle.to_lowercase().contains(&needle)
            || message
                .name
                .as_deref()
                .map(|name| name.to_lowercase().contains(&needle_text))
                .unwrap_or(false);
        if matches_author && seen.insert(message.actor.clone()) {
            items.push(account_json(
                &message.actor,
                message.name.as_deref(),
                handle,
                message.icon.as_deref(),
                false,
                following.contains(&message.actor),
            ));
        }
    }

    let mut statuses_matches: Vec<Value> = Vec::new();
    let mut seen_status_ids: HashSet<String> = HashSet::new();
    let mut hashtags: HashMap<String, u64> = HashMap::new();
    for actor in state.all_actors().await {
        let actor = actor.lock().await;
        let meta = json!({
            "name": actor.display_name.clone().unwrap_or_else(|| actor.username.clone()),
            "icon": actor.avatar_url,
        });
        for record in &actor.outbox {
            if record.activity["type"].as_str() != Some("Create") {
                continue;
            }
            let Some(note) = record.activity.get("object").filter(|value| value.is_object()) else {
                continue;
            };
            if note["type"].as_str() != Some("Note") {
                continue;
            }
            let content = note["content"].as_str().unwrap_or("");
            let plain = html_text_lines(content).join(" ").to_lowercase();
            let mut found_tags = Vec::new();
            for word in plain.split_whitespace() {
                if let Some(tag) = word.strip_prefix('#') {
                    let tag: String = tag
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
                        .collect();
                    if !tag.is_empty() {
                        *hashtags.entry(tag.clone()).or_insert(0) += 1;
                        found_tags.push(tag);
                    }
                }
            }
            let matches_text = !needle_text.is_empty()
                && (plain.contains(&needle_text)
                    || found_tags.iter().any(|tag| tag.contains(needle_text.trim_start_matches('#'))));
            if matches_text {
                let object_id = note["id"].as_str().unwrap_or("").to_string();
                if object_id.is_empty() || seen_status_ids.insert(object_id) {
                    let mut object = note.clone();
                    object["_actor"] = meta.clone();
                    statuses_matches.push(object);
                }
            }
        }
    }
    // Recherche dans l'index global des messages (fil cache, activités et
    // objets distants), pour couvrir tout l'historique connu du serveur.
    let mut remote_actors: HashMap<String, Value> = HashMap::new();
    for message in indexed_messages {
        if !message.object_id.is_empty() && !seen_status_ids.insert(message.object_id.clone()) {
            continue;
        }
        let mut object = message.object;
        if message.name.is_some() || message.icon.is_some() {
            object["_actor"] = json!({
                "name": message.name,
                "icon": message.icon,
            });
        } else if let Some(author) = object["attributedTo"].as_str().map(str::to_string) {
            if let Some(meta) =
                local_actor_metadata(&state, &author, &profiles, &mut remote_actors).await
            {
                object["_actor"] = meta;
            }
        }
        statuses_matches.push(object);
    }
    if let Ok(counts) = state.db.hashtag_counts(&base_needle) {
        hashtags.clear();
        for (tag, count) in counts {
            hashtags.insert(tag, count);
        }
    }
    statuses_matches.sort_by(|left, right| {
        right["published"]
            .as_str()
            .unwrap_or("")
            .cmp(left["published"].as_str().unwrap_or(""))
    });
    statuses_matches.truncate(30);
    let mut hashtag_list: Vec<Value> = hashtags
        .into_iter()
        .filter(|(tag, _)| needle_text.trim_start_matches('#').is_empty() || tag.contains(needle_text.trim_start_matches('#')))
        .map(|(tag, count)| json!({ "tag": tag, "count": count }))
        .collect();
    hashtag_list.sort_by(|a, b| {
        b["count"]
            .as_u64()
            .unwrap_or(0)
            .cmp(&a["count"].as_u64().unwrap_or(0))
            .then_with(|| {
                a["tag"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["tag"].as_str().unwrap_or(""))
            })
    });
    hashtag_list.truncate(12);

    // Un même compte peut être rencontré via son URL canonique (`/users/x`)
    // et son URL publique (`/@x`) : dédupliquer par handle.
    let mut deduped = Vec::with_capacity(items.len());
    let mut seen_handles = HashSet::new();
    for item in items {
        let handle = item["handle"]
            .as_str()
            .unwrap_or("")
            .trim()
            .trim_start_matches('@')
            .trim_end_matches('/')
            .to_lowercase();
        let key = if handle.is_empty() {
            item["actor"]
                .as_str()
                .unwrap_or("")
                .trim_end_matches('/')
                .to_lowercase()
        } else {
            handle
        };
        if seen_handles.insert(key) {
            deduped.push(item);
        }
    }
    items = deduped;

    Ok(Json(json!({
        "items": items,
        "statuses": statuses_matches,
        "hashtags": hashtag_list,
    })))
}

