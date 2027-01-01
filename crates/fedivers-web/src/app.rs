use anyhow::{anyhow, Result};
use fedivers_core::{Client, MediaRef};
use leptos::prelude::*;
use rexie::{ObjectStore, Rexie, TransactionMode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    },
};
use wasm_bindgen::{closure::Closure, prelude::*, JsCast};
use wasm_bindgen_futures::{spawn_local, JsFuture};

const DB_NAME: &str = "fedivers";
const STORE: &str = "vault";
const RECORD: &str = "identity";
const IDENTITIES_RECORD: &str = "identities";
const LEGACY_VAULT: &str = "session";
const LEGACY_KEY: &str = "fedivers.session";

thread_local! {
    static EMAIL_POLL: RefCell<Option<(String, i32)>> = RefCell::new(None);
    static NOW_TICK: RefCell<Option<RwSignal<i64>>> = RefCell::new(None);
    static TIMELINE_LIST: RefCell<Option<RwSignal<Option<i64>>>> = RefCell::new(None);
    static SEARCH_GEN: Cell<u32> = const { Cell::new(0) };
    static THREAD_FETCH_GEN: Cell<u32> = const { Cell::new(0) };
    static EXPANDED_POSTS: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Session {
    relay: String,
    actor: String,
    #[serde(default)]
    token: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Loading,
    Setup,
    Unlocked,
}

fn slugify(value: &str) -> String {
    let mut out = String::new();
    let mut last_underscore = false;
    for c in value.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            last_underscore = false;
        } else if !last_underscore && !out.is_empty() {
            out.push('_');
            last_underscore = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    out.chars().take(30).collect()
}

fn actor_handle(actor: &str) -> String {
    actor
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(actor)
        .trim_start_matches('@')
        .to_string()
}

fn actor_display_name(meta: Option<&Value>) -> Option<String> {
    meta.and_then(|actor| actor.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
}

fn actor_address(actor: &str) -> String {
    let Ok(url) = url::Url::parse(actor) else {
        return actor.to_string();
    };
    let username = actor_handle(actor);
    match (url.host_str(), url.port()) {
        (Some(host), Some(port)) => format!("@{username}@{host}:{port}"),
        (Some(host), None) => format!("@{username}@{host}"),
        (None, _) => format!("@{username}"),
    }
}

fn normalize_code(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

fn random_pairing_code() -> Option<String> {
    let crypto = web_sys::window()?.crypto().ok()?;
    let mut bytes = [0u8; 10];
    crypto.get_random_values_with_u8_array(&mut bytes).ok()?;

    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut raw = String::with_capacity(16);
    let mut buffer: u32 = 0;
    let mut bits = 0;
    for byte in bytes {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            raw.push(ALPHABET[((buffer >> bits) & 31) as usize] as char);
        }
    }

    let mut grouped = String::with_capacity(19);
    for (index, character) in raw.chars().enumerate() {
        if index > 0 && index % 4 == 0 {
            grouped.push('-');
        }
        grouped.push(character);
    }
    Some(grouped)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn page_at_top() -> bool {
    web_sys::window()
        .and_then(|window| window.scroll_y().ok())
        .map(|y| y <= 80.0)
        .unwrap_or(true)
}

fn default_relay() -> String {
    web_sys::window()
        .and_then(|window| window.location().origin().ok())
        .unwrap_or_else(|| "https://fedivers.veloinfo.quebec".to_string())
}

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

fn db_error(error: rexie::Error) -> anyhow::Error {
    anyhow::anyhow!("IndexedDB : {error:?}")
}

async fn open_db() -> Result<Rexie> {
    Rexie::builder(DB_NAME)
        .version(1)
        .add_object_store(ObjectStore::new(STORE))
        .build()
        .await
        .map_err(db_error)
}

async fn session_load() -> Result<Option<Session>> {
    let db = open_db().await?;
    let tx = db
        .transaction(&[STORE], TransactionMode::ReadOnly)
        .map_err(db_error)?;
    let store = tx.store(STORE).map_err(db_error)?;
    let value = store
        .get(JsValue::from_str(RECORD))
        .await
        .map_err(db_error)?;
    tx.done().await.map_err(db_error)?;
    match value {
        Some(value) => {
            let stored: Option<Session> = serde_wasm_bindgen::from_value(value).ok();
            Ok(stored.filter(|session| !session.token.is_empty()))
        }
        None => Ok(None),
    }
}

async fn identities_load() -> Result<Vec<Session>> {
    let db = open_db().await?;
    let tx = db
        .transaction(&[STORE], TransactionMode::ReadOnly)
        .map_err(db_error)?;
    let store = tx.store(STORE).map_err(db_error)?;
    let value = store
        .get(JsValue::from_str(IDENTITIES_RECORD))
        .await
        .map_err(db_error)?;
    tx.done().await.map_err(db_error)?;
    let list: Vec<Session> = value
        .and_then(|value| value.as_string())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    Ok(list)
}

async fn identities_save(list: &[Session]) -> Result<()> {
    let db = open_db().await?;
    let tx = db
        .transaction(&[STORE], TransactionMode::ReadWrite)
        .map_err(db_error)?;
    let store = tx.store(STORE).map_err(db_error)?;
    let text = serde_json::to_string(list)?;
    store
        .put(&JsValue::from_str(&text), Some(&JsValue::from_str(IDENTITIES_RECORD)))
        .await
        .map_err(db_error)?;
    tx.done().await.map_err(db_error)?;
    Ok(())
}

async fn remember_identity(session: &Session) -> Result<()> {
    let mut list = identities_load().await.unwrap_or_default();
    if let Some(existing) = list.iter_mut().find(|item| item.actor == session.actor) {
        *existing = session.clone();
    } else {
        list.push(session.clone());
    }
    identities_save(&list).await
}

async fn session_save(session: &Session) -> Result<()> {
    let db = open_db().await?;
    let tx = db
        .transaction(&[STORE], TransactionMode::ReadWrite)
        .map_err(db_error)?;
    let store = tx.store(STORE).map_err(db_error)?;
    let value = serde_wasm_bindgen::to_value(session)?;
    store
        .put(&value, Some(&JsValue::from_str(RECORD)))
        .await
        .map_err(db_error)?;
    // Ancien coffre à phrase secrète : inutilisable avec le nouveau modèle.
    store
        .delete(JsValue::from_str(LEGACY_VAULT))
        .await
        .map_err(db_error)?;
    store
        .delete(JsValue::from_str(IDENTITIES_RECORD))
        .await
        .map_err(db_error)?;
    tx.done().await.map_err(db_error)?;
    if let Some(storage) = storage() {
        let _ = storage.remove_item(LEGACY_KEY);
    }
    Ok(())
}

async fn session_delete(_actor: Option<&str>) -> Result<()> {
    let db = open_db().await?;
    let tx = db
        .transaction(&[STORE], TransactionMode::ReadWrite)
        .map_err(db_error)?;
    let store = tx.store(STORE).map_err(db_error)?;
    store
        .delete(JsValue::from_str(RECORD))
        .await
        .map_err(db_error)?;
    store
        .delete(JsValue::from_str(LEGACY_VAULT))
        .await
        .map_err(db_error)?;
    tx.done().await.map_err(db_error)?;
    Ok(())
}

fn download_key(actor: &str, key: &str) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Some(document) = window.document() else {
        return;
    };
    let parts = js_sys::Array::new();
    parts.push(&JsValue::from_str(key));
    let Ok(blob) = web_sys::Blob::new_with_str_sequence(&parts) else {
        return;
    };
    let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else {
        return;
    };
    if let Ok(element) = document.create_element("a") {
        if let Ok(anchor) = element.dyn_into::<web_sys::HtmlAnchorElement>() {
            anchor.set_href(&url);
            anchor.set_download(&format!("fedivers-{}.key", actor_handle(actor)));
            anchor.click();
        }
    }
    let _ = web_sys::Url::revoke_object_url(&url);
}

fn copy_icons() -> impl IntoView {
    view! {
        <span class="icon-stack">
            <svg class="icon-copy" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <rect x="9" y="9" width="12" height="12" rx="2"></rect>
                <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"></path>
            </svg>
            <svg class="icon-check" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M20 6 9 17l-5-5"></path>
            </svg>
        </span>
    }
}

async fn copy_with_clipboard(code: &str) -> bool {
    let Some(window) = web_sys::window() else {
        return false;
    };
    let clipboard = window.navigator().clipboard();
    JsFuture::from(clipboard.write_text(code)).await.is_ok()
}

fn copy_text(text: String, set_status: WriteSignal<String>) {
    spawn_local(async move {
        let copied = copy_with_clipboard(&text).await;
        set_status.set(if copied {
            "Copié".to_string()
        } else {
            "Copie impossible".to_string()
        });
    });
}

fn safe_image_url(raw: &str) -> Option<String> {
    let url = url::Url::parse(raw).ok()?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return None;
    }
    Some(url.to_string())
}

fn value_media_url(value: &Value) -> Option<String> {
    match value {
        Value::String(url) => Some(url.clone()),
        Value::Array(items) => items.iter().find_map(value_media_url),
        Value::Object(map) => map
            .get("url")
            .and_then(value_media_url)
            .or_else(|| map.get("href").and_then(Value::as_str).map(str::to_string)),
        _ => None,
    }
}

fn image_dedup_key(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(parsed) => format!(
            "{}{}",
            parsed.host_str().unwrap_or(""),
            parsed.path().trim_end_matches('/')
        ),
        Err(_) => url.to_string(),
    }
}

fn push_image(images: &mut Vec<(String, String)>, url: String, alt: String) {
    let key = image_dedup_key(&url);
    if images
        .iter()
        .all(|(known, _)| image_dedup_key(known) != key)
    {
        images.push((url, alt));
    }
}

/// Retire les images du corps HTML : elles sont déjà affichées dans la
/// grille média (et ne doivent pas être coupées par le repli du texte).
fn without_inline_images(html: &str) -> String {
    ammonia::Builder::default()
        .rm_tags(&["img"])
        .clean(html)
        .to_string()
}

fn content_images(html: &str) -> Vec<(String, String)> {
    let mut images = Vec::new();
    let Ok(parser) = web_sys::DomParser::new() else {
        return images;
    };
    let Ok(document) = parser.parse_from_string(html, web_sys::SupportedType::TextHtml) else {
        return images;
    };
    let Ok(nodes) = document.query_selector_all("img") else {
        return images;
    };
    for index in 0..nodes.length() {
        let Some(node) = nodes.item(index) else {
            continue;
        };
        let Ok(image) = node.dyn_into::<web_sys::HtmlImageElement>() else {
            continue;
        };
        if let Some(url) = safe_image_url(&image.src()) {
            push_image(&mut images, url, image.alt());
        }
    }
    images
}

fn post_images(object: &Value) -> Vec<(String, String)> {
    let mut images = Vec::new();
    if let Some(attachments) = object.get("attachment").and_then(Value::as_array) {
        for item in attachments {
            let kind = item.get("mediaType").and_then(Value::as_str).unwrap_or("");
            let typ = item.get("type").and_then(Value::as_str).unwrap_or("");
            if !kind.starts_with("image/") && typ != "Image" {
                continue;
            }
            let Some(url) = item.get("url").and_then(value_media_url) else {
                continue;
            };
            let Some(url) = safe_image_url(&url) else {
                continue;
            };
            let alt = item.get("name").and_then(Value::as_str).unwrap_or("");
            push_image(&mut images, url, alt.to_string());
        }
    }
    if let Some(html) = object.get("content").and_then(Value::as_str) {
        for (url, alt) in content_images(html) {
            push_image(&mut images, url, alt);
        }
    }
    images
}

fn safe_html(html: &str) -> String {
    ammonia::clean(html)
}

fn relative_time(iso: &str) -> String {
    if iso.is_empty() {
        return String::new();
    }
    let date = js_sys::Date::new(&JsValue::from_str(iso));
    let timestamp = date.get_time();
    if timestamp.is_nan() {
        return iso.to_string();
    }
    let now = NOW_TICK.with(|slot| {
        slot.borrow()
            .as_ref()
            .copied()
            .map(|signal| signal.get() as f64)
            .unwrap_or_else(js_sys::Date::now)
    });
    let seconds = ((now - timestamp) / 1000.0).max(0.0);
    if seconds < 60.0 {
        "à l’instant".to_string()
    } else if seconds < 3600.0 {
        format!("il y a {} min", (seconds / 60.0) as u64)
    } else if seconds < 86_400.0 {
        format!("il y a {} h", (seconds / 3600.0) as u64)
    } else if seconds < 604_800.0 {
        format!("il y a {} j", (seconds / 86_400.0) as u64)
    } else {
        format!(
            "{:02}/{:02}/{}",
            date.get_date(),
            date.get_month() + 1,
            date.get_full_year()
        )
    }
}

#[component]
fn RelativeTime(iso: String) -> impl IntoView {
    view! { <time>{move || relative_time(&iso)}</time> }
}

fn shorten_url(raw: &str) -> String {
    let Ok(url) = url::Url::parse(raw) else {
        return raw.to_string();
    };
    let host = url.host_str().unwrap_or(raw);
    let path = url.path().trim_end_matches('/');
    let mut text = format!("{host}{path}");
    if text.chars().count() > 48 {
        text = text.chars().take(45).collect::<String>() + "…";
    }
    text
}

fn shorten_links(html: &str, mentions: Option<&Value>) -> String {
    let Ok(parser) = web_sys::DomParser::new() else {
        return html.to_string();
    };
    let Ok(document) = parser.parse_from_string(html, web_sys::SupportedType::TextHtml) else {
        return html.to_string();
    };
    let Ok(anchors) = document.query_selector_all("a") else {
        return html.to_string();
    };
    let mentions_map = mentions.and_then(Value::as_object);
    for index in 0..anchors.length() {
        let Some(node) = anchors.item(index) else {
            continue;
        };
        let Ok(anchor) = node.dyn_into::<web_sys::HtmlAnchorElement>() else {
            continue;
        };
        let href = anchor.get_attribute("href").unwrap_or_default();
        let text = anchor.text_content().unwrap_or_default();
        if let Some(tag) = hashtag_from_link(&href) {
            let _ = anchor.set_attribute("href", &hashtag_href(&tag));
            let _ = anchor.remove_attribute("target");
        }
        if let Some(meta) = mentions_map.and_then(|map| map.get(&href)) {
            let name = meta
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty());
            let icon = meta
                .get("icon")
                .and_then(Value::as_str)
                .filter(|icon| icon.starts_with("http://") || icon.starts_with("https://"));
            if name.is_some() || icon.is_some() {
                let label = name.unwrap_or(text.trim()).to_string();
                let _ = anchor.set_attribute("class", "mention-link");
                let _ = anchor.set_text_content(Some(""));
                if let Some(icon) = icon {
                    if let Ok(image) = document.create_element("img") {
                        let _ = image.set_attribute("class", "mention-avatar");
                        let _ = image.set_attribute("src", icon);
                        let _ = image.set_attribute("alt", "");
                        let _ = image.set_attribute("loading", "lazy");
                        let _ = image.set_attribute("referrerpolicy", "no-referrer");
                        let _ = anchor.append_child(&image);
                    }
                }
                if let Ok(label_span) = document.create_element("span") {
                    let _ = label_span.set_attribute("class", "mention-name");
                    label_span.set_text_content(Some(&label));
                    let _ = anchor.append_child(&label_span);
                }
                continue;
            }
        }
        let looks_like_url = text.trim_start().starts_with("http://")
            || text.trim_start().starts_with("https://")
            || text.trim_start().starts_with("www.");
        if looks_like_url && !href.is_empty() {
            anchor.set_text_content(Some(&shorten_url(&href)));
            let _ = anchor.set_attribute("title", &href);
        }
        let current_href = anchor.get_attribute("href").unwrap_or_default();
        let local_prefix = format!("{}/", default_relay());
        let external = (current_href.starts_with("http://")
            || current_href.starts_with("https://"))
            && !current_href.starts_with(&local_prefix)
            && !is_actor_link(&current_href);
        if external {
            let _ = anchor.set_attribute("target", "_blank");
            let _ = anchor.set_attribute("rel", "noopener noreferrer");
        }
    }
    document
        .body()
        .map(|body| body.inner_html())
        .unwrap_or_else(|| html.to_string())
}

fn display_html(html: &str, mentions: Option<&Value>) -> String {
    shorten_links(&safe_html(html), mentions)
}

#[component]
fn PostContent(
    html: String,
    open_profile: Callback<String>,
    open_hashtag: Callback<String>,
    #[prop(optional, default = 750)] limit: usize,
) -> impl IntoView {
    let html = without_inline_images(&html);
    let plain = html_to_text(&html);
    let long = plain.chars().count() > limit;
    let expansion_key = sha256_hex(html.as_bytes());
    let initially_expanded = EXPANDED_POSTS.with(|set| set.borrow().contains(&expansion_key));
    let (expanded, set_expanded) = signal(initially_expanded);
    view! {
        <div class="post-content-wrap">
            <div
                class="post-content"
                class:clamped=move || (long && !expanded.get())
                inner_html=html
                on:click=move |ev| {
                    if let Some(href) = link_from_event(&ev) {
                        ev.stop_propagation();
                        if is_actor_link(&href) {
                            ev.prevent_default();
                            open_profile.run(href);
                        } else if let Some(tag) = hashtag_from_link(&href) {
                            if !is_local_hashtag_href(&href) {
                                ev.prevent_default();
                                open_hashtag.run(tag);
                            }
                        }
                    }
                }
            ></div>
            {long.then(|| view! {
                <button
                    type="button"
                    class="read-more"
                    on:click=move |ev| {
                        ev.stop_propagation();
                        let next = !expanded.get_untracked();
                        set_expanded.set(next);
                        EXPANDED_POSTS.with(|set| {
                            let mut set = set.borrow_mut();
                            if next {
                                set.insert(expansion_key.clone());
                            } else {
                                set.remove(&expansion_key);
                            }
                        });
                    }
                >
                    {move || if expanded.get() { "Réduire" } else { "Lire plus" }}
                </button>
            })}
        </div>
    }
}

#[component]
fn LinkPreview(preview: Value) -> impl IntoView {
    let url = preview["url"].as_str().unwrap_or("").to_string();
    let title = preview["title"].as_str().map(str::to_string);
    let description = preview["description"].as_str().map(str::to_string);
    let image = preview["image"].as_str().map(str::to_string);
    let site = preview["site"].as_str().map(str::to_string);
    let embed = preview["embed"]
        .as_str()
        .filter(|embed| embed.starts_with("https://www.youtube-nocookie.com/embed/"))
        .map(str::to_string);
    if let Some(embed) = embed {
        let (playing, set_playing) = signal(false);
        let embed_src = embed.clone();
        let iframe_title = title.clone().unwrap_or_else(|| "Vidéo YouTube".to_string());
        let thumb_image = image.clone();
        let thumb_title = title.clone();
        let watch_url = url.clone();
        return view! {
            <div class="youtube-embed" on:click=|ev| ev.stop_propagation()>
                {move || if playing.get() {
                    view! {
                        <iframe
                            class="youtube-player"
                            src=embed_src.clone()
                            title=iframe_title.clone()
                            allow="accelerometer; autoplay; clipboard-write; encrypted-media; gyroscope; picture-in-picture; web-share"
                            allowfullscreen=""
                        ></iframe>
                    }
                    .into_any()
                } else {
                    view! {
                        <div class="youtube-card">
                            <button
                                class="youtube-thumb"
                                type="button"
                                title="Lire la vidéo YouTube"
                                on:click=move |_| set_playing.set(true)
                            >
                                {thumb_image.clone().map(|src| view! {
                                    <img src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                                })}
                                <span class="youtube-play" aria-hidden="true">"▶"</span>
                                <span class="youtube-info">
                                    <span class="site">"YouTube"</span>
                                    {thumb_title.clone().map(|title| view! { <strong>{title}</strong> })}
                                </span>
                            </button>
                            <a
                                class="youtube-watch"
                                href=watch_url.clone()
                                target="_blank"
                                rel="noreferrer"
                                on:click=|ev| ev.stop_propagation()
                            >"Ouvrir sur YouTube"</a>
                        </div>
                    }
                    .into_any()
                }}
            </div>
        }
        .into_any();
    }
    view! {
        <a class="link-preview" href=url target="_blank" rel="noreferrer" on:click=|ev| ev.stop_propagation()>
            {image.map(|src| view! {
                <img src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
            })}
            <span class="link-preview-body">
                {site.map(|site| view! { <span class="site">{site}</span> })}
                {title.map(|title| view! { <strong>{title}</strong> })}
                {description.map(|description| view! { <span class="description">{description}</span> })}
            </span>
        </a>
    }
    .into_any()
}

fn account_list_view(items: Vec<Value>, status: String, open_profile: Callback<String>) -> AnyView {
    if items.is_empty() {
        return view! {
            <p class="status">{if status.is_empty() { "Aucun compte.".to_string() } else { status }}</p>
        }
        .into_any();
    }
    let mut items = items;
    items.sort_by(|a, b| {
        let activity_a = a["last_activity"].as_str().unwrap_or("");
        let activity_b = b["last_activity"].as_str().unwrap_or("");
        activity_b.cmp(activity_a).then_with(|| {
            a["handle"]
                .as_str()
                .unwrap_or("")
                .to_lowercase()
                .cmp(&b["handle"].as_str().unwrap_or("").to_lowercase())
        })
    });
    view! {
        <div class="search-results account-list">
            {items.into_iter().map(|item| {
                let actor = item["actor"].as_str().unwrap_or("").to_string();
                let handle = item["handle"].as_str().unwrap_or(&actor).to_string();
                let name = item["name"].as_str().unwrap_or(&handle).to_string();
                let icon = item["avatar"].as_str().map(str::to_string);
                let initial = handle
                    .trim_start_matches('@')
                    .chars()
                    .next()
                    .unwrap_or('?')
                    .to_uppercase()
                    .to_string();
                let avatar = match icon {
                    Some(src) => view! {
                        <img class="avatar" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                    }
                    .into_any(),
                    None => view! {
                        <span class="avatar avatar-fallback">{initial}</span>
                    }
                    .into_any(),
                };
                let profile = open_profile.clone();
                let actor_click = actor.clone();
                view! {
                    <div
                        class="search-result account-row"
                        data-account=actor_click.clone()
                        on:click=move |_| profile.run(actor_click.clone())
                    >
                        {avatar}
                        <div class="who">
                            <span class="name">{name}</span>
                        </div>
                    </div>
                }
            }).collect_view()}
        </div>
    }
    .into_any()
}

fn html_to_text(html: &str) -> String {
    let Ok(parser) = web_sys::DomParser::new() else {
        return html.to_string();
    };
    match parser.parse_from_string(html, web_sys::SupportedType::TextHtml) {
        Ok(document) => document
            .body()
            .and_then(|body| body.text_content())
            .unwrap_or_else(|| html.to_string()),
        Err(_) => html.to_string(),
    }
}

fn actor_image(value: Option<&Value>) -> Option<String> {
    fn extract(value: &Value) -> Option<String> {
        match value {
            Value::String(url) => Some(url.clone()),
            Value::Array(items) => items.iter().find_map(extract),
            Value::Object(map) => map
                .get("url")
                .and_then(extract)
                .or_else(|| map.get("href").and_then(Value::as_str).map(str::to_string)),
            _ => None,
        }
    }
    extract(value?)
}

const SELECTED_LIST_KEY: &str = "fedivers-selected-list";

fn current_timeline_list() -> Option<i64> {
    TIMELINE_LIST.with(|slot| slot.borrow().and_then(|signal| signal.get_untracked()))
}

fn persist_selected_list(list: Option<i64>) {
    let Some(storage) = storage() else {
        return;
    };
    match list {
        Some(id) => {
            let _ = storage.set_item(SELECTED_LIST_KEY, &id.to_string());
        }
        None => {
            let _ = storage.remove_item(SELECTED_LIST_KEY);
        }
    }
}

fn read_selected_list() -> Option<i64> {
    storage()?
        .get_item(SELECTED_LIST_KEY)
        .ok()
        .flatten()
        .and_then(|value| value.parse::<i64>().ok())
}

fn load_lists(
    session: Option<Session>,
    set_lists: WriteSignal<Vec<Value>>,
    set_status: WriteSignal<String>,
    selected_list: RwSignal<Option<i64>>,
) {
    let Some(stored) = session else {
        set_lists.set(Vec::new());
        return;
    };
    spawn_local(async move {
        let result = async {
            let mut client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
            client.lists().await
        }
        .await;
        match result {
            Ok(lists) => {
                if let Some(id) = selected_list.get_untracked() {
                    let exists = lists
                        .iter()
                        .any(|list| list["id"].as_i64() == Some(id));
                    if !exists {
                        selected_list.set(None);
                        persist_selected_list(None);
                    }
                }
                set_lists.set(lists);
            }
            Err(error) => set_status.set(format!("Listes indisponibles : {error}")),
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn sync_state(
    session: Option<Session>,
    set_items: WriteSignal<Vec<Value>>,
    set_status: WriteSignal<String>,
    set_name: WriteSignal<String>,
    set_summary_html: WriteSignal<String>,
    set_summary_text: WriteSignal<String>,
    set_avatar: WriteSignal<Option<String>>,
    set_header: WriteSignal<Option<String>>,
    set_profile_status: WriteSignal<String>,
) {
    let Some(stored) = session else {
        return;
    };
    refresh(Some(stored.clone()), set_items, set_status);
    load_profile(
        Some(stored),
        set_name,
        set_summary_html,
        set_summary_text,
        set_avatar,
        set_header,
        set_profile_status,
    );
}

fn load_profile(
    session: Option<Session>,
    set_name: WriteSignal<String>,
    set_summary_html: WriteSignal<String>,
    set_summary_text: WriteSignal<String>,
    set_avatar: WriteSignal<Option<String>>,
    set_header: WriteSignal<Option<String>>,
    set_status: WriteSignal<String>,
) {
    let Some(session) = session else {
        return;
    };
    spawn_local(async move {
        let result = async {
            let client = Client::from_session(&session.relay, &session.actor, &session.token)?;
            client.actor_json().await
        }
        .await;
        match result {
            Ok(profile) => {
                let summary = profile
                    .get("summary")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                set_name.set(
                    profile
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                );
                set_summary_text.set(html_to_text(&summary));
                set_summary_html.set(summary);
                set_avatar.set(actor_image(profile.get("icon")));
                set_header.set(actor_image(profile.get("image")));
            }
            Err(error) => set_status.set(format!("Profil indisponible : {error}")),
        }
    });
}

fn jpeg_exif_orientation(bytes: &[u8]) -> u8 {
    if bytes.len() < 4 || bytes[0] != 0xff || bytes[1] != 0xd8 {
        return 1;
    }
    let mut index = 2usize;
    while index + 4 <= bytes.len() {
        if bytes[index] != 0xff {
            index += 1;
            continue;
        }
        let mut marker = bytes[index + 1];
        index += 2;
        while marker == 0xff && index < bytes.len() {
            marker = bytes[index];
            index += 1;
        }
        if marker == 0xd9 || marker == 0xda {
            break;
        }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        if index + 2 > bytes.len() {
            break;
        }
        let length = u16::from_be_bytes([bytes[index], bytes[index + 1]]) as usize;
        if length < 2 || index + length > bytes.len() {
            break;
        }
        let segment = &bytes[index + 2..index + length];
        if marker == 0xe1 && segment.len() > 6 && &segment[..6] == b"Exif\0\0" {
            let tiff = &segment[6..];
            if tiff.len() < 8 {
                break;
            }
            let little = &tiff[..2] == b"II";
            let big = &tiff[..2] == b"MM";
            if !little && !big {
                break;
            }
            let read16 = |offset: usize| -> Option<u16> {
                let slice = tiff.get(offset..offset + 2)?;
                Some(if little {
                    u16::from_le_bytes([slice[0], slice[1]])
                } else {
                    u16::from_be_bytes([slice[0], slice[1]])
                })
            };
            let read32 = |offset: usize| -> Option<u32> {
                let slice = tiff.get(offset..offset + 4)?;
                Some(if little {
                    u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]])
                } else {
                    u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]])
                })
            };
            if read16(2) != Some(42) {
                break;
            }
            let Some(ifd_offset) = read32(4).map(|value| value as usize) else {
                break;
            };
            let Some(count) = read16(ifd_offset) else {
                break;
            };
            for entry in 0..count as usize {
                let offset = ifd_offset + 2 + entry * 12;
                if offset + 12 > tiff.len() {
                    break;
                }
                if read16(offset) == Some(0x0112) {
                    return read16(offset + 8).unwrap_or(1).clamp(1, 8) as u8;
                }
            }
            break;
        }
        index += length;
    }
    1
}

async fn normalize_image_orientation(
    bytes: Vec<u8>,
    content_type: String,
    orientation: u8,
) -> Option<(Vec<u8>, String, String)> {
    let script = r#"
        (async (bytes, type, orientation) => {
            try {
                const blob = new Blob([bytes], { type });
                const bitmap = await createImageBitmap(blob, { imageOrientation: "none" });
                const width = bitmap.width;
                const height = bitmap.height;
                const swap = orientation >= 5 && orientation <= 8;
                const canvas = document.createElement("canvas");
                canvas.width = swap ? height : width;
                canvas.height = swap ? width : height;
                const ctx = canvas.getContext("2d");
                if (!ctx) return null;
                switch (orientation) {
                    case 2: ctx.transform(-1, 0, 0, 1, width, 0); break;
                    case 3: ctx.transform(-1, 0, 0, -1, width, height); break;
                    case 4: ctx.transform(1, 0, 0, -1, 0, height); break;
                    case 5: ctx.transform(0, 1, 1, 0, 0, 0); break;
                    case 6: ctx.transform(0, 1, -1, 0, height, 0); break;
                    case 7: ctx.transform(0, -1, -1, 0, height, width); break;
                    case 8: ctx.transform(0, -1, 1, 0, 0, width); break;
                }
                ctx.drawImage(bitmap, 0, 0);
                const outType = (type === "image/png" || type === "image/webp") ? type : "image/jpeg";
                const outBlob = await new Promise((resolve) => canvas.toBlob(resolve, outType, 0.92));
                if (!outBlob) return null;
                const buffer = await outBlob.arrayBuffer();
                return {
                    bytes: new Uint8Array(buffer),
                    type: outType,
                    previewUrl: URL.createObjectURL(outBlob),
                };
            } catch (_) {
                return null;
            }
        })
    "#;
    let function = js_sys::eval(script).ok()?;
    let function: js_sys::Function = function.dyn_into().ok()?;
    let array = js_sys::Uint8Array::from(bytes.as_slice());
    let promise = function
        .call3(
            &JsValue::UNDEFINED,
            &array,
            &JsValue::from_str(&content_type),
            &JsValue::from(orientation as u32),
        )
        .ok()?;
    let promise: js_sys::Promise = promise.dyn_into().ok()?;
    let result = JsFuture::from(promise).await.ok()?;
    if result.is_null() || result.is_undefined() {
        return None;
    }
    let bytes_value = js_sys::Reflect::get(&result, &JsValue::from_str("bytes")).ok()?;
    let array: js_sys::Uint8Array = bytes_value.dyn_into().ok()?;
    let type_value = js_sys::Reflect::get(&result, &JsValue::from_str("type")).ok()?;
    let type_text = type_value.as_string()?;
    let preview_value = js_sys::Reflect::get(&result, &JsValue::from_str("previewUrl")).ok()?;
    let preview = preview_value.as_string()?;
    Some((array.to_vec(), type_text, preview))
}

#[derive(Clone, Debug, PartialEq)]
struct ComposerAttachment {
    bytes: Vec<u8>,
    content_type: String,
    preview: String,
    alt: String,
}

struct DecodedImage {
    bytes: Vec<u8>,
    content_type: String,
    preview: String,
}

async fn decode_image_file(file: web_sys::File) -> Result<DecodedImage, String> {
    if file.size() > 10.0 * 1024.0 * 1024.0 {
        return Err("Image trop lourde : 10 Mo maximum.".to_string());
    }
    let content_type = file.type_();
    if !content_type.starts_with("image/") {
        return Err("Le fichier collé n’est pas une image.".to_string());
    }
    let raw_preview = web_sys::Url::create_object_url_with_blob(file.as_ref()).ok();
    let Ok(buffer) = JsFuture::from(file.array_buffer()).await else {
        return Err("Lecture de l’image impossible.".to_string());
    };
    let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
    let orientation = jpeg_exif_orientation(&bytes);
    if orientation > 1 {
        if let Some((normalized, normalized_type, preview)) =
            normalize_image_orientation(bytes.clone(), content_type.clone(), orientation).await
        {
            return Ok(DecodedImage {
                bytes: normalized,
                content_type: normalized_type,
                preview,
            });
        }
    }
    Ok(DecodedImage {
        bytes,
        content_type,
        preview: raw_preview.unwrap_or_default(),
    })
}

fn load_image_file(
    file: web_sys::File,
    set_bytes: WriteSignal<Option<Vec<u8>>>,
    set_type: WriteSignal<String>,
    set_preview: WriteSignal<Option<String>>,
    set_pending: WriteSignal<bool>,
    set_status: WriteSignal<String>,
) {
    if file.size() > 10.0 * 1024.0 * 1024.0 {
        set_pending.set(false);
        set_status.set("Image trop lourde : 10 Mo maximum.".to_string());
        return;
    }
    let content_type = file.type_();
    if !content_type.starts_with("image/") {
        set_pending.set(false);
        set_status.set("Le fichier collé n’est pas une image.".to_string());
        return;
    }
    let preview = web_sys::Url::create_object_url_with_blob(file.as_ref()).ok();
    set_preview.set(preview);
    set_pending.set(true);
    set_status.set("Lecture de l’image…".to_string());
    spawn_local(async move {
        match decode_image_file(file).await {
            Ok(image) => {
                set_bytes.set(Some(image.bytes));
                set_type.set(image.content_type);
                if !image.preview.is_empty() {
                    set_preview.set(Some(image.preview));
                }
                set_pending.set(false);
                set_status.set(String::new());
            }
            Err(error) => {
                set_pending.set(false);
                set_status.set(error);
            }
        }
    });
}

fn read_image(
    event: &web_sys::Event,
    set_bytes: WriteSignal<Option<Vec<u8>>>,
    set_type: WriteSignal<String>,
    set_preview: WriteSignal<Option<String>>,
    set_pending: WriteSignal<bool>,
    set_status: WriteSignal<String>,
) {
    let Some(input) = event
        .target()
        .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok())
    else {
        return;
    };
    let Some(file) = input.files().and_then(|files| files.get(0)) else {
        return;
    };
    load_image_file(file, set_bytes, set_type, set_preview, set_pending, set_status);
}

fn add_composer_images(
    files: Vec<web_sys::File>,
    set_attachments: WriteSignal<Vec<ComposerAttachment>>,
    set_pending: WriteSignal<bool>,
    set_status: WriteSignal<String>,
) {
    if files.is_empty() {
        return;
    }
    set_pending.set(true);
    set_status.set("Lecture des images…".to_string());
    spawn_local(async move {
        let mut last_error = None;
        for file in files {
            match decode_image_file(file).await {
                Ok(image) => {
                    set_attachments.update(|items| {
                        items.push(ComposerAttachment {
                            bytes: image.bytes,
                            content_type: image.content_type,
                            preview: image.preview,
                            alt: String::new(),
                        });
                    });
                }
                Err(error) => last_error = Some(error),
            }
        }
        set_pending.set(false);
        set_status.set(last_error.unwrap_or_default());
    });
}

fn read_composer_images(
    event: &web_sys::Event,
    set_attachments: WriteSignal<Vec<ComposerAttachment>>,
    set_pending: WriteSignal<bool>,
    set_status: WriteSignal<String>,
) {
    let Some(input) = event
        .target()
        .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok())
    else {
        return;
    };
    let Some(file_list) = input.files() else {
        return;
    };
    let mut files = Vec::new();
    for index in 0..file_list.length() {
        if let Some(file) = file_list.get(index) {
            files.push(file);
        }
    }
    input.set_value("");
    add_composer_images(files, set_attachments, set_pending, set_status);
}

fn clipboard_image_files(event: &web_sys::ClipboardEvent) -> Vec<web_sys::File> {
    let Some(data) = event.clipboard_data() else {
        return Vec::new();
    };
    if let Some(files) = data.files() {
        let mut out = Vec::new();
        for index in 0..files.length() {
            if let Some(file) = files.get(index) {
                if file.type_().starts_with("image/") {
                    out.push(file);
                }
            }
        }
        if !out.is_empty() {
            return out;
        }
    }
    let items = data.items();
    let mut out = Vec::new();
    for index in 0..items.length() {
        let Some(item) = items.get(index) else {
            continue;
        };
        if item.kind() == "file" {
            if let Ok(Some(file)) = item.get_as_file() {
                if file.type_().starts_with("image/") {
                    out.push(file);
                }
            }
        }
    }
    out
}

fn utf16_to_byte(text: &str, offset: u32) -> usize {
    let mut units = 0u32;
    for (index, ch) in text.char_indices() {
        if units >= offset {
            return index;
        }
        units += ch.len_utf16() as u32;
    }
    text.len()
}

fn byte_to_utf16(text: &str, byte: usize) -> u32 {
    let byte = byte.min(text.len());
    text[..byte].encode_utf16().count() as u32
}

fn is_composer_token_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | '@' | ':')
}

/// Repère le jeton `@compte` ou `#hashtag` sous le curseur. Pour les
/// mentions, accepte aussi les espaces afin de chercher par nom affiché.
fn composer_token_at(
    text: &str,
    cursor_utf16: u32,
) -> Option<(u32, u32, char, String)> {
    let cursor = utf16_to_byte(text, cursor_utf16);
    let before = &text[..cursor];

    // Hashtag : pas d'espace dans un tag.
    let mut word_start = cursor;
    for (index, ch) in before.char_indices().rev() {
        if ch.is_alphanumeric() || ch == '_' || ch == '-' {
            word_start = index;
        } else {
            break;
        }
    }
    if let Some(prefix) = before[..word_start].strip_suffix('#') {
        let _ = prefix;
        let query = before[word_start..].to_string();
        let mut end = cursor;
        for (index, ch) in text[cursor..].char_indices() {
            if ch.is_alphanumeric() || ch == '_' || ch == '-' {
                end = cursor + index + ch.len_utf8();
            } else {
                break;
            }
        }
        return Some((
            byte_to_utf16(text, word_start - 1),
            byte_to_utf16(text, end),
            '#',
            query,
        ));
    }

    // Mention : le handle ou le nom affiché peut contenir des espaces.
    let at = before.rfind('@')?;
    if let Some(previous) = before[..at].chars().next_back() {
        if previous.is_alphanumeric() || matches!(previous, '_' | '/' | ':' | '@') {
            return None;
        }
    }
    let query = before[at + 1..].to_string();
    if query.ends_with(char::is_whitespace) || query.contains(['\n', '\r']) {
        return None;
    }
    if query.chars().count() > 80 {
        return None;
    }
    if !query.chars().all(|ch| {
        ch.is_alphanumeric()
            || ch.is_whitespace()
            || matches!(ch, '_' | '-' | '.' | '\'' | '’' | '@' | ':')
    }) {
        return None;
    }
    let mut end = cursor;
    for (index, ch) in text[cursor..].char_indices() {
        if ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | '\'' | '’' | '@' | ':') {
            end = cursor + index + ch.len_utf8();
        } else {
            break;
        }
    }
    Some((
        byte_to_utf16(text, at),
        byte_to_utf16(text, end),
        '@',
        query,
    ))
}

