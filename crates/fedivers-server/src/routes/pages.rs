use super::*;

#[derive(Deserialize)]
pub(crate) struct ThreadQuery {
    pub(crate) id: String,
}

const THREAD_CACHE_TTL_SECS: i64 = 7 * 24 * 60 * 60;

/// Complète les aperçus PeerTube manquants dans les fils déjà en cache
/// (anciens fils enregistrés avant la prise en charge des vidéos PeerTube).
async fn patch_cached_peertube_previews(state: &Arc<AppState>, items: &mut [Value]) {
    for item in items.iter_mut() {
        if item.get("_preview").map(Value::is_object).unwrap_or(false) {
            continue;
        }
        let Some(content) = item.get("content").and_then(Value::as_str).map(str::to_string) else {
            continue;
        };
        let mut links = content_hrefs(&content);
        if let Some(attachments) = item.get("attachment").and_then(Value::as_array) {
            for attachment in attachments {
                if let Some(href) = attachment.get("href").and_then(Value::as_str) {
                    links.push(href.to_string());
                }
            }
        }
        if links
            .iter()
            .any(|link| peertube_embed_url(link).is_some())
        {
            enrich_preview(state, item).await;
        }
    }
}

pub(crate) async fn cached_thread_items(
    state: &Arc<AppState>,
    focus_id: &str,
) -> anyhow::Result<Vec<Value>> {
    if let Ok(Some(mut items)) = state
        .db
        .get_fresh_thread_containing(focus_id, THREAD_CACHE_TTL_SECS)
    {
        patch_cached_peertube_previews(state, &mut items).await;
        return Ok(items);
    }
    let mut items = federation::fetch_thread(state, focus_id).await?;
    let mut actors: HashMap<String, Value> = HashMap::new();
    for item in &mut items {
        enrich_object(state, item, &mut actors).await;
    }
    if let Err(error) = state.db.upsert_thread(focus_id, &items) {
        tracing::debug!(%focus_id, %error, "cache du fil non persisté");
    }
    Ok(items)
}

/// Renvoie le fil complet autour d'un objet ActivityPub : ancêtres, objet
/// demandé et réponses descendantes.
pub(crate) fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub(crate) fn note_matches_tag(content: &str, needle: &str) -> bool {
    let plain = html_text_lines(content).join(" ").to_lowercase();
    plain.split_whitespace().any(|word| {
        let Some(tag) = word.strip_prefix('#') else {
            return false;
        };
        let tag: String = tag
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        tag == needle
    })
}

