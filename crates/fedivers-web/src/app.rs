use anyhow::{anyhow, Result};
use fedivers_client::Client;
use fedivers_core::keys::IdentityKey;
use leptos::prelude::*;
use rexie::{ObjectStore, Rexie, TransactionMode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use wasm_bindgen::{closure::Closure, prelude::*, JsCast};
use wasm_bindgen_futures::{spawn_local, JsFuture};

const DB_NAME: &str = "fedivers";
const STORE: &str = "vault";
const RECORD: &str = "identity";
const LEGACY_VAULT: &str = "session";
const LEGACY_KEY: &str = "fedivers.session";

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Session {
    relay: String,
    actor: String,
    key: String,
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
    actor.rsplit('/').next().unwrap_or(actor).to_string()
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
        Some(value) => Ok(serde_wasm_bindgen::from_value(value).ok()),
        None => Ok(None),
    }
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
    tx.done().await.map_err(db_error)?;
    if let Some(storage) = storage() {
        let _ = storage.remove_item(LEGACY_KEY);
    }
    Ok(())
}

async fn session_delete() -> Result<()> {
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

fn push_image(images: &mut Vec<(String, String)>, url: String, alt: String) {
    if images.iter().all(|(known, _)| known != &url) {
        images.push((url, alt));
    }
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
    let seconds = ((js_sys::Date::now() - timestamp) / 1000.0).max(0.0);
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

fn shorten_links(html: &str) -> String {
    let Ok(parser) = web_sys::DomParser::new() else {
        return html.to_string();
    };
    let Ok(document) = parser.parse_from_string(html, web_sys::SupportedType::TextHtml) else {
        return html.to_string();
    };
    let Ok(anchors) = document.query_selector_all("a") else {
        return html.to_string();
    };
    for index in 0..anchors.length() {
        let Some(node) = anchors.item(index) else {
            continue;
        };
        let Ok(anchor) = node.dyn_into::<web_sys::HtmlAnchorElement>() else {
            continue;
        };
        let href = anchor.get_attribute("href").unwrap_or_default();
        let text = anchor.text_content().unwrap_or_default();
        let looks_like_url = text.trim_start().starts_with("http://")
            || text.trim_start().starts_with("https://")
            || text.trim_start().starts_with("www.");
        if looks_like_url && !href.is_empty() {
            anchor.set_text_content(Some(&shorten_url(&href)));
            let _ = anchor.set_attribute("title", &href);
        }
    }
    document
        .body()
        .map(|body| body.inner_html())
        .unwrap_or_else(|| html.to_string())
}

fn display_html(html: &str) -> String {
    shorten_links(&safe_html(html))
}

fn link_preview(preview: Value) -> impl IntoView {
    let url = preview["url"].as_str().unwrap_or("").to_string();
    let title = preview["title"].as_str().map(str::to_string);
    let description = preview["description"].as_str().map(str::to_string);
    let image = preview["image"].as_str().map(str::to_string);
    let site = preview["site"].as_str().map(str::to_string);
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
            let client = Client::from_stored(&session.relay, &session.actor, &session.key)?;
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
    if file.size() > 10.0 * 1024.0 * 1024.0 {
        set_pending.set(false);
        set_status.set("Image trop lourde : 10 Mo maximum.".to_string());
        return;
    }
    let content_type = file.type_();
    let preview = web_sys::Url::create_object_url_with_blob(file.as_ref()).ok();
    set_preview.set(preview);
    set_pending.set(true);
    set_status.set("Lecture de l’image…".to_string());
    spawn_local(async move {
        let Ok(buffer) = JsFuture::from(file.array_buffer()).await else {
            set_pending.set(false);
            return;
        };
        let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
        set_bytes.set(Some(bytes));
        set_type.set(content_type);
        set_pending.set(false);
        set_status.set(String::new());
    });
}

fn search_accounts(
    session: Option<Session>,
    query: String,
    set_results: WriteSignal<Vec<Value>>,
    set_status: WriteSignal<String>,
) {
    let Some(session) = session else {
        return;
    };
    set_results.set(Vec::new());
    set_status.set("Recherche…".to_string());
    spawn_local(async move {
        let result = async {
            let mut client = Client::from_stored(&session.relay, &session.actor, &session.key)?;
            client.search(&query).await
        }
        .await;
        match result {
            Ok(items) => {
                let empty = items.is_empty();
                set_results.set(items);
                set_status.set(if empty {
                    "Aucun compte trouvé.".to_string()
                } else {
                    String::new()
                });
            }
            Err(error) => set_status.set(format!("Erreur : {error}")),
        }
    });
}

fn follow_account(
    session: Option<Session>,
    actor: String,
    label: String,
    set_status: WriteSignal<String>,
    set_items: WriteSignal<Vec<Value>>,
    set_followed: WriteSignal<Option<String>>,
) {
    let Some(session) = session else {
        return;
    };
    set_status.set("Envoi de la demande…".to_string());
    spawn_local(async move {
        let result = async {
            let mut client = Client::from_stored(&session.relay, &session.actor, &session.key)?;
            client.follow(&actor).await?;
            client.timeline().await
        }
        .await;
        match result {
            Ok(items) => {
                set_items.set(items);
                set_followed.set(Some(actor));
                set_status.set(format!("Demande envoyée à {label}."));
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

fn push_thread_url(id: &str) {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("thread", id)
        .finish();
    if let Some(window) = web_sys::window() {
        if let Ok(history) = window.history() {
            let _ = history.push_state_with_url(&JsValue::NULL, "", Some(&format!("?{query}")));
        }
    }
}

fn replace_app_url() {
    if let Some(window) = web_sys::window() {
        if let Ok(history) = window.history() {
            let path = window
                .location()
                .pathname()
                .unwrap_or_else(|_| "/app/".to_string());
            let _ = history.replace_state_with_url(&JsValue::NULL, "", Some(&path));
        }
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
            let mut client = Client::from_stored(&session.relay, &session.actor, &session.key)?;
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
    (segments.len() == 2 && segments[0] == "users")
        || (segments.len() == 1 && segments[0].starts_with('@'))
}

fn link_from_event(event: &web_sys::MouseEvent) -> Option<String> {
    let target = event.target()?;
    let element = target.dyn_into::<web_sys::Element>().ok()?;
    let anchor = element.closest("a").ok().flatten()?;
    anchor.get_attribute("href")
}

fn load_thread(
    session: Option<Session>,
    id: String,
    push: bool,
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
    set_open.set(true);
    set_focus.set(Some(id.clone()));
    set_items.set(Vec::new());
    set_status.set("Chargement de la discussion…".to_string());
    spawn_local(async move {
        let result = async {
            let mut client = Client::from_stored(&session.relay, &session.actor, &session.key)?;
            client.thread(&id).await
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
    let content_html = quote
        .get("content")
        .and_then(Value::as_str)
        .map(display_html)
        .unwrap_or_default();
    let images = post_images(&quote);
    let author_for_href = author.clone();
    let author_for_click = author.clone();
    let profile_for_author = open_profile.clone();
    let profile_for_content = open_profile;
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
                <span class="quote-label">{label}</span>
                <a
                    class="author"
                    href=author_for_href
                    on:click=move |ev| {
                        ev.prevent_default();
                        ev.stop_propagation();
                        profile_for_author.run(author_for_click.clone());
                    }
                >
                    {format!("@{handle}")}
                </a>
            </div>
            <div
                class="post-content"
                inner_html=content_html
                on:click=move |ev| {
                    if let Some(href) = link_from_event(&ev) {
                        ev.stop_propagation();
                        if is_actor_link(&href) {
                            ev.prevent_default();
                            profile_for_content.run(href);
                        }
                    }
                }
            ></div>
            {quote.get("_preview").cloned().map(link_preview)}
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
            let mut client = Client::from_stored(&stored.relay, &stored.actor, &stored.key)?;
            client.reactions(&object, kind).await
        }
        .await;
        match result {
            Ok(items) => {
                let empty = items.is_empty();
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

#[component]
fn PostMeta(
    object: Value,
    session: RwSignal<Option<Session>>,
    set_items: WriteSignal<Vec<Value>>,
    open_profile: Callback<String>,
    open_thread: Callback<String>,
    open_reply: Callback<(String, String)>,
    reply_count: Option<u64>,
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
    let shares = object
        .pointer("/shares/totalItems")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let likes = object
        .pointer("/likes/totalItems")
        .and_then(Value::as_u64)
        .unwrap_or(0);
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

    let (liked, set_liked) = signal(false);
    let (boosted, set_boosted) = signal(false);
    let (status, set_status) = signal(String::new());
    let (detail_open, set_detail_open) = signal(false);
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
    let on_reply = move |_| {
        open_reply.run((reply_object.clone(), reply_author.clone()));
    };

    let on_like = move |_| {
        let Some(stored) = session.get() else {
            return;
        };
        let object = like_object.clone();
        let author = like_author.clone();
        set_status.set("Envoi…".to_string());
        spawn_local(async move {
            let result = async {
                let client = Client::from_stored(&stored.relay, &stored.actor, &stored.key)?;
                client.like(&object, &author).await
            }
            .await;
            match result {
                Ok(_) => {
                    set_liked.set(true);
                    set_status.set("Aimé".to_string());
                }
                Err(error) => set_status.set(format!("Erreur : {error}")),
            }
        });
    };

    let on_boost = move |_| {
        let Some(stored) = session.get() else {
            return;
        };
        let object = boost_object.clone();
        let author = boost_author.clone();
        set_status.set("Partage…".to_string());
        spawn_local(async move {
            let result = async {
                let mut client = Client::from_stored(&stored.relay, &stored.actor, &stored.key)?;
                client.boost(&object, &author).await?;
                client.timeline().await
            }
            .await;
            match result {
                Ok(items) => {
                    set_items.set(items);
                    set_boosted.set(true);
                    set_status.set("Partagé".to_string());
                }
                Err(error) => set_status.set(format!("Erreur : {error}")),
            }
        });
    };

    let replies_object = object_id.clone();
    let shares_object = object_id.clone();
    let likes_object = object_id.clone();
    let visibility_detail = format!("Visibilité : {visibility}");
    let share_title = "Partages";
    let like_title = "Favoris";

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
                )
            >
                {move || {
                    let value = shares + u64::from(boosted.get());
                    format!("{value} partage{}", if value > 1 { "s" } else { "" })
                }}
            </button>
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
                )
            >
                {move || {
                    let value = likes + u64::from(liked.get());
                    format!("{value} favori{}", if value > 1 { "s" } else { "" })
                }}
            </button>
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
            <span class="stat-spacer"></span>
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
                disabled=!can_act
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
                disabled=!can_act
                title=move || if boosted.get() { "Partagé" } else { "Partager" }
                aria-label=move || if boosted.get() { "Partagé" } else { "Partager" }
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
            <span class="action-status">{move || status.get()}</span>
        </div>
        {move || detail_open.get().then(|| {
            let items = detail_items.get();
            view! {
                <div class="meta-overlay" on:click=move |_| set_detail_open.set(false)>
                    <section class="meta-panel" on:click=|ev| ev.stop_propagation()>
                        <header class="thread-head">
                            <h2>{move || detail_title.get()}</h2>
                            <button on:click=move |_| set_detail_open.set(false)>"Fermer"</button>
                        </header>
                        <p class="status">{move || detail_status.get()}</p>
                        <div class="reaction-list">
                            {items.into_iter().map(|item| {
                                let actor = item["actor"].as_str().unwrap_or("").to_string();
                                let name = item["name"].as_str().unwrap_or("").to_string();
                                let handle = item["handle"].as_str().unwrap_or("").to_string();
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
                                        on:click=move |_| {
                                            set_detail_open.set(false);
                                            open_profile.run(actor_for_click.clone());
                                        }
                                    >
                                        {avatar}
                                        <span class="who">
                                            <span class="name">{name}</span>
                                            <span class="handle">{handle}</span>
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
    open_thread: Callback<String>,
    open_reply: Callback<(String, String)>,
    session: RwSignal<Option<Session>>,
    set_items: WriteSignal<Vec<Value>>,
    set_lightbox_images: WriteSignal<Vec<(String, String)>>,
    set_lightbox_index: WriteSignal<usize>,
    depth: usize,
) -> AnyView {
    let id = object
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if object.get("_missing").and_then(Value::as_bool) == Some(true) {
        return view! {
            <div class="thread-node root">
                <article class="post thread-post missing">
                    <p class="reply-context">"Message parent introuvable ou supprimé."</p>
                </article>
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
        .map(display_html)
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
    let author_for_href = author.to_string();
    let author_for_click = author_for_href.clone();
    let profile_for_content = open_profile.clone();
    let profile_for_author = open_profile.clone();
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
                    open_thread.clone(),
                    open_reply.clone(),
                    session,
                    set_items,
                    set_lightbox_images,
                    set_lightbox_index,
                    depth + 1,
                )
            })
            .collect_view();
        view! {
            <div class="thread-children" class:collapsed=move || collapsed.get()>{views}</div>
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
            <article id=element_id class=class>
                <div class="thread-avatar">{avatar}</div>
                <div class="thread-body">
                <header class="post-head">
                    <div class="post-author">
                        <a
                            class="author"
                            href=author_for_href
                            on:click=move |ev| {
                                ev.prevent_default();
                                ev.stop_propagation();
                                profile_for_author.run(author_for_click.clone());
                            }
                        >
                            {format!("@{handle}")}
                        </a>
                    </div>
                    <time>{relative_time(published)}</time>
                </header>
                <div
                    class="post-content"
                    inner_html=content_html
                    on:click=move |ev| {
                        if let Some(href) = link_from_event(&ev) {
                            ev.stop_propagation();
                            if is_actor_link(&href) {
                                ev.prevent_default();
                                profile_for_content.run(href);
                            }
                        }
                    }
                ></div>
                {quote.map(|quote| embedded_post(quote, "Citation", open_profile.clone(), set_lightbox_images, set_lightbox_index))}
                {object.get("_preview").cloned().map(link_preview)}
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
                    open_thread=open_thread.clone()
                    open_reply=open_reply.clone()
                    reply_count=direct_replies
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
    open_thread: Callback<String>,
    open_reply: Callback<(String, String)>,
    session: RwSignal<Option<Session>>,
    set_items: WriteSignal<Vec<Value>>,
    set_lightbox_images: WriteSignal<Vec<(String, String)>>,
    set_lightbox_index: WriteSignal<usize>,
) -> impl IntoView {
    let ids: HashSet<String> = items
        .iter()
        .filter_map(|item| item.get("id").and_then(Value::as_str).map(str::to_string))
        .collect();
    let mut children: HashMap<String, Vec<Value>> = HashMap::new();
    let mut roots = Vec::new();
    for item in items {
        let parent = item.get("inReplyTo").and_then(Value::as_str);
        match parent {
            Some(parent) if ids.contains(parent) => {
                children.entry(parent.to_string()).or_default().push(item);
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
                open_thread.clone(),
                open_reply.clone(),
                session,
                set_items,
                set_lightbox_images,
                set_lightbox_index,
                0,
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
            let mut client = Client::from_stored(&session.relay, &session.actor, &session.key)?;
            client.timeline().await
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

fn scroll_to_top() {
    if let Some(window) = web_sys::window() {
        let _ = window.scroll_to_with_x_and_y(0.0, 0.0);
    }
}

#[component]
fn App() -> impl IntoView {
    let screen = RwSignal::new(Screen::Loading);
    let session = RwSignal::new(None::<Session>);

    let (relay, set_relay) = signal(default_relay());
    let (username, set_username) = signal(String::new());
    let (content, set_content) = signal(String::new());
    let (reply_to, set_reply_to) = signal(None::<String>);
    let (reply_actor, set_reply_actor) = signal(None::<String>);
    let (reply_handle, set_reply_handle) = signal(None::<String>);
    let (status, set_status) = signal(String::new());
    let (items, set_items) = signal(Vec::<Value>::new());
    let (thread_open, set_thread_open) = signal(false);
    let (thread_items, set_thread_items) = signal(Vec::<Value>::new());
    let (thread_focus, set_thread_focus) = signal(None::<String>);
    let (thread_status, set_thread_status) = signal(String::new());
    let (thread_pushed, set_thread_pushed) = signal(false);
    let (composer_open, set_composer_open) = signal(false);
    let (search_open, set_search_open) = signal(false);
    let (profile_open, set_profile_open) = signal(false);
    let (lightbox_images, set_lightbox_images) = signal(Vec::<(String, String)>::new());
    let (lightbox_index, set_lightbox_index) = signal(0usize);
    let (view_open, set_view_open) = signal(false);
    let (view_actor, set_view_actor) = signal(None::<String>);
    let (view_data, set_view_data) = signal(None::<Value>);
    let (view_status, set_view_status) = signal(String::new());
    let (view_pushed, set_view_pushed) = signal(false);
    let (view_posts, set_view_posts) = signal(Vec::<Value>::new());
    let (view_posts_status, set_view_posts_status) = signal(String::new());
    let (view_tab, set_view_tab) = signal("posts".to_string());

    let open_profile_cb = Callback::new(move |actor: String| {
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
        load_thread(
            session.get(),
            id,
            true,
            set_thread_open,
            set_thread_items,
            set_thread_focus,
            set_thread_status,
            set_thread_pushed,
        );
    });

    let open_reply_cb = Callback::new(move |(id, actor): (String, String)| {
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
        set_composer_open.set(true);
        set_search_open.set(false);
        scroll_to_top();
    });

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
        spawn_local(async move {
            let result = async {
                let mut client = Client::from_stored(&stored.relay, &stored.actor, &stored.key)?;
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
    let (import_actor, set_import_actor) = signal(String::new());
    let (search_query, set_search_query) = signal(String::new());
    let (search_results, set_search_results) = signal(Vec::<Value>::new());
    let (search_status, set_search_status) = signal(String::new());
    let (followed, set_followed) = signal(None::<String>);
    let (import_key, set_import_key) = signal(String::new());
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
    let (pair_code, set_pair_code) = signal(None::<String>);
    let (pair_copy_status, set_pair_copy_status) = signal(String::new());
    let (address_copy_status, set_address_copy_status) = signal(String::new());
    let (pair_input, set_pair_input) = signal(String::new());

    Effect::new(move |_| {
        spawn_local(async move {
            if let Some(storage) = storage() {
                if storage.get_item(LEGACY_KEY).ok().flatten().is_some() {
                    let _ = storage.remove_item(LEGACY_KEY);
                }
            }
            match session_load().await {
                Ok(Some(found)) => {
                    session.set(Some(found));
                    screen.set(Screen::Unlocked);
                    return;
                }
                Ok(None) => {}
                Err(error) => {
                    set_status.set(format!("Stockage local indisponible : {error}"));
                    screen.set(Screen::Setup);
                    return;
                }
            }

            screen.set(Screen::Setup);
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

    // Le profil vit sur le relais : on le rafraîchit quand l'onglet revient
    // au premier plan et périodiquement, pour suivre les autres appareils.
    Effect::new(move |_| {
        let Some(window) = web_sys::window() else {
            return;
        };

        let focus = Closure::<dyn FnMut()>::new(move || {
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
        let _ = window.add_event_listener_with_callback("focus", focus.as_ref().unchecked_ref());
        focus.forget();

        if let Some(document) = window.document() {
            let visibility = Closure::<dyn FnMut()>::new(move || {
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
            let _ = document.add_event_listener_with_callback(
                "visibilitychange",
                visibility.as_ref().unchecked_ref(),
            );
            visibility.forget();
        }

        let poll = Closure::<dyn FnMut()>::new(move || {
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
            30_000,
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
            let identity = IdentityKey::generate();
            match Client::register_async(&relay, &username, identity).await {
                Ok(client) => {
                    let stored = Session {
                        relay: client.relay().to_string(),
                        actor: client.actor().to_string(),
                        key: client.identity_base64(),
                    };
                    match session_save(&stored).await {
                        Ok(()) => set_status.set(String::new()),
                        Err(error) => set_status.set(format!("Identité non enregistrée : {error}")),
                    }
                    session.set(Some(stored));
                    screen.set(Screen::Unlocked);
                }
                Err(error) => {
                    let message = error.to_string();
                    if message.contains("409") {
                        set_status.set("Ce nom d’utilisateur existe déjà. Si c’est ton compte, utilise « J’ai déjà une identité » ou un code d’appairage ; sinon choisis un autre nom.".to_string());
                    } else {
                        set_status.set(format!("Erreur : {message}"));
                    }
                }
            }
        });
    };

    let on_import = move |_| {
        let actor = import_actor.get().trim().to_string();
        let key = import_key.get().trim().to_string();
        if actor.is_empty() || key.is_empty() {
            set_status.set("Acteur et clé sont requis.".to_string());
            return;
        }
        let Ok(url) = url::Url::parse(&actor) else {
            set_status.set("URL d’acteur invalide.".to_string());
            return;
        };
        let stored = Session {
            relay: url.origin().ascii_serialization(),
            actor: actor.clone(),
            key: key.clone(),
        };
        set_status.set("Vérification…".to_string());
        spawn_local(async move {
            let result = async {
                let mut client = Client::from_stored(&stored.relay, &stored.actor, &stored.key)?;
                client.timeline().await
            }
            .await;
            match result {
                Ok(items) => {
                    match session_save(&stored).await {
                        Ok(()) => set_status.set(String::new()),
                        Err(error) => set_status.set(format!("Identité non enregistrée : {error}")),
                    }
                    set_items.set(items);
                    session.set(Some(stored));
                    screen.set(Screen::Unlocked);
                }
                Err(error) => set_status.set(format!("Erreur : {error}")),
            }
        });
    };

    let on_export = move |_| {
        if let Some(stored) = session.get() {
            download_key(&stored.actor, &stored.key);
            set_status.set("Clé exportée.".to_string());
        }
    };

    let on_forget = move |_| {
        let confirmed = web_sys::window()
            .and_then(|window| {
                window
                    .confirm_with_message(
                        "Supprimer l’identité de ce navigateur ? Sans export, la clé sera perdue.",
                    )
                    .ok()
            })
            .unwrap_or(false);
        if !confirmed {
            return;
        }
        spawn_local(async move {
            let _ = session_delete().await;
            session.set(None);
            set_items.set(Vec::new());
            set_status.set("Identité locale supprimée.".to_string());
            screen.set(Screen::Setup);
        });
    };

    let on_pair = move |_| {
        let Some(stored) = session.get() else {
            return;
        };
        set_status.set("Génération du code…".to_string());
        spawn_local(async move {
            let Some(code) = random_pairing_code() else {
                set_status.set("Génération aléatoire indisponible.".to_string());
                return;
            };
            let normalized = normalize_code(&code);
            let result = async {
                let plaintext = serde_json::to_vec(&stored)?;
                let sealed = fedivers_crypto::seal(&normalized, &plaintext)?;
                let code_id = sha256_hex(normalized.as_bytes());
                let mut client = Client::from_stored(&stored.relay, &stored.actor, &stored.key)?;
                client
                    .pair_offer(&code_id, &sealed.salt, &sealed.nonce, &sealed.ciphertext)
                    .await?;
                Ok::<(), anyhow::Error>(())
            }
            .await;

            match result {
                Ok(()) => {
                    set_pair_code.set(Some(code));
                    set_pair_copy_status.set(String::new());
                    set_status.set("Code généré : valable 10 minutes, usage unique.".to_string());
                }
                Err(error) => set_status.set(format!("Erreur : {error}")),
            }
        });
    };

    let on_pair_join = move |_| {
        let code = normalize_code(&pair_input.get());
        if code.len() < 12 {
            set_status.set("Code d’appairage invalide.".to_string());
            return;
        }
        let relay = relay.get();
        set_status.set("Appairage…".to_string());
        spawn_local(async move {
            let code_id = sha256_hex(code.as_bytes());
            let result = async {
                let blob = Client::pair_fetch(&relay, &code_id).await?;
                let salt = blob["salt"].as_str().ok_or_else(|| anyhow!("sel absent"))?;
                let nonce = blob["nonce"]
                    .as_str()
                    .ok_or_else(|| anyhow!("nonce absent"))?;
                let ciphertext = blob["ciphertext"]
                    .as_str()
                    .ok_or_else(|| anyhow!("chiffré absent"))?;
                let plaintext = fedivers_crypto::open(&code, salt, nonce, ciphertext)
                    .map_err(|_| anyhow!("Code invalide ou expiré."))?;
                let stored: Session = serde_json::from_slice(&*plaintext)?;
                let mut client = Client::from_stored(&stored.relay, &stored.actor, &stored.key)?;
                let items = client.timeline().await?;
                session_save(&stored).await?;
                Ok::<_, anyhow::Error>((stored, items))
            }
            .await;

            match result {
                Ok((stored, items)) => {
                    set_pair_input.set(String::new());
                    set_items.set(items);
                    session.set(Some(stored));
                    screen.set(Screen::Unlocked);
                    set_status.set("Appareil appairé.".to_string());
                }
                Err(error) => set_status.set(format!("Erreur : {error}")),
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
                let mut client = Client::from_stored(&stored.relay, &stored.actor, &stored.key)?;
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
        if text.is_empty() {
            return;
        }
        let parent = reply_to.get();
        let parent_actor = reply_actor.get();
        set_status.set("Publication…".to_string());
        spawn_local(async move {
            match Client::from_stored(&stored.relay, &stored.actor, &stored.key) {
                Ok(client) => {
                    let result = match (parent, parent_actor) {
                        (Some(parent), Some(actor)) => client.reply(&text, &parent, &actor).await,
                        _ => client.post(&text).await,
                    };
                    match result {
                        Ok(_) => {
                            set_content.set(String::new());
                            set_reply_to.set(None);
                            set_reply_actor.set(None);
                            set_reply_handle.set(None);
                            set_composer_open.set(false);
                            refresh(Some(stored), set_items, set_status);
                        }
                        Err(error) => set_status.set(format!("Erreur : {error}")),
                    }
                }
                Err(error) => set_status.set(format!("Erreur : {error}")),
            }
        });
    };

    let on_search = move |_| {
        let query = search_query.get().trim().to_string();
        if query.is_empty() {
            set_search_status.set("Entre un handle ou un nom.".to_string());
            return;
        }
        set_followed.set(None);
        search_accounts(session.get(), query, set_search_results, set_search_status);
    };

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
                    <span class="muted">"relais ActivityPub expérimental"</span>
                </div>
            </header>
            <section class="card">
                <h1>"Crée ton identité"</h1>
                <p class="muted">
                    "Pas de mot de passe, comme Delta Chat : la clé est créée et
                    conservée dans ce navigateur. Un code d’appairage permet de
                    retrouver la même identité sur un autre appareil."
                </p>
                <label>"Relais" <input
                    prop:value=move || relay.get()
                    on:input=move |ev| set_relay.set(event_target_value(&ev))
                /></label>
                <label>"Nom d’utilisateur" <input
                    placeholder="martin_hamel"
                    prop:value=move || username.get()
                    on:input=move |ev| set_username.set(event_target_value(&ev))
                /></label>
                <p class="hint">"Identifiant : " {move || slugify(&username.get())}</p>
                <button class="primary" on:click=on_create>"Créer mon compte"</button>

                <details>
                    <summary>"J’ai déjà une identité"</summary>
                    <label>"Acteur (https://…/users/…)" <input
                        prop:value=move || import_actor.get()
                        on:input=move |ev| set_import_actor.set(event_target_value(&ev))
                    /></label>
                    <label>"Clé (base64)" <input
                        type="password"
                        prop:value=move || import_key.get()
                        on:input=move |ev| set_import_key.set(event_target_value(&ev))
                    /></label>
                    <p class="hint">"La clé sera conservée localement, sans phrase secrète."</p>
                    <button on:click=on_import>"Importer"</button>
                </details>

                <details>
                    <summary>"Ajouter cet appareil avec un code"</summary>
                    <label>"Code d’appairage" <input
                        placeholder="ABCD-EFGH-JKLM-NPQR"
                        prop:value=move || pair_input.get()
                        on:input=move |ev| set_pair_input.set(event_target_value(&ev))
                    /></label>
                    <p class="hint">
                        "Sur l’appareil déjà connecté : Identité locale → Ajouter un appareil."
                    </p>
                    <button on:click=on_pair_join>"Appairer"</button>
                </details>

                <p class="status">{move || status.get()}</p>
            </section>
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
                <button
                    class="icon-button"
                    class:copied=move || address_copy_status.get() == "Copié"
                    title=move || if address_copy_status.get() == "Copié" { "Adresse copiée" } else { "Copier l’adresse" }
                    aria-label=move || if address_copy_status.get() == "Copié" { "Adresse copiée" } else { "Copier l’adresse" }
                    on:click=on_copy_address
                >
                    {copy_icons()}
                </button>
            </header>

            {move || profile_open.get().then(|| view! {
            <section class="profile-card" id="my-profile">
                <div
                    class="profile-banner"
                    class:placeholder=move || profile_header.get().is_none()
                    style=move || profile_header.get().map(|url| format!("background-image:url(\"{url}\")")).unwrap_or_default()
                ></div>
                <div class="profile-body">
                    <div class="profile-avatar">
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
                        <div class="profile-bio" inner_html=move || safe_html(&profile_summary_html.get())></div>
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
                <label>"Nouveau message (Markdown)" <textarea
                    rows="3"
                    placeholder="Quoi de neuf ? **gras**, *italique*, [lien](https://…)"
                    prop:value=move || content.get()
                    on:input=move |ev| set_content.set(event_target_value(&ev))
                ></textarea></label>
                <button class="primary" on:click=on_post>"Publier"</button>
                <button on:click=move |_| {
                    set_composer_open.set(false);
                    set_reply_to.set(None);
                    set_reply_actor.set(None);
                    set_reply_handle.set(None);
                }>"Annuler"</button>
                <p class="status">{move || status.get()}</p>
            </section>
            })}

            {move || search_open.get().then(|| view! {
            <section class="card sheet" id="search-sheet">
                <label>"Rechercher un compte" <input
                    placeholder="@MartinNHamel@mastodon.social"
                    prop:value=move || search_query.get()
                    on:input=move |ev| set_search_query.set(event_target_value(&ev))
                /></label>
                <p class="hint">
                    "Handle complet, URL de profil, ou nom d’un compte local."
                </p>
                <button on:click=on_search>"Rechercher"</button>
                <p class="status">{move || search_status.get()}</p>
                <div class="search-results">
                    {move || search_results.get().into_iter().map(|item| {
                        let actor = item["actor"].as_str().unwrap_or("").to_string();
                        let handle = item["handle"].as_str().unwrap_or(&actor).to_string();
                        let name = item["name"].as_str().unwrap_or(&handle).to_string();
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
                        let actor_for_who = actor.clone();
                        let actor_for_label = actor.clone();
                        let actor_for_disabled = actor.clone();
                        let label = handle.clone();
                        let is_following = item["following"].as_bool().unwrap_or(false);
                        view! {
                            <div class="search-result">
                                {avatar}
                                <div
                                    class="who"
                                    on:click=move |_| open_profile_cb.run(actor_for_who.clone())
                                >
                                    <span class="name">{name}</span>
                                    <span class="handle">{handle}</span>
                                </div>
                                <button
                                    disabled=move || {
                                        is_following
                                            || followed.get().as_deref() == Some(actor_for_disabled.as_str())
                                    }
                                    on:click=move |_| {
                                        follow_account(
                                            session.get(),
                                            actor_for_click.clone(),
                                            label.clone(),
                                            set_search_status,
                                            set_items,
                                            set_followed,
                                        );
                                    }
                                >
                                    {move || {
                                        if is_following {
                                            "Abonné"
                                        } else if followed.get().as_deref()
                                            == Some(actor_for_label.as_str())
                                        {
                                            "Demandé"
                                        } else {
                                            "Suivre"
                                        }
                                    }}
                                </button>
                            </div>
                        }
                    }).collect_view()}
                </div>
            </section>
            })}

            <section class="timeline" id="timeline">
                {move || {
                    items.get().into_iter().filter_map(|item| {
                        let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
                        if kind == "Announce" {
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
                            let boosted = item.get("_object").cloned();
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
                            let boosted_view = boosted.map(|object| {
                                embedded_post(object, "Partagé", open_profile_cb, set_lightbox_images, set_lightbox_index).into_any()
                            });
                            return Some(view! {
                                <article
                                    class=class
                                    title="Ouvrir la discussion"
                                    on:click=move |_| {
                                        if let Some(id) = boosted_id.clone() {
                                            load_thread(
                                                session.get(),
                                                id,
                                                true,
                                                set_thread_open,
                                                set_thread_items,
                                                set_thread_focus,
                                                set_thread_status,
                                                set_thread_pushed,
                                            );
                                        }
                                    }
                                >
                                    <p class="boost-context">
                                        {booster_avatar}
                                        <strong>{format!("@{booster_handle}")}</strong>
                                        <span>" a partagé"</span>
                                        <time>{relative_time(published)}</time>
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
                                            reply_count=None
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
                        let content_html = display_html(raw);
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
                        let author_for_click = author_url.clone();
                        Some(view! {
                            <article
                                class=class
                                title="Ouvrir la discussion"
                                on:click=move |_| {
                                    if let Some(id) = post_id.clone() {
                                        load_thread(
                                            session.get(),
                                            id,
                                            true,
                                            set_thread_open,
                                            set_thread_items,
                                            set_thread_focus,
                                            set_thread_status,
                                            set_thread_pushed,
                                        );
                                    }
                                }
                            >
                                <header class="post-head">
                                    <div class="post-author">
                                        {avatar}
                                        <a
                                            class="author"
                                            href=author_url
                                            on:click=move |ev| {
                                                ev.prevent_default();
                                                ev.stop_propagation();
                                                profile_for_author.run(author_for_click.clone());
                                            }
                                        >
                                            {format!("@{handle}")}
                                        </a>
                                    </div>
                                    <div class="post-meta">
                                        {reply_to.clone().map(|_| view! {
                                            <span class="thread-badge">"fil"</span>
                                        })}
                                        <time>{relative_time(published)}</time>
                                    </div>
                                </header>
                                {reply_to.map(|_| view! {
                                    <p class="reply-context">"↳ Dans une discussion — clique pour voir le fil"</p>
                                })}
                                <div
                                    class="post-content"
                                    inner_html=content_html
                                    on:click=move |ev| {
                                        if let Some(href) = link_from_event(&ev) {
                                            ev.stop_propagation();
                                            if is_actor_link(&href) {
                                                ev.prevent_default();
                                                profile_for_content.run(href);
                                            }
                                        }
                                    }
                                ></div>
                                {quote.map(|quote| embedded_post(quote, "Citation", open_profile_cb, set_lightbox_images, set_lightbox_index))}
                                {object.get("_preview").cloned().map(link_preview)}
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
                                    reply_count=None
                                />
                            </article>
                        }
                        .into_any())
                    }).collect_view()
                }}
            </section>

            <details class="settings">
                <summary>"Identité locale"</summary>
                <p class="hint">
                    "La clé est stockée dans ce navigateur, sans phrase secrète.
                    Exporte-la avant de vider les données du site."
                </p>
                <p class="address-line">
                    <code>{move || session.get().map(|s| actor_address(&s.actor)).unwrap_or_default()}</code>
                    <button
                        class="icon-button"
                        class:copied=move || address_copy_status.get() == "Copié"
                        title=move || if address_copy_status.get() == "Copié" { "Adresse copiée" } else { "Copier l’adresse" }
                        aria-label=move || if address_copy_status.get() == "Copié" { "Adresse copiée" } else { "Copier l’adresse" }
                        on:click=on_copy_address
                    >
                        {copy_icons()}
                    </button>
                </p>
                <button on:click=on_export>"Exporter la clé"</button>
                <button class="danger" on:click=on_forget>"Supprimer l’identité locale"</button>

                <div class="pair-box">
                    <h2>"Ajouter un appareil"</h2>
                    <p class="hint">
                        "Génère un code à usage unique, puis saisis-le sur l’autre
                        appareil. Le relais ne reçoit que l’identité chiffrée."
                    </p>
                    <button on:click=on_pair>"Générer un code"</button>
                    {move || pair_code.get().map(|code| {
                        let display = code.clone();
                        let to_copy = code;
                        view! {
                            <div class="pair-row">
                                <span class="pair-code">{display}</span>
                                <button
                                    class="icon-button"
                                    class:copied=move || pair_copy_status.get() == "Copié"
                                    title=move || if pair_copy_status.get() == "Copié" { "Code copié" } else { "Copier le code" }
                                    aria-label=move || if pair_copy_status.get() == "Copié" { "Code copié" } else { "Copier le code" }
                                    on:click=move |_| copy_text(to_copy.clone(), set_pair_copy_status)
                                >
                                    {copy_icons()}
                                </button>
                            </div>
                            <p class="hint">"Valable 10 minutes, utilisable une seule fois."</p>
                        }
                    })}
                </div>
            </details>

            {move || thread_open.get().then(|| {
                let focus = thread_focus.get().unwrap_or_default();
                let items = thread_items.get();
                view! {
                    <div
                        class="thread-overlay"
                        on:click=move |_| close_thread(set_thread_open, set_thread_pushed, thread_pushed.get())
                    >
                        <section class="thread-panel" on:click=|ev| ev.stop_propagation()>
                            <header class="thread-head">
                                <h2>"Discussion"</h2>
                            </header>
                            <p class="status">{move || thread_status.get()}</p>
                            {thread_items_view(items, &focus, open_profile_cb, open_thread_cb, open_reply_cb, session, set_items, set_lightbox_images, set_lightbox_index)}
                        </section>
                        <button
                            class="thread-close"
                            on:click=move |ev| {
                                ev.stop_propagation();
                                close_thread(set_thread_open, set_thread_pushed, thread_pushed.get());
                            }
                        >
                            "Fermer"
                        </button>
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
                            {match data {
                                Some(profile) => {
                                    let actor = profile["actor"].as_str().unwrap_or("").to_string();
                                    let name = profile["name"].as_str().unwrap_or("").to_string();
                                    let handle = profile["handle"].as_str().unwrap_or("").to_string();
                                    let summary = profile["summary"].as_str().unwrap_or("").to_string();
                                    let icon = profile["icon"].as_str().map(str::to_string);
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
                                    let followed_actor = actor.clone();
                                    let followed_actor_disabled = actor.clone();
                                    let follow_actor = actor.clone();
                                    let is_following = profile["following"].as_bool().unwrap_or(false);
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
                                    let mut notes: Vec<Value> = view_posts
                                        .get()
                                        .into_iter()
                                        .filter_map(|item| {
                                            let object = match item["type"].as_str() {
                                                Some("Create") => item.get("object").cloned(),
                                                Some("Announce") => item.get("_object").cloned(),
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
                                    let posts_view = if notes.is_empty() {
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
                                            open_thread_cb,
                                            open_reply_cb,
                                            session,
                                            set_items,
                                            set_lightbox_images,
                                            set_lightbox_index,
                                        )
                                        .into_any()
                                    };
                                    view! {
                                        <div class=banner_class style=banner_style></div>
                                        <div class="profile-body">
                                            <div class="profile-avatar">{avatar}</div>
                                            <div class="profile-meta">
                                                <h1>{name}</h1>
                                                <span class="muted">{handle}</span>
                                                <div class="profile-bio" inner_html=move || safe_html(&summary)></div>
                                            </div>
                                        </div>
                                        <div class="profile-stats">
                                            <span><strong>{posts_count}</strong>" publications"</span>
                                            <span><strong>{following_count}</strong>" abonnements"</span>
                                            <span><strong>{followers_count}</strong>" abonnés"</span>
                                        </div>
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
                                                }
                                                .into_any()
                                            } else {
                                                view! {
                                                    <button
                                                        disabled=move || {
                                                            is_following
                                                                || followed.get().as_deref()
                                                                    == Some(followed_actor_disabled.as_str())
                                                        }
                                                        on:click=move |_| {
                                                            follow_account(
                                                                session.get(),
                                                                follow_actor.clone(),
                                                                label.clone(),
                                                                set_view_status,
                                                                set_items,
                                                                set_followed,
                                                            );
                                                        }
                                                    >
                                                        {move || {
                                                            if is_following {
                                                                "Abonné"
                                                            } else if followed.get().as_deref()
                                                                == Some(followed_actor.as_str())
                                                            {
                                                                "Demandé"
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
                        <button
                            class="thread-close"
                            on:click=move |ev| {
                                ev.stop_propagation();
                                close_profile(set_view_open, set_view_pushed, view_pushed.get());
                            }
                        >
                            "Fermer"
                        </button>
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
                    <div class="lightbox" on:click=move |_| set_lightbox_images.set(Vec::new())>
                        {if total > 1 {
                            Some(view! {
                                <button
                                    class="lightbox-nav prev"
                                    aria-label="Image précédente"
                                    on:click=move |ev| {
                                        ev.stop_propagation();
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
                            <img src=url alt=alt />
                            <figcaption>{format!("{caption} — {} / {total}", index + 1)}</figcaption>
                        </figure>
                        {if total > 1 {
                            Some(view! {
                                <button
                                    class="lightbox-nav next"
                                    aria-label="Image suivante"
                                    on:click=move |ev| {
                                        ev.stop_propagation();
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
                        <button
                            class="thread-close"
                            on:click=move |ev| {
                                ev.stop_propagation();
                                set_lightbox_images.set(Vec::new());
                            }
                        >
                            "Fermer"
                        </button>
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
                        set_search_open.set(false);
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
                <button on:click=move |_| scroll_to_top()>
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
                    class:active=move || search_open.get()
                    on:click=move |_| {
                        set_search_open.update(|open| *open = !*open);
                        set_composer_open.set(false);
                    }
                >
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                        stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <circle cx="11" cy="11" r="7"></circle>
                        <path d="m20 20-3.5-3.5"></path>
                    </svg>
                    "Chercher"
                </button>
            </nav>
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
:root { color-scheme: light dark; --thread-line: #c2ad95; }
* { box-sizing: border-box; }
body {
  margin: 0; min-height: 100vh; background: #f6f3ee; color: #1f1b16;
  font: 16px/1.55 system-ui, -apple-system, "Segoe UI", sans-serif;
}
.hidden { display: none !important; }
.app { max-width: 44rem; margin: 0 auto; padding: 1.5rem 1rem 3rem; }
.top { display: flex; align-items: center; justify-content: space-between; gap: .8rem; flex-wrap: wrap; margin-bottom: 1.2rem; }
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
.reply-target { display: flex; align-items: center; justify-content: space-between; gap: .5rem; flex-wrap: wrap; padding: .45rem .6rem; margin-bottom: .6rem; border-radius: 8px; background: #f3e7da; color: #8a4b1f; font-size: .82rem; }
.reply-target button { padding: .2rem .45rem; font-size: .75rem; }
.sheet { position: fixed; left: 50%; transform: translateX(-50%); bottom: 4.7rem; z-index: 29; width: min(44rem, calc(100vw - 1.5rem)); max-height: 65vh; overflow: auto; margin: 0; box-shadow: 0 20px 60px rgb(0 0 0 / 22%); }
.profile-card { background: #fffdf9; border: 1px solid #e4dbcf; border-radius: 16px; overflow: hidden; margin-bottom: 1rem; box-shadow: 0 10px 30px rgb(60 40 20 / 5%); }
.profile-banner { height: 9rem; background-size: cover; background-position: center; background-color: #d8c7b4; }
.profile-banner.placeholder { background-image: linear-gradient(120deg, #e8d8c4, #c9a77e); }
.profile-body { display: flex; align-items: flex-end; gap: .9rem; padding: 0 1.1rem .7rem; margin-top: -2.4rem; }
.profile-avatar .avatar { width: 5rem; height: 5rem; border: 3px solid #fffdf9; font-size: 1.6rem; }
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
.post-stats { display: flex; align-items: center; flex-wrap: wrap; gap: .55rem; margin-top: .7rem; padding-top: .5rem; border-top: 1px solid #efe7dc; color: #7a6a58; font-size: .78rem; }
.post-stats button { padding: .25rem .55rem; font-size: .78rem; }
.post-stats .stat-button { border: 0; background: transparent; padding: 0; color: inherit; font: inherit; cursor: pointer; text-align: left; }
.post-stats .stat-button:hover { color: #8a4b1f; text-decoration: underline; }
.meta-overlay { position: fixed; inset: 0; z-index: 35; display: flex; align-items: center; justify-content: center; padding: 1rem; background: rgb(31 27 22 / 45%); }
.meta-panel { width: 100%; max-width: 26rem; max-height: 55vh; overflow: auto; padding: .8rem .9rem 1rem; border-radius: 16px; background: #f6f3ee; box-shadow: 0 20px 60px rgb(0 0 0 / 25%); }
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
.post-action.like.active svg { fill: currentColor; }
.post-stats button.active { color: #8a4b1f; border-color: #c9a77e; background: #f8efe5; }
.post-stats .stat-spacer { flex: 1; }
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
.quote-card { margin-top: .6rem; padding: .65rem .75rem; border: 1px solid #e4dbcf; border-left: 4px solid #c9a77e; border-radius: 10px; background: #faf6f0; }
.quote-head { display: flex; align-items: center; gap: .45rem; margin-bottom: .4rem; }
.quote-label { font-size: .65rem; text-transform: uppercase; letter-spacing: .07em; color: #8a4b1f; background: #f3e7da; border-radius: 999px; padding: .08rem .4rem; }
.quote-card .post-content { font-size: .9rem; }
.quote-card .media-grid { grid-template-columns: repeat(auto-fit, minmax(6rem, 1fr)); }
.avatar-fallback { display: inline-flex; align-items: center; justify-content: center; color: #8a4b1f; font-weight: 700; font-size: .8rem; }
.author { color: #8a4b1f; font-weight: 600; text-decoration: none; overflow-wrap: anywhere; }
.author:hover { text-decoration: underline; }
.post-content { overflow-wrap: anywhere; }
.post-content p { margin: 0 0 .5rem; }
.post-content p:last-child { margin-bottom: 0; }
.post-content a { color: #8a4b1f; }
.post.clickable { cursor: pointer; }
.post.clickable:hover { border-color: #c9b9a5; }
.post-meta { display: flex; align-items: center; gap: .5rem; }
.thread-badge { font-size: .68rem; text-transform: uppercase; letter-spacing: .07em; color: #8a4b1f; background: #f3e7da; border-radius: 999px; padding: .1rem .45rem; }
.reply-context { color: #8a4b1f; font-size: .8rem; margin: 0 0 .4rem; }
.thread-overlay { position: fixed; inset: 0; z-index: 20; display: flex; justify-content: center; padding: 1rem; overflow: auto; background: rgb(31 27 22 / 45%); }
.thread-panel { width: 100%; max-width: 44rem; max-height: calc(100vh - 2rem); overflow: auto; padding: 1rem 1.1rem 1.6rem; border-radius: 16px; background: #f6f3ee; box-shadow: 0 20px 60px rgb(0 0 0 / 25%); }
.thread-head { display: flex; align-items: center; justify-content: space-between; gap: 1rem; margin-bottom: .4rem; }
.thread-head h2 { margin: 0; font-size: 1.25rem; }
.lightbox { position: fixed; inset: 0; z-index: 40; display: flex; align-items: center; justify-content: center; padding: 2.5rem 3.5rem; background: rgb(0 0 0 / 88%); }
.lightbox figure { margin: 0; max-width: 94vw; max-height: 90vh; display: flex; flex-direction: column; align-items: center; gap: .5rem; }
.lightbox img { max-width: 100%; max-height: 82vh; width: auto; height: auto; object-fit: contain; border-radius: 8px; background: #111; }
.lightbox figcaption { color: #f0e8dc; font-size: .85rem; text-align: center; }
.lightbox-nav { position: fixed; top: 50%; transform: translateY(-50%); z-index: 41; width: 2.8rem; height: 2.8rem; border-radius: 50%; border: 0; background: rgb(255 255 255 / 18%); color: #fff; font-size: 1.9rem; line-height: 1; }
.lightbox-nav.prev { left: 1rem; }
.lightbox-nav.next { right: 1rem; }
.lightbox .thread-close { z-index: 41; }
.profile-overlay { position: fixed; inset: 0; z-index: 25; display: flex; justify-content: center; padding: 1rem; overflow: auto; background: rgb(31 27 22 / 45%); }
.profile-view-card { width: 100%; max-width: 44rem; max-height: calc(100vh - 2rem); overflow: auto; margin: 0; }
.profile-close { margin: 0 1.1rem 1rem; }
.profile-stats { display: flex; gap: 1rem; flex-wrap: wrap; padding: 0 1.1rem .6rem; color: #7a6a58; font-size: .82rem; }
.profile-stats strong { color: #1f1b16; }
.profile-actions { display: flex; align-items: center; gap: .8rem; flex-wrap: wrap; padding: .2rem 1.1rem .7rem; }
.profile-tabs { display: flex; gap: .3rem; padding: 0 1.1rem; border-bottom: 1px solid #e4dbcf; }
.profile-tabs button { border: 0; border-bottom: 2px solid transparent; background: transparent; padding: .55rem .7rem; color: #7a6a58; }
.profile-tabs button.active { color: #8a4b1f; border-bottom-color: #8a4b1f; }
.profile-posts { padding: .7rem 1.1rem 1.3rem; }
.profile-posts .post { margin-bottom: .7rem; }
.search-result .who { cursor: pointer; }
.thread-close {
  position: fixed; right: 1.2rem; bottom: 1.2rem; z-index: 30;
  padding: .7rem 1.15rem; border-radius: 999px; border: 1px solid #8a4b1f;
  background: #8a4b1f; color: #fff; box-shadow: 0 8px 24px rgb(0 0 0 / 25%);
}
.thread-post {
  display: grid; grid-template-columns: 2.4rem minmax(0, 1fr); column-gap: .55rem;
  background: transparent; border: 0; border-radius: 0; box-shadow: none;
  padding: .25rem 0 .55rem; margin: 0;
}
.thread-avatar { grid-column: 1; padding-top: .15rem; }
.thread-avatar .avatar { width: 2rem; height: 2rem; }
.thread-body { grid-column: 2; min-width: 0; }
.thread-post .post-head { margin-bottom: .2rem; }
.thread-node { position: relative; }
/* Rail sur ::before et connecteur sur ::after : deux pseudo-éléments
   distincts, sinon le connecteur écrase le rail des nœuds imbriqués. */
.thread-node.has-children::before {
  content: ""; position: absolute; left: 1rem; top: 2.95rem; bottom: .55rem;
  width: 2px; background: var(--thread-line);
}
.thread-node.collapsed.has-children::before { display: none; }
.thread-collapse {
  position: absolute; left: .45rem; top: 2.4rem; z-index: 1;
  width: 1.1rem; height: 1.1rem; padding: 0; display: flex;
  align-items: center; justify-content: center; line-height: 1;
  border: 2px solid var(--thread-line); border-radius: 50%;
  background: #fffdf9; color: #8a4b1f; font-size: .8rem; cursor: pointer;
}
.thread-collapse:hover { border-color: #8a4b1f; }
.thread-children { margin-left: 2.4rem; }
.thread-children.collapsed { display: none; }
.thread-children > .thread-node::after {
  content: ""; position: absolute; left: -1.4rem; top: 1.15rem;
  width: 1.4rem; height: 2px; background: var(--thread-line);
}
.thread-post.focus { background: #f7eadc; border-radius: 10px; box-shadow: none; }
.media-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(9rem, 1fr)); align-items: start; gap: .45rem; margin-top: .65rem; }
.media-grid a { display: block; }
.media-grid a { display: flex; justify-content: center; }
.media-grid img { display: block; width: auto; max-width: 100%; max-height: 22rem; height: auto; object-fit: contain; border-radius: 10px; border: 1px solid #e4dbcf; background: #f0ebe4; }
.post time { color: #8b7b69; font-size: .78rem; white-space: nowrap; }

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
  input, textarea {
    background: #24201b; border-color: #4a4036; color: #f0e9df;
  }
  input::placeholder, textarea::placeholder { color: #8f8070; }
  button { background: #24201b; border-color: #4a4036; color: #f0e9df; }
  button.primary { background: #a8582a; border-color: #a8582a; color: #fff; }
  button.danger { color: #f0a0a0; border-color: #6a3a3a; }
  .author, .post-content a, .profile-tabs button.active, .stat-button:hover,
  .bottom-nav button.active, .icon-button.copied { color: #e2a36e; }
  .bottom-nav { background: rgb(18 16 14 / 96%); border-color: #3a332c; }
  .bottom-nav button { color: #c9b8a4; }
  .profile-banner.placeholder { background-image: linear-gradient(120deg, #2a241e, #45372a); }
  .quote-card, .link-preview, .pair-code { background: #24201b; border-color: #3a332c; }
  .media-grid img { border-color: #3a332c; background: #0d0c0b; }
  .reply-context { color: #e2a36e; }
  .quote-label, .thread-badge { color: #e2a36e; background: #332820; }
  .profile-tabs, .search-result, .post-stats, .reaction-row, .address-line {
    border-color: #3a332c;
  }
  .post.clickable:hover { border-color: #6b5a48; }
  .avatar, .avatar-fallback { background: #332a23; color: #e2a36e; }
  .status, .action-status { color: #e2a36e; }
  .thread-overlay, .profile-overlay, .meta-overlay { background: rgb(0 0 0 / 70%); }
  .thread-post { background: transparent; border-color: transparent; box-shadow: none; }
  .thread-post.focus { background: #2a221b; border-color: transparent; box-shadow: none; }
  .thread-collapse { background: #1c1916; color: #e2a36e; }
  .search-result button, .profile-actions button, .settings button { color: #f0e9df; }
  .search-result button:disabled, .profile-actions button:disabled { opacity: .5; }
}
"#;

#[wasm_bindgen(start)]
pub fn start() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
}