fn composer_textarea_element() -> Option<web_sys::HtmlTextAreaElement> {
    web_sys::window()?
        .document()?
        .get_element_by_id("composer-textarea")?
        .dyn_into::<web_sys::HtmlTextAreaElement>()
        .ok()
}

fn parse_px(value: &str) -> f64 {
    value.trim().trim_end_matches("px").parse::<f64>().unwrap_or(0.0)
}

/// Calcule la position du curseur dans le textarea (coordonnées viewport),
/// sa hauteur de ligne et la largeur disponible, via un miroir caché.
fn composer_caret_viewport(
    textarea: &web_sys::HtmlTextAreaElement,
) -> Option<(f64, f64, f64, f64)> {
    let window = web_sys::window()?;
    let document = window.document()?;
    let computed = window.get_computed_style(textarea).ok().flatten()?;
    let mirror = document.create_element("div").ok()?.dyn_into::<web_sys::HtmlElement>().ok()?;
    let mirror_style = mirror.style();
    let properties = [
        "box-sizing",
        "border-top-width",
        "border-right-width",
        "border-bottom-width",
        "border-left-width",
        "padding-top",
        "padding-right",
        "padding-bottom",
        "padding-left",
        "font-style",
        "font-variant",
        "font-weight",
        "font-stretch",
        "font-size",
        "line-height",
        "font-family",
        "text-align",
        "text-transform",
        "letter-spacing",
        "word-spacing",
        "text-indent",
        "word-break",
        "overflow-wrap",
        "tab-size",
        "white-space",
    ];
    for property in properties {
        if let Ok(value) = computed.get_property_value(property) {
            let _ = mirror_style.set_property(property, &value);
        }
    }
    let _ = mirror_style.set_property("position", "absolute");
    let _ = mirror_style.set_property("visibility", "hidden");
    let _ = mirror_style.set_property("top", "0");
    let _ = mirror_style.set_property("left", "-9999px");
    let _ = mirror_style.set_property("height", "auto");
    let _ = mirror_style.set_property("min-height", "0");
    let _ = mirror_style.set_property("max-height", "none");
    let _ = mirror_style.set_property("overflow", "hidden");
    let _ = mirror_style.set_property("pointer-events", "none");
    let _ = mirror_style.set_property("white-space", "pre-wrap");
    let _ = mirror_style.set_property("overflow-wrap", "break-word");
    let _ = mirror_style.set_property("word-wrap", "break-word");
    let _ = mirror_style.set_property("width", &format!("{}px", textarea.offset_width()));

    let value = textarea.value();
    let selection = textarea
        .selection_start()
        .ok()
        .flatten()
        .unwrap_or_else(|| value.encode_utf16().count() as u32);
    let cursor = utf16_to_byte(&value, selection);
    let prefix = &value[..cursor];
    mirror.set_text_content(Some(prefix));
    let marker = document.create_element("span").ok()?.dyn_into::<web_sys::HtmlElement>().ok()?;
    marker.set_text_content(Some("\u{200b}"));
    mirror.append_child(&marker).ok()?;
    document.body()?.append_child(&mirror).ok()?;

    let border_top = parse_px(&computed.get_property_value("border-top-width").unwrap_or_default());
    let border_left = parse_px(&computed.get_property_value("border-left-width").unwrap_or_default());
    let font_size = parse_px(&computed.get_property_value("font-size").unwrap_or_default()).max(14.0);
    let line_height = {
        let height = marker.offset_height() as f64;
        if height > 0.0 {
            height
        } else {
            font_size * 1.25
        }
    };
    let rect = textarea.get_bounding_client_rect();
    let x = rect.left() + marker.offset_left() as f64 + border_left
        - textarea.scroll_left() as f64;
    let y = rect.top() + marker.offset_top() as f64 + border_top
        - textarea.scroll_top() as f64;
    let width = rect.width().clamp(240.0, 420.0);
    let _ = mirror.remove();
    Some((x, y, line_height, width))
}

/// Position de la liste de suggestions relativement à son ancre (sous le
/// textarea) pour qu'elle apparaisse juste sous le curseur sans décaler la
/// mise en page.
fn composer_suggestion_position(
    textarea: &web_sys::HtmlTextAreaElement,
) -> Option<(f64, f64, f64)> {
    let (x, y, line_height, width) = composer_caret_viewport(textarea)?;
    let document = web_sys::window()?.document()?;
    let anchor = document
        .query_selector(".composer-suggestions-anchor")
        .ok()
        .flatten()?
        .get_bounding_client_rect();
    let mut left = x - anchor.left();
    let max_left = anchor.width() - width - 4.0;
    if left > max_left {
        left = max_left.max(0.0);
    }
    let top = y + line_height + 2.0 - anchor.top();
    Some((left, top, width))
}

fn cancel_composer_suggest_timer(timer: RwSignal<Option<i32>>) {
    if let Some(id) = timer.get_untracked() {
        timer.set(None);
        if let Some(window) = web_sys::window() {
            let _ = window.clear_timeout_with_handle(id);
        }
    }
}

fn clear_composer_suggestions(
    timer: RwSignal<Option<i32>>,
    generation: RwSignal<u32>,
    set_kind: WriteSignal<Option<String>>,
    set_items: WriteSignal<Vec<Value>>,
    set_index: WriteSignal<usize>,
    set_range: WriteSignal<Option<(u32, u32)>>,
) {
    generation.update(|value| *value = value.wrapping_add(1));
    cancel_composer_suggest_timer(timer);
    set_kind.set(None);
    set_items.set(Vec::new());
    set_index.set(0);
    set_range.set(None);
}

#[allow(clippy::too_many_arguments)]
fn request_composer_suggestions(
    text: &str,
    cursor: u32,
    session: Option<Session>,
    timer: RwSignal<Option<i32>>,
    generation: RwSignal<u32>,
    set_kind: WriteSignal<Option<String>>,
    set_items: WriteSignal<Vec<Value>>,
    set_index: WriteSignal<usize>,
    set_range: WriteSignal<Option<(u32, u32)>>,
) {
    cancel_composer_suggest_timer(timer);
    let Some((start, end, sigil, query)) = composer_token_at(text, cursor) else {
        clear_composer_suggestions(
            timer,
            generation,
            set_kind,
            set_items,
            set_index,
            set_range,
        );
        return;
    };
    let Some(session) = session else {
        clear_composer_suggestions(
            timer,
            generation,
            set_kind,
            set_items,
            set_index,
            set_range,
        );
        return;
    };
    let this_generation = generation.get_untracked().wrapping_add(1);
    generation.set(this_generation);
    set_kind.set(Some(sigil.to_string()));
    set_range.set(Some((start, end)));
    set_index.set(0);
    set_items.set(Vec::new());
    let full_query = format!("{sigil}{query}");
    let callback = Closure::<dyn FnMut()>::new(move || {
        let session = session.clone();
        let full_query = full_query.clone();
        spawn_local(async move {
            let result = async {
                let mut client =
                    Client::from_session(&session.relay, &session.actor, &session.token)?;
                client.suggest(&full_query).await
            }
            .await;
            if generation.get_untracked() != this_generation {
                return;
            }
            match result {
                Ok(value) => {
                    let items = if sigil == '@' {
                        value["accounts"].as_array().cloned().unwrap_or_default()
                    } else {
                        value["hashtags"].as_array().cloned().unwrap_or_default()
                    };
                    set_index.set(0);
                    set_items.set(items);
                }
                Err(_) => set_items.set(Vec::new()),
            }
        });
    });
    if let Some(window) = web_sys::window() {
        if let Ok(id) = window.set_timeout_with_callback_and_timeout_and_arguments_0(
            callback.as_ref().unchecked_ref(),
            180,
        ) {
            timer.set(Some(id));
        }
    }
    callback.forget();
}

#[allow(clippy::too_many_arguments)]
fn accept_composer_suggestion(
    content: ReadSignal<String>,
    set_content: WriteSignal<String>,
    range: Option<(u32, u32)>,
    sigil: char,
    item: &Value,
    timer: RwSignal<Option<i32>>,
    generation: RwSignal<u32>,
    set_kind: WriteSignal<Option<String>>,
    set_items: WriteSignal<Vec<Value>>,
    set_index: WriteSignal<usize>,
    set_range: WriteSignal<Option<(u32, u32)>>,
) {
    let Some((start, end)) = range else {
        return;
    };
    let replacement = match sigil {
        '@' => item["handle"]
            .as_str()
            .map(str::trim)
            .filter(|handle| !handle.is_empty())
            .map(str::to_string)
            .unwrap_or_default(),
        '#' => {
            let tag = item["tag"].as_str().unwrap_or("").trim_start_matches('#');
            if tag.is_empty() {
                return;
            }
            format!("#{tag}")
        }
        _ => return,
    };
    let text = content.get_untracked();
    let start_byte = utf16_to_byte(&text, start);
    let end_byte = utf16_to_byte(&text, end);
    if start_byte > end_byte || end_byte > text.len() {
        return;
    }
    let trailing_space = text[end_byte..]
        .chars()
        .next()
        .map(char::is_whitespace)
        .unwrap_or(true);
    let insertion = if trailing_space {
        replacement
    } else {
        format!("{replacement} ")
    };
    let mut updated = String::with_capacity(text.len() + insertion.len());
    updated.push_str(&text[..start_byte]);
    updated.push_str(&insertion);
    updated.push_str(&text[end_byte..]);
    let cursor = byte_to_utf16(&updated, start_byte + insertion.len());
    set_content.set(updated);
    clear_composer_suggestions(
        timer,
        generation,
        set_kind,
        set_items,
        set_index,
        set_range,
    );
    let callback = Closure::<dyn FnMut()>::new(move || {
        if let Some(textarea) = composer_textarea_element() {
            let _ = textarea.focus();
            let _ = textarea.set_selection_range(cursor, cursor);
        }
    });
    if let Some(window) = web_sys::window() {
        let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
            callback.as_ref().unchecked_ref(),
            0,
        );
    }
    callback.forget();
}

fn search_accounts(
    session: Option<Session>,
    query: String,
    set_results: WriteSignal<Vec<Value>>,
    set_statuses: WriteSignal<Vec<Value>>,
    set_hashtags: WriteSignal<Vec<Value>>,
    set_status: WriteSignal<String>,
) {
    let generation = SEARCH_GEN.with(|cell| {
        let next = cell.get().wrapping_add(1);
        cell.set(next);
        next
    });
    if query.trim().is_empty() {
        set_results.set(Vec::new());
        set_statuses.set(Vec::new());
        set_hashtags.set(Vec::new());
        set_status.set(String::new());
        return;
    }
    let Some(session) = session else {
        return;
    };
    spawn_local(async move {
        let result = async {
            let mut client = Client::from_session(&session.relay, &session.actor, &session.token)?;
            client.search_all(&query).await
        }
        .await;
        if SEARCH_GEN.with(|cell| cell.get()) != generation {
            return;
        }
        match result {
            Ok(value) => {
                let accounts = value["items"].as_array().cloned().unwrap_or_default();
                let statuses = value["statuses"].as_array().cloned().unwrap_or_default();
                let hashtags = value["hashtags"].as_array().cloned().unwrap_or_default();
                let empty = accounts.is_empty() && statuses.is_empty() && hashtags.is_empty();
                set_results.set(accounts);
                set_statuses.set(statuses);
                set_hashtags.set(hashtags);
                set_status.set(if empty {
                    "Aucun résultat.".to_string()
                } else {
                    String::new()
                });
            }
            Err(error) => set_status.set(format!("Erreur : {error}")),
        }
    });
}

fn toggle_follow_account(
    session: Option<Session>,
    actor: String,
    label: String,
    currently_following: bool,
    set_status: WriteSignal<String>,
    set_items: WriteSignal<Vec<Value>>,
    follow_states: RwSignal<HashMap<String, bool>>,
    follow_pending: RwSignal<Option<String>>,
) {
    let Some(session) = session else {
        return;
    };
    if follow_pending.get().as_deref() == Some(actor.as_str()) {
        return;
    }
    follow_pending.set(Some(actor.clone()));
    set_status.set(if currently_following {
        "Désabonnement…".to_string()
    } else {
        "Envoi de la demande…".to_string()
    });
    spawn_local(async move {
        let state_actor = actor.clone();
        let result = async {
            let mut client = Client::from_session(&session.relay, &session.actor, &session.token)?;
            if currently_following {
                client.unfollow(&actor).await?;
            } else {
                client.follow(&actor).await?;
                sleep_ms(1800).await;
            }
            client.timeline_for_list(current_timeline_list()).await
        }
        .await;
        follow_pending.set(None);
        match result {
            Ok(items) => {
                set_items.set(items);
                follow_states.update(|states| {
                    states.insert(state_actor, !currently_following);
                });
                set_status.set(if currently_following {
                    format!("Désabonné de {label}.")
                } else {
                    format!("Demande envoyée à {label}.")
                });
            }
            Err(error) => set_status.set(format!("Erreur : {error}")),
        }
    });
}

fn thread_query() -> Option<String> {
    let search = web_sys::window()?.location().search().ok()?;
    url::form_urlencoded::parse(search.trim_start_matches('?').as_bytes())
        .find(|(key, _)| key == "thread")
        .map(|(_, value)| value.into_owned())
}

fn thread_href(id: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("thread", id)
        .finish();
    format!("?{query}")
}

fn thread_server_href(id: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("id", id)
        .finish();
    format!("{}/discussion?{query}", default_relay().trim_end_matches('/'))
}

fn push_thread_url(id: &str) {
    let href = thread_href(id);
    if let Some(window) = web_sys::window() {
        if let Ok(history) = window.history() {
            let _ = history.push_state_with_url(&JsValue::NULL, "", Some(&href));
        }
    }
}

fn replace_app_url() {
    if let Some(window) = web_sys::window() {
        if let Ok(history) = window.history() {
            let path = window
                .location()
                .pathname()
                .unwrap_or_else(|_| "/".to_string());
            let _ = history.replace_state_with_url(&JsValue::NULL, "", Some(&path));
        }
    }
}

fn close_confirmation_window() {
    if let Some(window) = web_sys::window() {
        let _ = window.close();
        // Certains navigateurs refusent window.close() sur un onglet ouvert par
        // un lien ; ce second essai suffit souvent à fermer la fenêtre.
        let _ = js_sys::eval("window.open('', '_self'); window.close();");
    }
}

fn close_thread(set_open: WriteSignal<bool>, set_pushed: WriteSignal<bool>, pushed: bool) {
    set_open.set(false);
    if pushed {
        if let Some(window) = web_sys::window() {
            if let Ok(history) = window.history() {
                let _ = history.back();
            }
        }
        set_pushed.set(false);
    } else {
        replace_app_url();
    }
}

fn email_confirm_query() -> Option<(String, String)> {
    let search = web_sys::window()?.location().search().ok()?;
    let params = url::form_urlencoded::parse(search.trim_start_matches('?').as_bytes());
    for (key, value) in params {
        if key == "email_login" {
            return Some((value.into_owned(), "login".to_string()));
        }
        if key == "email_link" {
            return Some((value.into_owned(), "link".to_string()));
        }
    }
    None
}

async fn apply_email_confirmation(
    value: &Value,
    session: RwSignal<Option<Session>>,
    screen: RwSignal<Screen>,
    _local_identities: RwSignal<Vec<Session>>,
) -> String {
    let actor = value["actor"].as_str().unwrap_or("").to_string();
    let token = value["token"].as_str().unwrap_or("").to_string();
    let purpose = value["purpose"].as_str().unwrap_or("");
    if actor.is_empty() || token.is_empty() {
        return "Adresse confirmée, mais session serveur absente. Redemande un lien."
            .to_string();
    }
    let stored = Session {
        relay: default_relay(),
        actor,
        token,
    };
    if let Err(error) = session_save(&stored).await {
        return format!("Session non enregistrée : {error}");
    }
    session.set(Some(stored));
    screen.set(Screen::Unlocked);
    if purpose == "link" {
        "Adresse confirmée.".to_string()
    } else {
        "Connexion confirmée.".to_string()
    }
}

fn email_confirmation_key(token: &str) -> String {
    format!("fedivers-email-confirmed-{token}")
}

fn publish_email_confirmation(token: &str, value: &Value) {
    if let Some(storage) = storage() {
        let payload = serde_json::json!({
            "email": value.get("email").cloned().unwrap_or(Value::Null),
            "actor": value.get("actor").cloned().unwrap_or(Value::Null),
            "purpose": value.get("purpose").cloned().unwrap_or(Value::Null),
            "token": value.get("token").cloned().unwrap_or(Value::Null),
        });
        let _ = storage.set_item(
            &email_confirmation_key(token),
            &payload.to_string(),
        );
    }
}