const LOCAL_PAGE_CSS: &str = r#"
:root { color-scheme: light dark; }
* { box-sizing: border-box; }
body {
  margin: 0; min-height: 100vh; background: #f6f3ee; color: #1f1b16;
  font: 16px/1.55 system-ui, -apple-system, "Segoe UI", sans-serif;
}
.site-bar {
  max-width: 44rem; margin: 0 auto; padding: 1rem;
  display: flex; align-items: center; justify-content: space-between; gap: 1rem;
}
.brand {
  color: #1f1b16; font-size: 1.35rem; font-weight: 800;
  letter-spacing: -.02em; text-decoration: none;
}
.app-cta {
  display: inline-flex; align-items: center; padding: .45rem .85rem;
  border-radius: 999px; background: #8a4b1f; color: #fff !important;
  font-size: .85rem; font-weight: 600; text-decoration: none;
}
main { max-width: 44rem; margin: 0 auto; padding: .5rem 1rem 4rem; }
.hero {
  display: flex; align-items: center; gap: .9rem; margin-bottom: 1rem;
  padding: 1.2rem 1.3rem; border: 1px solid #e4dbcf; border-radius: 18px;
  background: linear-gradient(135deg, #fffdf9, #f4e7d8);
  box-shadow: 0 12px 32px rgb(60 40 20 / 6%);
}
.hero-icon {
  display: grid; place-items: center; flex: none; width: 3.2rem; height: 3.2rem;
  border-radius: 14px; background: #8a4b1f; color: #fff;
  font-size: 1.8rem; font-weight: 800;
}
h1 { margin: 0 0 .15rem; font-size: 1.5rem; overflow-wrap: anywhere; }
.sub { margin: 0; color: #7a6a58; font-size: .9rem; }
.actions { margin: 0 0 1rem; }
.empty {
  padding: 1.4rem; border: 1px dashed #d8ccbc; border-radius: 16px;
  background: #fffdf9; color: #7a6a58; text-align: center;
}
.post {
  margin-bottom: .9rem; padding: 1rem 1.1rem;
  background: #fffdf9; border: 1px solid #e4dbcf; border-radius: 16px;
  box-shadow: 0 10px 30px rgb(60 40 20 / 5%);
}
.post-head { display: flex; align-items: center; gap: .65rem; margin-bottom: .55rem; }
.avatar {
  display: grid; place-items: center; flex: none; width: 2.2rem; height: 2.2rem;
  border-radius: 50%; background: #e8ded2; color: #8a4b1f;
  font-weight: 700; object-fit: cover; overflow: hidden;
}
.who { display: flex; flex-direction: column; flex: 1; min-width: 0; }
.author {
  color: #1f1b16; font-weight: 700; text-decoration: none; overflow-wrap: anywhere;
}
.author:hover { text-decoration: underline; }
.handle { color: #7a6a58; font-size: .82rem; overflow-wrap: anywhere; }
.post-head time { color: #7b6a58; font-size: .8rem; white-space: nowrap; }
.content { overflow-wrap: anywhere; line-height: 1.55; }
.content a { color: #8a4b1f; text-decoration: underline; text-underline-offset: 2px; }
.content a.tag {
  display: inline-block; padding: .02rem .35rem; border-radius: 999px;
  background: #f3e7da; font-weight: 600; text-decoration: none;
}
@media (prefers-color-scheme: dark) {
  body { background: #12100e; color: #f0e9df; }
  .brand, .author { color: #f0e9df; }
  .hero, .post, .empty { background: #1c1916; border-color: #3a332c; }
  .hero { background: linear-gradient(135deg, #1c1916, #2a221b); }
  .hero-icon, .app-cta { background: #a8582a; }
  .sub, .handle, .post-head time, .empty { color: #c9b8a4; }
  .avatar { background: #332a23; color: #e2a36e; }
  .content a { color: #e2a36e; }
  .content a.tag { background: #332820; }
}
"#;

pub(crate) fn local_page_shell(title: &str, body: &str) -> String {
    format!(
        r#"<!doctype html><html lang="fr"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>{title}</title><style>{LOCAL_PAGE_CSS}</style></head><body><header class="site-bar"><a class="brand" href="/">fedivers</a><a class="app-cta" href="/">Ouvrir l’application</a></header><main>{body}</main></body></html>"#
    )
}

fn format_relative_time(published: &str) -> String {
    let Ok(date) = chrono::DateTime::parse_from_rfc3339(published) else {
        return published.to_string();
    };
    let now = Utc::now();
    let seconds = (now - date.with_timezone(&Utc)).num_seconds().max(0);
    if seconds < 60 {
        "à l’instant".to_string()
    } else if seconds < 3600 {
        format!("il y a {} min", seconds / 60)
    } else if seconds < 86_400 {
        format!("il y a {} h", seconds / 3600)
    } else if seconds < 604_800 {
        format!("il y a {} j", seconds / 86_400)
    } else {
        date.format("%d/%m/%Y").to_string()
    }
}

fn render_word_html(word: &str) -> String {
    // URL (http/https/www), en retirant la ponctuation finale éventuelle.
    let url_candidate = word.starts_with("http://")
        || word.starts_with("https://")
        || word.starts_with("www.");
    if url_candidate {
        let trimmed = word.trim_end_matches(|c: char| matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')' | '»'));
        if !trimmed.is_empty() {
            let trailing = &word[trimmed.len()..];
            let href = if trimmed.starts_with("www.") {
                format!("https://{trimmed}")
            } else {
                trimmed.to_string()
            };
            return format!(
                "<a href=\"{}\" target=\"_blank\" rel=\"noreferrer noopener\">{}</a>{}",
                escape_html(&href),
                escape_html(trimmed),
                escape_html(trailing)
            );
        }
    }
    if let Some(rest) = word.strip_prefix('#') {
        let tag: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        if !tag.is_empty() {
            let trailing = &rest[tag.len()..];
            let encoded: String = url::form_urlencoded::byte_serialize(tag.as_bytes()).collect();
            return format!(
                "<a class=\"tag\" href=\"/tags/{}\">#{}</a>{}",
                encoded,
                escape_html(&tag),
                escape_html(trailing)
            );
        }
    }
    escape_html(word)
}

fn render_content_html(content: &str) -> String {
    html_text_lines(content)
        .into_iter()
        .map(|line| {
            line.split(' ')
                .map(render_word_html)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("<br>")
}

pub(crate) fn render_note_html(
    actor: &str,
    name: Option<&str>,
    icon: Option<&str>,
    content: &str,
    published: &str,
    base_url: &str,
) -> String {
    let handle = handle_from_actor_id(actor, None);
    let display = name
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| handle.clone());
    let profile = actor.to_string();
    let initial = display
        .trim_start_matches('@')
        .chars()
        .next()
        .unwrap_or('?')
        .to_uppercase()
        .to_string();
    let avatar = match icon.filter(|url| url.starts_with("http://") || url.starts_with("https://")) {
        Some(url) => format!(
            "<img class=\"avatar\" src=\"{}\" alt=\"\" loading=\"lazy\" referrerpolicy=\"no-referrer\">",
            escape_html(url)
        ),
        None => format!(
            "<span class=\"avatar\">{}</span>",
            escape_html(&initial)
        ),
    };
    let text = render_content_html(content);
    let relative = escape_html(&format_relative_time(published));
    let time = escape_html(published);
    let _ = base_url;
    format!(
        "<article class=\"post\"><header class=\"post-head\">{avatar}<div class=\"who\"><a class=\"author\" href=\"{profile}\">{display}</a><span class=\"handle\">{handle}</span></div><time datetime=\"{time}\" title=\"{time}\">{relative}</time></header><div class=\"content\">{text}</div></article>",
        avatar = avatar,
        profile = escape_html(&profile),
        display = escape_html(&display),
        handle = escape_html(&handle),
        time = time,
        relative = relative,
        text = text,
    )
}

pub(crate) struct TaggedPost {
    pub(crate) id: String,
    pub(crate) actor: String,
    pub(crate) name: Option<String>,
    pub(crate) icon: Option<String>,
    pub(crate) content: String,
    pub(crate) published: String,
}

pub(crate) async fn collect_tagged_posts(state: &Arc<AppState>, needle: &str) -> Vec<TaggedPost> {
    let mut posts: Vec<TaggedPost> = Vec::new();
    let mut seen = HashSet::new();
    for message in state.db.posts_for_tag(needle, 500).unwrap_or_default() {
        if !seen.insert(message.object_id.clone()) {
            continue;
        }
        posts.push(TaggedPost {
            id: message.object_id,
            actor: message.actor,
            name: message.name,
            icon: message.icon,
            content: message.content,
            published: message.published,
        });
    }
    for handle in state.all_actors().await {
        let actor = handle.lock().await;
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
            if !note_matches_tag(content, needle) {
                continue;
            }
            let Some(id) = note["id"].as_str().map(str::to_string) else {
                continue;
            };
            if !seen.insert(id.clone()) {
                continue;
            }
            posts.push(TaggedPost {
                id,
                actor: actor.id.clone(),
                name: actor
                    .display_name
                    .clone()
                    .or_else(|| Some(actor.username.clone())),
                icon: actor.avatar_url.clone(),
                content: content.to_string(),
                published: note["published"].as_str().unwrap_or("").to_string(),
            });
        }
    }
    posts.sort_by(|left, right| right.published.cmp(&left.published));
    posts.truncate(100);
    posts
}

pub(crate) async fn tags_page(
    State(state): State<Arc<AppState>>,
    Path(tag): Path<String>,
) -> Response {
    let raw = tag.trim().trim_start_matches('#');
    let display: String = raw
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if display.is_empty() {
        return AppError::bad("hashtag invalide").into_response();
    }
    let needle = display.to_lowercase();
    let posts = collect_tagged_posts(&state, &needle).await;
    let base = state.config.base_url.trim_end_matches('/');
    let encoded: String = url::form_urlencoded::byte_serialize(display.as_bytes()).collect();
    let count = posts.len();
    let count_label = if count == 0 {
        "Aucune publication avec ce hashtag".to_string()
    } else if count == 1 {
        "1 publication sur ce serveur".to_string()
    } else {
        format!("{count} publications sur ce serveur")
    };
    let mut body = format!(
        "<section class=\"hero\"><div class=\"hero-icon\">#</div><div><h1>#{display}</h1><p class=\"sub\">{count_label}</p></div></section>",
        display = escape_html(&display),
        count_label = escape_html(&count_label),
    );
    body.push_str(&format!(
        "<p class=\"actions\"><a class=\"app-cta\" href=\"/?hashtag={}\">Voir ce hashtag dans l’application</a></p>",
        escape_html(&encoded)
    ));
    if posts.is_empty() {
        body.push_str(
            "<div class=\"empty\">Personne n’a encore publié avec ce hashtag.</div>",
        );
    }
    for post in posts {
        let _ = post.id;
        body.push_str(&render_note_html(
            &post.actor,
            post.name.as_deref(),
            post.icon.as_deref(),
            &post.content,
            &post.published,
            base,
        ));
    }
    let html = local_page_shell(&format!("#{} — fedivers", escape_html(&display)), &body);
    (
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        html,
    )
        .into_response()
}

pub(crate) async fn discussion_page(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ThreadQuery>,
) -> Response {
    if query.id.trim().is_empty() {
        return AppError::bad("identifiant d'objet absent").into_response();
    }
    let items = match cached_thread_items(&state, &query.id).await {
        Ok(items) => items,
        Err(error) => {
            return AppError::bad(format!("discussion indisponible : {error}")).into_response();
        }
    };
    let base = state.config.base_url.trim_end_matches('/');
    let mut body = String::from(
        "<h1>Discussion</h1><p class=\"sub\">Messages de cette discussion sur ce serveur</p>",
    );
    for item in &items {
        let id = item["id"].as_str().unwrap_or("");
        let actor = item["attributedTo"].as_str().unwrap_or("");
        let name = item
            .get("_actor")
            .and_then(|meta| meta["name"].as_str());
        let content = item["content"].as_str().unwrap_or("");
        let published = item["published"].as_str().unwrap_or("");
        if id.is_empty() {
            continue;
        }
        let icon = item
            .get("_actor")
            .and_then(|meta| meta["icon"].as_str());
        body.push_str(&render_note_html(actor, name, icon, content, published, base));
    }
    let html = local_page_shell("Discussion — fedivers", &body);
    (
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        html,
    )
        .into_response()
}

pub(crate) async fn api_thread(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<ThreadQuery>,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    let local = state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;
    let local_id = local.lock().await.id.clone();

    if query.id.trim().is_empty() {
        return Err(AppError::bad("identifiant d'objet absent"));
    }

    let mut items = cached_thread_items(&state, &query.id)
        .await
        .map_err(|error| AppError::bad(format!("fil indisponible : {error}")))?;
    annotate_local_state(&state, &local_id, &mut items).await;

    Ok(Json(json!({
        "items": items,
        "focus": query.id,
    })))
}

/// Version progressive du fil : renvoie immédiatement les éléments déjà
/// disponibles et lance la récupération complète en arrière-plan si besoin.
/// Le client recharge jusqu'à `complete = true`.
pub(crate) async fn api_thread_progress(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<ThreadQuery>,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    let local = state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;
    let local_id = local.lock().await.id.clone();
    if query.id.trim().is_empty() {
        return Err(AppError::bad("identifiant d'objet absent"));
    }

    if let Ok(Some(mut items)) = state
        .db
        .get_fresh_thread_containing(&query.id, THREAD_CACHE_TTL_SECS)
    {
        patch_cached_peertube_previews(&state, &mut items).await;
        annotate_local_state(&state, &local_id, &mut items).await;
        return Ok(Json(json!({
            "items": items,
            "focus": query.id,
            "complete": true,
            "error": Value::Null,
        })));
    }

    let (progress, started) = {
        let mut map = state.thread_progress.write().await;
        if let Some(existing) = map.get(&query.id).cloned() {
            (existing, false)
        } else {
            let progress = Arc::new(tokio::sync::RwLock::new(crate::store::ThreadProgress {
                items: Vec::new(),
                complete: false,
                error: None,
                started: Instant::now(),
            }));
            map.insert(query.id.clone(), progress.clone());
            (progress, true)
        }
    };

    if started {
        let state_task = state.clone();
        let focus_id = query.id.clone();
        let progress_task = progress.clone();
        tokio::spawn(async move {
            match federation::fetch_thread_with_progress(
                &state_task,
                &focus_id,
                Some(progress_task.clone()),
            )
            .await
            {
                Ok(items) => {
                    if let Err(error) = state_task.db.upsert_thread(&focus_id, &items) {
                        tracing::debug!(%focus_id, %error, "cache du fil non persisté");
                    }
                    let mut guard = progress_task.write().await;
                    guard.items = items;
                    guard.complete = true;
                    guard.error = None;
                }
                Err(error) => {
                    let mut guard = progress_task.write().await;
                    guard.complete = true;
                    guard.error = Some(error.to_string());
                }
            }
        });
    }

    let (mut items, complete, error) = {
        let guard = progress.read().await;
        (guard.items.clone(), guard.complete, guard.error.clone())
    };
    annotate_local_state(&state, &local_id, &mut items).await;
    Ok(Json(json!({
        "items": items,
        "focus": query.id,
        "complete": complete,
        "error": error,
    })))
}

/// Fil public d'un objet local (utilisé par la page de profil HTML).
/// Seuls les objets locaux sont acceptés ; les ancêtres distants sont
/// récupérés par le serveur avec ses protections SSRF habituelles.
pub(crate) async fn api_public_thread(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ThreadQuery>,
) -> ApiResult<Json<Value>> {
    let prefix = format!("{}/objects/", state.config.base_url);
    if !query.id.starts_with(&prefix) {
        return Err(AppError::bad("identifiant local requis"));
    }
    let items = cached_thread_items(&state, &query.id)
        .await
        .map_err(|error| AppError::bad(format!("fil indisponible : {error}")))?;

    let mut related: Option<String> = None;
    let mut messages = Vec::new();
    for item in items {
        let Some(id) = item["id"].as_str() else {
            continue;
        };
        if id == query.id {
            continue;
        }
        if id.starts_with(&prefix) {
            if related.is_none() {
                related = Some(id.to_string());
            }
            continue;
        }
        if let Ok(Some(mapped)) = state.db.get_legacy_object(id) {
            if mapped != query.id && related.is_none() {
                related = Some(mapped);
            }
            continue;
        }
        if let Some(parent) = item["inReplyTo"].as_str() {
            if parent.starts_with(&prefix) {
                if parent != query.id && related.is_none() {
                    related = Some(parent.to_string());
                }
            } else if let Ok(Some(mapped)) = state.db.get_legacy_object(parent) {
                if mapped != query.id && related.is_none() {
                    related = Some(mapped);
                }
            }
        }
        messages.push(item);
    }
    Ok(Json(json!({
        "related": related,
        "messages": messages,
    })))
}

#[derive(Deserialize)]
pub(crate) struct FollowersQuery {
    #[serde(default)]
    pub(crate) username: Option<String>,
    #[serde(default)]
    pub(crate) actor: Option<String>,
}

/// Liste des abonnés d'un acteur local, avec les profils distants mis en cache
/// dans SQLite (nom, handle, avatar) pour éviter de dépendre des serveurs
/// distants à chaque affichage.
pub(crate) async fn api_public_followers(
    State(state): State<Arc<AppState>>,
    Query(query): Query<FollowersQuery>,
) -> ApiResult<Json<Value>> {
    public_account_list(state, query, false).await
}

pub(crate) async fn api_public_following(
    State(state): State<Arc<AppState>>,
    Query(query): Query<FollowersQuery>,
) -> ApiResult<Json<Value>> {
    public_account_list(state, query, true).await
}

pub(crate) async fn public_account_list(
    state: Arc<AppState>,
    query: FollowersQuery,
    following: bool,
) -> ApiResult<Json<Value>> {
    let local_actor = if let Some(username) = query.username.as_deref() {
        state.actor_by_name(username).await
    } else if let Some(actor) = query.actor.as_deref() {
        state.actor_by_id(actor).await
    } else {
        None
    };
    let mut remote_limit = usize::MAX;
    let ids: Vec<String> = if let Some(actor) = local_actor {
        let handle = actor.lock().await;
        if following {
            handle.following.iter().cloned().collect()
        } else {
            handle.followers.keys().cloned().collect()
        }
    } else {
        let target = query
            .actor
            .as_deref()
            .or(query.username.as_deref())
            .ok_or_else(|| AppError::bad("acteur absent"))?;
        let remote = federation::resolve_actor(&state, target)
            .await
            .map_err(|error| AppError::bad(format!("acteur distant indisponible : {error}")))?;
        let collection = if following {
            remote.following
        } else {
            remote.followers
        };
        let Some(collection) = collection else {
            return Ok(Json(json!({ "items": [], "totalItems": 0 })));
        };
        match federation::fetch_account_collection(&state, &collection, 5).await {
            Ok((_total, ids)) => {
                remote_limit = 80;
                ids
            }
            Err(_) => Vec::new(),
        }
    };
    let mut profiles = state.db.load_follower_profiles().unwrap_or_default();

    let missing: Vec<String> = ids
        .iter()
        .take(remote_limit)
        .filter(|id| !profiles.contains_key(*id))
        .cloned()
        .collect();
    if !missing.is_empty() {
        let semaphore = Arc::new(tokio::sync::Semaphore::new(12));
        let mut tasks = tokio::task::JoinSet::new();
        for id in missing {
            let state = state.clone();
            let semaphore = semaphore.clone();
            tasks.spawn(async move {
                let Ok(_permit) = semaphore.acquire_owned().await else {
                    return None;
                };
                match tokio::time::timeout(
                    std::time::Duration::from_secs(4),
                    federation::fetch_remote_actor(&state, &id),
                )
                .await
                {
                    Ok(Ok(remote)) => Some((id, remote)),
                    _ => None,
                }
            });
        }
        while let Some(result) = tasks.join_next().await {
            let Ok(Some((id, remote))) = result else {
                continue;
            };
            let handle = handle_from_actor_id(&id, remote.username.as_deref());
            if let Err(error) = state.db.upsert_follower_profile(
                &id,
                Some(&handle),
                remote.name.as_deref(),
                remote.icon.as_deref(),
            ) {
                tracing::warn!(%id, %error, "persistance du profil distant impossible");
            } else {
                profiles.insert(
                    id.clone(),
                    crate::db::FollowerProfile {
                        handle: Some(handle),
                        display_name: remote.name,
                        avatar_url: remote.icon,
                        last_activity_at: None,
                    },
                );
            }
        }
    }

    let mut items: Vec<Value> = ids
        .into_iter()
        .map(|id| {
            let profile = profiles.get(&id);
            let handle = profile
                .and_then(|p| p.handle.clone())
                .unwrap_or_else(|| handle_from_actor_id(&id, None));
            json!({
                "actor": id,
                "handle": handle,
                "name": profile.and_then(|p| p.display_name.clone()),
                "avatar": profile.and_then(|p| p.avatar_url.clone()),
                "last_activity": profile.and_then(|p| p.last_activity_at.clone()),
            })
        })
        .collect();
    items.sort_by(|a, b| {
        let activity_a = a["last_activity"].as_str().unwrap_or("");
        let activity_b = b["last_activity"].as_str().unwrap_or("");
        activity_b
            .cmp(activity_a)
            .then_with(|| {
                a["handle"]
                    .as_str()
                    .unwrap_or("")
                    .to_lowercase()
                    .cmp(&b["handle"].as_str().unwrap_or("").to_lowercase())
            })
    });
    Ok(Json(json!({
        "items": items,
        "totalItems": items.len(),
    })))
}

/// Lit les balises Open Graph / Twitter Card d'une URL et met le résultat
/// en cache dans SQLite. Les échecs sont aussi mis en cache (`null`) pour
/// éviter de relancer une requête distante à chaque affichage.
pub(crate) async fn api_public_preview(
    State(state): State<Arc<AppState>>,
    Query(query): Query<PreviewQuery>,
) -> ApiResult<Json<Value>> {
    if query.url.len() > 2048
        || !(query.url.starts_with("http://") || query.url.starts_with("https://"))
    {
        return Err(AppError::bad("URL invalide"));
    }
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
        } else {
            preview = content_card_preview(&Value::Null, &query.url);
        }
    }
    let preview = preview.unwrap_or(Value::Null);
    if let Err(error) = state.db.upsert_link_preview(&query.url, &preview) {
        tracing::warn!(url = %query.url, %error, "persistance de l'aperçu impossible");
    }
    Ok(Json(json!({ "preview": preview })))
}
