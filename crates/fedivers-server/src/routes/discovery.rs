use super::*;

// ---------------------------------------------------------------------------
// Bien-être / découverte
// ---------------------------------------------------------------------------

pub(crate) async fn health() -> &'static str {
    "ok"
}

#[derive(Deserialize)]
pub(crate) struct WebfingerQuery {
    pub(crate) resource: String,
}

pub(crate) async fn webfinger(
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

pub(crate) async fn nodeinfo_links(State(state): State<Arc<AppState>>) -> Response {
    jrd_json(json!({
        "links": [{
            "rel": "http://nodeinfo.diaspora.software/ns/schema/2.1",
            "href": format!("{}/nodeinfo/2.1", state.config.base_url),
        }]
    }))
}

pub(crate) async fn nodeinfo(State(state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    let users = state.actors.read().await.len();
    let mut posts = 0usize;
    for actor in state.all_actors().await {
        posts += actor.lock().await.outbox.len();
    }

    Ok(Json(json!({
        "version": "2.1",
        "software": {
            "name": "fedivers",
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

pub(crate) async fn actor_document(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> ApiResult<Response> {
    let actor = actor_or_404(&state, &name).await?;
    let json = actor.lock().await.to_actor_json(&state.config.base_url);
    Ok(ap_json(json))
}

pub(crate) async fn outbox(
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

pub(crate) async fn followers(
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

pub(crate) async fn following(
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

pub(crate) async fn object_document(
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

pub(crate) async fn activity_document(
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