#[allow(clippy::too_many_arguments)]
async fn confirm_and_apply_email(
    token: String,
    kind: String,
    code: Option<String>,
    browser: Option<String>,
    close_on_success: bool,
    session: RwSignal<Option<Session>>,
    screen: RwSignal<Screen>,
    local_identities: RwSignal<Vec<Session>>,
    set_email_confirm_token: WriteSignal<Option<(String, String)>>,
    set_email_confirm_need_code: WriteSignal<bool>,
    set_email_confirm_status: WriteSignal<String>,
    show_toast: Option<Callback<String>>,
) {
    let relay = default_relay();
    match Client::confirm_email(&relay, &token, code.as_deref(), browser.as_deref()).await {
        Ok(value) => {
            publish_email_confirmation(&token, &value);
            if close_on_success {
                close_confirmation_window();
            }
            let message =
                apply_email_confirmation(&value, session, screen, local_identities).await;
            set_email_confirm_status.set(message.clone());
            set_email_confirm_need_code.set(false);
            set_email_confirm_token.set(Some((token, kind)));
            if let Some(toast) = show_toast {
                toast.run(message);
            }
            replace_app_url();
            scroll_to_top();
        }
        Err(error) => {
            let text = error.to_string();
            if text.to_lowercase().contains("code") {
                set_email_confirm_token.set(Some((token, kind)));
                set_email_confirm_need_code.set(true);
                let message =
                    "Entre le code de confirmation indiqué dans le message."
                        .to_string();
                set_email_confirm_status.set(message.clone());
                if let Some(toast) = show_toast {
                    toast.run(message);
                }
            } else {
                set_email_confirm_token.set(Some((token, kind)));
                set_email_confirm_need_code.set(false);
                let message = format!("Lien de confirmation invalide : {text}");
                set_email_confirm_status.set(message.clone());
                if let Some(toast) = show_toast {
                    toast.run(message);
                }
                replace_app_url();
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn start_email_confirmation_poll(
    token: String,
    kind: String,
    code: Option<String>,
    browser: Option<String>,
    session: RwSignal<Option<Session>>,
    screen: RwSignal<Screen>,
    local_identities: RwSignal<Vec<Session>>,
    set_email_confirm_token: WriteSignal<Option<(String, String)>>,
    set_email_confirm_need_code: WriteSignal<bool>,
    set_email_confirm_status: WriteSignal<String>,
    show_toast: Option<Callback<String>>,
) {
    EMAIL_POLL.with(|slot| {
        if let Some((_, handle)) = slot.borrow_mut().take() {
            if let Some(window) = web_sys::window() {
                let _ = window.clear_interval_with_handle(handle);
            }
        }
    });
    let key = email_confirmation_key(&token);
    let processed = Rc::new(Cell::new(false));
    let token_cb = token.clone();
    let kind_cb = kind.clone();
    let callback = Closure::<dyn FnMut()>::new(move || {
        if processed.get() {
            return;
        }
        let Some(storage) = storage() else {
            return;
        };
        let Some(raw) = storage.get_item(&key).ok().flatten() else {
            return;
        };
        processed.set(true);
        let _ = storage.remove_item(&key);
        let _ = storage.remove_item("fedivers-email-pending");
        EMAIL_POLL.with(|slot| {
            if let Some((_, handle)) = slot.borrow_mut().take() {
                if let Some(window) = web_sys::window() {
                    let _ = window.clear_interval_with_handle(handle);
                }
            }
        });
        let value: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
        if value.get("actor").and_then(Value::as_str).is_some()
            && value.get("token").and_then(Value::as_str).is_some()
        {
            let token_async = token_cb.clone();
            let kind_async = kind_cb.clone();
            let show_toast = show_toast.clone();
            spawn_local(async move {
                let message =
                    apply_email_confirmation(&value, session, screen, local_identities).await;
                set_email_confirm_status.set(message.clone());
                set_email_confirm_need_code.set(false);
                set_email_confirm_token.set(Some((token_async, kind_async)));
                if let Some(toast) = show_toast {
                    toast.run(message);
                }
                replace_app_url();
                scroll_to_top();
            });
        } else {
            let token_async = token_cb.clone();
            let kind_async = kind_cb.clone();
            let code_async = code.clone();
            let browser_async = browser.clone();
            let show_toast = show_toast.clone();
            spawn_local(async move {
                confirm_and_apply_email(
                    token_async,
                    kind_async,
                    code_async,
                    browser_async,
                    false,
                    session,
                    screen,
                    local_identities,
                    set_email_confirm_token,
                    set_email_confirm_need_code,
                    set_email_confirm_status,
                    show_toast,
                )
                .await;
            });
        }
    });
    if let Some(window) = web_sys::window() {
        if let Ok(handle) = window.set_interval_with_callback_and_timeout_and_arguments_0(
            callback.as_ref().unchecked_ref(),
            600,
        ) {
            EMAIL_POLL.with(|slot| {
                *slot.borrow_mut() = Some((token, handle));
            });
        }
    }
    callback.forget();
}

fn profile_query() -> Option<String> {
    let search = web_sys::window()?.location().search().ok()?;
    url::form_urlencoded::parse(search.trim_start_matches('?').as_bytes())
        .find(|(key, _)| key == "profile")
        .map(|(_, value)| value.into_owned())
}

fn push_profile_url(actor: &str) {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("profile", actor)
        .finish();
    if let Some(window) = web_sys::window() {
        if let Ok(history) = window.history() {
            let _ = history.push_state_with_url(&JsValue::NULL, "", Some(&format!("?{query}")));
        }
    }
}

fn close_profile(set_open: WriteSignal<bool>, set_pushed: WriteSignal<bool>, pushed: bool) {
    set_open.set(false);
    if pushed {
        if let Some(window) = web_sys::window() {
            if let Ok(history) = window.history() {
                let _ = history.back();
            }
        }
        set_pushed.set(false);
    } else {
        replace_app_url();
    }
}

#[allow(clippy::too_many_arguments)]
fn open_profile(
    session: Option<Session>,
    actor: String,
    push: bool,
    set_open: WriteSignal<bool>,
    set_actor: WriteSignal<Option<String>>,
    set_data: WriteSignal<Option<Value>>,
    set_status: WriteSignal<String>,
    set_pushed: WriteSignal<bool>,
) {
    let Some(session) = session else {
        return;
    };
    if push {
        push_profile_url(&actor);
        set_pushed.set(true);
    } else {
        set_pushed.set(false);
    }
    set_open.set(true);
    set_actor.set(Some(actor.clone()));
    set_data.set(None);
    set_status.set("Chargement du profil…".to_string());
    spawn_local(async move {
        let result = async {
            let mut client = Client::from_session(&session.relay, &session.actor, &session.token)?;
            client.profile(&actor).await
        }
        .await;
        match result {
            Ok(profile) => {
                set_data.set(Some(profile));
                set_status.set(String::new());
            }
            Err(error) => set_status.set(format!("Profil indisponible : {error}")),
        }
    });
}

fn is_actor_link(href: &str) -> bool {
    let Ok(url) = url::Url::parse(href) else {
        return false;
    };
    let segments: Vec<&str> = url
        .path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    (segments.len() == 2
        && matches!(segments[0], "users" | "profile" | "u" | "user" | "accounts"))
        || (segments.len() == 1
            && (segments[0].starts_with('@') || segments[0].starts_with('~')))
}

fn first_url(text: &str) -> Option<String> {
    let mut best: Option<(usize, String)> = None;
    for scheme in ["https://", "http://"] {
        if let Some(position) = text.find(scheme) {
            let rest = &text[position..];
            let end = rest
                .find(|c: char| c.is_whitespace() || matches!(c, ')' | '>' | '"' | '<' | ']'))
                .unwrap_or(rest.len());
            let candidate = rest[..end].trim_end_matches(|c: char| matches!(c, '.' | ',' | ';' | '!' | '?'));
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

fn hashtag_href(tag: &str) -> String {
    let raw = tag.trim_start_matches('#');
    let encoded: String = url::form_urlencoded::byte_serialize(raw.as_bytes()).collect();
    format!("{}/tags/{encoded}", default_relay().trim_end_matches('/'))
}

fn is_local_hashtag_href(href: &str) -> bool {
    href.starts_with(&format!("{}/tags/", default_relay().trim_end_matches('/')))
}

fn hashtag_query() -> Option<String> {
    let search = web_sys::window()?.location().search().ok()?;
    url::form_urlencoded::parse(search.trim_start_matches('?').as_bytes())
        .find(|(key, _)| key == "hashtag")
        .map(|(_, value)| value.into_owned())
}

fn html_to_edit_text(html: &str) -> String {
    let prepared = html
        .replace("</p>", "\n\n")
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n");
    html_to_text(&prepared).trim().to_string()
}

fn hashtag_from_link(href: &str) -> Option<String> {
    if let Some(query) = href.strip_prefix('?') {
        for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
            if key == "hashtag" && !value.is_empty() {
                return Some(value.into_owned());
            }
        }
    }
    let url = url::Url::parse(href).ok()?;
    let segments: Vec<&str> = url
        .path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    let raw = match segments.as_slice() {
        ["tags", tag] | ["tag", tag] | ["hashtag", tag] => *tag,
        _ => return None,
    };
    if raw.is_empty() {
        return None;
    }
    let decoded = url::form_urlencoded::parse(format!("x={raw}").as_bytes())
        .next()
        .map(|(_, value)| value.to_string())
        .unwrap_or_else(|| raw.to_string());
    Some(format!("#{decoded}"))
}

fn link_from_event(event: &web_sys::MouseEvent) -> Option<String> {
    let target = event.target()?;
    let element = target.dyn_into::<web_sys::Element>().ok()?;
    let anchor = element.closest("a").ok().flatten()?;
    anchor.get_attribute("href")
}

async fn sleep_ms(ms: i32) {
    let promise = js_sys::Promise::new(&mut |resolve, _reject| {
        if let Some(window) = web_sys::window() {
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
        }
    });
    let _ = JsFuture::from(promise).await;
}

fn post_object_from_items(items: &[Value], id: &str) -> Option<Value> {
    for item in items {
        if item["type"].as_str() == Some("Create")
            && item["object"]["id"].as_str() == Some(id)
        {
            return item.get("object").cloned();
        }
        if item["type"].as_str() == Some("Announce") {
            if let Some(object) = item.get("_object") {
                if object["id"].as_str() == Some(id) {
                    return Some(object.clone());
                }
            }
        }
        if item["type"].as_str() == Some("Note") && item["id"].as_str() == Some(id) {
            return Some(item.clone());
        }
    }
    None
}

fn css_attr_escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn capture_thread_scroll_anchor() -> Option<(String, f64)> {
    let document = web_sys::window()?.document()?;
    let panel = document.query_selector(".thread-panel").ok().flatten()?;
    let panel_rect = panel.get_bounding_client_rect();
    let posts = document
        .query_selector_all(".thread-post[data-thread-post]")
        .ok()?;
    for index in 0..posts.length() {
        let Some(node) = posts.item(index) else {
            continue;
        };
        let Ok(element) = node.dyn_into::<web_sys::Element>() else {
            continue;
        };
        let rect = element.get_bounding_client_rect();
        if rect.bottom() > panel_rect.top() + 1.0 && rect.top() < panel_rect.bottom() - 1.0 {
            let id = element.get_attribute("data-thread-post")?;
            return Some((id, rect.top()));
        }
    }
    None
}

fn restore_thread_scroll_anchor(anchor: &(String, f64)) {
    let Some(document) = web_sys::window().and_then(|window| window.document()) else {
        return;
    };
    let selector = format!(
        ".thread-post[data-thread-post=\"{}\"]",
        css_attr_escape(&anchor.0)
    );
    let Some(node) = document.query_selector(&selector).ok().flatten() else {
        return;
    };
    let delta = node.get_bounding_client_rect().top() - anchor.1;
    if delta.abs() < 0.5 {
        return;
    }
    for container_selector in [".thread-panel", ".thread-overlay"] {
        let Some(element) = document
            .query_selector(container_selector)
            .ok()
            .flatten()
        else {
            continue;
        };
        let Ok(html) = element.dyn_into::<web_sys::HtmlElement>() else {
            continue;
        };
        if html.scroll_height() > html.client_height() + 1 {
            html.set_scroll_top(html.scroll_top().saturating_add(delta.round() as i32));
            break;
        }
    }
}

fn animate_new_thread_posts(ids: HashSet<String>) {
    if ids.is_empty() {
        return;
    }
    let callback = Closure::<dyn FnMut()>::new(move || {
        let Some(document) = web_sys::window().and_then(|window| window.document()) else {
            return;
        };
        let mut nodes = Vec::new();
        for id in &ids {
            let selector = format!(
                ".thread-post[data-thread-post=\"{}\"]",
                css_attr_escape(id)
            );
            if let Some(element) = document.query_selector(&selector).ok().flatten() {
                let class = element.get_attribute("class").unwrap_or_default();
                if !class.split_whitespace().any(|part| part == "arriving") {
                    let _ = element.set_attribute("class", &format!("{class} arriving"));
                }
                nodes.push(element);
            }
        }
        if nodes.is_empty() {
            return;
        }
        let cleanup = Closure::<dyn FnMut()>::new(move || {
            for element in &nodes {
                let class = element.get_attribute("class").unwrap_or_default();
                let cleaned = class
                    .split_whitespace()
                    .filter(|part| *part != "arriving")
                    .collect::<Vec<_>>()
                    .join(" ");
                let _ = element.set_attribute("class", &cleaned);
            }
        });
        if let Some(window) = web_sys::window() {
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
                cleanup.as_ref().unchecked_ref(),
                850,
            );
        }
        cleanup.forget();
    });
    if let Some(window) = web_sys::window() {
        let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
            callback.as_ref().unchecked_ref(),
            0,
        );
    }
    callback.forget();
}

fn load_thread(
    session: Option<Session>,
    id: String,
    push: bool,
    initial: Option<Value>,
    set_open: WriteSignal<bool>,
    set_items: WriteSignal<Vec<Value>>,
    set_focus: WriteSignal<Option<String>>,
    set_status: WriteSignal<String>,
    set_pushed: WriteSignal<bool>,
) {
    let Some(session) = session else {
        return;
    };
    if push {
        push_thread_url(&id);
        set_pushed.set(true);
    } else {
        set_pushed.set(false);
    }
    let generation = THREAD_FETCH_GEN.with(|slot| {
        let next = slot.get().wrapping_add(1);
        slot.set(next);
        next
    });
    let initial_id = initial
        .as_ref()
        .and_then(|item| item["id"].as_str().map(str::to_string));
    let has_initial = initial.is_some();
    set_open.set(true);
    set_focus.set(Some(id.clone()));
    set_items.set(initial.into_iter().collect());
    set_status.set("Chargement de la discussion…".to_string());
    if let Some(initial_id) = &initial_id {
        animate_new_thread_posts(HashSet::from([initial_id.clone()]));
    }
    spawn_local(async move {
        let Ok(mut client) =
            Client::from_session(&session.relay, &session.actor, &session.token)
        else {
            set_status.set("Erreur : session invalide".to_string());
            return;
        };
        let mut last_ids: Vec<String> = initial_id.iter().cloned().collect();
        let mut last_id_set: HashSet<String> = initial_id.iter().cloned().collect();
        loop {
            let result = client.thread_progress(&id).await;
            if THREAD_FETCH_GEN.with(|slot| slot.get()) != generation {
                return;
            }
            match result {
                Ok(value) => {
                    let items = value["items"].as_array().cloned().unwrap_or_default();
                    let complete = value["complete"].as_bool().unwrap_or(true);
                    let error = value["error"].as_str().map(str::to_string);
                    let ids: Vec<String> = items
                        .iter()
                        .filter_map(|item| item["id"].as_str().map(str::to_string))
                        .collect();
                    if (!ids.is_empty() && ids != last_ids)
                        || (complete && !has_initial && ids.is_empty())
                    {
                        let fresh: HashSet<String> = ids
                            .iter()
                            .filter(|id| !last_id_set.contains(*id))
                            .cloned()
                            .collect();
                        last_id_set = ids.iter().cloned().collect();
                        last_ids = ids;
                        let anchor = capture_thread_scroll_anchor();
                        set_items.set(items);
                        if let Some(anchor) = anchor {
                            restore_thread_scroll_anchor(&anchor);
                            let anchor_for_timeout = anchor.clone();
                            let callback = Closure::<dyn FnMut()>::new(move || {
                                restore_thread_scroll_anchor(&anchor_for_timeout);
                            });
                            if let Some(window) = web_sys::window() {
                                let _ = window
                                    .set_timeout_with_callback_and_timeout_and_arguments_0(
                                        callback.as_ref().unchecked_ref(),
                                        0,
                                    );
                            }
                            callback.forget();
                        }
                        animate_new_thread_posts(fresh);
                    }
                    if complete {
                        if let Some(error) = error {
                            set_status.set(format!("Erreur : {error}"));
                        } else {
                            set_status.set(String::new());
                        }
                        break;
                    }
                }
                Err(error) => {
                    let message = error.to_string();
                    if message.contains("401") || message.contains("jeton invalide") {
                        set_status.set("__SESSION_EXPIRED__".to_string());
                    } else {
                        set_status.set(format!("Erreur : {message}"));
                    }
                    break;
                }
            }
            sleep_ms(300).await;
            if THREAD_FETCH_GEN.with(|slot| slot.get()) != generation {
                return;
            }
        }
    });
}

fn refresh_thread_in_place(
    session: Option<Session>,
    id: String,
    set_items: WriteSignal<Vec<Value>>,
) {
    let Some(session) = session else {
        return;
    };
    spawn_local(async move {
        let panel_scroll = web_sys::window()
            .and_then(|window| window.document())
            .and_then(|document| document.query_selector(".thread-panel").ok().flatten())
            .map(|panel| panel.scroll_top());
        let result = async {
            let mut client = Client::from_session(&session.relay, &session.actor, &session.token)?;
            client.thread(&id).await
        }
        .await;
        if let Ok(items) = result {
            set_items.set(items);
            if let Some(scroll_top) = panel_scroll {
                let window = web_sys::window();
                let document = window.as_ref().and_then(|window| window.document());
                if let (Some(window), Some(document)) = (window, document) {
                    let restore = Closure::<dyn FnMut()>::new(move || {
                        if let Ok(Some(panel)) = document.query_selector(".thread-panel") {
                            panel.set_scroll_top(scroll_top);
                        }
                    });
                    let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
                        restore.as_ref().unchecked_ref(),
                        0,
                    );
                    restore.forget();
                }
            }
        }
    });
}

fn open_lightbox(
    images: Vec<(String, String)>,
    index: usize,
    set_images: WriteSignal<Vec<(String, String)>>,
    set_index: WriteSignal<usize>,
) {
    if images.is_empty() {
        return;
    }
    let index = index.min(images.len() - 1);
    set_images.set(images);
    set_index.set(index);
}

fn embedded_post(
    quote: Value,
    label: &'static str,
    open_profile: Callback<String>,
    open_hashtag: Callback<String>,
    set_lightbox_images: WriteSignal<Vec<(String, String)>>,
    set_lightbox_index: WriteSignal<usize>,
) -> impl IntoView {
    let author = quote
        .get("attributedTo")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let handle = actor_handle(&author);
    let initial = handle
        .chars()
        .next()
        .unwrap_or('?')
        .to_uppercase()
        .to_string();
    let icon = quote
        .get("_actor")
        .and_then(|actor| actor.get("icon"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let display_name = actor_display_name(quote.get("_actor"));
    let author_view = match display_name {
        Some(name) => view! { <span class="author-name">{name}</span> }.into_any(),
        None => view! { {format!("@{handle}")} }.into_any(),
    };
    let content_html = quote
        .get("content")
        .and_then(Value::as_str)
        .map(|html| display_html(html, quote.get("_mentions")))
        .unwrap_or_default();
    let images = post_images(&quote);
    let author_for_href = author.clone();
    let author_for_click = author.clone();
    let profile_for_author = open_profile.clone();
    let profile_for_content = open_profile;
    let hashtag_for_content = open_hashtag;
    let avatar = match icon {
        Some(src) => view! {
            <img class="avatar small" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
        }
        .into_any(),
        None => view! {
            <span class="avatar avatar-fallback small">{initial}</span>
        }
        .into_any(),
    };

    view! {
        <div class="quote-card">
            <div class="quote-head">
                {avatar}
                <a
                    class="author"
                    href=author_for_href
                    data-account=author_for_click.clone()
                    on:click=move |ev| {
                        ev.prevent_default();
                        ev.stop_propagation();
                        profile_for_author.run(author_for_click.clone());
                    }
                >
                    {author_view}
                </a>
                <span class="quote-label">{label}</span>
            </div>
            <PostContent
                html=content_html
                open_profile=profile_for_content
                open_hashtag=hashtag_for_content
            />
            {quote.get("_preview").cloned().map(|preview| view! { <LinkPreview preview=preview /> })}
            {(!images.is_empty()).then(|| {
                let gallery = images.clone();
                view! {
                <div class="media-grid">
                    {images.into_iter().enumerate().map(|(index, (image_url, alt))| {
                        let href = image_url.clone();
                        let gallery = gallery.clone();
                        view! {
                            <a
                                href=href
                                on:click=move |ev| {
                                    ev.prevent_default();
                                    ev.stop_propagation();
                                    open_lightbox(gallery.clone(), index, set_lightbox_images, set_lightbox_index);
                                }
                            >
                                <img src=image_url alt=alt loading="lazy" referrerpolicy="no-referrer" />
                            </a>
                        }
                    }).collect_view()}
                </div>
                }
            })}
        </div>
    }
}

fn post_visibility(object: &Value) -> &'static str {
    const PUBLIC: &str = "https://www.w3.org/ns/activitystreams#Public";
    fn has(value: &Value, needle: &str) -> bool {
        value
            .as_array()
            .map(|items| items.iter().any(|item| item.as_str() == Some(needle)))
            .unwrap_or(false)
    }
    let to = object.get("to").unwrap_or(&Value::Null);
    let cc = object.get("cc").unwrap_or(&Value::Null);
    if has(to, PUBLIC) {
        "Public"
    } else if has(cc, PUBLIC) {
        "Non listé"
    } else if has(
        to,
        &format!(
            "{}/followers",
            object["attributedTo"].as_str().unwrap_or("")
        ),
    ) || has(
        cc,
        &format!(
            "{}/followers",
            object["attributedTo"].as_str().unwrap_or("")
        ),
    ) {
        "Abonnés"
    } else {
        "Direct"
    }
}

fn show_meta_detail(
    title: &str,
    text: String,
    set_open: WriteSignal<bool>,
    set_title: WriteSignal<String>,
    set_items: WriteSignal<Vec<Value>>,
    set_status: WriteSignal<String>,
) {
    set_title.set(title.to_string());
    set_items.set(Vec::new());
    set_status.set(text);
    set_open.set(true);
}

#[allow(clippy::too_many_arguments)]
fn load_reactions(
    session: RwSignal<Option<Session>>,
    object: String,
    kind: &'static str,
    title: &'static str,
    set_open: WriteSignal<bool>,
    set_title: WriteSignal<String>,
    set_items: WriteSignal<Vec<Value>>,
    set_status: WriteSignal<String>,
    set_count: WriteSignal<u64>,
) {
    let Some(stored) = session.get() else {
        return;
    };
    set_title.set(title.to_string());
    set_items.set(Vec::new());
    set_status.set("Chargement…".to_string());
    set_open.set(true);
    spawn_local(async move {
        let result = async {
            let mut client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
            client.reactions(&object, kind).await
        }
        .await;
        match result {
            Ok(items) => {
                let empty = items.is_empty();
                let count = items.len() as u64;
                set_count.update(|current| {
                    if count > *current {
                        *current = count;
                    }
                });
                set_items.set(items);
                set_status.set(if empty {
                    "Aucun résultat.".to_string()
                } else {
                    String::new()
                });
            }
            Err(error) => set_status.set(format!("Erreur : {error}")),
        }
    });
}

fn cancel_reaction_hover_timer(timer: RwSignal<Option<i32>>) {
    if let Some(id) = timer.get_untracked() {
        timer.set(None);
        if let Some(window) = web_sys::window() {
            let _ = window.clear_timeout_with_handle(id);
        }
    }
}

fn schedule_reaction_hover_hide(
    timer: RwSignal<Option<i32>>,
    set_kind: WriteSignal<Option<String>>,
) {
    cancel_reaction_hover_timer(timer);
    let callback = Closure::<dyn FnMut()>::new(move || {
        set_kind.set(None);
        timer.set(None);
    });
    if let Some(window) = web_sys::window() {
        if let Ok(id) = window.set_timeout_with_callback_and_timeout_and_arguments_0(
            callback.as_ref().unchecked_ref(),
            500,
        ) {
            timer.set(Some(id));
        }
    }
    callback.forget();
}

fn load_reaction_hover(
    session: RwSignal<Option<Session>>,
    object: String,
    kind: &'static str,
    cache: Rc<RefCell<HashMap<String, Vec<Value>>>>,
    set_kind: WriteSignal<Option<String>>,
    set_items: WriteSignal<Vec<Value>>,
    set_status: WriteSignal<String>,
    set_count: WriteSignal<u64>,
) {
    set_kind.set(Some(kind.to_string()));
    if let Some(items) = cache.borrow().get(kind).cloned() {
        let count = items.len() as u64;
        set_count.update(|current| {
            if count > *current {
                *current = count;
            }
        });
        set_items.set(items);
        set_status.set(String::new());
        return;
    }
    let Some(stored) = session.get() else {
        return;
    };
    set_items.set(Vec::new());
    set_status.set("Chargement…".to_string());
    spawn_local(async move {
        let result = async {
            let mut client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
            client.reactions(&object, kind).await
        }
        .await;
        match result {
            Ok(items) => {
                let count = items.len() as u64;
                set_count.update(|current| {
                    if count > *current {
                        *current = count;
                    }
                });
                cache.borrow_mut().insert(kind.to_string(), items.clone());
                set_items.set(items);
                set_status.set(String::new());
            }
            Err(error) => set_status.set(format!("Erreur : {error}")),
        }
    });
}

fn reaction_hover_panel(
    kind: &'static str,
    title: &'static str,
    hover_kind: ReadSignal<Option<String>>,
    hover_items: ReadSignal<Vec<Value>>,
    hover_status: ReadSignal<String>,
    open_profile: Callback<String>,
    hide_timer: RwSignal<Option<i32>>,
    set_kind: WriteSignal<Option<String>>,
) -> impl IntoView {
    view! {
        {move || (hover_kind.get().as_deref() == Some(kind)).then(|| {
            let items = hover_items.get();
            let status = hover_status.get();
            view! {
                <div
                    class="reaction-hover-card"
                    on:click=|ev| ev.stop_propagation()
                    on:mouseenter=move |_| cancel_reaction_hover_timer(hide_timer)
                    on:mouseleave=move |_| schedule_reaction_hover_hide(
                        hide_timer,
                        set_kind,
                    )
                >
                    <strong>{title}</strong>
                    <p class="status">{status}</p>
                    <div class="reaction-list">
                        {items.into_iter().map(|item| {
                            let actor = item["actor"].as_str().unwrap_or("").to_string();
                            let handle = item["handle"].as_str().unwrap_or("").to_string();
                            let name = item["name"]
                                .as_str()
                                .map(str::trim)
                                .filter(|name| !name.is_empty())
                                .map(str::to_string)
                                .unwrap_or_else(|| handle.clone());
                            let icon = item["icon"].as_str().map(str::to_string);
                            let initial = handle
                                .trim_start_matches('@')
                                .chars()
                                .next()
                                .unwrap_or('?')
                                .to_uppercase()
                                .to_string();
                            let avatar = match icon {
                                Some(src) => view! {
                                    <img class="avatar" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                                }
                                .into_any(),
                                None => view! {
                                    <span class="avatar avatar-fallback">{initial}</span>
                                }
                                .into_any(),
                            };
                            let actor_for_click = actor.clone();
                            let open_profile = open_profile.clone();
                            view! {
                                <button
                                    class="reaction-row"
                                    data-account=actor_for_click.clone()
                                    on:click=move |_| {
                                        open_profile.run(actor_for_click.clone());
                                    }
                                >
                                    {avatar}
                                    <span class="who">
                                        <span class="name">{name}</span>
                                    </span>
                                </button>
                            }
                        }).collect_view()}
                    </div>
                </div>
            }
        })}
    }
}

#[component]
fn PostMeta(
    object: Value,
    session: RwSignal<Option<Session>>,
    set_items: WriteSignal<Vec<Value>>,
    open_profile: Callback<String>,
    open_thread: Callback<String>,
    open_reply: Callback<(String, String, String)>,
    open_quote: Callback<(String, String)>,
    reply_count: Option<u64>,
    initial_boost_id: Option<String>,
    initially_boosted: bool,
) -> impl IntoView {
    let object_id = object
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let author = object
        .get("attributedTo")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let replies = reply_count.unwrap_or_else(|| {
        object
            .pointer("/replies/totalItems")
            .and_then(Value::as_u64)
            .unwrap_or(0)
    });
    let initial_shares = object
        .pointer("/shares/totalItems")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let initial_likes = object
        .pointer("/likes/totalItems")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let (shares, set_shares) = signal(initial_shares);
    let (likes, set_likes) = signal(initial_likes);
    let visibility = post_visibility(&object);
    let language = object
        .get("contentMap")
        .and_then(Value::as_object)
        .and_then(|map| map.keys().next())
        .cloned();
    let edited = object
        .get("updated")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|updated| object.get("published").and_then(Value::as_str) != Some(updated));

    let initially_liked = object.get("_likedByMe").and_then(Value::as_bool).unwrap_or(false);
    let initial_like_id = object
        .get("_likeId")
        .and_then(Value::as_str)
        .map(str::to_string);
    let initial_boost_id = initial_boost_id.or_else(|| {
        object
            .get("_boostAnnounceId")
            .and_then(Value::as_str)
            .map(str::to_string)
    });
    let initially_boosted =
        initially_boosted || object.get("_boostedByMe").and_then(Value::as_bool).unwrap_or(false);
    let (liked, set_liked) = signal(initially_liked);
    let (like_id, set_like_id) = signal(initial_like_id);
    let (boosted, set_boosted) = signal(initially_boosted);
    let (boost_id, set_boost_id) = signal(initial_boost_id);
    let (like_pending, set_like_pending) = signal(false);
    let (boost_pending, set_boost_pending) = signal(false);
    let show_toast = use_context::<Callback<String>>();
    let open_edit = use_context::<Callback<(String, String)>>();
    let edit_object_id = object_id.clone();
    let edit_content = object
        .get("content")
        .and_then(Value::as_str)
        .map(html_to_edit_text)
        .unwrap_or_default();
    let (status, set_status) = signal(String::new());
    let (detail_open, set_detail_open) = signal(false);
    let meta_panel_ref = NodeRef::<leptos::html::Section>::new();
    Effect::new(move |_| {
        if detail_open.get() {
            if let Some(panel) = meta_panel_ref.get() {
                let _ = panel.focus();
            }
        }
    });
    let (detail_title, set_detail_title) = signal(String::new());
    let (detail_items, set_detail_items) = signal(Vec::<Value>::new());
    let (detail_status, set_detail_status) = signal(String::new());

    let like_object = object_id.clone();
    let like_author = author.clone();
    let boost_object = object_id.clone();
    let boost_author = author.clone();
    let can_act = !object_id.is_empty() && !author.is_empty();
    let reply_object = object_id.clone();
    let reply_author = author.clone();
    let reply_visibility = match visibility {
        "Public" => "public",
        "Non listé" => "unlisted",
        "Abonnés" => "followers",
        _ => "direct",
    }
    .to_string();
    let on_reply = move |_| {
        open_reply.run((
            reply_object.clone(),
            reply_author.clone(),
            reply_visibility.clone(),
        ));
    };

    let on_like = move |_| {
        let Some(stored) = session.get() else {
            return;
        };
        if like_pending.get() {
            return;
        }
        let object = like_object.clone();
        let author = like_author.clone();
        let was_liked = liked.get();
        let existing_id = like_id.get();
        set_liked.set(!was_liked);
        set_like_pending.set(true);
        set_status.set(String::new());
        let show_toast = show_toast.clone();
        spawn_local(async move {
            let result = async {
                let client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                if was_liked {
                    let Some(like_id) = existing_id else {
                        anyhow::bail!("identifiant du favori introuvable");
                    };
                    client.unlike(&like_id, &object, &author).await?;
                    Ok::<Option<String>, anyhow::Error>(None)
                } else {
                    let response = client.like(&object, &author).await?;
                    Ok(response["id"].as_str().map(str::to_string))
                }
            }
            .await;
            set_like_pending.set(false);
            match result {
                Ok(new_id) => {
                    if was_liked {
                        set_like_id.set(None);
                    } else {
                        set_like_id.set(new_id);
                    }
                }
                Err(error) => {
                    set_liked.set(was_liked);
                    if let Some(toast) = show_toast {
                        toast.run(format!(
                            "Impossible de {} : {error}",
                            if was_liked { "retirer le favori" } else { "ajouter le favori" }
                        ));
                    }
                }
            }
        });
    };

    let quote_object = object_id.clone();
    let quote_author = author.clone();
    let on_quote = move |_| {
        open_quote.run((quote_object.clone(), quote_author.clone()));
    };
    let delete_object = object_id.clone();
    let delete_author = author.clone();
    let is_own_author = move || {
        session
            .get()
            .map(|stored| stored.actor == delete_author)
            .unwrap_or(false)
    };
    let on_delete = move |_| {
        let Some(stored) = session.get() else {
            return;
        };
        let confirmed = web_sys::window()
            .and_then(|window| {
                window
                    .confirm_with_message("Supprimer ce message ?")
                    .ok()
            })
            .unwrap_or(false);
        if !confirmed {
            return;
        }
        let object = delete_object.clone();
        set_status.set("Suppression…".to_string());
        spawn_local(async move {
            let result = async {
                let mut client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                client.delete(&object).await?;
                client.timeline_for_list(current_timeline_list()).await
            }
            .await;
            match result {
                Ok(items) => {
                    set_items.set(items);
                    set_status.set("Message supprimé.".to_string());
                }
                Err(error) => set_status.set(format!("Erreur : {error}")),
            }
        });
    };
    let delete_cb = Callback::new(move |_: ()| on_delete(()));

    let on_boost = move |_| {
        let Some(stored) = session.get() else {
            return;
        };
        if boost_pending.get() {
            return;
        }
        let object = boost_object.clone();
        let author = boost_author.clone();
        let was_boosted = boosted.get();
        let existing_id = boost_id.get();
        set_boosted.set(!was_boosted);
        set_boost_pending.set(true);
        set_status.set(String::new());
        let show_toast = show_toast.clone();
        spawn_local(async move {
            let result = async {
                let mut client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                let new_id = if was_boosted {
                    let Some(announce_id) = existing_id else {
                        anyhow::bail!("identifiant du partage introuvable");
                    };
                    client.unboost(&announce_id, &object, &author).await?;
                    None
                } else {
                    let response = client.boost(&object, &author).await?;
                    Some(response["id"].as_str().map(str::to_string))
                };
                if let Ok(items) = client.timeline_for_list(current_timeline_list()).await {
                    set_items.set(items);
                }
                Ok::<Option<String>, anyhow::Error>(new_id.flatten())
            }
            .await;
            set_boost_pending.set(false);
            match result {
                Ok(new_id) => {
                    if was_boosted {
                        set_boost_id.set(None);
                        set_status.set("Partage annulé".to_string());
                    } else {
                        set_boost_id.set(new_id);
                        set_status.set("Partagé".to_string());
                    }
                }
                Err(error) => {
                    set_boosted.set(was_boosted);
                    if let Some(toast) = show_toast {
                        toast.run(format!(
                            "Impossible de {} : {error}",
                            if was_boosted { "annuler le partage" } else { "partager" }
                        ));
                    }
                }
            }
        });
    };

    let replies_object = object_id.clone();
    let shares_object = object_id.clone();
    let likes_object = object_id.clone();
    let shares_hover_object = object_id.clone();
    let likes_hover_object = object_id.clone();
    let visibility_detail = format!("Visibilité : {visibility}");
    let share_title = "Partages";
    let like_title = "Favoris";
    let (hover_kind, set_hover_kind) = signal(None::<String>);
    let (hover_items, set_hover_items) = signal(Vec::<Value>::new());
    let (hover_status, set_hover_status) = signal(String::new());
    let hover_cache = Rc::new(RefCell::new(HashMap::<String, Vec<Value>>::new()));
    let shares_hover_cache = hover_cache.clone();
    let likes_hover_cache = hover_cache;
    let hover_hide_timer = RwSignal::new(None::<i32>);
    let shares_enter_timer = hover_hide_timer;
    let shares_leave_timer = hover_hide_timer;
    let likes_enter_timer = hover_hide_timer;
    let likes_leave_timer = hover_hide_timer;
    let shares_panel_timer = hover_hide_timer;
    let likes_panel_timer = hover_hide_timer;

    view! {
        <div class="post-stats" on:click=|ev| ev.stop_propagation()>
            <button
                class="stat-button"
                title="Détails de la visibilité"
                on:click=move |_| show_meta_detail(
                    "Visibilité",
                    visibility_detail.clone(),
                    set_detail_open,
                    set_detail_title,
                    set_detail_items,
                    set_detail_status,
                )
            >
                {visibility}
            </button>
            <button
                class="stat-button"
                on:click=move |_| open_thread.run(replies_object.clone())
            >
                {move || {
                    let value = replies + 0;
                    format!("{value} réponse{}", if value > 1 { "s" } else { "" })
                }}
            </button>
            <span
                class="stat-hover-wrap"
                on:mouseenter=move |_| {
                    cancel_reaction_hover_timer(shares_enter_timer);
                    load_reaction_hover(
                        session,
                        shares_hover_object.clone(),
                        "shares",
                        shares_hover_cache.clone(),
                        set_hover_kind,
                        set_hover_items,
                        set_hover_status,
                        set_shares,
                    );
                }
                on:mouseleave=move |_| {
                    schedule_reaction_hover_hide(shares_leave_timer, set_hover_kind)
                }
            >
                <button
                    class="stat-button"
                    on:click=move |_| load_reactions(
                        session,
                        shares_object.clone(),
                        "shares",
                        share_title,
                        set_detail_open,
                        set_detail_title,
                        set_detail_items,
                        set_detail_status,
                        set_shares,
                    )
                >
                    {move || {
                        let delta = if initially_boosted {
                            if boosted.get() { 0 } else { -1 }
                        } else if boosted.get() {
                            1
                        } else {
                            0
                        };
                        let value = (shares.get() as i64 + delta).max(0) as u64;
                        format!("{value} partage{}", if value > 1 { "s" } else { "" })
                    }}
                </button>
                {reaction_hover_panel(
                    "shares",
                    "Partages",
                    hover_kind,
                    hover_items,
                    hover_status,
                    open_profile.clone(),
                    shares_panel_timer,
                    set_hover_kind,
                )}
            </span>
            <span
                class="stat-hover-wrap"
                on:mouseenter=move |_| {
                    cancel_reaction_hover_timer(likes_enter_timer);
                    load_reaction_hover(
                        session,
                        likes_hover_object.clone(),
                        "likes",
                        likes_hover_cache.clone(),
                        set_hover_kind,
                        set_hover_items,
                        set_hover_status,
                        set_likes,
                    );
                }
                on:mouseleave=move |_| {
                    schedule_reaction_hover_hide(likes_leave_timer, set_hover_kind)
                }
            >
                <button
                    class="stat-button"
                    on:click=move |_| load_reactions(
                        session,
                        likes_object.clone(),
                        "likes",
                        like_title,
                        set_detail_open,
                        set_detail_title,
                        set_detail_items,
                        set_detail_status,
                        set_likes,
                    )
                >
                    {move || {
                        let delta = if initially_liked {
                            if liked.get() { 0 } else { -1 }
                        } else if liked.get() {
                            1
                        } else {
                            0
                        };
                        let value = (likes.get() as i64 + delta).max(0) as u64;
                        format!("{value} favori{}", if value > 1 { "s" } else { "" })
                    }}
                </button>
                {reaction_hover_panel(
                    "likes",
                    "Favoris",
                    hover_kind,
                    hover_items,
                    hover_status,
                    open_profile.clone(),
                    likes_panel_timer,
                    set_hover_kind,
                )}
            </span>
            {language.map(|language| {
                let text = format!("Langue du message : {language}");
                view! {
                    <button
                        class="stat-button stat-language"
                        on:click=move |_| show_meta_detail(
                            "Langue",
                            text.clone(),
                            set_detail_open,
                            set_detail_title,
                            set_detail_items,
                            set_detail_status,
                        )
                    >
                        {language}
                    </button>
                }
            })}
            {edited.map(|updated| {
                let text = format!("Modifié {}", relative_time(&updated));
                view! {
                    <button
                        class="stat-button"
                        title=updated
                        on:click=move |_| show_meta_detail(
                            "Message modifié",
                            text.clone(),
                            set_detail_open,
                            set_detail_title,
                            set_detail_items,
                            set_detail_status,
                        )
                    >
                        "modifié"
                    </button>
                }
            })}
            <span class="post-actions">
            <button
                class="post-action reply"
                disabled=!can_act
                title="Répondre"
                aria-label="Répondre"
                on:click=on_reply
            >
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                    stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="M9 17 4 12l5-5"></path>
                    <path d="M4 12h10a6 6 0 0 1 6 6v1"></path>
                </svg>
            </button>
            <button
                class="post-action like"
                class:active=move || liked.get()
                disabled=move || !can_act || like_pending.get()
                title=move || if liked.get() { "Aimé" } else { "Aimer" }
                aria-label=move || if liked.get() { "Aimé" } else { "Aimer" }
                on:click=on_like
            >
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                    stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="M20.84 4.61a5.5 5.5 0 0 0-7.78 0L12 5.67l-1.06-1.06a5.5 5.5 0 0 0-7.78 7.78L12 21.23l8.84-8.84a5.5 5.5 0 0 0 0-7.78z"></path>
                </svg>
            </button>
            <button
                class="post-action boost"
                class:active=move || boosted.get()
                disabled=move || !can_act || boost_pending.get()
                title=move || if boosted.get() { "Annuler le partage" } else { "Partager" }
                aria-label=move || if boosted.get() { "Annuler le partage" } else { "Partager" }
                on:click=on_boost
            >
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                    stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="m17 1 4 4-4 4"></path>
                    <path d="M3 11V9a4 4 0 0 1 4-4h14"></path>
                    <path d="m7 23-4-4 4-4"></path>
                    <path d="M21 13v2a4 4 0 0 1-4 4H3"></path>
                </svg>
            </button>
            <button
                class="post-action quote"
                disabled=!can_act
                title="Citer"
                aria-label="Citer"
                on:click=on_quote
            >
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                    stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="M7 7h4v4c0 3-1.5 5-4 6"></path>
                    <path d="M15 7h4v4c0 3-1.5 5-4 6"></path>
                </svg>
            </button>
            {move || is_own_author().then(|| {
                let edit_id_for_btn = edit_object_id.clone();
                let edit_content_for_btn = edit_content.clone();
                view! {
                <button
                    class="post-action edit"
                    disabled=!can_act
                    title="Modifier"
                    aria-label="Modifier"
                    on:click=move |_| {
                        if let Some(callback) = open_edit.clone() {
                            callback.run((edit_id_for_btn.clone(), edit_content_for_btn.clone()));
                        }
                    }
                >
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                        stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <path d="M12 20h9"></path>
                        <path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z"></path>
                    </svg>
                </button>
                <button
                    class="post-action delete"
                    disabled=!can_act
                    title="Supprimer"
                    aria-label="Supprimer"
                    on:click=move |_| delete_cb.run(())
                >
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                        stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <path d="M3 6h18"></path>
                        <path d="M8 6V4h8v2"></path>
                        <path d="M19 6l-1 14H6L5 6"></path>
                        <path d="M10 11v6"></path>
                        <path d="M14 11v6"></path>
                    </svg>
                </button>
            }})}
            </span>
            <span class="action-status">{move || status.get()}</span>
        </div>
        {move || detail_open.get().then(|| {
            let items = detail_items.get();
            view! {
                <div
                    class="meta-overlay"
                    on:click=move |_| set_detail_open.set(false)
                    on:keydown=move |ev: web_sys::KeyboardEvent| {
                        if ev.key() == "Escape" {
                            ev.stop_propagation();
                            ev.prevent_default();
                            set_detail_open.set(false);
                        }
                    }
                >
                    <section class="meta-panel" node_ref=meta_panel_ref tabindex="-1" on:click=|ev| ev.stop_propagation()>
                        <header class="thread-head">
                            <h2>{move || detail_title.get()}</h2>
                            <button on:click=move |_| set_detail_open.set(false)>"Fermer"</button>
                        </header>
                        <p class="status">{move || detail_status.get()}</p>
                        <div class="reaction-list">
                            {items.into_iter().map(|item| {
                                let actor = item["actor"].as_str().unwrap_or("").to_string();
                                let handle = item["handle"].as_str().unwrap_or("").to_string();
                                let name = item["name"]
                                    .as_str()
                                    .map(str::trim)
                                    .filter(|name| !name.is_empty())
                                    .map(str::to_string)
                                    .unwrap_or_else(|| handle.clone());
                                let icon = item["icon"].as_str().map(str::to_string);
                                let initial = handle
                                    .trim_start_matches('@')
                                    .chars()
                                    .next()
                                    .unwrap_or('?')
                                    .to_uppercase()
                                    .to_string();
                                let avatar = match icon {
                                    Some(src) => view! {
                                        <img class="avatar" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                                    }
                                    .into_any(),
                                    None => view! {
                                        <span class="avatar avatar-fallback">{initial}</span>
                                    }
                                    .into_any(),
                                };
                                let actor_for_click = actor.clone();
                                let open_profile = open_profile.clone();
                                view! {
                                    <button
                                        class="reaction-row"
                                        data-account=actor_for_click.clone()
                                        on:click=move |_| {
                                            set_detail_open.set(false);
                                            open_profile.run(actor_for_click.clone());
                                        }
                                    >
                                        {avatar}
                                        <span class="who">
                                            <span class="name">{name}</span>
                                        </span>
                                    </button>
                                }
                            }).collect_view()}
                        </div>
                    </section>
                </div>
            }
        })}
    }
}

fn popularity(object: &Value, loaded_replies: &HashMap<String, u64>) -> u64 {
    let likes = object
        .pointer("/likes/totalItems")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let shares = object
        .pointer("/shares/totalItems")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let declared_replies = object
        .pointer("/replies/totalItems")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let replies = object
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| loaded_replies.get(id).copied())
        .unwrap_or(0);
    likes + shares + replies.max(declared_replies)
}

fn thread_branch(
    object: Value,
    children: &HashMap<String, Vec<Value>>,
    focus: &str,
    open_profile: Callback<String>,
    open_hashtag: Callback<String>,
    open_thread: Callback<String>,
    open_reply: Callback<(String, String, String)>,
    open_quote: Callback<(String, String)>,
    session: RwSignal<Option<Session>>,
    set_items: WriteSignal<Vec<Value>>,
    set_lightbox_images: WriteSignal<Vec<(String, String)>>,
    set_lightbox_index: WriteSignal<usize>,
    depth: usize,
    in_branch: bool,
    allow_open_thread: bool,
) -> AnyView {
    let id = object
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if object.get("_missing").and_then(Value::as_bool) == Some(true) {
        let kids_count = children.get(&id).map_or(0, Vec::len);
        let single_child = kids_count == 1;
        let child_in_branch = in_branch || kids_count > 1;
        let child_views = children.get(&id).map(|kids| {
            kids.iter()
                .cloned()
                .map(|child| {
                    thread_branch(
                        child,
                        children,
                        focus,
                        open_profile.clone(),
                        open_hashtag.clone(),
                        open_thread.clone(),
                        open_reply.clone(),
                        open_quote.clone(),
                        session,
                        set_items,
                        set_lightbox_images,
                        set_lightbox_index,
                        depth + 1,
                        child_in_branch,
                        allow_open_thread,
                    )
                })
                .collect_view()
        });
        return view! {
            <div class="thread-node" class:root=depth == 0>
                <article class="post thread-post missing" data-thread-post=id.clone()>
                    <p class="reply-context">"Message parent introuvable ou supprimé."</p>
                </article>
                {child_views.map(|views| view! {
                    <div class="thread-children" class:single=single_child>{views}</div>
                })}
            </div>
        }
        .into_any();
    }

    let author = object
        .get("attributedTo")
        .and_then(Value::as_str)
        .unwrap_or("");
    let handle = actor_handle(author);
    let initial = handle
        .chars()
        .next()
        .unwrap_or('?')
        .to_uppercase()
        .to_string();
    let icon = object
        .get("_actor")
        .and_then(|actor| actor.get("icon"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let display_name = actor_display_name(object.get("_actor"));
    let author_view = match display_name {
        Some(name) => view! { <span class="author-name">{name}</span> }.into_any(),
        None => view! { {format!("@{handle}")} }.into_any(),
    };
    let avatar = match icon {
        Some(src) => view! {
            <img class="avatar" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
        }
        .into_any(),
        None => view! {
            <span class="avatar avatar-fallback">{initial}</span>
        }
        .into_any(),
    };
    let quote = object.get("_quote").cloned();
    let content_html = object
        .get("content")
        .and_then(Value::as_str)
        .map(|html| display_html(html, object.get("_mentions")))
        .unwrap_or_default();
    let published = object
        .get("published")
        .and_then(Value::as_str)
        .unwrap_or("");
    let images = post_images(&object);
    let direct_replies = children
        .get(&id)
        .map(|items| items.len() as u64)
        .filter(|count| *count > 0);
    let has_children = children.get(&id).is_some();
    let (collapsed, set_collapsed) = signal(false);
    let class = format!(
        "post thread-post{}{}",
        if id == focus { " focus" } else { "" },
        if has_children { " has-children" } else { "" },
    );
    let element_id = if id == focus { "thread-focus" } else { "" };
    let id_for_click = id.clone();
    let author_for_href = author.to_string();
    let author_for_click = author_for_href.clone();
    let profile_for_content = open_profile.clone();
    let profile_for_author = open_profile.clone();
    let hashtag_for_content = open_hashtag.clone();
    let meta_open_thread = if allow_open_thread {
        open_thread.clone()
    } else {
        Callback::new(|_| {})
    };
    let kids_count = children.get(&id).map_or(0, Vec::len);
    let single_child = kids_count == 1;
    let child_in_branch = in_branch || kids_count > 1;
    let child_views = children.get(&id).map(|kids| {
        let views = kids
            .iter()
            .cloned()
            .map(|child| {
                thread_branch(
                    child,
                    children,
                    focus,
                    open_profile.clone(),
                    open_hashtag.clone(),
                    open_thread.clone(),
                    open_reply.clone(),
                    open_quote.clone(),
                    session,
                    set_items,
                    set_lightbox_images,
                    set_lightbox_index,
                    depth + 1,
                    child_in_branch,
                    allow_open_thread,
                )
            })
            .collect_view();
        view! {
            <div class="thread-children" class:collapsed=move || collapsed.get() class:single=single_child>{views}</div>
        }
        .into_any()
    });

    view! {
        <div
            class="thread-node"
            class:root=depth == 0
            class:has-children=has_children
            class:collapsed=move || collapsed.get()
        >
            {has_children.then(|| view! {
                <button
                    class="thread-collapse"
                    title=move || if collapsed.get() { "Déplier les réponses" } else { "Replier les réponses" }
                    aria-label=move || if collapsed.get() { "Déplier les réponses" } else { "Replier les réponses" }
                    aria-expanded=move || (!collapsed.get()).to_string()
                    on:click=move |ev| {
                        ev.stop_propagation();
                        set_collapsed.update(|value| *value = !*value);
                    }
                >
                    {move || if collapsed.get() { "+" } else { "−" }}
                </button>
            })}
            <article
                id=element_id
                class=class
                data-thread-post=id.clone()
                on:click=move |ev| {
                    if !allow_open_thread || link_from_event(&ev).is_some() {
                        return;
                    }
                    open_thread.run(id_for_click.clone());
                }
            >
                <div class="thread-body">
                <header class="post-head">
                    <div class="post-author">
                        {avatar}
                        <a
                            class="author"
                            href=author_for_href
                            data-account=author_for_click.clone()
                            on:click=move |ev| {
                                ev.prevent_default();
                                ev.stop_propagation();
                                profile_for_author.run(author_for_click.clone());
                            }
                        >
                            {author_view}
                        </a>
                    </div>
                    <RelativeTime iso=published.to_string() />
                </header>
                {match object.get("_thread_summary").and_then(Value::as_array).cloned() {
                    Some(summary) if !summary.is_empty() => view! {
                        <div class="thread-summary" on:click=|ev| ev.stop_propagation()>
                            <span class="thread-summary-title">"Discussion"</span>
                            <div class="thread-summary-list">
                                {summary.into_iter().map(|entry| {
                                    let id = entry["id"].as_str().unwrap_or("").to_string();
                                    let actor = entry["actor"].as_str().unwrap_or("").to_string();
                                    let name = entry["name"]
                                        .as_str()
                                        .map(str::trim)
                                        .filter(|name| !name.is_empty())
                                        .map(str::to_string)
                                        .unwrap_or_else(|| actor_address(&actor));
                                    let icon = entry["icon"].as_str().map(str::to_string);
                                    let excerpt = entry["excerpt"].as_str().unwrap_or("").to_string();
                                    let current = entry["current"].as_bool().unwrap_or(false);
                                    let href = thread_server_href(&id);
                                    let initial = name
                                        .chars()
                                        .next()
                                        .unwrap_or('?')
                                        .to_uppercase()
                                        .to_string();
                                    let avatar = match icon {
                                        Some(src) => view! {
                                            <img class="avatar small" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                                        }
                                        .into_any(),
                                        None => view! {
                                            <span class="avatar avatar-fallback small">{initial}</span>
                                        }
                                        .into_any(),
                                    };
                                    view! {
                                        <a
                                            class="thread-summary-item"
                                            class:current=current
                                            href=href
                                            data-account=actor
                                            on:click=|ev| ev.stop_propagation()
                                        >
                                            {avatar}
                                            <span class="thread-summary-text">
                                                <strong>{name}</strong>
                                                <span class="thread-summary-excerpt">{excerpt}</span>
                                            </span>
                                        </a>
                                    }
                                }).collect_view()}
                            </div>
                        </div>
                    }
                    .into_any(),
                    // Dans l'overlay de discussion, on est déjà dans le fil :
                    // inutile de rappeler qu'il faut cliquer pour l'ouvrir.
                    _ => ().into_any(),
                }}
                <PostContent
                    html=content_html
                    open_profile=profile_for_content
                    open_hashtag=hashtag_for_content
                />
                {quote.map(|quote| embedded_post(quote, "Citation", open_profile.clone(), open_hashtag.clone(), set_lightbox_images, set_lightbox_index))}
                {object.get("_preview").cloned().map(|preview| view! { <LinkPreview preview=preview /> })}
                {(!images.is_empty()).then(|| {
                    let gallery = images.clone();
                    view! {
                    <div class="media-grid">
                        {images.into_iter().enumerate().map(|(index, (image_url, alt))| {
                            let href = image_url.clone();
                            let gallery = gallery.clone();
                            view! {
                                <a
                                    href=href
                                    on:click=move |ev| {
                                        ev.prevent_default();
                                        ev.stop_propagation();
                                        open_lightbox(gallery.clone(), index, set_lightbox_images, set_lightbox_index);
                                    }
                                >
                                    <img src=image_url alt=alt loading="lazy" referrerpolicy="no-referrer" />
                                </a>
                            }
                        }).collect_view()}
                    </div>
                    }
                })}
                <PostMeta
                    object=object.clone()
                    session=session
                    set_items=set_items
                    open_profile=open_profile.clone()
                    open_thread=meta_open_thread
                    open_reply=open_reply.clone()
                    open_quote=open_quote.clone()
                    reply_count=direct_replies
                    initial_boost_id=None
                    initially_boosted=false
                />
                </div>
            </article>
            {child_views}
        </div>
    }
    .into_any()
}

fn thread_items_view(
    items: Vec<Value>,
    focus: &str,
    open_profile: Callback<String>,
    open_hashtag: Callback<String>,
    open_thread: Callback<String>,
    open_reply: Callback<(String, String, String)>,
    open_quote: Callback<(String, String)>,
    session: RwSignal<Option<Session>>,
    set_items: WriteSignal<Vec<Value>>,
    set_lightbox_images: WriteSignal<Vec<(String, String)>>,
    set_lightbox_index: WriteSignal<usize>,
    allow_open_thread: bool,
) -> impl IntoView {
    let ids: HashSet<String> = items
        .iter()
        .filter_map(|item| item.get("id").and_then(Value::as_str).map(str::to_string))
        .collect();
    let mut children: HashMap<String, Vec<Value>> = HashMap::new();
    let mut roots = Vec::new();
    for item in items {
        let id = item.get("id").and_then(Value::as_str).map(str::to_string);
        let parent = item
            .get("inReplyTo")
            .and_then(Value::as_str)
            .map(str::to_string);
        match parent {
            Some(parent) if ids.contains(&parent) => {
                children.entry(parent).or_default().push(item);
            }
            _ => roots.push(item),
        }
    }

    // Réponses triées par popularité : mentions J'aime + partages +
    // réponses directes. À score égal, la plus ancienne passe d'abord pour
    // garder un fil stable entre deux chargements.
    let loaded_replies: HashMap<String, u64> = children
        .iter()
        .map(|(id, items)| (id.clone(), items.len() as u64))
        .collect();
    for items in children.values_mut() {
        items.sort_by(|a, b| {
            popularity(b, &loaded_replies)
                .cmp(&popularity(a, &loaded_replies))
                .then_with(|| {
                    let published_a = a.get("published").and_then(Value::as_str).unwrap_or("");
                    let published_b = b.get("published").and_then(Value::as_str).unwrap_or("");
                    published_a.cmp(published_b)
                })
        });
    }

    roots
        .into_iter()
        .map(|root| {
            thread_branch(
                root,
                &children,
                focus,
                open_profile.clone(),
                open_hashtag.clone(),
                open_thread.clone(),
                open_reply.clone(),
                open_quote.clone(),
                session,
                set_items,
                set_lightbox_images,
                set_lightbox_index,
                0,
                false,
                allow_open_thread,
            )
        })
        .collect_view()
}

fn refresh(
    session: Option<Session>,
    set_items: WriteSignal<Vec<Value>>,
    set_status: WriteSignal<String>,
) {
    let Some(session) = session else {
        set_items.set(Vec::new());
        return;
    };
    set_status.set("Chargement…".to_string());
    spawn_local(async move {
        let result = async {
            let mut client = Client::from_session(&session.relay, &session.actor, &session.token)?;
            client.timeline_for_list(current_timeline_list()).await
        }
        .await;
        match result {
            Ok(items) => {
                set_items.set(items);
                set_status.set(String::new());
            }
            Err(error) => set_status.set(format!("Erreur : {error}")),
        }
    });
}

fn load_notifications(
    session: Option<Session>,
    set_items: WriteSignal<Vec<Value>>,
    set_unread: WriteSignal<u64>,
) {
    let Some(stored) = session else {
        set_items.set(Vec::new());
        set_unread.set(0);
        return;
    };
    spawn_local(async move {
        let result = async {
            let mut client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
            client.notifications().await
        }
        .await;
        if let Ok(value) = result {
            set_items.set(value["items"].as_array().cloned().unwrap_or_default());
            set_unread.set(value["unread"].as_u64().unwrap_or(0));
        }
    });
}

fn load_notifications_count(session: Option<Session>, set_unread: WriteSignal<u64>) {
    let Some(stored) = session else {
        set_unread.set(0);
        return;
    };
    spawn_local(async move {
        if let Ok(mut client) = Client::from_session(&stored.relay, &stored.actor, &stored.token) {
            if let Ok(unread) = client.notifications_unread().await {
                set_unread.set(unread);
            }
        }
    });
}

fn scroll_to_top() {
    if let Some(window) = web_sys::window() {
        let _ = window.scroll_to_with_x_and_y(0.0, 0.0);
    }
}

#[component]
fn App() -> impl IntoView {
    let now_tick = RwSignal::new(js_sys::Date::now() as i64);
    NOW_TICK.with(|slot| *slot.borrow_mut() = Some(now_tick));
    Effect::new(move |_| {
        let Some(window) = web_sys::window() else {
            return;
        };
        let tick = Closure::<dyn FnMut()>::new(move || {
            now_tick.set(js_sys::Date::now() as i64);
        });
        let _ = window.set_interval_with_callback_and_timeout_and_arguments_0(
            tick.as_ref().unchecked_ref(),
            30_000,
        );
        tick.forget();
    });
    let screen = RwSignal::new(Screen::Loading);
    let session = RwSignal::new(None::<Session>);
    let local_identities = RwSignal::new(Vec::<Session>::new());
    let (email_input, set_email_input) = signal(String::new());
    let (email_status, set_email_status) = signal(String::new());
    let (email_login_code, set_email_login_code) = signal(None::<String>);
    let (email_link_input, set_email_link_input) = signal(String::new());
    let (linked_emails, set_linked_emails) = signal(Vec::<Value>::new());
    let (linked_accounts, set_linked_accounts) = signal(Vec::<Value>::new());
    let (email_link_status, set_email_link_status) = signal(String::new());
    let (email_link_code, set_email_link_code) = signal(None::<String>);
    let (email_confirm_token, set_email_confirm_token) = signal(None::<(String, String)>);
    let (email_confirm_need_code, set_email_confirm_need_code) = signal(false);
    let (email_confirm_code, set_email_confirm_code) = signal(String::new());
    let (email_confirm_status, set_email_confirm_status) = signal(String::new());
    let (confirmation_window, set_confirmation_window) = signal(false);

    let (relay, set_relay) = signal(default_relay());
    let (username, set_username) = signal(String::new());
    let (content, set_content) = signal(String::new());
    let (composer_images, set_composer_images) = signal(Vec::<ComposerAttachment>::new());
    let (composer_images_pending, set_composer_images_pending) = signal(false);
    let (edit_id, set_edit_id) = signal(None::<String>);
    let (composer_preview_mode, set_composer_preview_mode) = signal(false);
    let (composer_preview, set_composer_preview) = signal(None::<Value>);
    let (composer_preview_url, set_composer_preview_url) = signal(None::<String>);
    let (composer_visibility, set_composer_visibility) = signal("public".to_string());
    let (composer_suggest_kind, set_composer_suggest_kind) = signal(None::<String>);
    let (composer_suggest_items, set_composer_suggest_items) = signal(Vec::<Value>::new());
    let (composer_suggest_index, set_composer_suggest_index) = signal(0usize);
    let (composer_suggest_range, set_composer_suggest_range) = signal(None::<(u32, u32)>);
    let (composer_suggest_pos, set_composer_suggest_pos) = signal(None::<(f64, f64, f64)>);
    let composer_suggest_generation = RwSignal::new(0u32);
    let composer_suggest_timer = RwSignal::new(None::<i32>);
    let (reply_to, set_reply_to) = signal(None::<String>);
    let (reply_actor, set_reply_actor) = signal(None::<String>);
    let (reply_handle, set_reply_handle) = signal(None::<String>);
    let (quote_to, set_quote_to) = signal(None::<String>);
    let (quote_actor, set_quote_actor) = signal(None::<String>);
    let (quote_handle, set_quote_handle) = signal(None::<String>);
    let (status, set_status) = signal(String::new());
    Effect::new(move |_| {
        if status.get() == "__SESSION_EXPIRED__" {
            set_status.set(String::new());
            session.set(None);
            screen.set(Screen::Setup);
            spawn_local(async move {
                let _ = session_delete(None).await;
            });
            set_email_status.set(
                "Ta session a expiré. Reconnecte-toi avec ton adresse DeltaChat ou courriel."
                    .to_string(),
            );
        }
    });
    let (items, set_items) = signal(Vec::<Value>::new());
    let (lists, set_lists) = signal(Vec::<Value>::new());
    let (lists_open, set_lists_open) = signal(false);
    let (lists_status, set_lists_status) = signal(String::new());
    let (new_list_name, set_new_list_name) = signal(String::new());
    let (manage_list_id, set_manage_list_id) = signal(None::<i64>);
    let (list_add_query, set_list_add_query) = signal(String::new());
    let (list_add_results, set_list_add_results) = signal(Vec::<Value>::new());
    let (list_add_status, set_list_add_status) = signal(String::new());
    let selected_list = RwSignal::new(read_selected_list());
    TIMELINE_LIST.with(|slot| *slot.borrow_mut() = Some(selected_list));
    let (thread_open, set_thread_open) = signal(false);
    let (thread_over_profile, set_thread_over_profile) = signal(false);
    let (thread_items, set_thread_items) = signal(Vec::<Value>::new());
    let (thread_focus, set_thread_focus) = signal(None::<String>);
    let (thread_status, set_thread_status) = signal(String::new());
    let (thread_pushed, set_thread_pushed) = signal(false);
    let (composer_open, set_composer_open) = signal(false);
    Effect::new(move |_| {
        if !composer_open.get() {
            clear_composer_suggestions(
                composer_suggest_timer,
                composer_suggest_generation,
                set_composer_suggest_kind,
                set_composer_suggest_items,
                set_composer_suggest_index,
                set_composer_suggest_range,
            );
        }
    });
    // À l'ouverture du panneau d'édition (ou retour sur l'onglet Écrire),
    // place le focus dans le champ et le curseur en fin de texte.
    Effect::new(move |_| {
        if !composer_open.get() || composer_preview_mode.get() {
            return;
        }
        let callback = Closure::<dyn FnMut()>::new(move || {
            if let Some(textarea) = composer_textarea_element() {
                let end = textarea.value().encode_utf16().count() as u32;
                let _ = textarea.focus();
                let _ = textarea.set_selection_range(end, end);
            }
        });
        if let Some(window) = web_sys::window() {
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
                callback.as_ref().unchecked_ref(),
                0,
            );
        }
        callback.forget();
    });
    let (search_open, set_search_open) = signal(false);
    let search_input_ref = NodeRef::<leptos::html::Input>::new();
    let (profile_open, set_profile_open) = signal(false);
    let (lightbox_images, set_lightbox_images) = signal(Vec::<(String, String)>::new());
    let (lightbox_index, set_lightbox_index) = signal(0usize);
    let (lightbox_zoom, set_lightbox_zoom) = signal(1.0_f64);
    let (lightbox_pan, set_lightbox_pan) = signal((0.0_f64, 0.0_f64));
    let (lightbox_drag, set_lightbox_drag) = signal(None::<(f64, f64, f64, f64)>);
    let lightbox_pointers = RwSignal::new(HashMap::<i32, (f64, f64)>::new());
    let lightbox_pinch = RwSignal::new(None::<(f64, f64)>);
    Effect::new(move |_| {
        let _ = lightbox_images.get();
        let _ = lightbox_index.get();
        set_lightbox_zoom.set(1.0);
        set_lightbox_pan.set((0.0, 0.0));
        set_lightbox_drag.set(None);
        lightbox_pointers.set(HashMap::new());
        lightbox_pinch.set(None);
    });
    let (view_open, set_view_open) = signal(false);
    let (view_actor, set_view_actor) = signal(None::<String>);
    let (view_data, set_view_data) = signal(None::<Value>);
    let (view_status, set_view_status) = signal(String::new());
    let (view_pushed, set_view_pushed) = signal(false);
    let (view_posts, set_view_posts) = signal(Vec::<Value>::new());
    let (view_posts_status, set_view_posts_status) = signal(String::new());
    let (view_following, set_view_following) = signal(Vec::<Value>::new());
    let (view_followers, set_view_followers) = signal(Vec::<Value>::new());
    let (view_relations_status, set_view_relations_status) = signal(String::new());
    let (relations_loaded, set_relations_loaded) = signal(None::<String>);
    let (hover_relation, set_hover_relation) = signal(None::<String>);
    let (view_tab, set_view_tab) = signal("posts".to_string());

    let open_reply_cb = Callback::new(move |(id, actor, visibility): (String, String, String)| {
        set_edit_id.set(None);
        let handle = actor_address(&actor);
        let existing = content.get();
        let text = if existing.trim().is_empty() {
            format!("{handle} ")
        } else if existing.contains(&handle) {
            existing
        } else {
            format!("{handle} {existing}")
        };
        set_content.set(text);
        set_reply_to.set(Some(id));
        set_reply_actor.set(Some(actor));
        set_reply_handle.set(Some(handle));
        set_composer_preview_mode.set(false);
        set_composer_visibility.set(visibility);
        set_composer_open.set(true);
        set_search_open.set(false);
    });

    let open_quote_cb = Callback::new(move |(id, actor): (String, String)| {
        set_edit_id.set(None);
        let handle = actor_address(&actor);
        set_quote_to.set(Some(id));
        set_quote_actor.set(Some(actor));
        set_quote_handle.set(Some(handle));
        set_reply_to.set(None);
        set_reply_actor.set(None);
        set_reply_handle.set(None);
        set_composer_preview_mode.set(false);
        set_composer_visibility.set("public".to_string());
        set_composer_open.set(true);
        set_search_open.set(false);
    });

    Effect::new(move |_| {
        if !composer_preview_mode.get() {
            return;
        }
        let url = first_url(&content.get());
        if url == composer_preview_url.get() {
            return;
        }
        set_composer_preview_url.set(url.clone());
        set_composer_preview.set(None);
        let Some(url) = url else {
            return;
        };
        let Some(stored) = session.get() else {
            return;
        };
        let url_for_check = url.clone();
        spawn_local(async move {
            let result = async {
                let mut client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                client.preview(&url_for_check).await
            }
            .await;
            if composer_preview_url.get().as_deref() == Some(url_for_check.as_str()) {
                if let Ok(preview) = result {
                    if !preview.is_null() {
                        set_composer_preview.set(Some(preview));
                    }
                }
            }
        });
    });

    let open_edit_cb = Callback::new(move |(id, text): (String, String)| {
        set_edit_id.set(Some(id));
        set_reply_to.set(None);
        set_reply_actor.set(None);
        set_reply_handle.set(None);
        set_quote_to.set(None);
        set_quote_actor.set(None);
        set_quote_handle.set(None);
        set_content.set(text);
        set_composer_images.set(Vec::new());
        set_composer_images_pending.set(false);
        set_composer_preview_mode.set(false);
        set_composer_preview.set(None);
        set_composer_preview_url.set(None);
        set_composer_visibility.set("public".to_string());
        set_composer_open.set(true);
        set_search_open.set(false);
    });
    provide_context(open_edit_cb);

    // Après chargement du fil, amène le message cliqué dans la vue.
    Effect::new(move |_| {
        if thread_open.get() && !thread_items.get().is_empty() {
            if let Some(document) = web_sys::window().and_then(|window| window.document()) {
                if let Some(element) = document.get_element_by_id("thread-focus") {
                    element.scroll_into_view();
                }
            }
        }
    });

    Effect::new(move |_| {
        if !view_open.get() {
            return;
        }
        let Some(actor) = view_actor.get() else {
            return;
        };
        let Some(stored) = session.get() else {
            return;
        };
        set_view_posts.set(Vec::new());
        set_view_posts_status.set("Chargement des publications…".to_string());
        load_lists(
            session.get_untracked(),
            set_lists,
            set_lists_status,
            selected_list,
        );
        spawn_local(async move {
            let result = async {
                let mut client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                client.profile_posts(&actor).await
            }
            .await;
            match result {
                Ok(items) => {
                    set_view_posts.set(items);
                    set_view_posts_status.set(String::new());
                }
                Err(error) => set_view_posts_status.set(format!("Erreur : {error}")),
            }
        });
    });
    Effect::new(move |_| {
        if !view_open.get() {
            return;
        }
        let tab = view_tab.get();
        let kind = if let Some(hover) = hover_relation.get() {
            Some(hover)
        } else if tab == "following" || tab == "followers" {
            Some(tab)
        } else {
            None
        };
        let Some(kind) = kind else {
            return;
        };
        let Some(actor) = view_actor.get() else {
            return;
        };
        let Some(stored) = session.get() else {
            return;
        };
        let key = format!("{kind}:{actor}");
        if relations_loaded.get().as_deref() == Some(key.as_str()) {
            return;
        }
        set_relations_loaded.set(Some(key));
        set_view_relations_status.set("Chargement…".to_string());
        spawn_local(async move {
            let result = async {
                let client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                if kind == "following" {
                    client.following(&actor).await
                } else {
                    client.followers(&actor).await
                }
            }
            .await;
            match result {
                Ok(items) => {
                    if kind == "following" {
                        set_view_following.set(items);
                    } else {
                        set_view_followers.set(items);
                    }
                    set_view_relations_status.set(String::new());
                }
                Err(error) => {
                    set_relations_loaded.set(None);
                    set_view_relations_status.set(format!("Erreur : {error}"));
                }
            }
        });
    });

    Effect::new(move |_| {
        if !view_open.get() {
            return;
        }
        let Some(stored) = session.get() else {
            return;
        };
        if view_actor.get().as_deref() != Some(stored.actor.as_str()) {
            return;
        }
        spawn_local(async move {
            if let Ok(mut client) =
                Client::from_session(&stored.relay, &stored.actor, &stored.token)
            {
                if let Ok(items) = client.linked_emails().await {
                    set_linked_emails.set(items);
                }
                if let Ok(items) = client.linked_accounts().await {
                    set_linked_accounts.set(items);
                }
            }
        });
    });

    Effect::new(move |_| {
        if !search_open.get() {
            return;
        }
        if let Some(input) = search_input_ref.get() {
            let _ = input.focus();
        }
    });

    let (search_query, set_search_query) = signal(String::new());
    let (search_results, set_search_results) = signal(Vec::<Value>::new());
    let (search_statuses, set_search_statuses) = signal(Vec::<Value>::new());
    let (search_hashtags, set_search_hashtags) = signal(Vec::<Value>::new());
    let (search_status, set_search_status) = signal(String::new());
    let search_timer = RwSignal::new(None::<i32>);
    let (notifications, set_notifications) = signal(Vec::<Value>::new());
    let (notifications_unread, set_notifications_unread) = signal(0u64);
    let (notifications_open, set_notifications_open) = signal(false);

    // Empêche la page sous-jacente de défiler quand un overlay est ouvert.
    Effect::new(move |_| {
        let locked = thread_open.get()
            || view_open.get()
            || composer_open.get()
            || search_open.get()
            || notifications_open.get()
            || lists_open.get()
            || !lightbox_images.get().is_empty();
        if let Some(body) = web_sys::window()
            .and_then(|window| window.document())
            .and_then(|document| document.body())
        {
            let _ = body
                .style()
                .set_property("overflow", if locked { "hidden" } else { "" });
        }
    });

    Effect::new(move |_| {
        if screen.get() != Screen::Unlocked {
            set_notifications.set(Vec::new());
            set_notifications_unread.set(0);
            set_notifications_open.set(false);
            return;
        }
        set_notifications.set(Vec::new());
        load_notifications_count(session.get(), set_notifications_unread);
    });
    Effect::new(move |_| {
        let Some(window) = web_sys::window() else {
            return;
        };
        let poll = Closure::<dyn FnMut()>::new(move || {
            if screen.get_untracked() == Screen::Unlocked {
                if notifications_open.get_untracked() {
                    load_notifications(
                        session.get_untracked(),
                        set_notifications,
                        set_notifications_unread,
                    );
                } else {
                    load_notifications_count(session.get_untracked(), set_notifications_unread);
                }
            }
        });
        let _ = window.set_interval_with_callback_and_timeout_and_arguments_0(
            poll.as_ref().unchecked_ref(),
            15_000,
        );
        poll.forget();
    });
    Effect::new(move |_| {
        let current_screen = screen.get();
        let stored = session.get();
        if current_screen != Screen::Unlocked {
            set_lists.set(Vec::new());
            set_lists_open.set(false);
            set_manage_list_id.set(None);
            return;
        }
        load_lists(stored, set_lists, set_lists_status, selected_list);
    });
    let follow_states = RwSignal::new(HashMap::<String, bool>::new());
    let follow_pending = RwSignal::new(None::<String>);
    let (profile_name, set_profile_name) = signal(String::new());
    let (profile_summary_html, set_profile_summary_html) = signal(String::new());
    let (profile_summary_text, set_profile_summary_text) = signal(String::new());
    let (profile_avatar, set_profile_avatar) = signal(None::<String>);
    let (profile_header, set_profile_header) = signal(None::<String>);
    let (profile_status, set_profile_status) = signal(String::new());
    let (avatar_bytes, set_avatar_bytes) = signal(None::<Vec<u8>>);
    let (avatar_type, set_avatar_type) = signal(String::new());
    let (avatar_preview, set_avatar_preview) = signal(None::<String>);
    let (avatar_pending, set_avatar_pending) = signal(false);
    let (header_bytes, set_header_bytes) = signal(None::<Vec<u8>>);
    let (header_type, set_header_type) = signal(String::new());
    let (header_preview, set_header_preview) = signal(None::<String>);
    let (header_pending, set_header_pending) = signal(false);
    let (address_copy_status, set_address_copy_status) = signal(String::new());
    let (hover_account, set_hover_account) = signal(None::<String>);
    let (hover_profile, set_hover_profile) = signal(None::<Value>);
    let (hover_status, set_hover_status) = signal(String::new());
    let (hover_pos, set_hover_pos) = signal((0.0_f64, 0.0_f64));
    let hover_cache = Rc::new(RefCell::new(HashMap::<String, Value>::new()));
    let hover_hide_timer: Rc<Cell<Option<i32>>> = Rc::new(Cell::new(None));

    let open_profile_cb = Callback::new(move |actor: String| {
        set_thread_over_profile.set(false);
        set_search_open.set(false);
        set_composer_open.set(false);
        set_notifications_open.set(false);
        set_hover_account.set(None);
        set_hover_profile.set(None);
        set_hover_status.set(String::new());
        open_profile(
            session.get(),
            actor,
            true,
            set_view_open,
            set_view_actor,
            set_view_data,
            set_view_status,
            set_view_pushed,
        );
    });

    let open_thread_cb = Callback::new(move |id: String| {
        set_search_open.set(false);
        set_composer_open.set(false);
        set_notifications_open.set(false);
        set_hover_account.set(None);
        set_hover_profile.set(None);
        set_hover_status.set(String::new());
        set_thread_over_profile.set(view_open.get());
        let initial = post_object_from_items(&items.get_untracked(), &id)
            .or_else(|| post_object_from_items(&thread_items.get_untracked(), &id))
            .or_else(|| post_object_from_items(&view_posts.get_untracked(), &id))
            .or_else(|| post_object_from_items(&search_statuses.get_untracked(), &id));
        load_thread(
            session.get(),
            id,
            true,
            initial,
            set_thread_open,
            set_thread_items,
            set_thread_focus,
            set_thread_status,
            set_thread_pushed,
        );
    });
    let (toast_message, set_toast_message) = signal(None::<String>);
    let toast_token = Arc::new(AtomicU32::new(0));
    let show_toast = Callback::new(move |message: String| {
        set_toast_message.set(Some(message));
        let token = toast_token.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
        let token_check = toast_token.clone();
        let callback = Closure::<dyn FnMut()>::new(move || {
            if token_check.load(Ordering::SeqCst) == token {
                set_toast_message.set(None);
            }
        });
        if let Some(window) = web_sys::window() {
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
                callback.as_ref().unchecked_ref(),
                4000,
            );
        }
        callback.forget();
    });
    provide_context(show_toast);

    Effect::new(move |_| {
        spawn_local(async move {
            if let Some(storage) = storage() {
                if storage.get_item(LEGACY_KEY).ok().flatten().is_some() {
                    let _ = storage.remove_item(LEGACY_KEY);
                }
            }
            match session_load().await {
                Ok(Some(found)) => {
                    let session_for_search = found.clone();
                    session.set(Some(found));
                    screen.set(Screen::Unlocked);
                    if let Some(tag) = hashtag_query() {
                        set_search_query.set(tag.clone());
                        set_search_open.set(true);
                        search_accounts(
                            Some(session_for_search),
                            tag,
                            set_search_results,
                            set_search_statuses,
                            set_search_hashtags,
                            set_search_status,
                        );
                        replace_app_url();
                    }
                }
                Ok(None) => {
                    screen.set(Screen::Setup);
                }
                Err(error) => {
                    set_status.set(format!("Stockage local indisponible : {error}"));
                    screen.set(Screen::Setup);
                }
            }

            let confirming_link = email_confirm_query().is_some();
            if !confirming_link {
                if let Some(storage) = storage() {
                    if let Some(raw) = storage.get_item("fedivers-email-pending").ok().flatten() {
                        if let Ok(pending) = serde_json::from_str::<Value>(&raw) {
                            let token = pending["token"].as_str().unwrap_or("").to_string();
                            let kind = pending["kind"].as_str().unwrap_or("login").to_string();
                            let browser = pending["browser"].as_str().map(str::to_string);
                            if !token.is_empty() {
                                start_email_confirmation_poll(
                                    token,
                                    kind,
                                    None,
                                    browser,
                                    session,
                                    screen,
                                    local_identities,
                                    set_email_confirm_token,
                                    set_email_confirm_need_code,
                                    set_email_confirm_status,
                                    Some(show_toast),
                                );
                            }
                        }
                    }
                }
            }
            if let Some((token, kind)) = email_confirm_query() {
                set_confirmation_window.set(true);
                let browser = storage().and_then(|storage| {
                    storage
                        .get_item(&format!("fedivers-email-browser-{token}"))
                        .ok()
                        .flatten()
                });
                confirm_and_apply_email(
                    token,
                    kind,
                    None,
                    browser,
                    true,
                    session,
                    screen,
                    local_identities,
                    set_email_confirm_token,
                    set_email_confirm_need_code,
                    set_email_confirm_status,
                    Some(show_toast),
                )
                .await;
            }
        });
    });

    Effect::new(move |_| {
        let stored = session.get();
        sync_state(
            stored.clone(),
            set_items,
            set_status,
            set_profile_name,
            set_profile_summary_html,
            set_profile_summary_text,
            set_profile_avatar,
            set_profile_header,
            set_profile_status,
        );
        if let (Some(stored), Some(actor)) = (stored.clone(), profile_query()) {
            open_profile(
                Some(stored),
                actor,
                false,
                set_view_open,
                set_view_actor,
                set_view_data,
                set_view_status,
                set_view_pushed,
            );
        } else if let (Some(stored), Some(id)) = (stored, thread_query()) {
            load_thread(
                Some(stored),
                id,
                false,
                None,
                set_thread_open,
                set_thread_items,
                set_thread_focus,
                set_thread_status,
                set_thread_pushed,
            );
        }
    });

    // Le bouton Retour du navigateur ferme le fil.
    Effect::new(move |_| {
        let Some(window) = web_sys::window() else {
            return;
        };
        let popstate = Closure::<dyn FnMut()>::new(move || {
            if let Some(actor) = profile_query() {
                open_profile(
                    session.get(),
                    actor,
                    false,
                    set_view_open,
                    set_view_actor,
                    set_view_data,
                    set_view_status,
                    set_view_pushed,
                );
            } else {
                set_view_open.set(false);
                set_view_pushed.set(false);
            }
            match thread_query() {
                Some(id) => load_thread(
                    session.get(),
                    id,
                    false,
                    None,
                    set_thread_open,
                    set_thread_items,
                    set_thread_focus,
                    set_thread_status,
                    set_thread_pushed,
                ),
                None => {
                    set_thread_open.set(false);
                    set_thread_pushed.set(false);
                }
            }
        });
        let _ =
            window.add_event_listener_with_callback("popstate", popstate.as_ref().unchecked_ref());
        popstate.forget();
    });

    // Échap ferme le dialogue actif (le plus au-dessus d'abord).
    Effect::new(move |_| {
        let Some(window) = web_sys::window() else {
            return;
        };
        let keydown = Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(
            move |ev: web_sys::KeyboardEvent| {
                if ev.key() != "Escape" {
                    return;
                }
                if !lightbox_images.get_untracked().is_empty() {
                    set_lightbox_images.set(Vec::new());
                    ev.prevent_default();
                    return;
                }
                if composer_open.get_untracked() {
                    set_composer_open.set(false);
                    set_reply_to.set(None);
                    set_reply_actor.set(None);
                    set_reply_handle.set(None);
                    set_quote_to.set(None);
                    set_quote_actor.set(None);
                    set_quote_handle.set(None);
                    set_edit_id.set(None);
                    ev.prevent_default();
                    return;
                }
                if search_open.get_untracked() {
                    set_search_open.set(false);
                    ev.prevent_default();
                    return;
                }
                if notifications_open.get_untracked() {
                    set_notifications_open.set(false);
                    ev.prevent_default();
                    return;
                }
                if lists_open.get_untracked() {
                    set_lists_open.set(false);
                    ev.prevent_default();
                    return;
                }
                if thread_open.get_untracked() {
                    close_thread(
                        set_thread_open,
                        set_thread_pushed,
                        thread_pushed.get_untracked(),
                    );
                    ev.prevent_default();
                    return;
                }
                if view_open.get_untracked() {
                    close_profile(
                        set_view_open,
                        set_view_pushed,
                        view_pushed.get_untracked(),
                    );
                    ev.prevent_default();
                }
            },
        );
        let _ =
            window.add_event_listener_with_callback("keydown", keydown.as_ref().unchecked_ref());
        keydown.forget();
    });

    // Carte de survol d'un compte : affiche un résumé et permet de s'abonner
    // ou de se désabonner sans quitter la page.
    Effect::new(move |_| {
        let Some(window) = web_sys::window() else {
            return;
        };
        // Pas de carte de survol sur les appareils tactiles sans survol.
        if let Ok(Some(media)) = window.match_media("(hover: hover)") {
            if !media.matches() {
                return;
            }
        }
        let Some(document) = window.document() else {
            return;
        };
        let cache_over = hover_cache.clone();
        let hide_timer = hover_hide_timer.clone();
        let over = Closure::<dyn FnMut(web_sys::MouseEvent)>::new(move |ev: web_sys::MouseEvent| {
            let Some(target) = ev
                .target()
                .and_then(|target| target.dyn_into::<web_sys::Element>().ok())
            else {
                return;
            };
            if target
                .closest(".account-hover-card")
                .ok()
                .flatten()
                .is_some()
            {
                if let Some(handle) = hide_timer.take() {
                    if let Some(window) = web_sys::window() {
                        let _ = window.clear_timeout_with_handle(handle);
                    }
                }
                return;
            }
            let account = target
                .closest("[data-account]")
                .ok()
                .flatten()
                .and_then(|element| element.get_attribute("data-account"))
                .filter(|value| !value.is_empty())
                .or_else(|| {
                    let anchor = target.closest("a[href]").ok().flatten()?;
                    let href = anchor.get_attribute("href")?;
                    ((href.starts_with("http://") || href.starts_with("https://"))
                        && is_actor_link(&href))
                    .then_some(href)
                });
            if let Some(handle) = hide_timer.take() {
                if let Some(window) = web_sys::window() {
                    let _ = window.clear_timeout_with_handle(handle);
                }
            }
            let Some(actor) = account else {
                let hide = Closure::<dyn FnMut()>::new(move || {
                    set_hover_account.set(None);
                    set_hover_profile.set(None);
                    set_hover_status.set(String::new());
                });
                if let Some(window) = web_sys::window() {
                    if let Ok(handle) = window.set_timeout_with_callback_and_timeout_and_arguments_0(
                        hide.as_ref().unchecked_ref(),
                        500,
                    ) {
                        hide_timer.set(Some(handle));
                    }
                }
                hide.forget();
                return;
            };
            if hover_account.get().as_deref() == Some(actor.as_str()) {
                return;
            }
            set_hover_account.set(Some(actor.clone()));
            let width = web_sys::window()
                .and_then(|window| window.inner_width().ok())
                .and_then(|value| value.as_f64())
                .unwrap_or(1024.0);
            let height = web_sys::window()
                .and_then(|window| window.inner_height().ok())
                .and_then(|value| value.as_f64())
                .unwrap_or(768.0);
            let x = (ev.client_x() as f64 + 12.0)
                .min((width - 340.0).max(8.0))
                .max(8.0);
            let y = (ev.client_y() as f64 + 16.0)
                .min((height - 290.0).max(8.0))
                .max(8.0);
            set_hover_pos.set((x, y));
            if let Some(cached) = cache_over.borrow().get(&actor).cloned() {
                set_hover_profile.set(Some(cached));
                set_hover_status.set(String::new());
                return;
            }
            set_hover_profile.set(None);
            set_hover_status.set("Chargement du profil…".to_string());
            let Some(stored) = session.get() else {
                return;
            };
            let actor_fetch = actor.clone();
            let cache_fetch = cache_over.clone();
            spawn_local(async move {
                let result = async {
                    let mut client =
                        Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                    client.profile(&actor_fetch).await
                }
                .await;
                match result {
                    Ok(profile) => {
                        cache_fetch
                            .borrow_mut()
                            .insert(actor_fetch.clone(), profile.clone());
                        if hover_account.get().as_deref() == Some(actor_fetch.as_str()) {
                            set_hover_profile.set(Some(profile));
                            set_hover_status.set(String::new());
                        }
                    }
                    Err(error) => {
                        if hover_account.get().as_deref() == Some(actor_fetch.as_str()) {
                            set_hover_status.set(format!("Profil indisponible : {error}"));
                        }
                    }
                }
            });
        });
        let _ = document
            .add_event_listener_with_callback("mouseover", over.as_ref().unchecked_ref());
        over.forget();

        let click = Closure::<dyn FnMut(web_sys::MouseEvent)>::new(move |ev: web_sys::MouseEvent| {
            let inside = ev
                .target()
                .and_then(|target| target.dyn_into::<web_sys::Element>().ok())
                .and_then(|target| target.closest(".account-hover-card").ok().flatten())
                .is_some();
            if !inside {
                set_hover_account.set(None);
                set_hover_profile.set(None);
                set_hover_status.set(String::new());
            }
        });
        let _ = document.add_event_listener_with_callback("click", click.as_ref().unchecked_ref());
        click.forget();
    });

    // Le profil et le fil principal vivent sur le serveur : on les rafraîchit
    // quand on est en haut de l'écran (au retour sur l'onglet, au scroll vers le
    // haut et périodiquement). Quand on lit plus bas, on ne remplace pas le fil.
    Effect::new(move |_| {
        let Some(window) = web_sys::window() else {
            return;
        };

        let focus = Closure::<dyn FnMut()>::new(move || {
            if page_at_top() {
                sync_state(
                    session.get(),
                    set_items,
                    set_status,
                    set_profile_name,
                    set_profile_summary_html,
                    set_profile_summary_text,
                    set_profile_avatar,
                    set_profile_header,
                    set_profile_status,
                );
            }
        });
        let _ = window.add_event_listener_with_callback("focus", focus.as_ref().unchecked_ref());
        focus.forget();

        if let Some(document) = window.document() {
            let visibility = Closure::<dyn FnMut()>::new(move || {
                if page_at_top() {
                    sync_state(
                        session.get(),
                        set_items,
                        set_status,
                        set_profile_name,
                        set_profile_summary_html,
                        set_profile_summary_text,
                        set_profile_avatar,
                        set_profile_header,
                        set_profile_status,
                    );
                }
            });
            let _ = document.add_event_listener_with_callback(
                "visibilitychange",
                visibility.as_ref().unchecked_ref(),
            );
            visibility.forget();
        }

        let last_scroll_refresh = Rc::new(Cell::new(0.0_f64));
        let last_scroll_refresh_scroll = last_scroll_refresh.clone();
        let scroll = Closure::<dyn FnMut()>::new(move || {
            if !page_at_top() {
                return;
            }
            let now = js_sys::Date::now();
            if now - last_scroll_refresh_scroll.get() < 4_000.0 {
                return;
            }
            last_scroll_refresh_scroll.set(now);
            sync_state(
                session.get(),
                set_items,
                set_status,
                set_profile_name,
                set_profile_summary_html,
                set_profile_summary_text,
                set_profile_avatar,
                set_profile_header,
                set_profile_status,
            );
        });
        let _ =
            window.add_event_listener_with_callback("scroll", scroll.as_ref().unchecked_ref());
        scroll.forget();

        let poll = Closure::<dyn FnMut()>::new(move || {
            if !page_at_top() {
                return;
            }
            last_scroll_refresh.set(js_sys::Date::now());
            sync_state(
                session.get(),
                set_items,
                set_status,
                set_profile_name,
                set_profile_summary_html,
                set_profile_summary_text,
                set_profile_avatar,
                set_profile_header,
                set_profile_status,
            );
        });
        let _ = window.set_interval_with_callback_and_timeout_and_arguments_0(
            poll.as_ref().unchecked_ref(),
            10_000,
        );
        poll.forget();
    });

    let on_create = move |_| {
        let relay = relay.get();
        let username = slugify(&username.get());
        if username.is_empty() {
            set_status.set("Choisis un nom d’utilisateur.".to_string());
            return;
        }
        set_status.set("Création…".to_string());
        spawn_local(async move {
            match Client::register_server(&relay, &username).await {
                Ok(client) => {
                    let stored = Session {
                        relay: client.relay().to_string(),
                        actor: client.actor().to_string(),
                        token: client.session_token(),
                    };
                    match session_save(&stored).await {
                        Ok(()) => set_status.set(String::new()),
                        Err(error) => set_status.set(format!("Session non enregistrée : {error}")),
                    }
                    session.set(Some(stored));
                    screen.set(Screen::Unlocked);
                }
                Err(error) => {
                    let message = error.to_string();
                    if message.contains("409") {
                        set_status.set("Ce nom d’utilisateur existe déjà ; connecte-toi avec son adresse DeltaChat/courriel.".to_string());
                    } else {
                        set_status.set(format!("Erreur : {message}"));
                    }
                }
            }
        });
    };

    let on_logout = move |_| {
        spawn_local(async move {
            let _ = session_delete(None).await;
            session.set(None);
            set_items.set(Vec::new());
            set_view_open.set(false);
            set_thread_open.set(false);
            set_profile_open.set(false);
            set_composer_open.set(false);
            set_search_open.set(false);
            set_lists_open.set(false);
            set_manage_list_id.set(None);
            set_lists.set(Vec::new());
            selected_list.set(None);
            persist_selected_list(None);
            set_hover_account.set(None);
            set_hover_profile.set(None);
            set_status.set(String::new());
            screen.set(Screen::Setup);
            replace_app_url();
            scroll_to_top();
        });
    };

    let on_confirm_email_code = move |_| {
        let Some((token, kind)) = email_confirm_token.get() else {
            return;
        };
        let code = email_confirm_code.get().trim().to_string();
        set_email_confirm_status.set("Vérification…".to_string());
        spawn_local(async move {
            confirm_and_apply_email(
                token,
                kind,
                Some(code),
                None,
                confirmation_window.get(),
                session,
                screen,
                local_identities,
                set_email_confirm_token,
                set_email_confirm_need_code,
                set_email_confirm_status,
                Some(show_toast),
            )
            .await;
        });
    };

    let confirm_email_cb = Callback::new(move |_: ()| on_confirm_email_code(()));

    let on_email_login = move |_| {
        let address = email_input.get().trim().to_string();
        if address.is_empty() {
            set_email_status
                .set("Indique ton adresse DeltaChat (ou lien d’invitation) ou ton courriel.".to_string());
            return;
        }
        let relay = default_relay();
        set_email_login_code.set(None);
        set_email_status.set("Envoi du lien de confirmation…".to_string());
        spawn_local(async move {
            match Client::request_email_login(&relay, &address).await {
                Ok(value) => {
                    let token = value["token"].as_str().unwrap_or("").to_string();
                    let code = value["code"].as_str().unwrap_or("").to_string();
                    let browser = value["browser_token"].as_str().unwrap_or("").to_string();
                    if let Some(storage) = storage() {
                        let _ = storage.set_item(
                            &format!("fedivers-email-browser-{token}"),
                            &browser,
                        );
                    }
                    if let Some(storage) = storage() {
                        let pending = serde_json::json!({
                            "token": token,
                            "kind": "login",
                            "browser": browser,
                        });
                        let _ = storage.set_item("fedivers-email-pending", &pending.to_string());
                    }
                    set_email_login_code.set(Some(code.clone()));
                    set_email_status.set(
                        "Lien envoyé. Ouvre-le depuis ton compte DeltaChat/courriel ; la confirmation sera reprise automatiquement ici. Sur un autre appareil, saisis le code indiqué dans le message."
                            .to_string(),
                    );
                    start_email_confirmation_poll(
                        token.clone(),
                        "login".to_string(),
                        Some(code.clone()),
                        Some(browser.clone()),
                        session,
                        screen,
                        local_identities,
                        set_email_confirm_token,
                        set_email_confirm_need_code,
                        set_email_confirm_status,
                        Some(show_toast),
                    );
                    set_email_confirm_token.set(Some((token, "login".to_string())));
                    set_email_confirm_need_code.set(true);
                    set_email_confirm_status.set(
                        "Saisis le code de confirmation indiqué dans le message, ou ouvre le lien de confirmation."
                            .to_string(),
                    );
                    scroll_to_top();
                }
                Err(error) => set_email_status.set(format!("Erreur : {error}")),
            }
        });
    };

    let on_email_link = move |_| {
        let Some(stored) = session.get() else {
            return;
        };
        let address = email_link_input.get().trim().to_string();
        if address.is_empty() {
            set_email_link_status
                .set("Indique ton adresse DeltaChat (ou lien d’invitation) ou ton courriel.".to_string());
            return;
        }
        set_email_link_code.set(None);
        set_email_link_status.set("Envoi du lien de confirmation…".to_string());
        spawn_local(async move {
            let result = async {
                let mut client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                client.request_email_link(&address).await
            }
            .await;
            match result {
                Ok(value) => {
                    let token = value["token"].as_str().unwrap_or("").to_string();
                    let code = value["code"].as_str().unwrap_or("").to_string();
                    let browser = value["browser_token"].as_str().unwrap_or("").to_string();
                    if let Some(storage) = storage() {
                        let _ = storage.set_item(
                            &format!("fedivers-email-browser-{token}"),
                            &browser,
                        );
                    }
                    if let Some(storage) = storage() {
                        let pending = serde_json::json!({
                            "token": token,
                            "kind": "link",
                            "browser": browser,
                        });
                        let _ = storage.set_item("fedivers-email-pending", &pending.to_string());
                    }
                    set_email_link_code.set(Some(code.clone()));
                    set_email_link_status.set(
                        "Lien envoyé. Ouvre-le depuis ton compte DeltaChat/courriel ; la confirmation sera reprise automatiquement ici. Sur un autre appareil, saisis le code indiqué dans le message."
                            .to_string(),
                    );
                    start_email_confirmation_poll(
                        token.clone(),
                        "link".to_string(),
                        Some(code.clone()),
                        Some(browser.clone()),
                        session,
                        screen,
                        local_identities,
                        set_email_confirm_token,
                        set_email_confirm_need_code,
                        set_email_confirm_status,
                        Some(show_toast),
                    );
                    set_email_confirm_token.set(Some((token, "link".to_string())));
                    set_email_confirm_need_code.set(true);
                    set_email_confirm_status.set(
                        "Saisis le code de confirmation indiqué dans le message, ou ouvre le lien de confirmation."
                            .to_string(),
                    );
                }
                Err(error) => set_email_link_status.set(format!("Erreur : {error}")),
            }
        });
    };

    let on_copy_address = move |_| {
        if let Some(stored) = session.get() {
            copy_text(actor_address(&stored.actor), set_address_copy_status);
        }
    };

    let on_save_profile = move |_| {
        let Some(stored) = session.get() else {
            return;
        };
        if avatar_pending.get() || header_pending.get() {
            set_profile_status.set("Lecture des images en cours…".to_string());
            return;
        }
        set_profile_status.set("Enregistrement…".to_string());
        spawn_local(async move {
            let result = async {
                let mut client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                let avatar = match avatar_bytes.get() {
                    Some(bytes) => Some(client.upload_media(bytes, &avatar_type.get()).await?),
                    None => profile_avatar.get(),
                };
                let header = match header_bytes.get() {
                    Some(bytes) => Some(client.upload_media(bytes, &header_type.get()).await?),
                    None => profile_header.get(),
                };
                let summary = fedivers_core::markdown::to_html(&profile_summary_text.get());
                client
                    .update_profile(
                        &profile_name.get(),
                        &summary,
                        avatar.as_deref(),
                        header.as_deref(),
                    )
                    .await?;
                client.actor_json().await
            }
            .await;

            match result {
                Ok(profile) => {
                    let summary = profile
                        .get("summary")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    set_profile_name.set(
                        profile
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    );
                    set_profile_summary_text.set(html_to_text(&summary));
                    set_profile_summary_html.set(summary);
                    set_profile_avatar.set(actor_image(profile.get("icon")));
                    set_profile_header.set(actor_image(profile.get("image")));
                    set_avatar_bytes.set(None);
                    set_header_bytes.set(None);
                    set_avatar_preview.set(None);
                    set_header_preview.set(None);
                    set_avatar_pending.set(false);
                    set_header_pending.set(false);
                    set_profile_status.set("Profil mis à jour.".to_string());
                    refresh(Some(stored), set_items, set_status);
                }
                Err(error) => set_profile_status.set(format!("Erreur : {error}")),
            }
        });
    };

    let on_post = move |_| {
        let Some(stored) = session.get() else {
            return;
        };
        let text = content.get();
        let text = text.trim().to_string();
        let visibility = composer_visibility.get();
        let images = composer_images.get();
        if text.is_empty() && images.is_empty() {
            return;
        }
        if edit_id.get().is_none() && visibility == "direct" && !text.contains('@') {
            set_status.set("Un message direct doit mentionner au moins un compte.".to_string());
            return;
        }
        if composer_images_pending.get() {
            set_status.set("Lecture des images en cours…".to_string());
            return;
        }
        let parent = reply_to.get();
        let parent_actor = reply_actor.get();
        let quote = quote_to.get();
        let quote_actor_value = quote_actor.get();
        let in_thread = thread_open.get();
        let thread_refresh_id = if in_thread { thread_focus.get() } else { None };
        let is_reply = parent.is_some();
        let editing = edit_id.get();
        set_status.set("Publication…".to_string());
        spawn_local(async move {
            match Client::from_session(&stored.relay, &stored.actor, &stored.token) {
                Ok(mut client) => {
                    let parent_focus = parent.clone();
                    let result = async {
                        let mut uploaded: Vec<(String, String, String)> = Vec::new();
                        for image in &images {
                            let url = client
                                .upload_media(image.bytes.clone(), &image.content_type)
                                .await?;
                            uploaded.push((url, image.content_type.clone(), image.alt.clone()));
                        }
                        let media: Vec<MediaRef> = uploaded
                            .iter()
                            .map(|(url, media_type, alt)| MediaRef {
                                url,
                                media_type,
                                alt,
                            })
                            .collect();
                        match (editing, quote, quote_actor_value, parent, parent_actor) {
                            (Some(object_id), _, _, _, _) => {
                                client
                                    .edit_with_attachments(&object_id, &text, &media)
                                    .await
                            }
                            (_, Some(quote), Some(actor), _, _) => {
                                client
                                    .quote_with_attachments_visibility(
                                        &quote,
                                        &actor,
                                        &text,
                                        &media,
                                        &visibility,
                                    )
                                    .await
                            }
                            (_, _, _, Some(parent), Some(actor)) => {
                                client
                                    .reply_with_attachments_visibility(
                                        &text,
                                        &parent,
                                        &actor,
                                        &media,
                                        &visibility,
                                    )
                                    .await
                            }
                            _ => {
                                client
                                    .post_with_attachments_visibility(&text, &media, &visibility)
                                    .await
                            }
                        }
                    }
                    .await;
                    match result {
                        Ok(_) => {
                            set_content.set(String::new());
                            set_composer_visibility.set("public".to_string());
                            set_composer_images.set(Vec::new());
                            set_composer_images_pending.set(false);
                            set_reply_to.set(None);
                            set_reply_actor.set(None);
                            set_reply_handle.set(None);
                            set_quote_to.set(None);
                            set_quote_actor.set(None);
                            set_quote_handle.set(None);
                            set_edit_id.set(None);
                            set_composer_preview_mode.set(false);
                            set_composer_preview.set(None);
                            set_composer_preview_url.set(None);
                            set_composer_open.set(false);
                            if view_open.get_untracked() {
                                if let Some(viewing) = view_actor.get_untracked() {
                                    let stored_for_view = stored.clone();
                                    spawn_local(async move {
                                        if let Ok(mut client) = Client::from_session(
                                            &stored_for_view.relay,
                                            &stored_for_view.actor,
                                            &stored_for_view.token,
                                        ) {
                                            if let Ok(items) = client.profile_posts(&viewing).await {
                                                set_view_posts.set(items);
                                            }
                                        }
                                    });
                                }
                            }
                            if in_thread {
                                let focus_id = thread_refresh_id
                                    .clone()
                                    .or(parent_focus);
                                if let Some(focus_id) = focus_id {
                                    refresh_thread_in_place(
                                        Some(stored),
                                        focus_id,
                                        set_thread_items,
                                    );
                                }
                            } else if !is_reply {
                                refresh(Some(stored), set_items, set_status);
                            }
                        }
                        Err(error) => set_status.set(format!("Erreur : {error}")),
                    }
                }
                Err(error) => set_status.set(format!("Erreur : {error}")),
            }
        });
    };

    let search_cb = Callback::new(move |_: ()| {
        let query = search_query.get().trim().to_string();
        search_accounts(
            session.get(),
            query,
            set_search_results,
            set_search_statuses,
            set_search_hashtags,
            set_search_status,
        );
    });
    let open_hashtag_cb = Callback::new(move |tag: String| {
        set_search_query.set(tag);
        set_search_open.set(true);
        set_composer_open.set(false);
        set_hover_account.set(None);
        set_hover_profile.set(None);
        search_cb.run(());
        scroll_to_top();
    });

    let select_list_cb = Callback::new(move |list: Option<i64>| {
        selected_list.set(list);
        persist_selected_list(list);
        set_lists_open.set(false);
        set_manage_list_id.set(None);
        let stored = session.get_untracked();
        refresh(stored.clone(), set_items, set_status);
        if let Some(stored) = stored {
            let selected = list;
            spawn_local(async move {
                sleep_ms(1200).await;
                if selected_list.get_untracked() == selected {
                    refresh(Some(stored), set_items, set_status);
                }
            });
        }
        scroll_to_top();
    });

    let create_list_cb = Callback::new(move |_: ()| {
        let Some(stored) = session.get_untracked() else {
            return;
        };
        let name = new_list_name.get_untracked().trim().to_string();
        if name.is_empty() {
            set_lists_status.set("Donne un nom à la liste.".to_string());
            return;
        }
        set_lists_status.set("Création…".to_string());
        spawn_local(async move {
            let result = async {
                let mut client =
                    Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                client.create_list(&name).await
            }
            .await;
            match result {
                Ok(_) => {
                    set_new_list_name.set(String::new());
                    set_lists_status.set("Liste créée.".to_string());
                    load_lists(Some(stored), set_lists, set_lists_status, selected_list);
                }
                Err(error) => set_lists_status.set(format!("Erreur : {error}")),
            }
        });
    });

    let rename_list_cb = Callback::new(move |(list_id, name): (i64, String)| {
        let Some(stored) = session.get_untracked() else {
            return;
        };
        set_lists_status.set("Renommage…".to_string());
        spawn_local(async move {
            let result = async {
                let mut client =
                    Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                client.rename_list(list_id, &name).await
            }
            .await;
            match result {
                Ok(_) => {
                    set_lists_status.set("Liste renommée.".to_string());
                    load_lists(Some(stored), set_lists, set_lists_status, selected_list);
                }
                Err(error) => set_lists_status.set(format!("Erreur : {error}")),
            }
        });
    });

    let delete_list_cb = Callback::new(move |list_id: i64| {
        let Some(stored) = session.get_untracked() else {
            return;
        };
        set_lists_status.set("Suppression…".to_string());
        spawn_local(async move {
            let result = async {
                let mut client =
                    Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                client.delete_list(list_id).await
            }
            .await;
            match result {
                Ok(_) => {
                    if selected_list.get_untracked() == Some(list_id) {
                        selected_list.set(None);
                        persist_selected_list(None);
                        refresh(Some(stored.clone()), set_items, set_status);
                    }
                    if manage_list_id.get_untracked() == Some(list_id) {
                        set_manage_list_id.set(None);
                    }
                    set_lists_status.set("Liste supprimée.".to_string());
                    load_lists(Some(stored), set_lists, set_lists_status, selected_list);
                }
                Err(error) => set_lists_status.set(format!("Erreur : {error}")),
            }
        });
    });

    let search_list_accounts_cb =
        Callback::new(move |(_list_id, query): (i64, String)| {
            let query = query.trim().to_string();
            if query.is_empty() {
                set_list_add_status.set(String::new());
                set_list_add_results.set(Vec::new());
                return;
            }
            let Some(stored) = session.get_untracked() else {
                return;
            };
            set_list_add_status.set("Recherche…".to_string());
            spawn_local(async move {
                let result = async {
                    let mut client =
                        Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                    client.search_known_accounts(&query).await
                }
                .await;
                if list_add_query.get_untracked().trim() != query {
                    return;
                }
                match result {
                    Ok(items) => {
                        set_list_add_status.set(if items.is_empty() {
                            "Aucun compte connu du serveur ne correspond.".to_string()
                        } else {
                            String::new()
                        });
                        set_list_add_results.set(items);
                    }
                    Err(error) => set_list_add_status.set(format!("Erreur : {error}")),
                }
            });
        });

    let set_list_member_cb =
        Callback::new(move |(list_id, actor, add): (i64, String, bool)| {
            let Some(stored) = session.get_untracked() else {
                return;
            };
            set_lists_status.set(
                if add {
                    "Ajout du compte…"
                } else {
                    "Retrait du compte…"
                }
                .to_string(),
            );
            spawn_local(async move {
                let result = async {
                    let mut client =
                        Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                    if add {
                        client.add_list_account(list_id, &actor).await
                    } else {
                        client.remove_list_account(list_id, &actor).await
                    }
                }
                .await;
                match result {
                    Ok(_) => {
                        let message = if add {
                            "Compte ajouté à la liste."
                        } else {
                            "Compte retiré de la liste."
                        };
                        set_lists_status.set(message.to_string());
                        set_view_status.set(message.to_string());
                        load_lists(
                            Some(stored.clone()),
                            set_lists,
                            set_lists_status,
                            selected_list,
                        );
                        if add {
                            let stored_delayed = stored.clone();
                            spawn_local(async move {
                                sleep_ms(1500).await;
                                if selected_list.get_untracked() == Some(list_id) {
                                    refresh(Some(stored_delayed), set_items, set_status);
                                }
                            });
                        } else if selected_list.get_untracked() == Some(list_id) {
                            refresh(Some(stored), set_items, set_status);
                        }
                    }
                    Err(error) => {
                        let message = format!("Erreur : {error}");
                        set_lists_status.set(message.clone());
                        set_view_status.set(message);
                    }
                }
            });
        });

    let loading = view! {
        <main class="app">
            <section class="card">
                <p class="muted">"Chargement…"</p>
            </section>
        </main>
    }
    .into_any();

    let setup = view! {
        <main class="app">
            <header class="top">
                <div>
                    <strong>"fedivers"</strong>
                </div>
            </header>
            {move || if email_confirm_token.get().is_some() {
                let is_login = email_confirm_token
                    .get()
                    .map(|(_, kind)| kind == "login")
                    .unwrap_or(false);
                view! {
                    <section class="card" id="email-confirm">
                        <h1>{if is_login { "Connexion" } else { "Confirmation" }}</h1>
                        {move || if email_confirm_need_code.get() {
                            view! {
                                <p class="hint">"Saisis le code à 6 chiffres reçu dans le message."</p>
                                <label>"Code de confirmation"
                                    <input
                                        inputmode="numeric"
                                        autocomplete="one-time-code"
                                        prop:value=move || email_confirm_code.get()
                                        on:input=move |ev| set_email_confirm_code.set(event_target_value(&ev))
                                    />
                                </label>
                                <button class="primary" on:click=move |_| confirm_email_cb.run(())>
                                    "Valider"
                                </button>
                            }
                            .into_any()
                        } else {
                            view! { <p class="hint">"Validation en cours…"</p> }.into_any()
                        }}
                        <p class="status">{move || email_confirm_status.get()}</p>
                        <button on:click=move |_| {
                            set_email_confirm_token.set(None);
                            set_email_confirm_need_code.set(false);
                            set_email_confirm_code.set(String::new());
                            set_email_confirm_status.set(String::new());
                            set_email_status.set(String::new());
                            replace_app_url();
                        }>"Annuler"</button>
                    </section>
                }
                .into_any()
            } else {
                view! {
                    <section class="card">
                        <h1>"Créer un compte"</h1>
                        <p class="muted">
                            "Le compte est créé sur le serveur. Connecte ensuite ton adresse DeltaChat ou ton courriel pour t’y connecter depuis n’importe quel appareil."
                        </p>
                        <label>"Relais" <input
                            prop:value=move || relay.get()
                            on:input=move |ev| set_relay.set(event_target_value(&ev))
                        /></label>
                        <label>"Nom d’utilisateur" <input
                            placeholder="mon_compte"
                            prop:value=move || username.get()
                            on:input=move |ev| set_username.set(event_target_value(&ev))
                        /></label>
                        <p class="hint">"Identifiant : " {move || slugify(&username.get())}</p>
                        <button class="primary" on:click=on_create>"Créer mon compte"</button>
                        <p class="status">{move || status.get()}</p>
                    </section>
                    <section class="card">
                        <h1>"Se connecter avec DeltaChat ou courriel"</h1>
                        <p class="hint">
                            "Reçois un lien de confirmation sur ton compte DeltaChat (ou un courriel simple). Le lien ouvre une session sur le compte associé à cette adresse, sur cet appareil ou un autre."
                        </p>
                        <label>"Adresse DeltaChat (ou lien d’invitation) ou courriel"
                            <input
                                prop:value=move || email_input.get()
                                on:input=move |ev| set_email_input.set(event_target_value(&ev))
                            />
                        </label>
                        <button on:click=on_email_login>"Recevoir le lien de confirmation"</button>
                        <p class="status">{move || email_status.get()}</p>
                    </section>
                }
                .into_any()
            }}
        </main>
    }
    .into_any();

    let signed_in = view! {
        <main class="app">
            <header class="top">
                <div class="me">
                    <strong>"fedivers"</strong>
                    <span class="muted address">
                        {move || session.get().map(|s| actor_address(&s.actor)).unwrap_or_default()}
                    </span>
                </div>
            </header>

            {move || email_confirm_token.get().map(|_| view! {
                <section class="card">
                    <h1>"Confirmation DeltaChat / courriel"</h1>
                    {move || if email_confirm_need_code.get() {
                        view! {
                            <label>"Code de confirmation"
                                <input
                                    prop:value=move || email_confirm_code.get()
                                    on:input=move |ev| set_email_confirm_code.set(event_target_value(&ev))
                                />
                            </label>
                            <button class="primary" on:click=move |_| confirm_email_cb.run(())>
                                "Valider le code"
                            </button>
                        }
                        .into_any()
                    } else {
                        view! {
                            <button on:click=move |_| {
                                set_email_confirm_token.set(None);
                                replace_app_url();
                            }>"Fermer"</button>
                        }
                        .into_any()
                    }}
                    <p class="status">{move || email_confirm_status.get()}</p>
                </section>
            })}

            {move || profile_open.get().then(|| view! {
            <section class="profile-card" id="my-profile">
                <div
                    class="profile-banner"
                    class:placeholder=move || profile_header.get().is_none()
                    style=move || profile_header.get().map(|url| format!("background-image:url(\"{url}\")")).unwrap_or_default()
                ></div>
                <div class="profile-body">
                    <div
                        class="profile-avatar profile-avatar-zoom"
                        on:click=move |_| {
                            if let Some(src) = profile_avatar.get() {
                                open_lightbox(
                                    vec![(src, "Photo de profil".to_string())],
                                    0,
                                    set_lightbox_images,
                                    set_lightbox_index,
                                );
                            }
                        }
                    >
                        {move || match profile_avatar.get() {
                            Some(src) => view! {
                                <img class="avatar" src=src alt="" referrerpolicy="no-referrer" />
                            }
                            .into_any(),
                            None => {
                                let initial = session
                                    .get()
                                    .map(|stored| actor_handle(&stored.actor))
                                    .and_then(|handle| handle.chars().next())
                                    .unwrap_or('?')
                                    .to_uppercase()
                                    .to_string();
                                view! {
                                    <span class="avatar avatar-fallback">{initial}</span>
                                }
                                .into_any()
                            }
                        }}
                    </div>
                    <div class="profile-meta">
                        <h1>{move || profile_name.get()}</h1>
                        <span class="muted">
                            {move || session.get().map(|stored| actor_address(&stored.actor)).unwrap_or_default()}
                        </span>
                        <div
                            class="profile-bio"
                            inner_html=move || display_html(&profile_summary_html.get(), None)
                            on:click=move |ev| {
                                if let Some(href) = link_from_event(&ev) {
                                    if let Some(tag) = hashtag_from_link(&href) {
                                        if !is_local_hashtag_href(&href) {
                                            ev.prevent_default();
                                            ev.stop_propagation();
                                            open_hashtag_cb.run(tag);
                                        }
                                    }
                                }
                            }
                        ></div>
                    </div>
                </div>
                <details class="profile-editor">
                    <summary>"Modifier le profil"</summary>
                    <label>"Nom affiché" <input
                        prop:value=move || profile_name.get()
                        on:input=move |ev| set_profile_name.set(event_target_value(&ev))
                    /></label>
                    <label>"Description (Markdown)" <textarea
                        rows="4"
                        prop:value=move || profile_summary_text.get()
                        on:input=move |ev| set_profile_summary_text.set(event_target_value(&ev))
                    ></textarea></label>
                    <label>"Avatar (10 Mo max)" <input
                        type="file"
                        accept="image/png,image/jpeg,image/gif,image/webp"
                        on:change=move |ev| read_image(&ev, set_avatar_bytes, set_avatar_type, set_avatar_preview, set_avatar_pending, set_profile_status)
                    /></label>
                    {move || avatar_preview.get().map(|src| view! {
                        <img class="profile-preview" src=src alt="Aperçu de l’avatar" />
                    })}
                    <label>"Image de fond (10 Mo max)" <input
                        type="file"
                        accept="image/png,image/jpeg,image/gif,image/webp"
                        on:change=move |ev| read_image(&ev, set_header_bytes, set_header_type, set_header_preview, set_header_pending, set_profile_status)
                    /></label>
                    {move || header_preview.get().map(|src| view! {
                        <img class="profile-preview wide" src=src alt="Aperçu de l’image de fond" />
                    })}
                    <button class="primary" on:click=on_save_profile>"Enregistrer le profil"</button>
                    <p class="status">{move || profile_status.get()}</p>
                </details>
            </section>

            <button class="profile-close" on:click=move |_| set_profile_open.set(false)>"Fermer"</button>
            })}

            {move || composer_open.get().then(|| view! {
            <section class="card sheet" id="composer-sheet">
                {move || reply_handle.get().map(|handle| view! {
                    <div class="reply-target">
                        <span>"En réponse à " <strong>{handle}</strong></span>
                        <button on:click=move |_| {
                            set_reply_to.set(None);
                            set_reply_actor.set(None);
                            set_reply_handle.set(None);
                        }>"Annuler la réponse"</button>
                    </div>
                })}
                {move || quote_handle.get().map(|handle| view! {
                    <div class="reply-target">
                        <span>"Citation de " <strong>{handle}</strong></span>
                        <button on:click=move |_| {
                            set_quote_to.set(None);
                            set_quote_actor.set(None);
                            set_quote_handle.set(None);
                        }>"Annuler la citation"</button>
                    </div>
                })}
                <div class="composer-tabs">
                    <button
                        class:active=move || !composer_preview_mode.get()
                        on:click=move |_| set_composer_preview_mode.set(false)
                    >
                        "Écrire"
                    </button>
                    <button
                        class:active=move || composer_preview_mode.get()
                        on:click=move |_| set_composer_preview_mode.set(true)
                    >
                        "Aperçu"
                    </button>
                </div>
                {move || if composer_preview_mode.get() {
                    let raw = content.get();
                    let html = display_html(&fedivers_core::markdown::to_html(&raw), None);
                    let empty = raw.trim().is_empty();
                    view! {
                        <div class="composer-preview">
                            {empty.then(|| view! {
                                <p class="muted">"Rien à prévisualiser pour l’instant."</p>
                            })}
                            <div class="post-content" inner_html=html></div>
                            {move || composer_preview.get().map(|preview| view! {
                                <LinkPreview preview=preview />
                            })}
                        </div>
                    }
                    .into_any()
                } else {
                    view! {
                        <label>{move || if edit_id.get().is_some() { "Modifier le message (Markdown)" } else { "Nouveau message (Markdown)" }} <textarea
                            id="composer-textarea"
                            rows="9"
                            placeholder="Quoi de neuf ? Colle une image ou écris en **Markdown**… (@compte, #hashtag)"
                            prop:value=move || content.get()
                            on:input=move |ev| {
                                let text = event_target_value(&ev);
                                let textarea = ev
                                    .target()
                                    .and_then(|target| target.dyn_into::<web_sys::HtmlTextAreaElement>().ok());
                                let cursor = textarea
                                    .as_ref()
                                    .and_then(|target| target.selection_start().ok().flatten())
                                    .unwrap_or_else(|| text.encode_utf16().count() as u32);
                                set_composer_suggest_pos.set(
                                    textarea
                                        .as_ref()
                                        .and_then(composer_suggestion_position),
                                );
                                set_content.set(text.clone());
                                request_composer_suggestions(
                                    &text,
                                    cursor,
                                    session.get_untracked(),
                                    composer_suggest_timer,
                                    composer_suggest_generation,
                                    set_composer_suggest_kind,
                                    set_composer_suggest_items,
                                    set_composer_suggest_index,
                                    set_composer_suggest_range,
                                );
                            }
                            on:keydown=move |ev| {
                                let items = composer_suggest_items.get_untracked();
                                if items.is_empty() || composer_suggest_kind.get_untracked().is_none() {
                                    return;
                                }
                                let len = items.len();
                                match ev.key().as_str() {
                                    "ArrowDown" => {
                                        ev.prevent_default();
                                        set_composer_suggest_index.update(|index| {
                                            *index = (*index + 1) % len;
                                        });
                                    }
                                    "ArrowUp" => {
                                        ev.prevent_default();
                                        set_composer_suggest_index.update(|index| {
                                            *index = if *index == 0 { len - 1 } else { *index - 1 };
                                        });
                                    }
                                    "Enter" | "Tab" => {
                                        ev.prevent_default();
                                        let index = composer_suggest_index.get_untracked().min(len - 1);
                                        let Some(item) = items.get(index).cloned() else {
                                            return;
                                        };
                                        let sigil = composer_suggest_kind
                                            .get_untracked()
                                            .and_then(|kind| kind.chars().next())
                                            .unwrap_or('@');
                                        accept_composer_suggestion(
                                            content,
                                            set_content,
                                            composer_suggest_range.get_untracked(),
                                            sigil,
                                            &item,
                                            composer_suggest_timer,
                                            composer_suggest_generation,
                                            set_composer_suggest_kind,
                                            set_composer_suggest_items,
                                            set_composer_suggest_index,
                                            set_composer_suggest_range,
                                        );
                                    }
                                    "Escape" => {
                                        ev.prevent_default();
                                        ev.stop_propagation();
                                        clear_composer_suggestions(
                                            composer_suggest_timer,
                                            composer_suggest_generation,
                                            set_composer_suggest_kind,
                                            set_composer_suggest_items,
                                            set_composer_suggest_index,
                                            set_composer_suggest_range,
                                        );
                                    }
                                    _ => {}
                                }
                            }
                            on:paste=move |ev| {
                                let files = clipboard_image_files(&ev);
                                if !files.is_empty() {
                                    ev.prevent_default();
                                    add_composer_images(
                                        files,
                                        set_composer_images,
                                        set_composer_images_pending,
                                        set_status,
                                    );
                                }
                            }
                        ></textarea></label>
                        <div class="composer-suggestions-anchor">
                    {move || {
                        let Some(kind) = composer_suggest_kind.get() else {
                            return ().into_any();
                        };
                        let items = composer_suggest_items.get();
                        if items.is_empty() {
                            return ().into_any();
                        }
                        let active_index = composer_suggest_index.get();
                        let sigil = kind.chars().next().unwrap_or('@');
                        let style = composer_suggest_pos
                            .get()
                            .map(|(left, top, width)| {
                                format!("left: {left}px; top: {top}px; width: {width}px;")
                            })
                            .unwrap_or_default();
                        view! {
                            <div class="composer-suggestions" role="listbox" style=style>
                                {items.into_iter().enumerate().map(|(index, item)| {
                                    let selected = index == active_index;
                                    let item_for_click = item.clone();
                                    let class = if selected {
                                        "composer-suggestion active"
                                    } else {
                                        "composer-suggestion"
                                    };
                                    if sigil == '@' {
                                        let actor = item["actor"].as_str().unwrap_or("").to_string();
                                        let handle = item["handle"].as_str().unwrap_or(&actor).to_string();
                                        let name = item["name"]
                                            .as_str()
                                            .map(str::trim)
                                            .filter(|name| !name.is_empty())
                                            .map(str::to_string)
                                            .unwrap_or_else(|| handle.clone());
                                        let icon = item["icon"].as_str().map(str::to_string);
                                        let initial = handle
                                            .trim_start_matches('@')
                                            .chars()
                                            .next()
                                            .unwrap_or('?')
                                            .to_uppercase()
                                            .to_string();
                                        let avatar = match icon {
                                            Some(src) => view! {
                                                <img class="avatar" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                                            }
                                            .into_any(),
                                            None => view! {
                                                <span class="avatar avatar-fallback">{initial}</span>
                                            }
                                            .into_any(),
                                        };
                                        view! {
                                            <button
                                                type="button"
                                                class=class
                                                role="option"
                                                aria-selected=selected.to_string()
                                                on:mousedown=move |ev| ev.prevent_default()
                                                on:click=move |_| accept_composer_suggestion(
                                                    content,
                                                    set_content,
                                                    composer_suggest_range.get_untracked(),
                                                    '@',
                                                    &item_for_click,
                                                    composer_suggest_timer,
                                                    composer_suggest_generation,
                                                    set_composer_suggest_kind,
                                                    set_composer_suggest_items,
                                                    set_composer_suggest_index,
                                                    set_composer_suggest_range,
                                                    )
                                            >
                                                {avatar}
                                                <span class="who">
                                                    <span class="name">{name}</span>
                                                    <span class="handle">{handle}</span>
                                                </span>
                                            </button>
                                        }
                                        .into_any()
                                    } else {
                                        let tag = item["tag"]
                                            .as_str()
                                            .map(str::trim)
                                            .filter(|tag| !tag.is_empty())
                                            .map(|tag| format!("#{}", tag.trim_start_matches('#')))
                                            .unwrap_or_default();
                                        let count = item["count"].as_u64().unwrap_or(0);
                                        view! {
                                            <button
                                                type="button"
                                                class=class
                                                role="option"
                                                aria-selected=selected.to_string()
                                                on:mousedown=move |ev| ev.prevent_default()
                                                on:click=move |_| accept_composer_suggestion(
                                                    content,
                                                    set_content,
                                                    composer_suggest_range.get_untracked(),
                                                    '#',
                                                    &item_for_click,
                                                    composer_suggest_timer,
                                                    composer_suggest_generation,
                                                    set_composer_suggest_kind,
                                                    set_composer_suggest_items,
                                                    set_composer_suggest_index,
                                                    set_composer_suggest_range,
                                                    )
                                            >
                                                <span class="tag">{tag}</span>
                                                <span class="count">
                                                    {count} publication{if count > 1 { "s" } else { "" }}
                                                </span>
                                            </button>
                                        }
                                        .into_any()
                                    }
                                }).collect_view()}
                            </div>
                        }
                        .into_any()
                    }}
                        </div>
                    }
                    .into_any()
                }}
                {move || edit_id.get().is_none().then(|| view! {
                    <label class="composer-visibility">
                        <span>"Visibilité"</span>
                        <select
                            prop:value=move || composer_visibility.get()
                            on:change=move |ev| set_composer_visibility.set(event_target_value(&ev))
                        >
                            <option value="public">"Public — tout le monde"</option>
                            <option value="unlisted">"Non listé — hors fils publics"</option>
                            <option value="followers">"Abonnés — tes abonnés"</option>
                            <option value="direct">"Direct — comptes mentionnés"</option>
                        </select>
                    </label>
                })}
                <label class="composer-upload" title="Ajouter des images (ou colle-les dans le texte)">
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                        stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <rect x="3" y="3" width="18" height="18" rx="2"></rect>
                        <circle cx="8.5" cy="8.5" r="1.5"></circle>
                        <path d="m21 15-5-5L5 21"></path>
                    </svg>
                    "Ajouter des images"
                    <input
                        type="file"
                        multiple=true
                        accept="image/png,image/jpeg,image/gif,image/webp"
                        on:change=move |ev| read_composer_images(
                            &ev,
                            set_composer_images,
                            set_composer_images_pending,
                            set_status,
                        )
                    />
                </label>
                {move || (!composer_images.get().is_empty()).then(|| view! {
                    <div class="composer-attachments">
                        {move || composer_images.get().into_iter().enumerate().map(|(index, image)| {
                            let preview = image.preview;
                            view! {
                                <div class="composer-attachment">
                                    <div class="composer-attachment-preview">
                                        <img src=preview alt="Aperçu de l’image jointe" />
                                        <button
                                            class="composer-remove"
                                            title="Retirer l’image"
                                            aria-label="Retirer l’image"
                                            on:click=move |_| {
                                                set_composer_images.update(|items| {
                                                    if index < items.len() {
                                                        items.remove(index);
                                                    }
                                                });
                                            }
                                        >
                                            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                                                stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                                                <path d="M18 6 6 18"></path>
                                                <path d="m6 6 12 12"></path>
                                            </svg>
                                        </button>
                                    </div>
                                    <label class="composer-alt">"Texte alternatif (alt)"
                                        <textarea
                                            rows="2"
                                            placeholder="Décris l’image pour l’accessibilité"
                                            prop:value=move || composer_images
                                                .get()
                                                .get(index)
                                                .map(|image| image.alt.clone())
                                                .unwrap_or_default()
                                            on:input=move |ev| {
                                                let value = event_target_value(&ev);
                                                set_composer_images.update(|items| {
                                                    if let Some(item) = items.get_mut(index) {
                                                        item.alt = value;
                                                    }
                                                });
                                            }
                                        ></textarea>
                                    </label>
                                </div>
                            }
                        }).collect_view()}
                    </div>
                })}
                <button class="primary" on:click=on_post>"Publier"</button>
                <button on:click=move |_| {
                    set_composer_open.set(false);
                    set_reply_to.set(None);
                    set_reply_actor.set(None);
                    set_reply_handle.set(None);
                    set_quote_to.set(None);
                    set_quote_actor.set(None);
                    set_quote_handle.set(None);
                    set_edit_id.set(None);
                }>"Annuler"</button>
                <p class="status">{move || status.get()}</p>
            </section>
            })}

            {move || search_open.get().then(|| view! {
            <section class="card sheet" id="search-sheet">
                <div class="sheet-head">
                    <h2 class="sheet-title">"Recherche"</h2>
                    <button class="overlay-close" on:click=move |_| set_search_open.set(false)>"Fermer"</button>
                </div>
                <form on:submit=move |ev| {
                    ev.prevent_default();
                    if let Some(id) = search_timer.get_untracked() {
                        search_timer.set(None);
                        if let Some(window) = web_sys::window() {
                            let _ = window.clear_timeout_with_handle(id);
                        }
                    }
                    search_cb.run(());
                }>
                    <label>"Rechercher" <input
                        node_ref=search_input_ref
                        autofocus=true
                        placeholder="Compte, mot-clé ou #hashtag"
                        prop:value=move || search_query.get()
                        on:input=move |ev| {
                            set_search_query.set(event_target_value(&ev));
                            if let Some(id) = search_timer.get_untracked() {
                                search_timer.set(None);
                                if let Some(window) = web_sys::window() {
                                    let _ = window.clear_timeout_with_handle(id);
                                }
                            }
                            let callback = Closure::<dyn FnMut()>::new(move || {
                                search_timer.set(None);
                                search_cb.run(());
                            });
                            if let Some(window) = web_sys::window() {
                                if let Ok(id) = window
                                    .set_timeout_with_callback_and_timeout_and_arguments_0(
                                        callback.as_ref().unchecked_ref(),
                                        300,
                                    )
                                {
                                    search_timer.set(Some(id));
                                }
                            }
                            callback.forget();
                        }
                    /></label>
                    <p class="hint">
                        "Recherche locale (comptes, messages et hashtags connus du serveur), mise à jour pendant la saisie."
                    </p>
                    <button type="submit">"Rechercher"</button>
                </form>
                <p class="status">{move || search_status.get()}</p>
                {move || (!search_results.get().is_empty()).then(|| view! {
                    <h2 class="search-section-title">"Comptes"</h2>
                })}
                <div class="search-results">
                    {move || search_results.get().into_iter().map(|item| {
                        let actor = item["actor"].as_str().unwrap_or("").to_string();
                        let handle = item["handle"].as_str().unwrap_or(&actor).to_string();
                        let name = item["name"]
                            .as_str()
                            .map(str::trim)
                            .filter(|name| !name.is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| handle.clone());
                        let icon = item["icon"].as_str().map(str::to_string);
                        let initial = handle
                            .trim_start_matches('@')
                            .chars()
                            .next()
                            .unwrap_or('?')
                            .to_uppercase()
                            .to_string();
                        let avatar = match icon {
                            Some(src) => view! {
                                <img class="avatar" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                            }
                            .into_any(),
                            None => view! {
                                <span class="avatar avatar-fallback">{initial}</span>
                            }
                            .into_any(),
                        };
                        let actor_for_who = actor.clone();
                        let actor_for_action = actor.clone();
                        let actor_for_state = actor.clone();
                        let actor_for_pending_btn = actor.clone();
                        let actor_for_pending_label = actor.clone();
                        let label = handle.clone();
                        let initially_following = item["following"].as_bool().unwrap_or(false);
                        let is_following = move || {
                            follow_states
                                .with(|states| states.get(&actor_for_state).copied())
                                .unwrap_or(initially_following)
                        };
                        view! {
                            <div class="search-result">
                                {avatar}
                                <div
                                    class="who"
                                    data-account=actor_for_who.clone()
                                    on:click=move |_| open_profile_cb.run(actor_for_who.clone())
                                >
                                    <span class="name">{name}</span>
                                    <span class="handle">{handle}</span>
                                </div>
                                <button
                                    disabled=move || {
                                        follow_pending.get().as_deref()
                                            == Some(actor_for_pending_btn.as_str())
                                    }
                                    on:click=move |_| {
                                        let following = follow_states
                                            .with(|states| states.get(&actor_for_action).copied())
                                            .unwrap_or(initially_following);
                                        toggle_follow_account(
                                            session.get(),
                                            actor_for_action.clone(),
                                            label.clone(),
                                            following,
                                            set_search_status,
                                            set_items,
                                            follow_states,
                                            follow_pending,
                                        );
                                    }
                                >
                                    {move || {
                                        if follow_pending.get().as_deref()
                                            == Some(actor_for_pending_label.as_str())
                                        {
                                            "…"
                                        } else if is_following() {
                                            "Se désabonner"
                                        } else {
                                            "Suivre"
                                        }
                                    }}
                                </button>
                            </div>
                        }
                    }).collect_view()}
                </div>
                <div class="search-hashtags">
                    {move || (!search_hashtags.get().is_empty()).then(|| view! {
                        <h2>"Hashtags"</h2>
                        <div class="hashtag-list">
                            {search_hashtags.get().into_iter().map(|item| {
                                let tag = item["tag"].as_str().unwrap_or("").to_string();
                                let count = item["count"].as_u64().unwrap_or(0);
                                let query = format!("#{tag}");
                                let query_for_click = query.clone();
                                view! {
                                    <button
                                        on:click=move |_| {
                                            set_search_query.set(query_for_click.clone());
                                            search_cb.run(());
                                        }
                                    >
                                        {query}" · "{count}
                                    </button>
                                }
                            }).collect_view()}
                        </div>
                    })}
                </div>
                {move || (!search_statuses.get().is_empty()).then(|| view! {
                    <div class="search-statuses">
                        <h2>"Messages"</h2>
                        {thread_items_view(
                            search_statuses.get(),
                            "",
                            open_profile_cb,
                            open_hashtag_cb,
                            open_thread_cb,
                            open_reply_cb,
                            open_quote_cb,
                            session,
                            set_items,
                            set_lightbox_images,
                            set_lightbox_index,
                            true,
                        )}
                    </div>
                })}
            </section>
            })}

            {move || notifications_open.get().then(|| view! {
            <section class="card sheet" id="notifications-sheet">
                <div class="sheet-head">
                    <h2 class="sheet-title">"Notifications"</h2>
                    <button class="overlay-close" on:click=move |_| set_notifications_open.set(false)>"Fermer"</button>
                </div>
                <div class="notifications-head">
                    <span class="muted">
                        {move || {
                            let count = notifications_unread.get();
                            if count == 0 {
                                "À jour".to_string()
                            } else {
                                format!("{count} non lue{}", if count > 1 { "s" } else { "" })
                            }
                        }}
                    </span>
                    {move || (!notifications.get().is_empty()).then(|| view! {
                        <button class="notif-read-all" on:click=move |_| {
                            let Some(stored) = session.get() else { return; };
                            set_notifications.update(|items| {
                                for item in items {
                                    item["read"] = Value::Bool(true);
                                }
                            });
                            spawn_local(async move {
                                if let Ok(mut client) = Client::from_session(
                                    &stored.relay,
                                    &stored.actor,
                                    &stored.token,
                                ) {
                                    if let Ok(result) = client.mark_notifications_read(None).await {
                                        if let Some(unread) = result["unread"].as_u64() {
                                            set_notifications_unread.set(unread);
                                        }
                                    }
                                }
                            });
                        }>"Tout marquer lu"</button>
                    })}
                </div>
                <div class="notifications-list">
                    {move || notifications.get().into_iter().map(|item| {
                        let id = item["id"].as_str().unwrap_or("").to_string();
                        let kind = item["kind"].as_str().unwrap_or("").to_string();
                        let actor = item["actor"].as_str().unwrap_or("").to_string();
                        let actor_name = item["actorName"]
                            .as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| actor.clone());
                        let actor_handle_text = item["actorHandle"]
                            .as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| actor_address(&actor));
                        let actor_icon = item["actorIcon"].as_str().map(str::to_string);
                        let object_id = item["objectId"].as_str().map(str::to_string);
                        let preview = item["preview"].as_str().unwrap_or("").to_string();
                        let created_at = item["createdAt"].as_str().unwrap_or("").to_string();
                        let read = item["read"].as_bool().unwrap_or(false);
                        let verb = match kind.as_str() {
                            "reply" => "a répondu à votre publication",
                            "mention" => "vous a mentionné",
                            "like" => "a aimé votre publication",
                            "boost" => "a partagé votre publication",
                            "follow" => "s’est abonné",
                            _ => "a interagi avec vous",
                        };
                        let initial = actor_handle_text
                            .trim_start_matches('@')
                            .chars()
                            .next()
                            .unwrap_or('?')
                            .to_uppercase()
                            .to_string();
                        let avatar = match actor_icon {
                            Some(src) => view! {
                                <img class="avatar" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                            }
                            .into_any(),
                            None => view! {
                                <span class="avatar avatar-fallback">{initial}</span>
                            }
                            .into_any(),
                        };
                        let id_click = id.clone();
                        let id_update = id.clone();
                        let kind_click = kind.clone();
                        let actor_click = actor.clone();
                        let object_click = object_id.clone();
                        view! {
                            <button
                                class="notification-row"
                                class:unread=!read
                                on:click=move |_| {
                                    let id_inner = id_click.clone();
                                    let id_update_click = id_update.clone();
                                    if let Some(stored) = session.get() {
                                        spawn_local(async move {
                                            if let Ok(mut client) = Client::from_session(
                                                &stored.relay,
                                                &stored.actor,
                                                &stored.token,
                                            ) {
                                                if let Ok(result) = client
                                                    .mark_notifications_read(Some(&id_inner))
                                                    .await
                                                {
                                                    if let Some(unread) = result["unread"].as_u64() {
                                                        set_notifications_unread.set(unread);
                                                    }
                                                }
                                            }
                                        });
                                    }
                                    set_notifications.update(|items| {
                                        for item in items {
                                            if item["id"].as_str() == Some(id_update_click.as_str()) {
                                                item["read"] = Value::Bool(true);
                                            }
                                        }
                                    });
                                    set_notifications_open.set(false);
                                    if kind_click == "follow" {
                                        open_profile_cb.run(actor_click.clone());
                                    } else if let Some(object) = object_click.clone() {
                                        open_thread_cb.run(object);
                                    }
                                }
                            >
                                {avatar}
                                <span class="notification-body">
                                    <span class="notification-text">
                                        <strong>{actor_name}</strong>
                                        " "
                                        {verb}
                                    </span>
                                    <span class="handle">{actor_handle_text}</span>
                                    <span class="notification-preview">{preview}</span>
                                    <RelativeTime iso=created_at.to_string() />
                                </span>
                                {(!read).then(|| view! { <span class="notif-dot" aria-hidden="true"></span> })}
                            </button>
                        }
                    }).collect_view()}
                </div>
            </section>
            })}

            <div class="timeline-picker">
                <button
                    class:active=move || selected_list.get().is_none()
                    on:click=move |_| select_list_cb.run(None)
                >
                    "Accueil"
                </button>
                {move || lists.get().into_iter().map(|list| {
                    let id = list["id"].as_i64().unwrap_or(0);
                    let name = list["name"].as_str().unwrap_or("").to_string();
                    let count = list["count"].as_u64().unwrap_or(0);
                    view! {
                        <button
                            class:active=move || selected_list.get() == Some(id)
                            title=format!("{count} comptes")
                            on:click=move |_| select_list_cb.run(Some(id))
                        >
                            {name}
                        </button>
                    }
                }).collect_view()}
                <button
                    class="timeline-refresh"
                    title="Rafraîchir le fil (relire les outbox)"
                    aria-label="Rafraîchir le fil"
                    on:click=move |_| {
                        let Some(stored) = session.get_untracked() else {
                            return;
                        };
                        let list = selected_list.get_untracked();
                        show_toast.run("Rafraîchissement des comptes…".to_string());
                        spawn_local(async move {
                            let result = async {
                                let mut client = Client::from_session(
                                    &stored.relay,
                                    &stored.actor,
                                    &stored.token,
                                )?;
                                client.refresh_timeline(list).await
                            }
                            .await;
                            match result {
                                Ok(value) => {
                                    let queued = value["queued"].as_u64().unwrap_or(0);
                                    if queued == 0 {
                                        show_toast.run("Aucun compte à rafraîchir.".to_string());
                                    } else {
                                        show_toast.run(format!("Rafraîchissement de {queued} compte(s) lancé…"));
                                        sleep_ms(2500).await;
                                        refresh(Some(stored), set_items, set_status);
                                    }
                                }
                                Err(error) => {
                                    show_toast.run(format!("Erreur : {error}"));
                                }
                            }
                        });
                    }
                >
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                        stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <path d="M21 12a9 9 0 1 1-2.64-6.36"></path>
                        <path d="M21 3v6h-6"></path>
                    </svg>
                </button>
            </div>

            {move || lists_open.get().then(|| view! {
            <section class="card sheet" id="lists-sheet">
                <div class="sheet-head">
                    <h2 class="sheet-title">"Listes thématiques"</h2>
                    <button class="overlay-close" on:click=move |_| set_lists_open.set(false)>"Fermer"</button>
                </div>
                <p class="hint">
                    "Regroupe des comptes par thème et affiche leur fil dédié sans mélanger le reste."
                </p>
                <form class="list-create-form" on:submit=move |ev| {
                    ev.prevent_default();
                    create_list_cb.run(());
                }>
                    <label>"Nouvelle liste"
                        <input
                            placeholder="Vélos, Québec, Art…"
                            prop:value=move || new_list_name.get()
                            on:input=move |ev| set_new_list_name.set(event_target_value(&ev))
                        />
                    </label>
                    <button type="submit">"Créer"</button>
                </form>
                <p class="status">{move || lists_status.get()}</p>
                <div class="lists-list">
                    {move || {
                        let all_lists = lists.get();
                        all_lists.into_iter().map(|list| {
                            let id = list["id"].as_i64().unwrap_or(0);
                            let name = list["name"].as_str().unwrap_or("").to_string();
                            let count = list["count"].as_u64().unwrap_or(0);
                            let accounts = list["accounts"].as_array().cloned().unwrap_or_default();
                            let name_rename = name.clone();
                            let name_delete = name.clone();
                            let is_managed_btn = move || manage_list_id.get() == Some(id);
                            let is_managed_panel = move || manage_list_id.get() == Some(id);
                            view! {
                                <div class="list-row" class:active=move || selected_list.get() == Some(id)>
                                    <div class="list-row-head">
                                        <div class="list-row-title">
                                            <strong>{name}</strong>
                                            <span class="muted">
                                                {format!("{count} compte{}", if count > 1 { "s" } else { "" })}
                                            </span>
                                        </div>
                                        <div class="list-row-actions">
                                            <button
                                                class="primary"
                                                on:click=move |_| select_list_cb.run(Some(id))
                                            >
                                                {move || if selected_list.get() == Some(id) { "Affiché" } else { "Afficher" }}
                                            </button>
                                            <button
                                                on:click=move |_| {
                                                    if manage_list_id.get_untracked() == Some(id) {
                                                        set_manage_list_id.set(None);
                                                    } else {
                                                        set_manage_list_id.set(Some(id));
                                                        set_list_add_query.set(String::new());
                                                        set_list_add_results.set(Vec::new());
                                                        set_list_add_status.set(String::new());
                                                    }
                                                }
                                            >
                                                {move || if is_managed_btn() { "Fermer" } else { "Gérer" }}
                                            </button>
                                        </div>
                                    </div>
                                    {move || is_managed_panel().then(|| view! {
                                        <div class="list-manage">
                                            <div class="list-manage-actions">
                                                <button on:click={
                                                    let current = name_rename.clone();
                                                    move |_| {
                                                        if let Some(window) = web_sys::window() {
                                                            if let Ok(Some(value)) = window.prompt_with_message_and_default("Renommer la liste", &current) {
                                                                let value = value.trim().to_string();
                                                                if !value.is_empty() && value != current {
                                                                    rename_list_cb.run((id, value));
                                                                }
                                                            }
                                                        }
                                                    }
                                                }>"Renommer"</button>
                                                <button on:click={
                                                    let current = name_delete.clone();
                                                    move |_| {
                                                        if let Some(window) = web_sys::window() {
                                                            if window
                                                                .confirm_with_message(&format!("Supprimer la liste « {current} » ?"))
                                                                .unwrap_or(false)
                                                            {
                                                                delete_list_cb.run(id);
                                                            }
                                                        }
                                                    }
                                                }>"Supprimer"</button>
                                            </div>
                                            <div class="list-accounts">
                                                {if accounts.is_empty() {
                                                    view! { <p class="hint">"Aucun compte dans cette liste."</p> }.into_any()
                                                } else {
                                                    accounts.clone().into_iter().map(|account| {
                                                        let actor = account["actor"].as_str().unwrap_or("").to_string();
                                                        let handle = account["handle"].as_str().unwrap_or("").to_string();
                                                        let label = account["name"]
                                                            .as_str()
                                                            .filter(|name| !name.trim().is_empty())
                                                            .map(str::to_string)
                                                            .unwrap_or_else(|| handle.clone());
                                                        let icon = account["icon"].as_str().map(str::to_string);
                                                        let initial = handle
                                                            .trim_start_matches('@')
                                                            .chars()
                                                            .next()
                                                            .unwrap_or('?')
                                                            .to_uppercase()
                                                            .to_string();
                                                        let avatar = match icon {
                                                            Some(src) => view! {
                                                                <img class="avatar small" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                                                            }
                                                            .into_any(),
                                                            None => view! {
                                                                <span class="avatar avatar-fallback small">{initial}</span>
                                                            }
                                                            .into_any(),
                                                        };
                                                        let actor_remove = actor.clone();
                                                        view! {
                                                            <div class="list-account">
                                                                {avatar}
                                                                <div class="who">
                                                                    <span class="name">{label}</span>
                                                                    <span class="handle">{handle}</span>
                                                                </div>
                                                                <button on:click=move |_| set_list_member_cb.run((id, actor_remove.clone(), false))>
                                                                    "Retirer"
                                                                </button>
                                                            </div>
                                                        }
                                                    }).collect_view().into_any()
                                                }}
                                            </div>
                                            <form class="list-add-form" on:submit=move |ev| {
                                                ev.prevent_default();
                                                search_list_accounts_cb.run((id, list_add_query.get_untracked()));
                                            }>
                                                <input
                                                    placeholder="Compte déjà connu du serveur (nom, @compte@domaine…)"
                                                    prop:value=move || list_add_query.get()
                                                    on:input=move |ev| {
                                                        let value = event_target_value(&ev);
                                                        set_list_add_query.set(value.clone());
                                                        search_list_accounts_cb.run((id, value));
                                                    }
                                                />
                                                <button type="submit">"Chercher"</button>
                                            </form>
                                            <p class="status">{move || list_add_status.get()}</p>
                                            <div class="list-add-results">
                                                {move || {
                                                    let list_id = id;
                                                    let current_lists = lists.get();
                                                    let members: HashSet<String> = current_lists
                                                        .iter()
                                                        .find(|item| item["id"].as_i64() == Some(list_id))
                                                        .and_then(|item| item["accounts"].as_array())
                                                        .map(|accounts| {
                                                            accounts
                                                                .iter()
                                                                .filter_map(|account| account["actor"].as_str().map(str::to_string))
                                                                .collect()
                                                        })
                                                        .unwrap_or_default();
                                                    list_add_results.get().into_iter().map(|account| {
                                                        let actor = account["actor"].as_str().unwrap_or("").to_string();
                                                        let handle = account["handle"].as_str().unwrap_or("").to_string();
                                                        let label = account["name"]
                                                            .as_str()
                                                            .filter(|name| !name.trim().is_empty())
                                                            .map(str::to_string)
                                                            .unwrap_or_else(|| handle.clone());
                                                        let icon = account["icon"].as_str().map(str::to_string);
                                                        let initial = handle
                                                            .trim_start_matches('@')
                                                            .chars()
                                                            .next()
                                                            .unwrap_or('?')
                                                            .to_uppercase()
                                                            .to_string();
                                                        let avatar = match icon {
                                                            Some(src) => view! {
                                                                <img class="avatar small" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                                                            }
                                                            .into_any(),
                                                            None => view! {
                                                                <span class="avatar avatar-fallback small">{initial}</span>
                                                            }
                                                            .into_any(),
                                                        };
                                                        let already = members.contains(&actor);
                                                        let actor_add = actor.clone();
                                                        view! {
                                                            <div class="list-account">
                                                                {avatar}
                                                                <div class="who">
                                                                    <span class="name">{label}</span>
                                                                    <span class="handle">{handle}</span>
                                                                </div>
                                                                <button
                                                                    disabled=already
                                                                    on:click=move |_| set_list_member_cb.run((list_id, actor_add.clone(), true))
                                                                >
                                                                    {if already { "Ajouté" } else { "Ajouter" }}
                                                                </button>
                                                            </div>
                                                        }
                                                    }).collect_view()
                                                }}
                                            </div>
                                        </div>
                                    })}
                                </div>
                            }
                        }).collect_view()
                    }}
                </div>
            </section>
            })}

            <section class="timeline" id="timeline">
                {move || {
                    items.get().into_iter().filter_map(|item| {
                        let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
                        if kind == "Announce" {
                            let boosted = item.get("_object").cloned();
                            if !boosted.as_ref().map(Value::is_object).unwrap_or(false) {
                                return None;
                            }
                            let booster = item.get("actor").and_then(Value::as_str).unwrap_or("");
                            let booster_handle = actor_handle(booster);
                            let booster_initial = booster_handle
                                .chars()
                                .next()
                                .unwrap_or('?')
                                .to_uppercase()
                                .to_string();
                            let booster_icon = item
                                .get("_actor")
                                .and_then(|actor| actor.get("icon"))
                                .and_then(Value::as_str)
                                .map(str::to_string);
                            let booster_name = actor_display_name(item.get("_actor"));
                            let booster_avatar = match booster_icon {
                                Some(src) => view! {
                                    <img class="avatar small" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                                }
                                .into_any(),
                                None => view! {
                                    <span class="avatar avatar-fallback small">{booster_initial}</span>
                                }
                                .into_any(),
                            };
                            let published = item.get("published").and_then(Value::as_str).unwrap_or("");
                            let boosted_id = boosted
                                .as_ref()
                                .and_then(|object| object.get("id"))
                                .and_then(Value::as_str)
                                .map(str::to_string);
                            let class = if boosted_id.is_some() {
                                "post clickable boost"
                            } else {
                                "post boost"
                            };
                            let boosted_meta = boosted.clone();
                            let announce_id_for_boost = item.get("id").and_then(Value::as_str).map(str::to_string);
                            let boosted_by_me = item
                                .get("actor")
                                .and_then(Value::as_str)
                                .map(|actor| session.get().map(|stored| stored.actor == actor).unwrap_or(false))
                                .unwrap_or(false);
                            let boosted_view = boosted.map(|object| {
                                embedded_post(object, "Partagé", open_profile_cb, open_hashtag_cb, set_lightbox_images, set_lightbox_index).into_any()
                            });
                            return Some(view! {
                                <article
                                    class=class
                                    on:click=move |ev| {
                                        if link_from_event(&ev).is_some() {
                                            return;
                                        }
                                        if let Some(id) = boosted_id.clone() {
                                            open_thread_cb.run(id);
                                        }
                                    }
                                >
                                    <p class="boost-context">
                                        {booster_avatar}
                                        {match booster_name {
                                            Some(name) => view! {
                                                <strong class="author-name" data-account=booster.to_string()>{name}</strong>
                                            }
                                            .into_any(),
                                            None => view! {
                                                <strong data-account=booster.to_string()>{format!("@{booster_handle}")}</strong>
                                            }
                                            .into_any(),
                                        }}
                                        <span class="boost-label">
                                            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                                                stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                                                <path d="m17 1 4 4-4 4"></path>
                                                <path d="M3 11V9a4 4 0 0 1 4-4h14"></path>
                                                <path d="m7 23-4-4 4-4"></path>
                                                <path d="M21 13v2a4 4 0 0 1-4 4H3"></path>
                                            </svg>
                                            " a partagé"
                                        </span>
                                        <RelativeTime iso=published.to_string() />
                                    </p>
                                    {boosted_view}
                                    {boosted_meta.map(|object| view! {
                                        <PostMeta
                                            object=object
                                            session=session
                                            set_items=set_items
                                            open_profile=open_profile_cb
                                            open_thread=open_thread_cb
                                            open_reply=open_reply_cb
                                            open_quote=open_quote_cb
                                            reply_count=None
                                            initial_boost_id=if boosted_by_me { announce_id_for_boost.clone() } else { None }
                                            initially_boosted=boosted_by_me
                                        />
                                    })}
                                </article>
                            }
                            .into_any());
                        }
                        if kind != "Create" {
                            return None;
                        }
                        let object = item.get("object")?;
                        let raw = object.get("content").and_then(Value::as_str).unwrap_or("");
                        let content_html = display_html(raw, object.get("_mentions"));
                        let author = object
                            .get("attributedTo")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let handle = actor_handle(author);
                        let author_url = author.to_string();
                        let published = object.get("published").and_then(Value::as_str).unwrap_or("");
                        let images = post_images(&object);
                        let quote = object.get("_quote").cloned();
                        let post_id = object.get("id").and_then(Value::as_str).map(str::to_string);
                        let reply_to = object.get("inReplyTo").and_then(Value::as_str).map(str::to_string);
                        let clickable = post_id.is_some();
                        let icon = item
                            .get("_actor")
                            .and_then(|actor| actor.get("icon"))
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        let display_name = actor_display_name(
                            item.get("_actor").or_else(|| object.get("_actor")),
                        );
                        let author_view = match display_name {
                            Some(name) => view! { <span class="author-name">{name}</span> }.into_any(),
                            None => view! { {format!("@{handle}")} }.into_any(),
                        };
                        let initial = handle.chars().next().unwrap_or('?').to_uppercase().to_string();
                        let avatar = match icon {
                            Some(src) => view! {
                                <img class="avatar" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                            }
                            .into_any(),
                            None => view! {
                                <span class="avatar avatar-fallback">{initial}</span>
                            }
                            .into_any(),
                        };
                        let class = if clickable { "post clickable" } else { "post" };
                        let profile_for_author = open_profile_cb;
                        let profile_for_content = open_profile_cb;
                        let hashtag_for_content = open_hashtag_cb;
                        let author_for_click = author_url.clone();
                        Some(view! {
                            <article
                                class=class
                                on:click=move |ev| {
                                    if link_from_event(&ev).is_some() {
                                        return;
                                    }
                                    if let Some(id) = post_id.clone() {
                                        open_thread_cb.run(id);
                                    }
                                }
                            >
                                <header class="post-head">
                                    <div class="post-author">
                                        {avatar}
                                        <a
                                            class="author"
                                            href=author_url
                                            data-account=author_for_click.clone()
                                            on:click=move |ev| {
                                                ev.prevent_default();
                                                ev.stop_propagation();
                                                profile_for_author.run(author_for_click.clone());
                                            }
                                        >
                                            {author_view}
                                        </a>
                                        {reply_to.clone().map(|_| view! {
                                            <span class="thread-badge" title="Dans une discussion">
                                                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                                                    stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                                                    <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"></path>
                                                </svg>
                                                "fil"
                                            </span>
                                        })}
                                    </div>
                                    <div class="post-meta">
                                        <RelativeTime iso=published.to_string() />
                                    </div>
                                </header>
                                {match object.get("_thread_summary").and_then(Value::as_array).cloned() {
                                    Some(summary) if !summary.is_empty() => view! {
                                        <div class="thread-summary" on:click=|ev| ev.stop_propagation()>
                                            <span class="thread-summary-title">"Discussion"</span>
                                            <div class="thread-summary-list">
                                                {summary.into_iter().map(|entry| {
                                                    let id = entry["id"].as_str().unwrap_or("").to_string();
                                                    let actor = entry["actor"].as_str().unwrap_or("").to_string();
                                                    let name = entry["name"]
                                                        .as_str()
                                                        .map(str::trim)
                                                        .filter(|name| !name.is_empty())
                                                        .map(str::to_string)
                                                        .unwrap_or_else(|| actor_address(&actor));
                                                    let icon = entry["icon"].as_str().map(str::to_string);
                                                    let excerpt = entry["excerpt"].as_str().unwrap_or("").to_string();
                                                    let current = entry["current"].as_bool().unwrap_or(false);
                                                    let href = thread_server_href(&id);
                                                    let initial = name
                                                        .chars()
                                                        .next()
                                                        .unwrap_or('?')
                                                        .to_uppercase()
                                                        .to_string();
                                                    let avatar = match icon {
                                                        Some(src) => view! {
                                                            <img class="avatar small" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                                                        }
                                                        .into_any(),
                                                        None => view! {
                                                            <span class="avatar avatar-fallback small">{initial}</span>
                                                        }
                                                        .into_any(),
                                                    };
                                                    view! {
                                                        <a
                                                            class="thread-summary-item"
                                                            class:current=current
                                                            href=href
                                                            data-account=actor
                                                            on:click=|ev| ev.stop_propagation()
                                                        >
                                                            {avatar}
                                                            <span class="thread-summary-text">
                                                                <strong>{name}</strong>
                                                                <span class="thread-summary-excerpt">{excerpt}</span>
                                                            </span>
                                                        </a>
                                                    }
                                                }).collect_view()}
                                            </div>
                                        </div>
                                    }
                                    .into_any(),
                                    _ => reply_to.map(|_| view! {
                                        <p class="reply-context">"↳ Dans une discussion — clique pour voir le fil"</p>
                                    })
                                    .into_any(),
                                }}
                                <PostContent
                                    html=content_html
                                    open_profile=profile_for_content
                                    open_hashtag=hashtag_for_content
                                />
                                {quote.map(|quote| embedded_post(quote, "Citation", open_profile_cb, open_hashtag_cb, set_lightbox_images, set_lightbox_index))}
                                {object.get("_preview").cloned().map(|preview| view! { <LinkPreview preview=preview /> })}
                                {(!images.is_empty()).then(|| {
                                    let gallery = images.clone();
                                    view! {
                                    <div class="media-grid">
                                        {images.into_iter().enumerate().map(|(index, (image_url, alt))| {
                                            let href = image_url.clone();
                                            let gallery = gallery.clone();
                                            view! {
                                                <a
                                                    href=href
                                                    on:click=move |ev| {
                                                        ev.prevent_default();
                                                        ev.stop_propagation();
                                                        open_lightbox(gallery.clone(), index, set_lightbox_images, set_lightbox_index);
                                                    }
                                                >
                                                    <img src=image_url alt=alt loading="lazy" referrerpolicy="no-referrer" />
                                                </a>
                                            }
                                        }).collect_view()}
                                    </div>
                                    }
                                })}
                                <PostMeta
                                    object=object.clone()
                                    session=session
                                    set_items=set_items
                                    open_profile=open_profile_cb
                                    open_thread=open_thread_cb
                                    open_reply=open_reply_cb
                                    open_quote=open_quote_cb
                                    reply_count=None
                                    initial_boost_id=None
                                    initially_boosted=false
                                />
                            </article>
                        }
                        .into_any())
                    }).collect_view()
                }}
            </section>

            {move || thread_open.get().then(|| {
                let focus = thread_focus.get().unwrap_or_default();
                view! {
                    <div
                        class="thread-overlay"
                        class:above-profile=move || thread_over_profile.get()
                        on:click=move |_| close_thread(set_thread_open, set_thread_pushed, thread_pushed.get())
                    >
                        <section class="thread-panel" on:click=|ev| ev.stop_propagation()>
                            <header class="thread-head">
                                <h2>"Discussion"</h2>
                                <button
                                    class="overlay-close"
                                    on:click=move |ev| {
                                        ev.stop_propagation();
                                        close_thread(set_thread_open, set_thread_pushed, thread_pushed.get());
                                    }
                                >
                                    "Fermer"
                                </button>
                            </header>
                            <p class="status">{move || thread_status.get()}</p>
                            {move || {
                                let items = thread_items.get();
                                thread_items_view(items, &focus, open_profile_cb, open_hashtag_cb, open_thread_cb, open_reply_cb, open_quote_cb, session, set_items, set_lightbox_images, set_lightbox_index, false)
                            }}
                        </section>
                    </div>
                }
            })}

            {move || view_open.get().then(|| {
                let data = view_data.get();
                view! {
                    <div
                        class="profile-overlay"
                        on:click=move |_| close_profile(set_view_open, set_view_pushed, view_pushed.get())
                    >
                        <section class="profile-card profile-view-card" on:click=|ev| ev.stop_propagation()>
                            <div class="profile-view-head">
                                <strong>"Profil"</strong>
                                <button
                                    class="overlay-close"
                                    on:click=move |ev| {
                                        ev.stop_propagation();
                                        close_profile(set_view_open, set_view_pushed, view_pushed.get());
                                    }
                                >
                                    "Fermer"
                                </button>
                            </div>
                            {match data {
                                Some(profile) => {
                                    let actor = profile["actor"].as_str().unwrap_or("").to_string();
                                    let handle = profile["handle"].as_str().unwrap_or("").to_string();
                                    let name = profile["name"]
                                        .as_str()
                                        .map(str::trim)
                                        .filter(|name| !name.is_empty())
                                        .map(str::to_string)
                                        .unwrap_or_else(|| handle.clone());
                                    let summary = profile["summary"].as_str().unwrap_or("").to_string();
                                    let icon = profile["icon"].as_str().map(str::to_string);
                                    let icon_for_zoom = icon.clone();
                                    let name_for_zoom = name.clone();
                                    let image = profile["image"].as_str().map(str::to_string);
                                    let initial = handle
                                        .trim_start_matches('@')
                                        .chars()
                                        .next()
                                        .unwrap_or('?')
                                        .to_uppercase()
                                        .to_string();
                                    let avatar = match icon {
                                        Some(src) => view! {
                                            <img class="avatar" src=src alt="" referrerpolicy="no-referrer" />
                                        }
                                        .into_any(),
                                        None => view! {
                                            <span class="avatar avatar-fallback">{initial}</span>
                                        }
                                        .into_any(),
                                    };
                                    let label = handle.clone();
                                    let actor_for_state = actor.clone();
                                    let actor_for_pending_btn = actor.clone();
                                    let actor_for_pending_label = actor.clone();
                                    let follow_actor = actor.clone();
                                    let list_picker_actor = actor.clone();
                                    let profile_actor_for_shares = actor.clone();
                                    let initially_following = profile["following"].as_bool().unwrap_or(false);
                                    let is_following = move || {
                                        follow_states
                                            .with(|states| states.get(&actor_for_state).copied())
                                            .unwrap_or(initially_following)
                                    };
                                    let banner_class = if image.is_some() {
                                        "profile-banner"
                                    } else {
                                        "profile-banner placeholder"
                                    };
                                    let banner_style = image
                                        .as_ref()
                                        .map(|url| format!("background-image:url(\"{url}\")"))
                                        .unwrap_or_default();
                                    let posts_count = profile.pointer("/counts/posts").and_then(Value::as_u64).unwrap_or(0);
                                    let followers_count = profile.pointer("/counts/followers").and_then(Value::as_u64).unwrap_or(0);
                                    let following_count = profile.pointer("/counts/following").and_then(Value::as_u64).unwrap_or(0);
                                    let is_own = session
                                        .get()
                                        .map(|stored| stored.actor == actor)
                                        .unwrap_or(false);
                                    let tab = view_tab.get();
                                    let raw_posts = view_posts.get();
                                    let shares: Vec<Value> = raw_posts
                                        .iter()
                                        .filter(|item| item["type"].as_str() == Some("Announce"))
                                        .cloned()
                                        .collect();
                                    let mut notes: Vec<Value> = raw_posts
                                        .into_iter()
                                        .filter_map(|item| {
                                            let object = match item["type"].as_str() {
                                                Some("Create") => item.get("object").cloned(),
                                                _ => None,
                                            }?;
                                            if tab == "media" && post_images(&object).is_empty() {
                                                return None;
                                            }
                                            Some(object)
                                        })
                                        .collect();
                                    notes.sort_by(|left, right| {
                                        right["published"]
                                            .as_str()
                                            .unwrap_or("")
                                            .cmp(left["published"].as_str().unwrap_or(""))
                                    });
                                    let posts_status = view_posts_status.get();
                                    let shares_view = if shares.is_empty() {
                                        view! { <p class="status">"Aucun partage."</p> }.into_any()
                                    } else {
                                        view! {
                                            <div class="shares-list">
                                                {shares.into_iter().map(|item| {
                                                    let announce_id = item["id"].as_str().unwrap_or("").to_string();
                                                    let object = item.get("_object").cloned();
                                                    let target = object.as_ref().and_then(|o| o["id"].as_str()).unwrap_or("").to_string();
                                                    let author = object.as_ref().and_then(|o| o["attributedTo"].as_str()).unwrap_or("").to_string();
                                                    let published = item["published"].as_str().unwrap_or("").to_string();
                                                    let body = object.map(|object| embedded_post(
                                                        object,
                                                        "Partagé",
                                                        open_profile_cb,
                                                        open_hashtag_cb,
                                                        set_lightbox_images,
                                                        set_lightbox_index,
                                                    ).into_any()).unwrap_or_else(|| view! {
                                                        <p class="status">"Message partagé indisponible."</p>
                                                    }.into_any());
                                                    let can_unboost = is_own && !announce_id.is_empty() && !target.is_empty() && !author.is_empty();
                                                    let announce_for_click = announce_id.clone();
                                                    let target_for_click = target.clone();
                                                    let author_for_click = author.clone();
                                                    view! {
                                                        <article class="post share-item">
                                                            <p class="post-meta">
                                                                <span>"Partagé " <RelativeTime iso=published.to_string() /></span>
                                                            </p>
                                                            {body}
                                                            {can_unboost.then(|| view! {
                                                                <button on:click=move |_| {
                                                                    let Some(stored) = session.get() else { return; };
                                                                    let announce_id = announce_for_click.clone();
                                                                    let target = target_for_click.clone();
                                                                    let author = author_for_click.clone();
                                                                    set_view_status.set("Annulation du partage…".to_string());
                                                                    spawn_local(async move {
                                                                        let result = async {
                                                                            let mut client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                                                                            client.unboost(&announce_id, &target, &author).await?;
                                                                            client.timeline_for_list(current_timeline_list()).await
                                                                        }.await;
                                                                        match result {
                                                                            Ok(items) => {
                                                                                set_items.set(items);
                                                                                set_view_posts.update(|posts| posts.retain(|post| post["id"].as_str() != Some(announce_id.as_str())));
                                                                                set_view_status.set("Partage annulé.".to_string());
                                                                            }
                                                                            Err(error) => set_view_status.set(format!("Erreur : {error}")),
                                                                        }
                                                                    });
                                                                }>"Annuler le partage"</button>
                                                            })}
                                                        </article>
                                                    }
                                                }).collect_view()}
                                            </div>
                                        }
                                        .into_any()
                                    };
                                    let posts_view = if tab == "following" {
                                        account_list_view(
                                            view_following.get(),
                                            view_relations_status.get(),
                                            open_profile_cb,
                                        )
                                    } else if tab == "followers" {
                                        account_list_view(
                                            view_followers.get(),
                                            view_relations_status.get(),
                                            open_profile_cb,
                                        )
                                    } else if tab == "shares" {
                                        shares_view
                                    } else if notes.is_empty() {
                                        view! {
                                            <p class="status">
                                                {if posts_status.is_empty() {
                                                    if tab == "media" { "Aucun média." } else { "Aucune publication." }
                                                } else {
                                                    posts_status.as_str()
                                                }}
                                            </p>
                                        }
                                        .into_any()
                                    } else {
                                        thread_items_view(
                                            notes,
                                            "",
                                            open_profile_cb,
                                            open_hashtag_cb,
                                            open_thread_cb,
                                            open_reply_cb,
                                            open_quote_cb,
                                            session,
                                            set_items,
                                            set_lightbox_images,
                                            set_lightbox_index,
                                            true,
                                        )
                                        .into_any()
                                    };
                                    view! {
                                        <div class=banner_class style=banner_style></div>
                                        <div class="profile-body">
                                            <div
                                                class="profile-avatar profile-avatar-zoom"
                                                on:click=move |_| {
                                                    if let Some(src) = icon_for_zoom.clone() {
                                                        open_lightbox(
                                                            vec![(src, format!("Photo de profil de {name_for_zoom}"))],
                                                            0,
                                                            set_lightbox_images,
                                                            set_lightbox_index,
                                                        );
                                                    }
                                                }
                                            >{avatar}</div>
                                            <div class="profile-meta">
                                                <h1>{name}</h1>
                                                <span class="muted">{handle}</span>
                                                <a
                                                    class="profile-original"
                                                    href=actor.clone()
                                                    target="_blank"
                                                    rel="noreferrer"
                                                >"Voir le profil original ↗"</a>
                                                <div
                                                    class="profile-bio"
                                                    inner_html=move || display_html(&summary, None)
                                                    on:click=move |ev| {
                                                        if let Some(href) = link_from_event(&ev) {
                                                            if let Some(tag) = hashtag_from_link(&href) {
                                                                if !is_local_hashtag_href(&href) {
                                                                    ev.prevent_default();
                                                                    ev.stop_propagation();
                                                                    open_hashtag_cb.run(tag);
                                                                }
                                                            }
                                                        }
                                                    }
                                                ></div>
                                            </div>
                                        </div>
                                        <div class="profile-stats">
                                            <button
                                                class="profile-stat"
                                                on:click=move |_| set_view_tab.set("posts".to_string())
                                            >
                                                <strong>{posts_count}</strong>" publications"
                                            </button>
                                            <span
                                                class="relation-stat"
                                                on:mouseenter=move |_| {
                                                    set_hover_relation.set(Some("following".to_string()));
                                                }
                                                on:mouseleave=move |_| set_hover_relation.set(None)
                                            >
                                                <button
                                                    class="profile-stat"
                                                    on:click=move |_| set_view_tab.set("following".to_string())
                                                >
                                                    <strong>{following_count}</strong>" abonnements"
                                                </button>
                                                {move || {
                                                    (hover_relation.get().as_deref() == Some("following")).then(|| {
                                                        let items = view_following.get();
                                                        let status = view_relations_status.get();
                                                        view! {
                                                            <div
                                                                class="relation-popover"
                                                                on:click=|ev| ev.stop_propagation()
                                                            >
                                                                {account_list_view(items, status, open_profile_cb)}
                                                            </div>
                                                        }
                                                    })
                                                }}
                                            </span>
                                            <span
                                                class="relation-stat"
                                                on:mouseenter=move |_| {
                                                    set_hover_relation.set(Some("followers".to_string()));
                                                }
                                                on:mouseleave=move |_| set_hover_relation.set(None)
                                            >
                                                <button
                                                    class="profile-stat"
                                                    on:click=move |_| set_view_tab.set("followers".to_string())
                                                >
                                                    <strong>{followers_count}</strong>" abonnés"
                                                </button>
                                                {move || {
                                                    (hover_relation.get().as_deref() == Some("followers")).then(|| {
                                                        let items = view_followers.get();
                                                        let status = view_relations_status.get();
                                                        view! {
                                                            <div
                                                                class="relation-popover"
                                                                on:click=|ev| ev.stop_propagation()
                                                            >
                                                                {account_list_view(items, status, open_profile_cb)}
                                                            </div>
                                                        }
                                                    })
                                                }}
                                            </span>
                                        </div>
                                        {is_own.then(|| view! {
                                            <div class="profile-accounts">
                                                <span class="section-label">"Comptes liés"</span>
                                                <div class="account-switch-list">
                                                    {move || linked_accounts.get().into_iter().map(|item| {
                                                        let target = item["actor"].as_str().unwrap_or("").to_string();
                                                        let name = item["name"].as_str().unwrap_or("").to_string();
                                                        let username = item["username"].as_str().unwrap_or("").to_string();
                                                        let is_current = session.get().map(|stored| stored.actor == target).unwrap_or(false);
                                                        let target_click = target.clone();
                                                        view! {
                                                            <button
                                                                class="account-switch"
                                                                class:current=is_current
                                                                disabled=is_current
                                                                on:click=move |_| {
                                                                    let Some(stored) = session.get() else { return; };
                                                                    let target = target_click.clone();
                                                                    if target == stored.actor { return; }
                                                                    spawn_local(async move {
                                                                        let result = async {
                                                                            let mut client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                                                                            client.switch_account(&target).await
                                                                        }.await;
                                                                        match result {
                                                                            Ok(value) => {
                                                                                let Some(token) = value["token"].as_str().map(str::to_string) else { return; };
                                                                                let actor = value["actor"].as_str().unwrap_or(&target).to_string();
                                                                                let new_session = Session {
                                                                                    relay: stored.relay.clone(),
                                                                                    actor,
                                                                                    token,
                                                                                };
                                                                                let _ = session_save(&new_session).await;
                                                                                session.set(Some(new_session.clone()));
                                                                                set_view_open.set(false);
                                                                                set_view_pushed.set(false);
                                                                                set_items.set(Vec::new());
                                                                                refresh(Some(new_session.clone()), set_items, set_status);
                                                                                load_profile(
                                                                                    Some(new_session),
                                                                                    set_profile_name,
                                                                                    set_profile_summary_html,
                                                                                    set_profile_summary_text,
                                                                                    set_profile_avatar,
                                                                                    set_profile_header,
                                                                                    set_profile_status,
                                                                                );
                                                                                scroll_to_top();
                                                                            }
                                                                            Err(error) => set_view_status.set(format!("Basculement impossible : {error}")),
                                                                        }
                                                                    });
                                                                }
                                                            >
                                                                <span class="account-switch-name">
                                                                    {if name.is_empty() { username.clone() } else { name }}
                                                                </span>
                                                                <span class="account-switch-handle">
                                                                    {format!("@{username}@fedivers.veloinfo.quebec")}
                                                                </span>
                                                                {is_current.then(|| view! { <span class="account-switch-badge">"actif"</span> })}
                                                            </button>
                                                        }
                                                    }).collect_view()}
                                                </div>
                                            </div>
                                        })}
                                        <div class="profile-actions">
                                            {if is_own {
                                                view! {
                                                    <button on:click=move |_| {
                                                        set_view_open.set(false);
                                                        set_profile_open.set(true);
                                                        replace_app_url();
                                                        scroll_to_top();
                                                    }>
                                                        "Modifier le profil"
                                                    </button>
                                                    <button on:click=on_copy_address>
                                                        {move || if address_copy_status.get() == "Copié" {
                                                            "Adresse copiée"
                                                        } else {
                                                            "Copier le nom"
                                                        }}
                                                    </button>
                                                    <button on:click=on_logout>"Se déconnecter"</button>
                                                }
                                                .into_any()
                                            } else {
                                                view! {
                                                    <button
                                                        disabled=move || {
                                                            follow_pending.get().as_deref()
                                                                == Some(actor_for_pending_btn.as_str())
                                                        }
                                                        on:click=move |_| {
                                                            let following = follow_states
                                                                .with(|states| states.get(&follow_actor).copied())
                                                                .unwrap_or(initially_following);
                                                            toggle_follow_account(
                                                                session.get(),
                                                                follow_actor.clone(),
                                                                label.clone(),
                                                                following,
                                                                set_view_status,
                                                                set_items,
                                                                follow_states,
                                                                follow_pending,
                                                            );
                                                        }
                                                    >
                                                        {move || {
                                                            if follow_pending.get().as_deref()
                                                                == Some(actor_for_pending_label.as_str())
                                                            {
                                                                "…"
                                                            } else if is_following() {
                                                                "Se désabonner"
                                                            } else {
                                                                "Suivre"
                                                            }
                                                        }}
                                                    </button>
                                                }
                                                .into_any()
                                            }}
                                            <p class="status">{move || view_status.get()}</p>
                                        </div>
                                        <section class="list-picker" aria-label="Ajouter à une liste">
                                            <div class="list-picker-title">"Ajouter à une liste"</div>
                                            {move || {
                                                let actor_id = list_picker_actor.clone();
                                                let lists_now = lists.get();
                                                if lists_now.is_empty() {
                                                    return view! {
                                                        <div class="list-picker-empty">
                                                            <p class="hint">"Aucune liste pour le moment."</p>
                                                            <button on:click=move |_| {
                                                                set_lists_open.set(true);
                                                                set_manage_list_id.set(None);
                                                                load_lists(
                                                                    session.get_untracked(),
                                                                    set_lists,
                                                                    set_lists_status,
                                                                    selected_list,
                                                                );
                                                            }>"Créer une liste"</button>
                                                        </div>
                                                    }
                                                    .into_any();
                                                }
                                                view! {
                                                    <div class="list-picker-list">
                                                        {lists_now.into_iter().map(|list| {
                                                            let list_id = list["id"].as_i64().unwrap_or(0);
                                                            let name = list["name"].as_str().unwrap_or("").to_string();
                                                            let member = list["accounts"]
                                                                .as_array()
                                                                .map(|accounts| {
                                                                    accounts.iter().any(|account| {
                                                                        account["actor"].as_str() == Some(actor_id.as_str())
                                                                    })
                                                                })
                                                                .unwrap_or(false);
                                                            let actor_click = actor_id.clone();
                                                            view! {
                                                                <button
                                                                    type="button"
                                                                    class:selected=member
                                                                    aria-pressed=member.to_string()
                                                                    title=if member { "Retirer de cette liste" } else { "Ajouter à cette liste" }
                                                                    on:click=move |_| set_list_member_cb.run((list_id, actor_click.clone(), !member))
                                                                >
                                                                    {if member { "✓ " } else { "+ " }}{name}
                                                                </button>
                                                            }
                                                        }).collect_view()}
                                                    </div>
                                                }
                                                .into_any()
                                            }}
                                        </section>
                                        {is_own.then(|| view! {
                                            <details class="pair-box profile-account" open=true>
                                                <summary>"Adresses liées"</summary>
                                                {move || {
                                                    let items = linked_emails.get();
                                                    if items.is_empty() {
                                                        view! {
                                                            <p class="hint">"Aucune adresse liée pour le moment."</p>
                                                        }
                                                        .into_any()
                                                    } else {
                                                        view! {
                                                            <ul class="linked-emails">
                                                                {items.into_iter().enumerate().map(|(index, item)| {
                                                                    let email = item["email"].as_str().unwrap_or("").to_string();
                                                                    view! {
                                                                        <li class="linked-email-item" class:featured=index == 0>
                                                                            <span class="linked-email">{email}</span>
                                                                        </li>
                                                                    }
                                                                }).collect_view()}
                                                            </ul>
                                                        }
                                                        .into_any()
                                                    }
                                                }}
                                                <p class="hint">
                                                    "Reçois un lien de confirmation sur ton compte DeltaChat ou ton courriel pour lier une nouvelle adresse."
                                                </p>
                                                <label>"Ajouter une adresse DeltaChat (ou lien d’invitation) ou un courriel"
                                                    <input
                                                        prop:value=move || email_link_input.get()
                                                        on:input=move |ev| set_email_link_input.set(event_target_value(&ev))
                                                    />
                                                </label>
                                                <button on:click=on_email_link>"Envoyer le lien de confirmation"</button>
                                                <p class="status">{move || email_link_status.get()}</p>
                                                {move || (email_confirm_need_code.get()
                                                    && email_confirm_token.get().map(|(_, kind)| kind == "link").unwrap_or(false))
                                                    .then(|| view! {
                                                        <label>"Code de confirmation (dans le message)"
                                                            <input
                                                                inputmode="numeric"
                                                                autocomplete="one-time-code"
                                                                prop:value=move || email_confirm_code.get()
                                                                on:input=move |ev| set_email_confirm_code.set(event_target_value(&ev))
                                                            />
                                                        </label>
                                                        <button class="primary" on:click=move |_| confirm_email_cb.run(())>
                                                            "Valider le code"
                                                        </button>
                                                    })}
                                            </details>
                                        })}
                                        <div class="profile-tabs">
                                            <button
                                                class:active=move || view_tab.get() == "posts"
                                                on:click=move |_| set_view_tab.set("posts".to_string())
                                            >
                                                "Publications"
                                            </button>
                                            <button
                                                class:active=move || view_tab.get() == "media"
                                                on:click=move |_| set_view_tab.set("media".to_string())
                                            >
                                                "Médias"
                                            </button>
                                            <button
                                                class:active=move || view_tab.get() == "shares"
                                                on:click={
                                                    let viewed_actor = profile_actor_for_shares.clone();
                                                    move |_| {
                                                        set_view_tab.set("shares".to_string());
                                                        if let Some(stored) = session.get() {
                                                            let viewed_actor = viewed_actor.clone();
                                                            spawn_local(async move {
                                                                let result = async {
                                                                    let mut client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                                                                    client.profile_posts(&viewed_actor).await
                                                                }.await;
                                                                if let Ok(items) = result {
                                                                    set_view_posts.set(items);
                                                                }
                                                            });
                                                        }
                                                    }
                                                }
                                            >
                                                "Partages"
                                            </button>
                                            <button
                                                class:active=move || view_tab.get() == "following"
                                                on:click=move |_| set_view_tab.set("following".to_string())
                                            >
                                                "Abonnements"
                                            </button>
                                            <button
                                                class:active=move || view_tab.get() == "followers"
                                                on:click=move |_| set_view_tab.set("followers".to_string())
                                            >
                                                "Abonnés"
                                            </button>
                                        </div>
                                        <div class="profile-posts">{posts_view}</div>
                                    }
                                    .into_any()
                                }
                                None => view! {
                                    <p class="status" style="padding:1.2rem">{move || view_status.get()}</p>
                                }
                                .into_any(),
                            }}
                        </section>
                    </div>
                }
            })}

            {move || {
                let images = lightbox_images.get();
                if images.is_empty() {
                    return None;
                }
                let index = lightbox_index.get().min(images.len() - 1);
                let total = images.len();
                let (url, alt) = images[index].clone();
                let caption = if alt.is_empty() { "Image".to_string() } else { alt.clone() };
                let prev_total = total;
                let next_total = total;
                Some(view! {
                    <div
                        class="lightbox"
                        on:click=move |_| set_lightbox_images.set(Vec::new())
                        on:wheel=move |ev: web_sys::WheelEvent| {
                            ev.prevent_default();
                            ev.stop_propagation();
                            let delta = ev.delta_y();
                            if delta == 0.0 {
                                return;
                            }
                            let factor = if delta < 0.0 { 1.12 } else { 0.89 };
                            let next = (lightbox_zoom.get_untracked() * factor).clamp(1.0, 5.0);
                            set_lightbox_zoom.set(next);
                            if next <= 1.001 {
                                set_lightbox_pan.set((0.0, 0.0));
                            }
                        }
                    >
                        {if total > 1 {
                            Some(view! {
                                <button
                                    class="lightbox-nav prev"
                                    aria-label="Image précédente"
                                    on:click=move |ev| {
                                        ev.stop_propagation();
                                        lightbox_pointers.set(HashMap::new());
                                        set_lightbox_index.update(|index| {
                                            *index = if *index == 0 { prev_total - 1 } else { *index - 1 };
                                        });
                                    }
                                >
                                    "‹"
                                </button>
                            })
                        } else {
                            None
                        }}
                        <figure on:click=|ev| ev.stop_propagation()>
                            <div
                                class="lightbox-stage"
                                class:zoomed=move || (lightbox_zoom.get() > 1.001)
                                on:pointerdown=move |ev: web_sys::PointerEvent| {
                                    if ev.pointer_type() == "mouse" && ev.button() != 0 {
                                        return;
                                    }
                                    let id = ev.pointer_id();
                                    let x = ev.client_x() as f64;
                                    let y = ev.client_y() as f64;
                                    lightbox_pointers.update(|map| {
                                        map.insert(id, (x, y));
                                    });
                                    let count = lightbox_pointers.with_untracked(|map| map.len());
                                    if count >= 2 {
                                        let values: Vec<(f64, f64)> = lightbox_pointers
                                            .with_untracked(|map| map.values().copied().collect());
                                        let dx = values[0].0 - values[1].0;
                                        let dy = values[0].1 - values[1].1;
                                        let distance = (dx * dx + dy * dy).sqrt().max(1.0);
                                        if lightbox_pinch.with_untracked(|pinch| pinch.is_none()) {
                                            lightbox_pinch.set(Some((
                                                distance,
                                                lightbox_zoom.get_untracked(),
                                            )));
                                        }
                                        set_lightbox_drag.set(None);
                                    } else if lightbox_zoom.get_untracked() > 1.001 {
                                        let (px, py) = lightbox_pan.get_untracked();
                                        set_lightbox_drag.set(Some((x, y, px, py)));
                                    }
                                }
                                on:pointermove=move |ev: web_sys::PointerEvent| {
                                    let id = ev.pointer_id();
                                    if !lightbox_pointers
                                        .with_untracked(|map| map.contains_key(&id))
                                    {
                                        return;
                                    }
                                    let x = ev.client_x() as f64;
                                    let y = ev.client_y() as f64;
                                    lightbox_pointers.update(|map| {
                                        map.insert(id, (x, y));
                                    });
                                    let count = lightbox_pointers.with_untracked(|map| map.len());
                                    if count >= 2 {
                                        let values: Vec<(f64, f64)> = lightbox_pointers
                                            .with_untracked(|map| map.values().copied().collect());
                                        let dx = values[0].0 - values[1].0;
                                        let dy = values[0].1 - values[1].1;
                                        let distance = (dx * dx + dy * dy).sqrt().max(1.0);
                                        if let Some((start_distance, start_zoom)) =
                                            lightbox_pinch.get_untracked()
                                        {
                                            let next = (start_zoom * distance / start_distance)
                                                .clamp(1.0, 5.0);
                                            set_lightbox_zoom.set(next);
                                            if next <= 1.001 {
                                                set_lightbox_pan.set((0.0, 0.0));
                                            }
                                        }
                                    } else if let Some((sx, sy, px, py)) =
                                        lightbox_drag.get_untracked()
                                    {
                                        set_lightbox_pan
                                            .set((px + (x - sx), py + (y - sy)));
                                    }
                                }
                                on:pointerup=move |ev: web_sys::PointerEvent| {
                                    let id = ev.pointer_id();
                                    lightbox_pointers.update(|map| {
                                        map.remove(&id);
                                    });
                                    let remaining = lightbox_pointers.with_untracked(|map| map.len());
                                    if remaining < 2 {
                                        lightbox_pinch.set(None);
                                    }
                                    if remaining == 0 {
                                        set_lightbox_drag.set(None);
                                    } else if lightbox_zoom.get_untracked() > 1.001 {
                                        if let Some((x, y)) = lightbox_pointers
                                            .with_untracked(|map| map.values().next().copied())
                                        {
                                            let (px, py) = lightbox_pan.get_untracked();
                                            set_lightbox_drag.set(Some((x, y, px, py)));
                                        }
                                    }
                                }
                                on:pointercancel=move |ev: web_sys::PointerEvent| {
                                    let id = ev.pointer_id();
                                    lightbox_pointers.update(|map| {
                                        map.remove(&id);
                                    });
                                    let remaining = lightbox_pointers.with_untracked(|map| map.len());
                                    if remaining < 2 {
                                        lightbox_pinch.set(None);
                                    }
                                    if remaining == 0 {
                                        set_lightbox_drag.set(None);
                                    }
                                }
                                on:pointerleave=move |ev: web_sys::PointerEvent| {
                                    let id = ev.pointer_id();
                                    lightbox_pointers.update(|map| {
                                        map.remove(&id);
                                    });
                                    let remaining = lightbox_pointers.with_untracked(|map| map.len());
                                    if remaining < 2 {
                                        lightbox_pinch.set(None);
                                    }
                                    if remaining == 0 {
                                        set_lightbox_drag.set(None);
                                    }
                                }
                            >
                                <img
                                    src=url
                                    alt=alt
                                    draggable="false"
                                    style=move || {
                                        let zoom = lightbox_zoom.get();
                                        let (x, y) = lightbox_pan.get();
                                        format!("transform: translate({x}px, {y}px) scale({zoom});")
                                    }
                                    on:dblclick=move |ev| {
                                        ev.stop_propagation();
                                        if lightbox_zoom.get_untracked() > 1.001 {
                                            set_lightbox_zoom.set(1.0);
                                            set_lightbox_pan.set((0.0, 0.0));
                                        } else {
                                            set_lightbox_zoom.set(2.5);
                                            set_lightbox_pan.set((0.0, 0.0));
                                        }
                                    }
                                />
                            </div>
                            <figcaption>
                                {move || {
                                    let zoom = lightbox_zoom.get();
                                    if zoom > 1.001 {
                                        format!("{caption} — {} / {total} — {:.0} %", index + 1, zoom * 100.0)
                                    } else {
                                        format!("{caption} — {} / {total}", index + 1)
                                    }
                                }}
                            </figcaption>
                        </figure>
                        {if total > 1 {
                            Some(view! {
                                <button
                                    class="lightbox-nav next"
                                    aria-label="Image suivante"
                                    on:click=move |ev| {
                                        ev.stop_propagation();
                                        lightbox_pointers.set(HashMap::new());
                                        set_lightbox_index.update(|index| {
                                            *index = if *index + 1 >= next_total { 0 } else { *index + 1 };
                                        });
                                    }
                                >
                                    "›"
                                </button>
                            })
                        } else {
                            None
                        }}
                        <div class="lightbox-topbar">
                        <div class="lightbox-tools" on:click=|ev| ev.stop_propagation()>
                            <button
                                type="button"
                                title="Zoom arrière"
                                aria-label="Zoom arrière"
                                disabled=move || (lightbox_zoom.get() <= 1.001)
                                on:click=move |_| {
                                    let next = (lightbox_zoom.get_untracked() / 1.5).clamp(1.0, 5.0);
                                    set_lightbox_zoom.set(next);
                                    if next <= 1.001 {
                                        set_lightbox_pan.set((0.0, 0.0));
                                    }
                                }
                            >
                                "−"
                            </button>
                            <button
                                type="button"
                                title="Réinitialiser le zoom"
                                aria-label="Réinitialiser le zoom"
                                on:click=move |_| {
                                    set_lightbox_zoom.set(1.0);
                                    set_lightbox_pan.set((0.0, 0.0));
                                }
                            >
                                {move || format!("{:.0} %", lightbox_zoom.get() * 100.0)}
                            </button>
                            <button
                                type="button"
                                title="Zoom avant"
                                aria-label="Zoom avant"
                                disabled=move || (lightbox_zoom.get() >= 4.999)
                                on:click=move |_| {
                                    let next = (lightbox_zoom.get_untracked() * 1.5).clamp(1.0, 5.0);
                                    set_lightbox_zoom.set(next);
                                }
                            >
                                "+"
                            </button>
                        </div>
                        <button
                            class="overlay-close lightbox-close"
                            on:click=move |ev| {
                                ev.stop_propagation();
                                set_lightbox_images.set(Vec::new());
                            }
                        >
                            "Fermer"
                        </button>
                        </div>
                    </div>
                })
            }}

            <div class="composer-fab-wrap">
                <button
                    class="composer-fab"
                    class:active=move || composer_open.get()
                    title="Composer"
                    aria-label="Composer"
                    on:click=move |_| {
                        set_composer_open.update(|open| *open = !*open);
                        if composer_open.get() {
                            set_composer_preview_mode.set(false);
                            set_edit_id.set(None);
                            set_composer_visibility.set("public".to_string());
                        }
                        set_search_open.set(false);
                        set_notifications_open.set(false);
                        set_lists_open.set(false);
                    }
                >
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                        stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <path d="M12 20h9"></path>
                        <path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z"></path>
                    </svg>
                </button>
            </div>

            <nav class="bottom-nav">
                <button on:click=move |_| {
                    set_view_open.set(false);
                    set_view_pushed.set(false);
                    set_thread_open.set(false);
                    set_thread_pushed.set(false);
                    set_profile_open.set(false);
                    set_composer_open.set(false);
                    set_search_open.set(false);
                    set_notifications_open.set(false);
                    set_lists_open.set(false);
                    replace_app_url();
                    scroll_to_top();
                }>
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                        stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <path d="m3 11 9-8 9 8v10a1 1 0 0 1-1 1h-5v-6H9v6H4a1 1 0 0 1-1-1z"></path>
                    </svg>
                    "Accueil"
                </button>
                <button
                    class="profile-tab"
                    class:active=move || view_open.get()
                    on:click=move |_| {
                        if let Some(stored) = session.get() {
                            open_profile(
                                Some(stored.clone()),
                                stored.actor.clone(),
                                true,
                                set_view_open,
                                set_view_actor,
                                set_view_data,
                                set_view_status,
                                set_view_pushed,
                            );
                        }
                        set_profile_open.set(false);
                        set_composer_open.set(false);
                        set_search_open.set(false);
                        set_notifications_open.set(false);
                        set_lists_open.set(false);
                    }
                >
                    {move || {
                        let initial = session
                            .get()
                            .map(|stored| actor_handle(&stored.actor))
                            .and_then(|handle| handle.chars().next())
                            .unwrap_or('?')
                            .to_uppercase()
                            .to_string();
                        match profile_avatar.get() {
                            Some(src) => view! {
                                <img class="avatar nav-avatar" src=src alt="" referrerpolicy="no-referrer" />
                            }
                            .into_any(),
                            None => view! {
                                <span class="avatar avatar-fallback nav-avatar">{initial}</span>
                            }
                            .into_any(),
                        }
                    }}
                    <span class="nav-name">
                        {move || {
                            let name = profile_name.get();
                            if name.trim().is_empty() {
                                session
                                    .get()
                                    .map(|stored| actor_handle(&stored.actor))
                                    .unwrap_or_default()
                            } else {
                                name
                            }
                        }}
                    </span>
                </button>
                <button
                    class:active=move || notifications_open.get()
                    on:click=move |_| {
                        set_notifications_open.update(|open| *open = !*open);
                        set_composer_open.set(false);
                        set_search_open.set(false);
                        set_lists_open.set(false);
                        if notifications_open.get() {
                            load_notifications(
                                session.get(),
                                set_notifications,
                                set_notifications_unread,
                            );
                        }
                    }
                >
                    <span class="nav-icon-wrap">
                        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                            stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                            <path d="M18 8a6 6 0 0 0-12 0c0 7-3 7-3 9h18c0-2-3-2-3-9"></path>
                            <path d="M13.73 21a2 2 0 0 1-3.46 0"></path>
                        </svg>
                        {move || (notifications_unread.get() > 0).then(|| {
                            let count = notifications_unread.get();
                            view! {
                                <span class="notif-badge">
                                    {if count > 99 { "99+".to_string() } else { count.to_string() }}
                                </span>
                            }
                        })}
                    </span>
                    "Notifs"
                </button>
                <button
                    class:active=move || search_open.get()
                    on:click=move |_| {
                        set_search_open.update(|open| *open = !*open);
                        set_composer_open.set(false);
                        set_notifications_open.set(false);
                        set_lists_open.set(false);
                    }
                >
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                        stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <circle cx="11" cy="11" r="7"></circle>
                        <path d="m20 20-3.5-3.5"></path>
                    </svg>
                    "Chercher"
                </button>
                <button
                    class:active=move || lists_open.get()
                    on:click=move |_| {
                        set_lists_open.update(|open| *open = !*open);
                        set_composer_open.set(false);
                        set_notifications_open.set(false);
                        set_search_open.set(false);
                        if lists_open.get() {
                            load_lists(
                                session.get(),
                                set_lists,
                                set_lists_status,
                                selected_list,
                            );
                        }
                    }
                >
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                        stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <path d="M8 6h13"></path>
                        <path d="M8 12h13"></path>
                        <path d="M8 18h13"></path>
                        <path d="M3 6h.01"></path>
                        <path d="M3 12h.01"></path>
                        <path d="M3 18h.01"></path>
                    </svg>
                    "Listes"
                </button>
            </nav>

            {move || hover_account.get().map(|actor| {
                let profile = hover_profile.get();
                let status = hover_status.get();
                let pos = hover_pos.get();
                let handle = profile
                    .as_ref()
                    .and_then(|value| value["handle"].as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| actor_address(&actor));
                let name = profile
                    .as_ref()
                    .and_then(|value| value["name"].as_str())
                    .filter(|name| !name.trim().is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| handle.clone());
                let icon = profile
                    .as_ref()
                    .and_then(|value| value["icon"].as_str())
                    .map(str::to_string);
                let initial = handle
                    .trim_start_matches('@')
                    .chars()
                    .next()
                    .unwrap_or('?')
                    .to_uppercase()
                    .to_string();
                let avatar = match icon {
                    Some(src) => view! {
                        <img class="avatar" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                    }
                    .into_any(),
                    None => view! {
                        <span class="avatar avatar-fallback">{initial}</span>
                    }
                    .into_any(),
                };
                let summary = profile
                    .as_ref()
                    .and_then(|value| value["summary"].as_str())
                    .map(html_to_text)
                    .unwrap_or_default();
                let summary: String = summary.trim().chars().take(320).collect();
                let followers = profile
                    .as_ref()
                    .and_then(|value| value.pointer("/counts/followers"))
                    .and_then(Value::as_u64);
                let following_count = profile
                    .as_ref()
                    .and_then(|value| value.pointer("/counts/following"))
                    .and_then(Value::as_u64);
                let following = follow_states
                    .with(|states| states.get(&actor).copied())
                    .or_else(|| {
                        profile
                            .as_ref()
                            .and_then(|value| value["following"].as_bool())
                    })
                    .unwrap_or(false);
                let pending = follow_pending.get().as_deref() == Some(actor.as_str());
                let is_self = session
                    .get()
                    .map(|stored| stored.actor == actor)
                    .unwrap_or(false);
                let actor_open = actor.clone();
                let actor_follow = actor.clone();
                let actor_link = profile
                    .as_ref()
                    .and_then(|value| value["actor"].as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| actor.clone());
                let label = handle.clone();
                view! {
                    <div
                        class="account-hover-card"
                        style=format!("left:{:.0}px; top:{:.0}px;", pos.0, pos.1)
                        on:click=|ev| ev.stop_propagation()
                    >
                        <div class="hover-head">
                            {avatar}
                            <div class="who">
                                <button
                                    class="hover-name"
                                    on:click=move |_| {
                                        set_hover_account.set(None);
                                        set_hover_profile.set(None);
                                        set_hover_status.set(String::new());
                                        open_profile_cb.run(actor_open.clone());
                                    }
                                >
                                    {name}
                                </button>
                                <span class="handle">{handle}</span>
                            </div>
                        </div>
                        {(!summary.is_empty()).then(|| view! {
                            <p class="hover-bio">{summary}</p>
                        })}
                        <div class="hover-counts">
                            {followers.map(|count| view! { <span><strong>{count}</strong>" abonnés"</span> })}
                            {following_count.map(|count| view! { <span><strong>{count}</strong>" abonnements"</span> })}
                        </div>
                        <a
                            class="hover-original"
                            href=actor_link
                            target="_blank"
                            rel="noreferrer"
                            on:click=|ev| ev.stop_propagation()
                        >"Voir le profil original ↗"</a>
                        <div class="hover-actions">
                            {(!is_self).then(|| view! {
                                <button
                                    class="hover-follow"
                                    class:active=following
                                    disabled=pending
                                    on:click=move |_| {
                                        let profile_value = hover_profile.get();
                                        let currently_following = follow_states
                                            .with(|states| states.get(&actor_follow).copied())
                                            .or_else(|| {
                                                profile_value
                                                    .as_ref()
                                                    .and_then(|value| value["following"].as_bool())
                                            })
                                            .unwrap_or(false);
                                        toggle_follow_account(
                                            session.get(),
                                            actor_follow.clone(),
                                            label.clone(),
                                            currently_following,
                                            set_hover_status,
                                            set_items,
                                            follow_states,
                                            follow_pending,
                                        );
                                    }
                                >
                                    {move || if follow_pending.get().as_deref() == Some(actor.as_str()) {
                                        "…"
                                    } else if follow_states
                                        .with(|states| states.get(&actor).copied())
                                        .or_else(|| hover_profile.get().and_then(|value| value["following"].as_bool()))
                                        .unwrap_or(false)
                                    {
                                        "Se désabonner"
                                    } else {
                                        "S'abonner"
                                    }}
                                </button>
                            })}
                        </div>
                        {(!status.is_empty()).then(|| view! {
                            <p class="hover-status">{status}</p>
                        })}
                    </div>
                }
            })}

            {move || toast_message.get().map(|message| view! {
                <div
                    class="toast"
                    role="status"
                    on:click=move |_| set_toast_message.set(None)
                >
                    {message}
                </div>
            })}
        </main>
    }
    .into_any();

    view! {
        <style>{CSS}</style>
        <div class="screen" class:hidden=move || screen.get() != Screen::Loading>{loading}</div>
        <div class="screen" class:hidden=move || screen.get() != Screen::Setup>{setup}</div>
        <div class="screen" class:hidden=move || screen.get() != Screen::Unlocked>{signed_in}</div>
    }
}

