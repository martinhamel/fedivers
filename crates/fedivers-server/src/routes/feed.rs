use super::*;

pub(crate) async fn api_inbox(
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

pub(crate) async fn api_outbox(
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

pub(crate) fn feed_response(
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

pub(crate) async fn actor_metadata(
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
    } else if let Ok(Some(cached)) = state.db.get_actor_meta(author) {
        cached
    } else if let Ok(remote) = federation::resolve_actor(state, author).await {
        let meta = json!({ "name": remote.name, "icon": remote.icon });
        if let Err(error) = state.db.upsert_actor_meta(author, &meta) {
            tracing::debug!(%author, %error, "métadonnées d'acteur non persistées");
        }
        meta
    } else {
        return None;
    };
    cache.insert(author.to_string(), meta.clone());
    Some(meta)
}

pub(crate) fn strip_quote_inline(html: &str) -> String {
    const OPEN: &str = "<p class=\"quote-inline\">";
    if let Some(start) = html.find(OPEN) {
        if let Some(end) = html[start..].find("</p>") {
            return format!("{}{}", &html[..start], &html[start + end + 4..]);
        }
    }
    html.to_string()
}

pub(crate) fn meta_attribute(tag: &str, name: &str) -> Option<String> {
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

pub(crate) fn meta_tag(html: &str, property: &str) -> Option<String> {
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

pub(crate) fn html_unescape(value: &str) -> String {
    value
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

pub(crate) fn is_actor_profile_url(link: &str) -> bool {
    let Ok(url) = url::Url::parse(link) else {
        return false;
    };
    let segments: Vec<&str> = url
        .path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    (segments.len() == 2
        && matches!(segments[0], "users" | "profile" | "u" | "user" | "accounts"))
        || (segments.len() == 3
            && matches!(segments[0], "ap" | "activitypub")
            && matches!(segments[1], "users" | "actors" | "accounts" | "profile"))
        || (segments.len() == 1
            && (segments[0].starts_with('@') || segments[0].starts_with('~')))
}

pub(crate) fn is_hashtag_url(link: &str) -> bool {
    let Ok(url) = url::Url::parse(link) else {
        return false;
    };
    let segments: Vec<&str> = url
        .path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    segments.len() == 2
        && matches!(segments[0], "tags" | "tag" | "hashtags" | "hashtag")
}

pub(crate) fn extract_href(content: &str) -> Option<String> {
    let position = content.find("href=\"")?;
    let rest = &content[position + 6..];
    let end = rest.find('"')?;
    let href = &rest[..end];
    (href.starts_with("http://") || href.starts_with("https://")).then(|| href.to_string())
}

pub(crate) fn first_url_in_html(content: &str) -> Option<String> {
    let text = html_text_lines(content).join(" ");
    let mut best: Option<(usize, String)> = None;
    for scheme in ["https://", "http://"] {
        if let Some(position) = text.find(scheme) {
            let rest = &text[position..];
            let end = rest
                .find(|c: char| c.is_whitespace() || matches!(c, ')' | '>' | '"' | '<' | ']'))
                .unwrap_or(rest.len());
            let candidate = rest[..end]
                .trim_end_matches(|c: char| matches!(c, '.' | ',' | ';' | '!' | '?'));
            if url::Url::parse(candidate).is_ok()
                && best
                    .as_ref()
                    .map(|(best_position, _)| position < *best_position)
                    .unwrap_or(true)
            {
                best = Some((position, candidate.to_string()));
            }
        }
    }
    best.map(|(_, url)| url)
}

pub(crate) fn has_media(object: &Value) -> bool {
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

pub(crate) fn youtube_video_id(url: &url::Url) -> Option<String> {
    let host = url.host_str()?.to_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let mut segments = url.path_segments()?;
    let first = segments.next().unwrap_or("");
    let candidate = if host == "youtu.be" {
        first.to_string()
    } else if host == "youtube.com"
        || host == "m.youtube.com"
        || host == "music.youtube.com"
        || host == "youtube-nocookie.com"
    {
        match first {
            "watch" => url
                .query_pairs()
                .find(|(key, _)| key == "v")
                .map(|(_, value)| value.to_string())
                .unwrap_or_default(),
            "shorts" | "embed" | "live" | "v" => {
                segments.next().unwrap_or("").to_string()
            }
            _ => String::new(),
        }
    } else {
        return None;
    };
    let valid = (6..=20).contains(&candidate.len())
        && candidate
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    valid.then_some(candidate)
}

pub(crate) fn peertube_video_id(url: &url::Url) -> Option<String> {
    let segments: Vec<&str> = url
        .path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    let candidate = match segments.as_slice() {
        ["w", id] | ["videos", "watch", id] | ["videos", "embed", id] => *id,
        _ => return None,
    };
    let valid = (6..=64).contains(&candidate.len())
        && candidate
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    valid.then(|| candidate.to_string())
}

fn peertube_origin(url: &url::Url) -> Option<String> {
    let host = url.host_str()?;
    match url.port() {
        Some(port) => Some(format!("{}://{}:{}", url.scheme(), host, port)),
        None => Some(format!("{}://{}", url.scheme(), host)),
    }
}

pub(crate) fn peertube_embed_url(link: &str) -> Option<String> {
    let url = url::Url::parse(link).ok()?;
    if url.scheme() != "https" && url.scheme() != "http" {
        return None;
    }
    let id = peertube_video_id(&url)?;
    let origin = peertube_origin(&url)?;
    Some(format!("{origin}/videos/embed/{id}"))
}

pub(crate) async fn fetch_peertube_preview(
    state: &AppState,
    link: &str,
    url: &url::Url,
    video_id: &str,
) -> Option<Value> {
    let origin = peertube_origin(url)?;
    if federation::check_url(state, url).await.is_err() {
        return None;
    }
    let embed = format!("{origin}/videos/embed/{video_id}");
    let site_name = url
        .host_str()
        .map(|host| host.trim_start_matches("www.").to_string())
        .unwrap_or_else(|| "PeerTube".to_string());
    let mut metadata = None;
    let mut endpoint = url::Url::parse(&format!("{origin}/services/oembed")).ok()?;
    endpoint
        .query_pairs_mut()
        .append_pair("url", link)
        .append_pair("format", "json");
    if federation::check_url(state, &endpoint).await.is_ok() {
        let fetch = async {
            let response = state
                .http
                .get(endpoint)
                .header(reqwest::header::ACCEPT, "application/json")
                .send()
                .await
                .ok()?;
            if !response.status().is_success() {
                return None;
            }
            let bytes = response.bytes().await.ok()?;
            let value: Value = serde_json::from_slice(&bytes).ok()?;
            let title = value["title"]
                .as_str()
                .map(str::trim)
                .filter(|title| !title.is_empty())
                .map(str::to_string);
            let author = value["author_name"]
                .as_str()
                .map(str::trim)
                .filter(|author| !author.is_empty())
                .map(str::to_string);
            let image = value["thumbnail_url"]
                .as_str()
                .filter(|image| image.starts_with("http://") || image.starts_with("https://"))
                .map(str::to_string);
            Some((title, author, image))
        };
        metadata = tokio::time::timeout(Duration::from_secs(3), fetch)
            .await
            .ok()
            .flatten();
    }
    let (title, author, image) = metadata.unwrap_or((None, None, None));
    Some(json!({
        "url": link,
        "site": "PeerTube".to_string() + " · " + &site_name,
        "title": title,
        "description": author.map(|name| format!("Vidéo de {name}")),
        "image": image,
        "video_id": video_id,
        "embed": embed,
    }))
}

pub(crate) async fn fetch_youtube_preview(state: &AppState, link: &str, video_id: &str) -> Value {
    let title = async {
        let mut endpoint = url::Url::parse("https://www.youtube.com/oembed").ok()?;
        endpoint
            .query_pairs_mut()
            .append_pair("url", link)
            .append_pair("format", "json");
        let response = state
            .http
            .get(endpoint)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        let bytes = response.bytes().await.ok()?;
        let value: Value = serde_json::from_slice(&bytes).ok()?;
        Some((
            value["title"].as_str().map(str::to_string),
            value["author_name"].as_str().map(str::to_string),
        ))
    };
    let (title, author) = tokio::time::timeout(Duration::from_secs(3), title)
        .await
        .ok()
        .flatten()
        .unwrap_or((None, None));
    json!({
        "url": link,
        "site": "YouTube",
        "title": title,
        "description": author.map(|name| format!("Vidéo de {name}")),
        "image": format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg"),
        "video_id": video_id,
        "embed": format!("https://www.youtube-nocookie.com/embed/{video_id}"),
    })
}

pub(crate) async fn fetch_preview(state: &AppState, link: &str) -> Option<Value> {
    let url = url::Url::parse(link).ok()?;
    if let Some(video_id) = youtube_video_id(&url) {
        return Some(fetch_youtube_preview(state, link, &video_id).await);
    }
    if let Some(video_id) = peertube_video_id(&url) {
        return fetch_peertube_preview(state, link, &url, &video_id).await;
    }
    federation::check_url(state, &url).await.ok()?;
    let request = state
        .http
        .get(url.clone())
        .header(reqwest::header::ACCEPT, "text/html,application/xhtml+xml");
    let response = tokio::time::timeout(Duration::from_secs(2), request.send())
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
    let bytes = tokio::time::timeout(Duration::from_secs(2), response.bytes())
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
            let value = html_unescape(value.trim());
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

/// Récupère la carte de lien déjà calculée par l'instance Mastodon d'origine
/// quand le site cible bloque le serveur (pare-feu / défi JavaScript).
pub(crate) async fn mastodon_card_preview(state: &AppState, object: &Value, link: &str) -> Option<Value> {
    let status_url = match object.get("url") {
        Some(Value::String(url)) => Some(url.clone()),
        Some(Value::Array(items)) => items.iter().find_map(|item| {
            item.as_str().map(str::to_string).or_else(|| {
                item.get("href")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
        }),
        _ => None,
    }
    .or_else(|| object.get("id").and_then(Value::as_str).map(str::to_string))?;
    let parsed = url::Url::parse(&status_url).ok()?;
    let status_id = parsed.path_segments()?.next_back()?.to_string();
    if status_id.is_empty() || !status_id.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let host = parsed.host_str()?;
    let origin = match parsed.port() {
        Some(port) => format!("{}://{}:{}", parsed.scheme(), host, port),
        None => format!("{}://{}", parsed.scheme(), host),
    };
    let api = url::Url::parse(&format!("{origin}/api/v1/statuses/{status_id}")).ok()?;
    federation::check_url(state, &api).await.ok()?;
    let request = state
        .http
        .get(api)
        .header(reqwest::header::ACCEPT, "application/json");
    let response = tokio::time::timeout(Duration::from_secs(3), request.send())
        .await
        .ok()?
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let bytes = tokio::time::timeout(Duration::from_secs(3), response.bytes())
        .await
        .ok()?
        .ok()?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    let card = value.get("card")?.as_object()?;
    let title = card
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let description = card
        .get("description")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let image = card
        .get("image")
        .and_then(Value::as_str)
        .filter(|value| value.starts_with("http://") || value.starts_with("https://"));
    let site = card
        .get("provider_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| parsed.host_str().map(str::to_string));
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

pub(crate) fn html_text_lines(html: &str) -> Vec<String> {
    let prepared = html
        .replace("\r", "")
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("</p>", "\n")
        .replace("</div>", "\n")
        .replace("</li>", "\n");
    let mut text = String::new();
    let mut in_tag = false;
    for ch in prepared.chars() {
        if ch == '<' {
            in_tag = true;
        } else if ch == '>' {
            in_tag = false;
        } else if !in_tag {
            text.push(ch);
        }
    }
    text.lines()
        .map(|line| html_unescape(line.trim()))
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect()
}

/// Dernier recours : construit une carte à partir du texte du message et
/// d'une capture du site, quand ni le site ni l'instance d'origine ne
/// fournissent de métadonnées Open Graph.
pub(crate) fn content_card_preview(object: &Value, link: &str) -> Option<Value> {
    let parsed = url::Url::parse(link).ok()?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return None;
    }
    let host = parsed
        .host_str()?
        .trim_start_matches("www.")
        .to_string();
    let lines = object
        .get("content")
        .and_then(Value::as_str)
        .map(html_text_lines)
        .unwrap_or_default();
    let title = lines
        .first()
        .cloned()
        .unwrap_or_else(|| host.clone());
    let title: String = title.chars().take(160).collect();
    let description = (lines.len() > 1).then(|| {
        lines[1..]
            .join(" ")
            .chars()
            .take(300)
            .collect::<String>()
    });
    let image = format!("https://image.thum.io/get/width/600/crop/340/{link}");
    Some(json!({
        "url": link,
        "site": host,
        "title": title,
        "description": description,
        "image": image,
    }))
}

fn normalize_preview_image(preview: &mut Value) -> bool {
    let Some(image) = preview
        .get("image")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return false;
    };
    let fixed = html_unescape(&image);
    if fixed != image {
        preview["image"] = json!(fixed);
        true
    } else {
        false
    }
}

pub(crate) async fn enrich_preview(state: &AppState, object: &mut Value) {
    if object.get("_quote").is_some() {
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
                .and_then(|content| extract_href(content).or_else(|| first_url_in_html(content)))
        });
    let Some(link) = link else {
        return;
    };
    let peertube_embed = peertube_embed_url(&link);
    if has_media(object) && peertube_embed.is_none() {
        return;
    }
    let is_mention_link = object
        .get("tag")
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter().any(|tag| {
                tag["type"].as_str() == Some("Mention")
                    && tag["href"].as_str() == Some(link.as_str())
            })
        })
        .unwrap_or(false);
    if is_mention_link || is_actor_profile_url(&link) || is_hashtag_url(&link) {
        return;
    }
    if let Some(cached) = state.previews.read().await.get(&link).cloned() {
        if cached.at.elapsed() < Duration::from_secs(3600) {
            if let Some(mut value) = cached.value {
                normalize_preview_image(&mut value);
                if let Some(embed) = &peertube_embed {
                    if value.get("embed").and_then(Value::as_str).is_none() {
                        value["embed"] = json!(embed);
                        if value.get("site").and_then(Value::as_str).is_none() {
                            value["site"] = json!("PeerTube");
                        }
                    }
                }
                object["_preview"] = value;
            }
            return;
        }
    }
    if let Ok(Some(mut cached)) = state.db.get_link_preview(&link) {
        if !cached.is_null() {
            let image_fixed = normalize_preview_image(&mut cached);
            let mut changed = image_fixed;
            if let Some(embed) = &peertube_embed {
                if cached.get("embed").and_then(Value::as_str).is_none() {
                    cached["embed"] = json!(embed);
                    if cached.get("site").and_then(Value::as_str).is_none() {
                        cached["site"] = json!("PeerTube");
                    }
                    changed = true;
                }
            }
            if changed {
                let _ = state.db.upsert_link_preview(&link, &cached);
            }
            state.previews.write().await.insert(
                link.clone(),
                CachedPreview {
                    at: Instant::now(),
                    value: Some(cached.clone()),
                },
            );
            object["_preview"] = cached;
            return;
        }
    }
    let mut preview = fetch_preview(state, &link).await;
    if preview.is_none() {
        preview = mastodon_card_preview(state, object, &link).await;
    }
    if preview.is_none() {
        preview = content_card_preview(object, &link);
    }
    if let Some(value) = preview.as_mut() {
        normalize_preview_image(value);
    }
    let stored = preview.clone().unwrap_or(Value::Null);
    if let Err(error) = state.db.upsert_link_preview(&link, &stored) {
        tracing::debug!(%link, %error, "aperçu de lien non persisté");
    }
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

/// Compte les `Like`, `Announce` et réponses connus du serveur pour un objet.
pub(crate) async fn engagement_totals(state: &Arc<AppState>, object_id: &str) -> (u64, u64, u64) {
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

fn record_engagement(
    activity: &Value,
    counts: &mut HashMap<String, (u64, u64, u64)>,
    seen: &mut HashSet<String>,
) {
    if let Some(id) = activity["id"].as_str() {
        if !seen.insert(id.to_string()) {
            return;
        }
    }
    let target = activity["object"]
        .as_str()
        .or_else(|| activity["object"]["id"].as_str());
    if let Some(target) = target {
        match activity["type"].as_str() {
            Some("Like") => counts.entry(target.to_string()).or_default().0 += 1,
            Some("Announce") => counts.entry(target.to_string()).or_default().1 += 1,
            _ => {}
        }
    }
    if let Some(parent) = activity["object"]["inReplyTo"].as_str() {
        counts.entry(parent.to_string()).or_default().2 += 1;
    }
}

async fn engagement_counts(
    state: &Arc<AppState>,
    extra_items: &[Value],
) -> HashMap<String, (u64, u64, u64)> {
    let mut counts: HashMap<String, (u64, u64, u64)> = HashMap::new();
    let mut seen = HashSet::new();
    for actor in state.all_actors().await {
        let actor = actor.lock().await;
        for record in actor.outbox.iter().chain(actor.inbox.iter()) {
            record_engagement(&record.activity, &mut counts, &mut seen);
        }
    }
    for item in extra_items {
        record_engagement(item, &mut counts, &mut seen);
    }
    counts
}

fn apply_engagement_totals(
    item: &mut Value,
    counts: &HashMap<String, (u64, u64, u64)>,
) {
    let object = if item["type"].as_str() == Some("Announce") {
        item.get_mut("_object")
    } else {
        item.get_mut("object")
    }
    .filter(|value| value.is_object());
    let Some(object) = object else {
        return;
    };
    let Some(object_id) = object["id"].as_str().map(str::to_string) else {
        return;
    };
    let Some((likes, shares, replies)) = counts.get(&object_id).copied() else {
        return;
    };
    merge_total(object, "likes", likes);
    merge_total(object, "shares", shares);
    merge_total(object, "replies", replies);
}

/// Conserve le total distant s'il est plus complet que le décompte local.
pub(crate) fn merge_total(object: &mut Value, field: &str, count: u64) {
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

pub(crate) fn content_hrefs(content: &str) -> Vec<String> {
    let mut hrefs = Vec::new();
    for chunk in content.split("href=\"").skip(1) {
        if let Some(end) = chunk.find('"') {
            let href = &chunk[..end];
            if href.starts_with("http://") || href.starts_with("https://") {
                hrefs.push(href.to_string());
            }
        }
    }
    hrefs
}

/// Associe à chaque lien de mention son nom affiché et son avatar pour que
/// la PWA puisse afficher une pastille compte au lieu d'une simple adresse.
pub(crate) async fn enrich_mentions(
    state: &Arc<AppState>,
    object: &mut Value,
    actors: &mut HashMap<String, Value>,
) {
    let Some(content) = object
        .get("content")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return;
    };
    let mut map = serde_json::Map::new();
    let mut seen = HashSet::new();
    for href in content_hrefs(&content) {
        if !is_actor_profile_url(&href) || !seen.insert(href.clone()) {
            continue;
        }
        let Some(meta) = actor_metadata(state, &href, actors).await else {
            continue;
        };
        let name = meta
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty());
        let icon = meta
            .get("icon")
            .and_then(Value::as_str)
            .filter(|icon| !icon.is_empty());
        if name.is_none() && icon.is_none() {
            continue;
        }
        map.insert(
            href,
            json!({ "name": name, "icon": icon }),
        );
    }
    if !map.is_empty() {
        object["_mentions"] = Value::Object(map);
    }
}

pub(crate) async fn enrich_object(
    state: &Arc<AppState>,
    object: &mut Value,
    actors: &mut HashMap<String, Value>,
) {
    let totals = match object["id"].as_str() {
        Some(object_id) => Some(engagement_totals(state, object_id).await),
        None => None,
    };
    enrich_object_with_totals(state, object, actors, totals).await;
}

pub(crate) async fn enrich_object_with_totals(
    state: &Arc<AppState>,
    object: &mut Value,
    actors: &mut HashMap<String, Value>,
    totals: Option<(u64, u64, u64)>,
) {
    if let Some(author) = object["attributedTo"].as_str().map(str::to_string) {
        if let Some(meta) = actor_metadata(state, &author, actors).await {
            object["_actor"] = meta;
        }
    }
    enrich_mentions(state, object, actors).await;

    // Les objets locaux ne portent pas de collections `likes`/`shares` : on
    // recompte les activités reçues et envoyées pour que l'affichage et le
    // tri par popularité disposent des mêmes totaux que sur Mastodon.
    if let Some((likes, shares, replies)) = totals {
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
    enrich_mentions(state, &mut quoted, actors).await;
    enrich_preview(state, &mut quoted).await;
    if let Some(content) = object["content"].as_str() {
        object["content"] = json!(strip_quote_inline(content));
    }
    object["_quote"] = quoted;
    enrich_preview(state, object).await;
}

#[derive(Deserialize)]
pub(crate) struct TimelineQuery {
    #[serde(default)]
    pub(crate) list: Option<i64>,
    #[allow(dead_code)]
    #[serde(default)]
    pub(crate) ts: Option<String>,
}

#[derive(Deserialize, Default)]
pub(crate) struct TimelineRefreshRequest {
    #[serde(default)]
    pub(crate) list_id: Option<i64>,
}

pub(crate) fn activity_timeline_object_id(activity: &Value) -> Option<String> {
    activity
        .get("object")
        .and_then(|object| object.get("id"))
        .and_then(Value::as_str)
        .or_else(|| activity.get("id").and_then(Value::as_str))
        .map(str::to_string)
}

/// Récupère une seule fois l'outbox d'un compte pour amorcer son historique
/// dans le cache de timeline. Le flux normal vient ensuite du push ActivityPub.
pub(crate) async fn backfill_outbox_for(
    state: &Arc<AppState>,
    local_id: &str,
    target_id: &str,
    force: bool,
) {
    if !force {
        if state
            .db
            .timeline_has_actor(local_id, target_id)
            .unwrap_or(false)
        {
            return;
        }
        if state
            .db
            .timeline_backfill_recent(local_id, target_id, 24 * 3600)
            .unwrap_or(false)
        {
            return;
        }
    }
    if let Some(local) = state.actor_by_id(target_id).await {
        let local = local.lock().await;
        if let Err(error) = state.db.upsert_actor_meta(
            target_id,
            &json!({
                "name": local.display_name.clone().unwrap_or_else(|| local.username.clone()),
                "icon": local.avatar_url,
            }),
        ) {
            tracing::debug!(actor = %target_id, %error, "méta locale non persistée");
        }
    } else if let Ok(remote) = federation::resolve_actor(state, target_id).await {
        let _ = state.db.upsert_actor_meta(
            &remote.id,
            &json!({ "name": remote.name, "icon": remote.icon }),
        );
    }
    let items = match federation::fetch_outbox(state, target_id).await {
        Ok(items) => items,
        Err(error) => {
            tracing::debug!(%target_id, %error, "backfill : outbox distante illisible");
            let _ = state.db.record_timeline_backfill(local_id, target_id);
            return;
        }
    };
    for item in items {
        let Some(object_id) = activity_timeline_object_id(&item) else {
            continue;
        };
        let published = published_key(&item);
        if let Err(error) = state
            .db
            .insert_timeline_item(local_id, &object_id, published, &item)
        {
            tracing::debug!(%error, "backfill : cache SQLite impossible");
        }
    }
    let _ = state.db.record_timeline_backfill(local_id, target_id);
}

/// Rattrapage initial au démarrage : seuls les comptes suivis qui n'ont encore
/// aucun message en cache sont interrogés, une fois au maximum par jour.
#[allow(dead_code)]
pub(crate) async fn backfill_following(state: Arc<AppState>) {
    let mut pairs = Vec::new();
    for actor_handle in state.all_actors().await {
        let (local_id, following) = {
            let actor = actor_handle.lock().await;
            (
                actor.id.clone(),
                actor.following.iter().cloned().collect::<Vec<_>>(),
            )
        };
        for target in following {
            if target == local_id {
                continue;
            }
            if state
                .db
                .timeline_has_actor(&local_id, &target)
                .unwrap_or(false)
            {
                continue;
            }
            if state
                .db
                .timeline_backfill_recent(&local_id, &target, 24 * 3600)
                .unwrap_or(false)
            {
                continue;
            }
            pairs.push((local_id.clone(), target));
        }
    }
    if pairs.is_empty() {
        return;
    }
    tracing::info!(count = pairs.len(), "rattrapage initial des outbox");
    let semaphore = Arc::new(tokio::sync::Semaphore::new(4));
    let mut tasks = tokio::task::JoinSet::new();
    for (local_id, target) in pairs {
        let state = state.clone();
        let semaphore = semaphore.clone();
        tasks.spawn(async move {
            let Ok(_permit) = semaphore.acquire_owned().await else {
                return;
            };
            backfill_outbox_for(&state, &local_id, &target, false).await;
        });
    }
    while tasks.join_next().await.is_some() {}
}

/// Rafraîchissement manuel : relit les outbox d'une liste ou de tous les
/// comptes suivis, à la demande explicite de l'utilisateur.
pub(crate) async fn api_timeline_refresh(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(request): Json<TimelineRefreshRequest>,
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
            actor.following.iter().cloned().collect::<Vec<_>>(),
        )
    };
    let targets: Vec<String> = if let Some(list_id) = request.list_id {
        if !state.db.list_owned_by(&local_id, list_id)? {
            return Err(AppError::not_found("liste"));
        }
        state.db.list_accounts(&local_id, list_id)?
    } else {
        following
            .into_iter()
            .filter(|target| target != &local_id)
            .collect()
    };
    let queued = targets.len();
    state.announce_retries.write().await.clear();
    let state_bg = state.clone();
    let local_bg = local_id.clone();
    tokio::spawn(async move {
        let semaphore = Arc::new(tokio::sync::Semaphore::new(4));
        let mut tasks = tokio::task::JoinSet::new();
        for target in targets {
            let state = state_bg.clone();
            let semaphore = semaphore.clone();
            let local_id = local_bg.clone();
            tasks.spawn(async move {
                let Ok(_permit) = semaphore.acquire_owned().await else {
                    return;
                };
                backfill_outbox_for(&state, &local_id, &target, true).await;
            });
        }
        while tasks.join_next().await.is_some() {}
        tracing::info!(actor = %local_bg, queued, "rafraîchissement manuel terminé");
    });
    Ok(Json(json!({ "queued": queued })))
}

/// Enrichit les éléments du fil en parallèle avec un budget de temps borné :
/// le rendu doit rester rapide même si un serveur distant répond lentement.
pub(crate) async fn enrich_timeline_items(
    state: Arc<AppState>,
    items: Vec<Value>,
    engagement: Arc<HashMap<String, (u64, u64, u64)>>,
) -> Vec<Value> {
    let mut tasks = tokio::task::JoinSet::new();
    for (index, item) in items.iter().cloned().enumerate() {
        let state = state.clone();
        let engagement = engagement.clone();
        tasks.spawn(async move {
            let mut actors: HashMap<String, Value> = HashMap::new();
            let mut item = item;
            if item["type"].as_str() == Some("Announce") {
                if let Some(actor) = item["actor"].as_str().map(str::to_string) {
                    if let Some(meta) = actor_metadata(&state, &actor, &mut actors).await {
                        item["_actor"] = meta;
                    }
                }
                let announce_id = item["id"].as_str().map(str::to_string);
                let target = item["object"].as_str().map(str::to_string);
                if let Some(target) = target {
                    if let Ok(mut boosted) = federation::fetch_object(&state, &target).await {
                        if let Some(announce_id) = &announce_id {
                            state.announce_retries.write().await.remove(announce_id);
                        }
                        let totals = boosted["id"]
                            .as_str()
                            .and_then(|id| engagement.get(id).copied());
                        enrich_object_with_totals(&state, &mut boosted, &mut actors, totals)
                            .await;
                        item["_object"] = boosted;
                    } else if let Some(announce_id) = &announce_id {
                        state
                            .announce_retries
                            .write()
                            .await
                            .insert(announce_id.clone(), std::time::Instant::now());
                    }
                } else if item["object"].is_object() {
                    let mut boosted = item["object"].clone();
                    let totals = boosted["id"]
                        .as_str()
                        .and_then(|id| engagement.get(id).copied());
                    enrich_object_with_totals(&state, &mut boosted, &mut actors, totals).await;
                    item["_object"] = boosted;
                }
            } else {
                let meta = if let Some(object) = item.get_mut("object") {
                    let totals = object["id"]
                        .as_str()
                        .and_then(|id| engagement.get(id).copied());
                    enrich_object_with_totals(&state, object, &mut actors, totals).await;
                    object.get("_actor").cloned()
                } else {
                    None
                };
                if let Some(meta) = meta {
                    item["_actor"] = meta;
                }
            }
            (index, item)
        });
    }

    let mut enriched = HashMap::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    loop {
        if tasks.is_empty() {
            break;
        }
        match tokio::time::timeout_at(deadline, tasks.join_next()).await {
            Ok(Some(Ok((index, item)))) => {
                enriched.insert(index, item);
            }
            Ok(Some(Err(error))) => {
                tracing::debug!(%error, "timeline : enrichissement interrompu");
            }
            Ok(None) => break,
            Err(_) => {
                tasks.abort_all();
                tracing::debug!("timeline : enrichissement différé");
                break;
            }
        }
    }
    items
        .into_iter()
        .enumerate()
        .map(|(index, item)| enriched.remove(&index).unwrap_or(item))
        .collect()
}

pub(crate) fn annotate_object_state(
    object: &mut Value,
    liked: &HashMap<String, String>,
    announced: &HashMap<String, String>,
) {
    let Some(id) = object.get("id").and_then(Value::as_str).map(str::to_string) else {
        return;
    };
    if let Some(like_id) = liked.get(&id) {
        object["_likedByMe"] = json!(true);
        object["_likeId"] = json!(like_id);
    }
    if let Some(announce_id) = announced.get(&id) {
        object["_boostedByMe"] = json!(true);
        object["_boostAnnounceId"] = json!(announce_id);
    }
}

pub(crate) async fn annotate_local_state(state: &Arc<AppState>, actor_id: &str, items: &mut [Value]) {
    let Some(handle) = state.actor_by_id(actor_id).await else {
        return;
    };
    let mut liked = HashMap::new();
    let mut announced = HashMap::new();
    {
        let actor = handle.lock().await;
        for record in &actor.outbox {
            let activity = &record.activity;
            match activity["type"].as_str() {
                Some("Like") => {
                    if let Some(target) = activity["object"]
                        .as_str()
                        .or_else(|| activity["object"]["id"].as_str())
                    {
                        liked.insert(target.to_string(), record.id.clone());
                    }
                }
                Some("Announce") => {
                    if let Some(target) = activity["object"]
                        .as_str()
                        .or_else(|| activity["object"]["id"].as_str())
                    {
                        announced.insert(target.to_string(), record.id.clone());
                    }
                }
                _ => {}
            }
        }
    }
    for item in items {
        if let Some(object) = item.get_mut("object") {
            if object.is_object() {
                annotate_object_state(object, &liked, &announced);
            }
        }
        if let Some(object) = item.get_mut("_object") {
            if object.is_object() {
                annotate_object_state(object, &liked, &announced);
            }
        }
    }
}

pub(crate) fn thread_summary_entry(state: &AppState, object: &Value, current: bool) -> Value {
    let id = object
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let author = object
        .get("attributedTo")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let meta = object.get("_actor").cloned().or_else(|| {
        state
            .db
            .get_actor_meta(&author)
            .ok()
            .flatten()
    });
    let name = meta
        .as_ref()
        .and_then(|value| value.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string);
    let icon = meta
        .as_ref()
        .and_then(|value| value.get("icon"))
        .and_then(Value::as_str)
        .filter(|icon| !icon.is_empty())
        .map(str::to_string);
    let excerpt: String = object
        .get("content")
        .and_then(Value::as_str)
        .map(html_text_lines)
        .map(|lines| lines.join(" "))
        .unwrap_or_default()
        .chars()
        .take(140)
        .collect();
    let url = match object.get("url") {
        Some(Value::String(url)) => url.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .find_map(|item| item.as_str().map(str::to_string))
            .unwrap_or_else(|| id.clone()),
        _ => id.clone(),
    };
    json!({
        "id": id,
        "actor": author,
        "name": name,
        "icon": icon,
        "excerpt": excerpt,
        "url": url,
        "current": current,
    })
}

/// Ajoute au message en réponse un résumé de la chaîne de discussion avec
/// l'identifiant de chaque message pour des liens directs.
pub(crate) fn attach_thread_summaries(state: &AppState, items: &mut [Value]) {
    let cache: HashMap<String, Value> = items
        .iter()
        .filter_map(|item| {
            let object = item
                .get("object")
                .filter(|value| value.is_object())
                .or_else(|| item.get("_object").filter(|value| value.is_object()))?;
            let id = object.get("id")?.as_str()?.to_string();
            Some((id, object.clone()))
        })
        .collect();
    for item in items.iter_mut() {
        let Some(object) = item.get_mut("object").filter(|value| value.is_object()) else {
            continue;
        };
        let Some(first_parent) = object
            .get("inReplyTo")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            continue;
        };
        let mut ancestors = Vec::new();
        let mut seen = HashSet::new();
        let mut next_parent = Some(first_parent);
        while let Some(parent_id) = next_parent.take() {
            if ancestors.len() >= 6 || !seen.insert(parent_id.clone()) {
                break;
            }
            let parent = cache.get(&parent_id).cloned().or_else(|| {
                state
                    .db
                    .get_remote_object(&parent_id)
                    .ok()
                    .flatten()
            }).or_else(|| {
                state
                    .db
                    .get_timeline_object(&parent_id)
                    .ok()
                    .flatten()
            });
            let Some(parent) = parent else {
                break;
            };
            next_parent = parent
                .get("inReplyTo")
                .and_then(Value::as_str)
                .map(str::to_string);
            ancestors.push(parent);
        }
        if ancestors.is_empty() {
            continue;
        }
        ancestors.reverse();
        // On ne répète pas le message principal dans le résumé : seuls ses
        // ancêtres y figurent, avec leurs liens directs.
        let summary: Vec<Value> = ancestors
            .iter()
            .map(|ancestor| thread_summary_entry(state, ancestor, false))
            .collect();
        object["_thread_summary"] = Value::Array(summary);
    }
}

pub(crate) async fn api_timeline(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<TimelineQuery>,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    let handle = state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;

    let (local_id, following, own_items) = {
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
    let list_accounts: Option<Vec<String>> = if let Some(list_id) = query.list {
        if !state.db.list_owned_by(&local_id, list_id)? {
            return Err(AppError::not_found("liste"));
        }
        Some(state.db.list_accounts(&local_id, list_id)?)
    } else {
        None
    };
    let list_set: Option<HashSet<String>> = list_accounts
        .as_ref()
        .map(|accounts| accounts.iter().cloned().collect());
    let mut items = Vec::new();
    if list_set
        .as_ref()
        .map_or(true, |accounts| accounts.contains(&local_id))
    {
        items.extend(own_items);
    }

    // Les comptes locaux suivis ne passent pas par le cache des outbox
    // distantes : leurs publications sont ajoutées directement au fil.
    let mut local_following = HashSet::new();
    for target in &following {
        if let Some(actor_handle) = state.actor_by_id(target).await {
            if list_set
                .as_ref()
                .map_or(true, |accounts| accounts.contains(target))
            {
                let actor = actor_handle.lock().await;
                items.extend(actor.outbox.iter().map(|record| record.activity.clone()));
            }
            local_following.insert(target.clone());
        }
    }
    let _ = &local_following;
    let _ = &following;

    let cached_remote = if let Some(accounts) = &list_accounts {
        state
            .db
            .load_timeline_items_for_accounts(&local_id, accounts, 150)
            .unwrap_or_default()
    } else {
        state
            .db
            .load_timeline_items(&local_id, 150)
            .unwrap_or_default()
    };
    items.extend(cached_remote);

    // Une activité peut apparaître dans l'outbox locale et chez un abonné.
    let mut seen = HashSet::new();
    items.retain(|item| {
        item.get("id")
            .and_then(Value::as_str)
            .map(|id| seen.insert(id.to_string()))
            .unwrap_or(true)
    });
    items.sort_by(|left, right| published_key(right).cmp(published_key(left)));
    let dedupe_key = |item: &Value| -> Option<String> {
        match item["type"].as_str() {
            Some("Announce") => {
                let actor = item["actor"].as_str().unwrap_or("");
                let target = item["object"]
                    .as_str()
                    .or_else(|| item["object"]["id"].as_str())
                    .unwrap_or("");
                (!target.is_empty()).then(|| format!("boost:{actor}:{target}"))
            }
            Some("Create") => item["object"]["id"]
                .as_str()
                .map(|id| format!("object:{id}")),
            _ => None,
        }
    };
    let mut seen_content = HashSet::new();
    items.retain(|item| {
        dedupe_key(item)
            .map(|key| seen_content.insert(key))
            .unwrap_or(true)
    });
    items.truncate(150);
    let view_key = match query.list {
        Some(list_id) => format!("{local_id}#list{list_id}"),
        None => local_id.clone(),
    };
    let mut items = enrich_timeline_cached(&state, &view_key, items).await;
    annotate_local_state(&state, &local_id, &mut items).await;
    attach_thread_summaries(&state, &mut items);

    Ok(Json(json!({ "items": items })))
}

async fn enrich_timeline_cached(
    state: &Arc<AppState>,
    view_key: &str,
    items: Vec<Value>,
) -> Vec<Value> {
    let engagement = Arc::new(engagement_counts(state, &items).await);
    let cached = state
        .timeline_views
        .read()
        .await
        .get(view_key)
        .cloned()
        .unwrap_or_default();
    let mut results: Vec<Option<Value>> = vec![None; items.len()];
    let mut keys: Vec<String> = Vec::with_capacity(items.len());
    let mut pending_indices = Vec::new();
    let mut pending_items = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let key = item
            .get("id")
            .and_then(Value::as_str)
            .or_else(|| {
                item.get("object")
                    .and_then(|object| object.get("id"))
                    .and_then(Value::as_str)
            })
            .map(str::to_string)
            .unwrap_or_else(|| format!("idx:{index}"));
        keys.push(key.clone());
        if let Some((raw, enriched)) = cached.get(&key) {
            if raw == item {
                let missing_boost = enriched.get("type").and_then(Value::as_str)
                    == Some("Announce")
                    && !enriched
                        .get("_object")
                        .map(Value::is_object)
                        .unwrap_or(false);
                let failed_recently = if missing_boost {
                    state.announce_retries.read().await.contains_key(&key)
                } else {
                    false
                };
                if !failed_recently {
                    results[index] = Some(enriched.clone());
                    continue;
                }
            }
        }
        pending_indices.push(index);
        pending_items.push(item.clone());
    }
    if !pending_items.is_empty() {
        let enriched =
            enrich_timeline_items(state.clone(), pending_items, engagement.clone()).await;
        for (index, item) in pending_indices.into_iter().zip(enriched) {
            results[index] = Some(item);
        }
    }
    let mut new_cache = HashMap::new();
    let mut out = Vec::with_capacity(items.len());
    for (index, raw) in items.into_iter().enumerate() {
        let mut enriched = results[index].take().unwrap_or_else(|| raw.clone());
        apply_engagement_totals(&mut enriched, &engagement);
        let available = enriched.get("type").and_then(Value::as_str) != Some("Announce")
            || enriched
                .get("_object")
                .map(Value::is_object)
                .unwrap_or(false);
        new_cache.insert(keys[index].clone(), (raw, enriched.clone()));
        if available {
            out.push(enriched);
        }
    }
    state
        .timeline_views
        .write()
        .await
        .insert(view_key.to_string(), new_cache);
    out
}

pub(crate) fn published_key(activity: &Value) -> &str {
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