const CSS: &str = r#"
:root { color-scheme: light dark; --thread-line: #c2ad95; --thread-indent: .85rem; --thread-rail: .7rem; --thread-gutter: 1.7rem; }
* { box-sizing: border-box; }
img, video, iframe { max-width: 100%; }
body {
  margin: 0; min-height: 100vh; background: #f6f3ee; color: #1f1b16;
  font: 16px/1.55 system-ui, -apple-system, "Segoe UI", sans-serif;
}
.hidden { display: none !important; }
.app { max-width: 44rem; margin: 0 auto; padding: 1.5rem 1rem 3rem; }
.top { display: flex; align-items: center; justify-content: space-between; gap: .8rem; flex-wrap: wrap; margin-bottom: 1.2rem; }
.top-actions { display: flex; align-items: center; gap: .4rem; }
.logout-button { padding: .35rem .7rem; font-size: .78rem; border-radius: 999px; }
.me { min-width: 0; }
.top strong { font-size: 1.35rem; letter-spacing: -.02em; }
.muted { color: #7a6a58; font-size: .92rem; margin-left: .5rem; }
.address { display: block; margin-left: 0; font-size: .82rem; overflow-wrap: anywhere; }
.app { padding-bottom: 7.5rem; }
.composer-fab-wrap { position: fixed; left: 50%; transform: translateX(-50%); bottom: 4.8rem; z-index: 31; width: min(44rem, 100vw); padding: 0 1rem; display: flex; justify-content: flex-end; pointer-events: none; box-sizing: border-box; }
.composer-fab { position: static; pointer-events: auto; width: 3.5rem; height: 3.5rem; border-radius: 50%; border: 0; background: #8a4b1f; color: #fff; display: flex; align-items: center; justify-content: center; box-shadow: 0 10px 28px rgb(0 0 0 / 28%); }
.composer-fab svg { width: 1.5rem; height: 1.5rem; }
.composer-fab.active { background: #6f3b18; }
.bottom-nav { position: fixed; left: 0; right: 0; bottom: 0; z-index: 30; display: flex; justify-content: center; gap: .2rem; padding: .4rem .5rem calc(.4rem + env(safe-area-inset-bottom)); background: rgb(246 243 238 / 96%); border-top: 1px solid #e4dbcf; backdrop-filter: blur(10px); }
.bottom-nav button { flex: 1; max-width: 11rem; border: 0; background: transparent; display: flex; flex-direction: column; align-items: center; gap: .15rem; padding: .35rem .2rem; font-size: .7rem; color: #5d4e3e; }
.bottom-nav button.active { color: #8a4b1f; }
.bottom-nav svg { width: 1.25rem; height: 1.25rem; }
.nav-avatar { width: 1.45rem; height: 1.45rem; font-size: .65rem; }
.nav-name { max-width: 7.5rem; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: .7rem; }
.nav-icon-wrap { position: relative; display: inline-flex; }
.notif-badge {
  position: absolute; top: -.45rem; right: -.6rem; min-width: 1.05rem; height: 1.05rem;
  padding: 0 .25rem; border-radius: 999px; background: #d62828; color: #fff;
  font-size: .62rem; font-weight: 700; line-height: 1.05rem; text-align: center;
  box-shadow: 0 0 0 2px #f6f3ee;
}
.sheet-title { margin: .2rem 0 .4rem; font-size: 1.2rem; }
.notifications-head { display: flex; align-items: center; justify-content: space-between; gap: .6rem; margin-bottom: .4rem; }
.notifications-head .muted { margin-left: 0; }
.notif-read-all { padding: .25rem .55rem; font-size: .78rem; border-radius: 999px; }
.notifications-list { display: flex; flex-direction: column; }
.notification-row {
  display: flex; align-items: flex-start; gap: .65rem; width: 100%;
  padding: .65rem .4rem; border: 0; border-top: 1px solid #e4dbcf; border-radius: 0;
  background: transparent; color: inherit; text-align: left; cursor: pointer;
}
.notification-row.unread { background: #faf3ea; }
.notification-body { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: .15rem; }
.notification-text { font-size: .9rem; }
.notification-text strong { font-weight: 700; }
.notification-preview {
  color: #6b5a48; font-size: .84rem; display: -webkit-box;
  -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden;
}
.notification-preview:empty { display: none; }
.notification-row time { color: #7a6a58; font-size: .75rem; }
.notif-dot { width: .55rem; height: .55rem; border-radius: 50%; background: #8a4b1f; flex: none; margin-top: .35rem; }
.reply-target { display: flex; align-items: center; justify-content: space-between; gap: .5rem; flex-wrap: wrap; padding: .45rem .6rem; margin-bottom: .6rem; border-radius: 8px; background: #f3e7da; color: #8a4b1f; font-size: .82rem; }
.composer-visibility { display: flex; align-items: center; flex-wrap: wrap; gap: .6rem; margin: .65rem 0 .35rem; }
.composer-visibility span { flex: none; }
.composer-visibility select {
  flex: 0 1 auto; width: auto; max-width: min(100%, 20rem); min-width: 0;
  padding: .45rem .65rem; border: 1px solid #d8ccbc;
  border-radius: 10px; background: #fff; color: inherit; font: inherit; font-size: .88rem;
}
.reply-target button { padding: .2rem .45rem; font-size: .75rem; }
.sheet { position: fixed; left: 50%; transform: translateX(-50%); bottom: 4.7rem; z-index: 29; width: min(44rem, calc(100vw - 1.5rem)); max-width: calc(100vw - 1.5rem); min-width: 0; max-height: 80vh; overflow-y: auto; overflow-x: hidden; overscroll-behavior: contain; margin: 0; box-shadow: 0 20px 60px rgb(0 0 0 / 22%); }
#composer-sheet textarea { min-height: 11rem; resize: vertical; }
.sheet-head {
  position: sticky; top: -1.1rem; z-index: 6;
  display: flex; align-items: center; justify-content: space-between; gap: 1rem;
  margin: -1.1rem -1.2rem .55rem;
  padding: 1.1rem 1.2rem .45rem;
  background: inherit; border-bottom: 1px solid #e4dbcf;
}
.sheet-head .sheet-title { margin: 0; }
.overlay-close {
  flex: none; padding: .35rem .75rem; border-radius: 999px;
  border: 1px solid #d8ccbc; background: #fff; color: #5d4e3e;
  font-size: .84rem; font-weight: 600;
}
.profile-view-head {
  position: sticky; top: 0; z-index: 6;
  display: flex; align-items: center; justify-content: space-between; gap: 1rem;
  padding: .65rem 1.1rem; border-bottom: 1px solid #e4dbcf;
  background: inherit;
}
.composer-tabs { display: flex; gap: .3rem; margin: .4rem 0 .6rem; border-bottom: 1px solid #e4dbcf; }
.composer-tabs button { border: 0; border-bottom: 2px solid transparent; border-radius: 0; background: transparent; padding: .45rem .75rem; color: #7a6a58; }
.composer-tabs button.active { color: #8a4b1f; border-bottom-color: #8a4b1f; font-weight: 600; }
.composer-preview { min-height: 4.2rem; padding: .65rem .75rem; border: 1px solid #e4dbcf; border-radius: 10px; background: #fff; }
.composer-preview .post-content p:first-child { margin-top: 0; }
.composer-preview .post-content p:last-child { margin-bottom: 0; }
.composer-suggestions-anchor { position: relative; height: 0; z-index: 8; }
.composer-suggestions {
  position: absolute; margin: 0;
  border: 1px solid #e4dbcf; border-radius: 10px;
  background: #fffdf9; overflow: hidden; max-height: 14rem; overflow-y: auto;
  box-shadow: 0 14px 34px rgb(0 0 0 / 22%);
}
.composer-suggestion {
  display: flex; align-items: center; gap: .55rem; width: 100%;
  border: 0; border-radius: 0; background: transparent; padding: .45rem .65rem;
  text-align: left; color: inherit; cursor: pointer;
}
.composer-suggestion:hover, .composer-suggestion.active { background: #f3e7da; }
.composer-suggestion .avatar { width: 1.6rem; height: 1.6rem; flex: none; }
.composer-suggestion .who { display: flex; flex-direction: column; min-width: 0; }
.composer-suggestion .name { font-weight: 600; }
.composer-suggestion .handle { color: #7a6a58; font-size: .85rem; overflow: hidden; text-overflow: ellipsis; }
.composer-suggestion .tag { font-weight: 600; }
.composer-suggestion .count { color: #7a6a58; font-size: .82rem; margin-left: auto; }
.composer-upload {
  position: relative; display: inline-flex; align-items: center; gap: .35rem;
  width: fit-content; margin: .45rem 0 .3rem; padding: .35rem .65rem;
  border: 1px solid #d8ccbc; border-radius: 999px; background: #fff;
  color: #5d4e3e; font-size: .8rem; cursor: pointer;
}
.composer-upload svg { width: 1rem; height: 1rem; flex: none; }
.composer-upload input[type="file"] {
  position: absolute; inset: 0; width: 100%; height: 100%;
  margin: 0; padding: 0; opacity: 0; cursor: pointer;
}
.composer-attachments { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 18rem), 1fr)); gap: .6rem; margin: .6rem 0; }
.composer-attachment { display: flex; flex-direction: column; gap: .65rem; margin: .6rem 0; padding: .65rem; border: 1px solid #e4dbcf; border-radius: 10px; background: #faf6f0; }
.composer-attachments .composer-attachment { margin: 0; }
.composer-attachment-preview { position: relative; align-self: flex-start; max-width: 100%; }
.composer-attachment img { display: block; max-width: 100%; max-height: 16rem; width: auto; height: auto; border-radius: 8px; object-fit: contain; background: #fff; }
.composer-alt { display: block; width: 100%; margin: 0; }
.composer-alt textarea { width: 100%; min-height: 5.5rem; resize: vertical; font: inherit; }
.composer-remove {
  position: absolute; top: .4rem; right: .4rem; width: 2rem; height: 2rem;
  padding: 0; display: inline-flex; align-items: center; justify-content: center;
  border-radius: 50%; border: 1px solid transparent;
  background: rgb(0 0 0 / 65%); color: #fff;
}
.composer-remove svg { width: 1rem; height: 1rem; }
.profile-card { background: #fffdf9; border: 1px solid #e4dbcf; border-radius: 16px; overflow: hidden; margin-bottom: 1rem; box-shadow: 0 10px 30px rgb(60 40 20 / 5%); }
.profile-banner { height: 9rem; background-size: cover; background-position: center; background-color: #d8c7b4; }
.profile-banner.placeholder { background-image: linear-gradient(120deg, #e8d8c4, #c9a77e); }
.profile-body { display: flex; align-items: flex-end; gap: .9rem; padding: 0 1.1rem .7rem; margin-top: -2.4rem; }
.profile-avatar .avatar { width: 5rem; height: 5rem; border: 3px solid #fffdf9; font-size: 1.6rem; }
.profile-avatar-zoom { cursor: zoom-in; }
.account-hover-card { position: fixed; z-index: 60; width: min(21rem, calc(100vw - 1rem)); padding: .8rem .9rem; border-radius: 12px; border: 1px solid #e4dbcf; background: #fffdf9; color: #1f1b16; box-shadow: 0 16px 40px rgb(0 0 0 / 24%); }
@media (hover: none) { .account-hover-card { display: none !important; } }
.hover-head { display: flex; align-items: center; gap: .6rem; }
.hover-head .who { display: flex; flex-direction: column; min-width: 0; flex: 1; }
.hover-name { border: 0; background: transparent; padding: 0; font: inherit; font-weight: 700; text-align: left; color: inherit; cursor: pointer; overflow-wrap: anywhere; }
.hover-name:hover { color: #8a4b1f; text-decoration: underline; }
.hover-head .handle { color: #7a6a58; font-size: .82rem; overflow-wrap: anywhere; }
.hover-bio { margin: .55rem 0 0; font-size: .84rem; color: #4b3f33; white-space: pre-line; overflow-wrap: anywhere; }
.hover-counts { display: flex; gap: .8rem; flex-wrap: wrap; margin-top: .5rem; color: #7a6a58; font-size: .78rem; }
.hover-counts strong { color: #1f1b16; }
.hover-original { display: inline-block; margin-top: .5rem; font-size: .8rem; color: #8a4b1f; text-decoration: none; }
.hover-original:hover { text-decoration: underline; }
.hover-actions { margin-top: .6rem; display: flex; gap: .5rem; }
.profile-original { display: inline-block; margin-top: .3rem; font-size: .82rem; color: #8a4b1f; text-decoration: none; }
.profile-original:hover { text-decoration: underline; }
.hover-follow { padding: .4rem .8rem; border-radius: 999px; border: 1px solid #8a4b1f; background: #8a4b1f; color: #fff; font-size: .82rem; cursor: pointer; }
.hover-follow.active { background: transparent; color: #8a4b1f; }
.hover-status { margin: .45rem 0 0; font-size: .78rem; color: #7a6a58; }
.hover-status:empty { display: none; }
.profile-meta { flex: 1; min-width: 0; padding-top: 2.5rem; }
.profile-meta h1 { font-size: 1.3rem; margin: 0; }
.profile-bio { margin-top: .4rem; font-size: .92rem; overflow-wrap: anywhere; }
.profile-bio p { margin: 0 0 .35rem; }
.profile-editor { padding: 0 1.1rem 1rem; }
.profile-preview { display: block; width: 5rem; height: 5rem; object-fit: cover; border-radius: 10px; border: 1px solid #e4dbcf; margin: -.3rem 0 .8rem; }
.profile-preview.wide { width: 100%; height: 7rem; }
.card, .post {
  background: #fffdf9; border: 1px solid #e4dbcf; border-radius: 16px;
  padding: 1.1rem 1.2rem; margin-bottom: 1rem;
  box-shadow: 0 10px 30px rgb(60 40 20 / 5%);
}
h1 { margin: 0 0 .4rem; font-size: 1.6rem; letter-spacing: -.03em; }
label { display: block; margin: .8rem 0; font-size: .92rem; color: #5d4e3e; }
input, textarea {
  display: block; width: 100%; margin-top: .3rem; padding: .6rem .7rem;
  border: 1px solid #d8ccbc; border-radius: 10px; background: #fff; color: inherit;
  font: inherit;
}
textarea { resize: vertical; }
button {
  padding: .55rem .9rem; border: 1px solid #d8ccbc; border-radius: 10px;
  background: #fff; color: inherit; font: inherit; cursor: pointer;
}
button.primary { background: #8a4b1f; border-color: #8a4b1f; color: #fff; }
button.danger { color: #9d2f2f; border-color: #e2baba; }
button:hover { filter: brightness(.97); }
button:disabled { opacity: .55; cursor: default; filter: none; }
details { margin-top: 1rem; color: #5d4e3e; }
summary { cursor: pointer; }
.hint { color: #7a6a58; font-size: .85rem; margin: -.3rem 0 .8rem; }
.status { min-height: 1.2rem; color: #8a4b1f; font-size: .9rem; }
.search-results { margin-top: .4rem; }
.hashtag-list { display: flex; flex-wrap: wrap; gap: .4rem; }
.search-section-title, .search-hashtags h2, .search-statuses h2 { margin: .9rem 0 .4rem; font-size: .95rem; }
.search-result { display: flex; align-items: center; gap: .7rem; padding: .6rem 0; border-top: 1px solid #e4dbcf; }
.search-result .who { flex: 1; min-width: 0; }
.search-result .name { display: block; font-weight: 600; overflow-wrap: anywhere; }
.search-result .handle { color: #7a6a58; font-size: .85rem; overflow-wrap: anywhere; }
.search-result button { flex: none; }
.address-line { display: flex; align-items: center; gap: .5rem; flex-wrap: wrap; margin: .4rem 0 .8rem; }
.address-line code { font-size: .85rem; overflow-wrap: anywhere; }
.settings { margin-top: 1.6rem; }
.settings button { margin-right: .4rem; margin-top: .3rem; }
.pair-box { margin-top: 1.2rem; padding-top: .8rem; border-top: 1px solid #e4dbcf; }
.pair-box h2 { font-size: 1rem; margin: .2rem 0 .4rem; }
.pair-row { display: flex; align-items: center; gap: .6rem; flex-wrap: wrap; margin: .7rem 0 .3rem; }
.pair-row button { margin: 0; }
.icon-button {
  display: inline-flex; align-items: center; justify-content: center;
  padding: .35rem; border-radius: 8px; color: #6b5a48;
}
.icon-button svg { width: 1.1rem; height: 1.1rem; display: block; }
.icon-stack { display: inline-flex; }
.icon-check { display: none; }
.icon-button.copied { color: #2f7a3f; }
.icon-button.copied .icon-copy { display: none; }
.icon-button.copied .icon-check { display: block; }
.pair-code {
  display: inline-block; padding: .5rem .8rem;
  border: 1px dashed #c9b9a5; border-radius: 10px; background: #fff;
  font: 600 1.05rem/1 ui-monospace, SFMono-Regular, Menlo, monospace;
  letter-spacing: .12em; user-select: all;
}
.post-head { display: flex; align-items: center; justify-content: space-between; gap: .6rem; margin-bottom: .45rem; }
.post-author { display: flex; align-items: center; gap: .5rem; min-width: 0; }
.avatar { width: 1.9rem; height: 1.9rem; border-radius: 50%; object-fit: cover; background: #e8ded2; flex: none; }
.avatar.small { width: 1.4rem; height: 1.4rem; font-size: .65rem; }
.bottom-nav .nav-avatar { width: 1.25rem; height: 1.25rem; font-size: .58rem; }
.bottom-nav .nav-name { line-height: 1.2; }
.post-stats { display: flex; align-items: center; flex-wrap: wrap; gap: .55rem; margin-top: .7rem; padding-top: .5rem; border-top: 1px solid #efe7dc; color: #7a6a58; font-size: .78rem; }
.post-stats button { padding: .25rem .55rem; font-size: .78rem; }
.post-stats .stat-button { border: 0; background: transparent; padding: 0; color: inherit; font: inherit; cursor: pointer; text-align: left; }
.post-stats .stat-button:hover { color: #8a4b1f; text-decoration: underline; }
.stat-hover-wrap { position: relative; display: inline-flex; }
.reaction-hover-card {
  position: absolute; left: 0; bottom: calc(100% + .45rem); z-index: 55;
  width: min(20rem, calc(100vw - 2rem)); max-height: 18rem; overflow: auto;
  padding: .65rem .75rem; border: 1px solid #e4dbcf; border-radius: 12px;
  background: #fffdf9; color: #1f1b16; box-shadow: 0 16px 40px rgb(0 0 0 / 24%);
}
.reaction-hover-card .status { min-height: 0; margin: .25rem 0 0; }
.reaction-hover-card .status:empty { display: none; }
.reaction-hover-card .reaction-list { margin-top: .35rem; }
.reaction-hover-card .reaction-row { padding: .35rem 0; }
.reaction-hover-card .reaction-row .avatar { width: 1.6rem; height: 1.6rem; }
.reaction-hover-card .reaction-row .name { font-size: .88rem; }
.meta-overlay { position: fixed; inset: 0; z-index: 35; display: flex; align-items: center; justify-content: center; padding: 1rem; background: rgb(31 27 22 / 45%); }
.meta-panel { width: 100%; max-width: min(26rem, 100%); min-width: 0; max-height: 55vh; overflow-y: auto; overflow-x: hidden; overscroll-behavior: contain; padding: .8rem .9rem 1rem; border-radius: 16px; background: #f6f3ee; box-shadow: 0 20px 60px rgb(0 0 0 / 25%); }
.meta-panel .thread-head h2 { font-size: 1.05rem; }
.meta-panel .reaction-row { padding: .35rem 0; }
.meta-panel .reaction-row .avatar { width: 1.6rem; height: 1.6rem; }
.meta-panel .reaction-row .name { font-size: .9rem; }
.meta-panel .reaction-row .handle { font-size: .75rem; }
.reaction-list { margin-top: .5rem; }
.reaction-row { display: flex; align-items: center; gap: .65rem; width: 100%; padding: .55rem 0; border: 0; border-top: 1px solid #e4dbcf; background: transparent; color: inherit; font: inherit; text-align: left; cursor: pointer; }
.reaction-row .who { display: flex; flex-direction: column; min-width: 0; }
.reaction-row .name { font-weight: 600; }
.reaction-row .handle { color: #7a6a58; font-size: .82rem; }
.post-stats button.post-action { width: 2rem; height: 2rem; padding: 0; display: inline-flex; align-items: center; justify-content: center; border-radius: 50%; }
.post-action svg { width: 1.05rem; height: 1.05rem; }
.post-action.like.active { color: #d62828; }
.post-action.like.active svg { fill: currentColor; }
.post-action.boost.active { color: #2f8a4c; }
.post-stats button.active { color: #8a4b1f; border-color: #c9a77e; background: #f8efe5; }
.post-stats .post-actions { display: inline-flex; align-items: center; gap: .55rem; flex: none; margin-left: auto; }
.post-stats .action-status { color: #8a4b1f; }
.stat-language { text-transform: uppercase; font-size: .68rem; border: 1px solid #e4dbcf; border-radius: 4px; padding: 0 .25rem; }
.boost-context { display: flex; align-items: center; gap: .45rem; flex-wrap: wrap; margin: 0 0 .55rem; color: #7a6a58; font-size: .85rem; }
.boost-context strong { color: #8a4b1f; }
.boost-context time { margin-left: auto; color: #8b7b69; font-size: .75rem; }
.link-preview { display: flex; gap: .7rem; margin-top: .65rem; padding: .6rem; border: 1px solid #e4dbcf; border-radius: 10px; background: #faf6f0; color: inherit; text-decoration: none; }
.link-preview img { width: 7rem; height: 7rem; object-fit: cover; border-radius: 8px; flex: none; }
.link-preview-body { display: flex; flex-direction: column; gap: .2rem; min-width: 0; }
.link-preview .site { color: #8a4b1f; font-size: .72rem; text-transform: uppercase; letter-spacing: .05em; }
.link-preview strong { overflow-wrap: anywhere; }
.link-preview .description { color: #6b5a48; font-size: .85rem; display: -webkit-box; -webkit-line-clamp: 3; -webkit-box-orient: vertical; overflow: hidden; }
.youtube-embed { margin-top: .65rem; }
.youtube-card { border: 1px solid #e4dbcf; border-radius: 10px; overflow: hidden; background: #faf6f0; }
.youtube-thumb { position: relative; display: block; width: 100%; padding: 0; border: 0; background: #111; aspect-ratio: 16 / 9; cursor: pointer; overflow: hidden; }
.youtube-thumb img { width: 100%; height: 100%; object-fit: cover; display: block; opacity: .88; }
.youtube-play { position: absolute; top: 50%; left: 50%; transform: translate(-50%, -50%); width: 3.2rem; height: 3.2rem; border-radius: 50%; display: grid; place-items: center; padding-left: .2rem; background: rgb(0 0 0 / 65%); color: #fff; font-size: 1.2rem; }
.youtube-info { position: absolute; left: 0; right: 0; bottom: 0; display: flex; flex-direction: column; gap: .15rem; padding: .8rem .8rem .55rem; text-align: left; color: #fff; background: linear-gradient(transparent, rgb(0 0 0 / 80%)); }
.youtube-info .site { font-size: .7rem; text-transform: uppercase; letter-spacing: .05em; }
.youtube-info strong { font-size: .92rem; display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
.youtube-watch { display: block; padding: .45rem .7rem; font-size: .8rem; color: #8a4b1f; text-decoration: none; }
.youtube-player { display: block; width: 100%; aspect-ratio: 16 / 9; border: 0; border-radius: 10px; background: #000; }
.quote-card { margin-top: .6rem; padding: .65rem .75rem; border: 1px solid #e4dbcf; border-left: 4px solid #c9a77e; border-radius: 10px; background: #faf6f0; }
.quote-head { display: flex; align-items: center; gap: .45rem; margin-bottom: .4rem; }
.quote-label { font-size: .65rem; text-transform: uppercase; letter-spacing: .07em; color: #8a4b1f; background: #f3e7da; border-radius: 999px; padding: .08rem .4rem; }
.quote-card .post-content { font-size: .9rem; }
.quote-card .media-grid { grid-template-columns: repeat(auto-fit, minmax(6rem, 1fr)); }
.avatar-fallback { display: inline-flex; align-items: center; justify-content: center; color: #8a4b1f; font-weight: 700; font-size: .8rem; }
.author { color: #8a4b1f; font-weight: 600; text-decoration: none; overflow-wrap: anywhere; }
.author-name { color: #1f1b16; font-weight: 700; }
.author-handle { color: #8a4b1f; font-size: .85em; font-weight: 500; margin-left: .35rem; }
.author:hover { text-decoration: underline; }
.post-content-wrap { min-width: 0; }
.post-content { overflow-wrap: anywhere; min-width: 0; }
.post-content.clamped {
  max-height: 10.5rem; overflow: hidden;
  -webkit-mask-image: linear-gradient(to bottom, #000 70%, transparent 100%);
  mask-image: linear-gradient(to bottom, #000 70%, transparent 100%);
}
.read-more {
  display: inline-block; margin: .25rem 0 0; padding: 0;
  border: 0; background: transparent; color: #8a4b1f;
  font: inherit; font-size: .85rem; font-weight: 600; cursor: pointer;
}
.read-more:hover { text-decoration: underline; filter: none; }
.post-content pre { max-width: 100%; overflow-x: auto; }
.post-content table { display: block; max-width: 100%; overflow-x: auto; }
.post-content a.mention-link { display: inline-flex; align-items: center; gap: .25rem; padding: .02rem .4rem .02rem .12rem; border-radius: 999px; background: #f3e7da; text-decoration: none; vertical-align: baseline; }
.mention-avatar { width: 1.15em; height: 1.15em; border-radius: 50%; object-fit: cover; flex: none; display: inline-block; }
.mention-name { font-weight: 600; }
.toast { position: fixed; left: 50%; bottom: calc(5.4rem + env(safe-area-inset-bottom)); transform: translateX(-50%); z-index: 80; max-width: min(28rem, calc(100vw - 2rem)); padding: .7rem 1rem; border-radius: 999px; background: rgb(31 27 22 / 95%); color: #fff; font-size: .86rem; text-align: center; box-shadow: 0 12px 32px rgb(0 0 0 / 38%); cursor: pointer; }
.post-content p { margin: 0 0 .5rem; }
.post-content p:last-child { margin-bottom: 0; }
.post-content a { color: #8a4b1f; }
.post.clickable { cursor: pointer; }
.post.clickable:hover { border-color: #c9b9a5; }
.post-meta { display: flex; align-items: center; gap: .5rem; }
.thread-badge { display: inline-flex; align-items: center; gap: .22rem; font-size: .68rem; text-transform: uppercase; letter-spacing: .07em; color: #8a4b1f; background: #f3e7da; border-radius: 999px; padding: .1rem .45rem; }
.thread-badge svg, .boost-label svg { width: .8rem; height: .8rem; flex: none; }
.boost-label { display: inline-flex; align-items: center; gap: .22rem; }
.reply-context { color: #8a4b1f; font-size: .8rem; margin: 0 0 .4rem; }
.thread-summary { margin: 0 0 .6rem; padding: .5rem .65rem; border: 1px solid #e4dbcf; border-radius: 10px; background: #faf6f0; }
.thread-summary-title { display: block; margin-bottom: .3rem; color: #8a4b1f; font-size: .72rem; font-weight: 700; text-transform: uppercase; letter-spacing: .06em; }
.thread-summary-list { display: flex; flex-direction: column; gap: .2rem; }
.thread-summary-item { display: flex; align-items: center; gap: .5rem; padding: .2rem .25rem; border-radius: 8px; color: inherit; text-decoration: none; }
.thread-summary-item:hover { background: #f1e7db; }
.thread-summary-item.current { background: #f3e7da; }
.thread-summary-text { display: flex; flex-direction: column; min-width: 0; gap: .05rem; }
.thread-summary-text strong { font-size: .82rem; }
.thread-summary-excerpt { color: #6b5a48; font-size: .78rem; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.thread-overlay { position: fixed; inset: 0; z-index: 20; display: flex; justify-content: center; padding: 1rem 1rem calc(6.5rem + env(safe-area-inset-bottom)); overflow-y: auto; overflow-x: hidden; overscroll-behavior: contain; background: rgb(31 27 22 / 45%); }
.thread-overlay.above-profile { z-index: 28; }
.thread-panel { width: 100%; max-width: min(44rem, 100%); min-width: 0; max-height: calc(100vh - 8rem); overflow-y: auto; overflow-x: hidden; overscroll-behavior: contain; padding: 1rem 1.1rem 1.6rem; border-radius: 16px; background: #f6f3ee; box-shadow: 0 20px 60px rgb(0 0 0 / 25%); }
.thread-head { display: flex; align-items: center; justify-content: space-between; gap: 1rem; margin-bottom: .4rem; }
.thread-panel .thread-head {
  position: sticky; top: -1rem; z-index: 6;
  margin: -1rem -1.1rem .55rem;
  padding: 1rem 1.1rem .5rem;
  background: #f6f3ee; border-bottom: 1px solid #e4dbcf;
}
.meta-panel .thread-head {
  position: sticky; top: -.8rem; z-index: 6;
  margin: -.8rem -.9rem .45rem;
  padding: .8rem .9rem .45rem;
  background: #f6f3ee; border-bottom: 1px solid #e4dbcf;
}
.thread-head h2 { margin: 0; font-size: 1.25rem; min-width: 0; overflow-wrap: anywhere; }
.lightbox { position: fixed; inset: 0; z-index: 40; display: flex; align-items: center; justify-content: center; padding: 2.5rem 3.5rem; overflow: hidden; background: rgb(0 0 0 / 88%); }
.lightbox figure { margin: 0; width: min(94vw, 100%); max-height: 90vh; min-width: 0; display: flex; flex-direction: column; align-items: center; gap: .5rem; }
.lightbox-stage {
  width: 100%; max-width: 94vw; height: 82vh; max-height: 82vh;
  display: flex; align-items: center; justify-content: center;
  overflow: hidden; touch-action: none; user-select: none; cursor: zoom-in;
}
.lightbox-stage.zoomed { cursor: grab; }
.lightbox-stage.zoomed:active { cursor: grabbing; }
.lightbox img {
  max-width: 100%; max-height: 100%; width: auto; height: auto; object-fit: contain;
  border-radius: 8px; background: #111; will-change: transform;
  transform-origin: center center; transition: transform .12s ease-out;
}
.lightbox-stage.zoomed img { transition: none; }
.lightbox figcaption { color: #f0e8dc; font-size: .85rem; text-align: center; }
.lightbox-topbar {
  position: fixed; left: 1rem; right: 1rem; top: calc(.8rem + env(safe-area-inset-top)); z-index: 41;
  display: flex; align-items: flex-start; justify-content: space-between; gap: 1rem;
  pointer-events: none;
}
.lightbox-topbar > * { pointer-events: auto; }
.lightbox-tools {
  display: flex; gap: .35rem; padding: .3rem; border-radius: 999px;
  background: rgb(0 0 0 / 55%);
}
.lightbox-close {
  padding: .45rem .85rem; border-radius: 999px;
  border: 1px solid rgb(255 255 255 / 25%); background: rgb(0 0 0 / 55%);
  color: #fff; font-weight: 600;
}
.lightbox-tools button { min-width: 2.4rem; padding: .45rem .65rem; border-radius: 999px; border: 1px solid rgb(255 255 255 / 25%); background: rgb(255 255 255 / 14%); color: #fff; font-weight: 600; }
.lightbox-tools button:disabled { opacity: .4; }
.lightbox-nav { position: fixed; top: 50%; transform: translateY(-50%); z-index: 41; width: 2.8rem; height: 2.8rem; border-radius: 50%; border: 0; background: rgb(255 255 255 / 18%); color: #fff; font-size: 1.9rem; line-height: 1; }
.lightbox-nav.prev { left: 1rem; }
.lightbox-nav.next { right: 1rem; }
.lightbox .thread-close { z-index: 41; }
.profile-overlay { position: fixed; inset: 0; z-index: 25; display: flex; justify-content: center; padding: 1rem 1rem calc(6.5rem + env(safe-area-inset-bottom)); overflow-y: auto; overflow-x: hidden; overscroll-behavior: contain; background: rgb(31 27 22 / 45%); }
.profile-view-card { width: 100%; max-width: min(44rem, 100%); min-width: 0; max-height: calc(100vh - 7.5rem); overflow-y: auto; overflow-x: hidden; overscroll-behavior: contain; margin: 0; }
.share-item { margin-bottom: .7rem; }
.profile-close { margin: 0 1.1rem 1rem; }
.profile-stats { display: flex; gap: 1rem; flex-wrap: wrap; padding: 0 1.1rem .6rem; color: #7a6a58; font-size: .82rem; }
.profile-stats strong { color: #1f1b16; }
.profile-stat { background: none; border: 0; padding: .1rem .2rem; color: inherit; font: inherit; cursor: pointer; border-radius: 6px; }
.profile-stat:hover { text-decoration: underline; }
.relation-stat { position: relative; display: inline-block; padding-bottom: .35rem; margin-bottom: -.35rem; }
.relation-popover {
  position: absolute; left: 0; top: calc(100% - .3rem); z-index: 40;
  width: min(24rem, 78vw); max-height: 20rem; overflow: auto;
  padding: .4rem .75rem; border-radius: 12px; border: 1px solid #e4dbcf;
  background: #fffdf9; color: #1f1b16; box-shadow: 0 12px 32px rgb(0 0 0 / 18%);
  font-size: .9rem;
}
.account-row { cursor: pointer; }
.account-list { max-height: 24rem; overflow: auto; }
.profile-actions { display: flex; align-items: center; gap: .8rem; flex-wrap: wrap; padding: .2rem 1.1rem .7rem; }
.profile-tabs { display: flex; gap: .1rem; padding: 0 .6rem; border-bottom: 1px solid #e4dbcf; overflow-x: auto; scrollbar-width: none; }
.profile-tabs::-webkit-scrollbar { display: none; }
.profile-tabs button { flex: 1 1 auto; min-width: 0; border: 0; border-bottom: 2px solid transparent; background: transparent; padding: .5rem .16rem; color: #7a6a58; font-size: .76rem; line-height: 1.2; text-align: center; white-space: nowrap; }
.profile-tabs button.active { color: #8a4b1f; border-bottom-color: #8a4b1f; }
.profile-account { margin: .2rem 1.1rem 1rem; }
.profile-accounts { margin: .2rem 1.1rem .6rem; }
.section-label { display: block; margin-bottom: .35rem; color: #8a4b1f; font-size: .72rem; font-weight: 700; text-transform: uppercase; letter-spacing: .06em; }
.account-switch-list { display: flex; flex-direction: column; gap: .35rem; }
.account-switch { display: flex; align-items: center; gap: .6rem; flex-wrap: wrap; width: 100%; text-align: left; padding: .45rem .65rem; border-radius: 10px; }
.account-switch.current { background: #f3e7da; }
.account-switch-name { font-weight: 700; }
.account-switch-handle { color: #7a6a58; font-size: .8rem; }
.account-switch-badge { margin-left: auto; font-size: .7rem; text-transform: uppercase; letter-spacing: .05em; color: #8a4b1f; }
.linked-emails { list-style: none; margin: .4rem 0 .7rem; padding: 0; display: flex; flex-direction: column; gap: .35rem; }
.linked-email-item { display: flex; align-items: center; }
.linked-email { display: inline-block; padding: .3rem .7rem; border-radius: 999px; background: #f3e7da; color: #5d4e3e; font-size: .88rem; overflow-wrap: anywhere; }
.linked-email-item.featured .linked-email { background: #8a4b1f; color: #fff; font-weight: 700; font-size: .98rem; }
.profile-posts { padding: .7rem 1.1rem 1.3rem; }
.profile-posts .post { margin-bottom: .7rem; }
.search-result .who { cursor: pointer; }

.thread-post {
  display: block;
  background: transparent; border: 0; border-radius: 0; box-shadow: none;
  padding: .25rem 0 .55rem var(--thread-gutter); margin: 0; position: relative;
}
.thread-post .post-author .avatar { width: 2rem; height: 2rem; }
.thread-body { min-width: 0; }
.thread-post .post-head { margin-bottom: .2rem; }
.thread-node { position: relative; }
/* Le rail s'arrête au connecteur du dernier enfant pour ne pas prolonger
   une ligne dans le vide sous la dernière réponse. */
.thread-node.has-children > .thread-post::before {
  content: ""; position: absolute; left: calc(var(--thread-rail) - 1px); top: 1.25rem; bottom: 0;
  width: 2px; background: var(--thread-line);
}
.thread-node.has-children > .thread-post::after {
  content: ""; position: absolute;
  left: calc(var(--thread-rail) - 1px); top: 1.25rem;
  width: calc(var(--thread-gutter) - var(--thread-rail) + 1px);
  height: 2px; background: var(--thread-line);
}
.thread-node.collapsed.has-children > .thread-post::before { display: none; }
.thread-children > .thread-node::before {
  content: ""; position: absolute; z-index: 1;
  left: calc(var(--thread-rail) - var(--thread-indent) - 1px);
  top: 0; bottom: 0;
  width: 2px; background: var(--thread-line);
}
.thread-children > .thread-node:last-child::before {
  bottom: auto; height: calc(1.25rem + 2px);
}
.thread-collapse {
  position: absolute; left: calc(var(--thread-rail) - .55rem); top: .7rem; z-index: 1;
  width: 1.1rem; height: 1.1rem; padding: 0; display: flex;
  align-items: center; justify-content: center; line-height: 1;
  border: 2px solid var(--thread-line); border-radius: 50%;
  background: #fffdf9; color: #8a4b1f; font-size: .8rem; cursor: pointer;
}
.thread-collapse:hover { border-color: #8a4b1f; }
.thread-children { margin-left: var(--thread-indent); }
.thread-children.single { --thread-indent: 0rem; margin-left: 0; }
.thread-children.collapsed { display: none; }
.thread-children > .thread-node::after {
  content: ""; position: absolute; z-index: 1;
  left: calc(var(--thread-rail) - var(--thread-indent) - 1px);
  top: 1.25rem;
  width: calc(var(--thread-indent) + var(--thread-gutter) - var(--thread-rail) + 1px);
  height: 2px; background: var(--thread-line);
}
@keyframes thread-arrive {
  from { opacity: 0; transform: translateY(6px); }
  to { opacity: 1; transform: none; }
}
.thread-post.arriving { animation: thread-arrive .7s cubic-bezier(0.22, 0.61, 0.36, 1) both; }
@media (prefers-reduced-motion: reduce) {
  .thread-post.arriving { animation: none; }
}
.thread-post.focus { background: #f7eadc; border-radius: 10px; box-shadow: none; }
.media-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(9rem, 1fr)); align-items: start; gap: .45rem; margin-top: .65rem; }
.media-grid a { display: block; }
.media-grid a { display: flex; justify-content: center; }
.media-grid img { display: block; width: auto; max-width: 100%; max-height: 22rem; height: auto; object-fit: contain; border-radius: 10px; border: 1px solid #e4dbcf; background: #f0ebe4; }
.post time { color: #8b7b69; font-size: .78rem; white-space: nowrap; }

.timeline-picker { display: flex; align-items: center; gap: .4rem; overflow-x: auto; padding: .1rem 0 .6rem; margin-bottom: .1rem; scrollbar-width: none; }
.timeline-picker::-webkit-scrollbar { display: none; }
.timeline-picker button { flex: none; border: 1px solid #e1d6c7; background: #fbf8f3; color: #5d4e3e; border-radius: 999px; padding: .32rem .75rem; font-size: .82rem; white-space: nowrap; }
.timeline-picker button.active { background: #8a4b1f; border-color: #8a4b1f; color: #fff; }
.timeline-picker .timeline-refresh { margin-left: auto; position: sticky; right: 0; width: 2.1rem; height: 2.1rem; padding: 0; display: inline-flex; align-items: center; justify-content: center; background: #f6f3ee; }
.timeline-refresh svg { width: 1rem; height: 1rem; }
.list-create-form { display: flex; gap: .5rem; align-items: flex-end; margin: .4rem 0; }
.list-create-form label { flex: 1; margin: 0; }
.lists-list { display: flex; flex-direction: column; gap: .55rem; margin-top: .5rem; }
.list-row { border: 1px solid #e4dbcf; border-radius: 12px; padding: .6rem .7rem; background: #fbf8f3; }
.list-row.active { border-color: #c58a5a; background: #faf1e6; }
.list-row-head { display: flex; align-items: center; justify-content: space-between; gap: .6rem; flex-wrap: wrap; }
.list-row-title { display: flex; align-items: baseline; gap: .4rem; min-width: 0; }
.list-row-title .muted { margin-left: 0; font-size: .78rem; }
.list-row-actions, .list-manage-actions { display: flex; gap: .35rem; flex-wrap: wrap; }
.list-row-actions button, .list-manage-actions button { padding: .28rem .6rem; font-size: .78rem; border-radius: 999px; }
.list-manage { margin-top: .6rem; border-top: 1px solid #e4dbcf; padding-top: .55rem; display: flex; flex-direction: column; gap: .5rem; }
.list-accounts, .list-add-results { display: flex; flex-direction: column; gap: .3rem; }
.list-account { display: flex; align-items: center; gap: .5rem; min-width: 0; }
.list-account .who { flex: 1; min-width: 0; display: flex; flex-direction: column; line-height: 1.25; }
.list-account .name { font-size: .86rem; font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.list-account .handle { font-size: .76rem; color: #7a6a58; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.list-account button { padding: .22rem .55rem; font-size: .76rem; border-radius: 999px; flex: none; }
.list-account button:disabled { opacity: .6; }
.list-add-form { display: flex; gap: .4rem; margin: 0; }
.list-add-form input { flex: 1; min-width: 0; margin: 0; }
.list-add-form button { flex: none; padding: .35rem .7rem; }
.list-picker { margin: .55rem 0 .2rem; border: 1px solid #e4dbcf; border-radius: 10px; padding: .55rem .65rem; background: #fbf8f3; }
.list-picker-title { font-size: .86rem; font-weight: 600; color: #5d4e3e; }
.list-picker-empty { display: flex; align-items: center; justify-content: space-between; gap: .5rem; flex-wrap: wrap; }
.list-picker-empty .hint { margin: .45rem 0 .1rem; }
.list-picker-empty button { padding: .28rem .6rem; font-size: .78rem; border-radius: 999px; }
.list-picker-list { display: flex; flex-wrap: wrap; gap: .35rem; margin-top: .5rem; }
.list-picker-list button { padding: .28rem .6rem; font-size: .78rem; border-radius: 999px; }
.list-picker-list button.selected { background: #f3e7da; border-color: #c58a5a; color: #8a4b1f; }

@media (prefers-color-scheme: dark) {
  :root { --thread-line: #7a5f47; }
  body { background: #12100e; color: #f0e9df; }
  .card, .post, .profile-card, .profile-view-card, .sheet, .meta-panel, .thread-panel {
    background: #1c1916; border-color: #3a332c;
    box-shadow: 0 10px 30px rgb(0 0 0 / 35%);
  }
  h1, .post-stats strong, .profile-stats strong { color: #f0e9df; }
  .muted, .hint, .post time, .post-stats, .profile-stats, .search-result .handle,
  .reaction-row .handle, .link-preview .description, .post-content, .profile-bio {
    color: #c9b8a4;
  }
  input, textarea, select, .composer-preview {
    background: #24201b; border-color: #4a4036; color: #f0e9df;
  }
  .composer-tabs { border-color: #3a332c; }
  .composer-tabs button.active { color: #e2a36e; border-bottom-color: #e2a36e; }
  input::placeholder, textarea::placeholder { color: #8f8070; }
  button { background: #24201b; border-color: #4a4036; color: #f0e9df; }
  button.primary { background: #a8582a; border-color: #a8582a; color: #fff; }
  button.danger { color: #f0a0a0; border-color: #6a3a3a; }
  .read-more { color: #e2a36e; background: transparent; }
  .author, .author-handle, .post-content a, .profile-tabs button.active, .stat-button:hover,
  .bottom-nav button.active, .icon-button.copied { color: #e2a36e; }
  .author-name { color: #f0e9df; }
  .bottom-nav { background: rgb(18 16 14 / 96%); border-color: #3a332c; }
  .bottom-nav button { color: #c9b8a4; }
  .profile-banner.placeholder { background-image: linear-gradient(120deg, #2a241e, #45372a); }
  .quote-card, .link-preview, .pair-code, .youtube-card, .account-hover-card, .thread-summary, .relation-popover, .composer-attachment, .reaction-hover-card, .composer-suggestions { background: #24201b; border-color: #3a332c; }
  .composer-suggestion:hover, .composer-suggestion.active { background: #332820; }
  .composer-suggestion .handle, .composer-suggestion .count { color: #c9b8a4; }
  .reaction-hover-card { color: #f0e9df; }
  .composer-attachment img { background: #12100e; }
  .composer-upload, .composer-remove { background: #24201b; border-color: #4a4036; color: #f0e9df; }
  .account-hover-card, .relation-popover { color: #f0e9df; }
  .hover-head .handle, .hover-bio, .hover-counts, .hover-status { color: #c9b8a4; }
  .hover-counts strong { color: #f0e9df; }
  .hover-original, .hover-name:hover, .hover-follow.active { color: #e2a36e; }
  .hover-follow.active { border-color: #e2a36e; }
  .thread-summary-item:hover, .thread-summary-item.current { background: #332820; }
  .notification-row { border-color: #3a332c; }
  .notification-row.unread { background: #2a221b; }
  .notification-preview, .notification-row time { color: #c9b8a4; }
  .notif-dot { background: #e2a36e; }
  .notif-badge { box-shadow: 0 0 0 2px #12100e; }
  .thread-summary-excerpt { color: #c9b8a4; }
  .youtube-watch { color: #d99a6c; }
  .media-grid img { border-color: #3a332c; background: #0d0c0b; }
  .reply-context, .thread-summary-title { color: #e2a36e; }
  .quote-label, .thread-badge, .post-content a.mention-link { color: #e2a36e; background: #332820; }
  .toast { background: #f0e9df; color: #1f1b16; }
  .profile-tabs, .search-result, .post-stats, .reaction-row, .address-line {
    border-color: #3a332c;
  }
  .post.clickable:hover { border-color: #6b5a48; }
  .avatar, .avatar-fallback { background: #332a23; color: #e2a36e; }
  .status, .action-status { color: #e2a36e; }
  .thread-overlay, .profile-overlay, .meta-overlay { background: rgb(0 0 0 / 70%); }
  .sheet-head, .profile-view-head, .thread-panel .thread-head, .meta-panel .thread-head { border-color: #3a332c; }
  .thread-panel .thread-head, .meta-panel .thread-head { background: #1c1916; }
  .thread-post { background: transparent; border-color: transparent; box-shadow: none; }
  .thread-post.focus { background: #2a221b; border-color: transparent; box-shadow: none; }
  .thread-collapse { background: #1c1916; color: #e2a36e; }
  .search-result button, .profile-actions button, .settings button { color: #f0e9df; }
  .search-result button:disabled, .profile-actions button:disabled { opacity: .5; }
  .timeline-picker button, .list-row, .list-picker { background: #1c1916; border-color: #3a332c; color: #e8ddd0; }
  .timeline-picker button.active { background: #a8582a; border-color: #a8582a; color: #fff; }
  .timeline-picker .timeline-refresh { background: #12100e; }
  .list-row.active { background: #2a221b; border-color: #a8582a; }
  .list-manage { border-color: #3a332c; }
  .list-account .handle { color: #c9b8a4; }
  .list-picker-title { color: #e8ddd0; }
  .list-picker-list button.selected { background: #332820; border-color: #e2a36e; color: #e2a36e; }
}
"#;

#[wasm_bindgen(start)]
pub fn start() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
}
