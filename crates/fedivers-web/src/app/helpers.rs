use super::common::*;

pub(super) fn slugify(value: &str) -> String {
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

pub(super) fn actor_handle(actor: &str) -> String {
    actor
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(actor)
        .trim_start_matches('@')
        .to_string()
}

pub(super) fn actor_display_name(meta: Option<&Value>) -> Option<String> {
    meta.and_then(|actor| actor.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
}

pub(super) fn actor_address(actor: &str) -> String {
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

pub(super) fn normalize_code(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

pub(super) fn random_pairing_code() -> Option<String> {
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

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(super) fn page_at_top() -> bool {
    web_sys::window()
        .and_then(|window| window.scroll_y().ok())
        .map(|y| y <= 80.0)
        .unwrap_or(true)
}

pub(super) fn default_relay() -> String {
    web_sys::window()
        .and_then(|window| window.location().origin().ok())
        .unwrap_or_else(|| "https://fedivers.veloinfo.quebec".to_string())
}

pub(super) fn account_list_view(items: Vec<Value>, status: String, open_profile: Callback<String>) -> AnyView {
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

/// Vrai uniquement sur les appareils à souris/trackpad capables de survol.
/// Les téléphones/tablettes tactiles ne doivent pas déclencher les aperçus
/// au survol (mouseenter est émulé après un tap par certains navigateurs).
pub(super) fn hover_supported() -> bool {
    web_sys::window()
        .and_then(|window| {
            window
                .match_media("(hover: hover) and (pointer: fine)")
                .ok()
                .flatten()
        })
        .map(|media| media.matches())
        .unwrap_or(false)
}

pub(super) fn ui_icon(kind: &'static str) -> AnyView {
    match kind {
        "gear" => view! {
            <svg class="ui-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <circle cx="12" cy="12" r="3"></circle>
                <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"></path>
            </svg>
        }.into_any(),
        "copy" => view! {
            <svg class="ui-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <rect x="9" y="9" width="13" height="13" rx="2"></rect>
                <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"></path>
            </svg>
        }.into_any(),
        "logout" => view! {
            <svg class="ui-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4"></path>
                <path d="m16 17 5-5-5-5"></path>
                <path d="M21 12H9"></path>
            </svg>
        }.into_any(),
        "check" => view! {
            <svg class="ui-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M20 6 9 17l-5-5"></path>
            </svg>
        }.into_any(),
        "mail" => view! {
            <svg class="ui-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <rect x="2" y="4" width="20" height="16" rx="2"></rect>
                <path d="m22 7-8.97 5.7a1.94 1.94 0 0 1-2.06 0L2 7"></path>
            </svg>
        }.into_any(),
        "link" => view! {
            <svg class="ui-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"></path>
                <path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"></path>
            </svg>
        }.into_any(),
        "move" => view! {
            <svg class="ui-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M5 12h14"></path>
                <path d="m12 5 7 7-7 7"></path>
            </svg>
        }.into_any(),
        "send" => view! {
            <svg class="ui-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="m22 2-7 20-4-9-9-4Z"></path>
                <path d="M22 2 11 13"></path>
            </svg>
        }.into_any(),
        "eye" => view! {
            <svg class="ui-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7-10-7-10-7Z"></path>
                <circle cx="12" cy="12" r="3"></circle>
            </svg>
        }.into_any(),
        "pencil" => view! {
            <svg class="ui-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M12 20h9"></path>
                <path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z"></path>
            </svg>
        }.into_any(),
        "search" => view! {
            <svg class="ui-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <circle cx="11" cy="11" r="7"></circle>
                <path d="m20 20-3.5-3.5"></path>
            </svg>
        }.into_any(),
        "chat" => view! {
            <svg class="ui-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"></path>
            </svg>
        }.into_any(),
        "image" => view! {
            <svg class="ui-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <rect x="3" y="3" width="18" height="18" rx="2"></rect>
                <circle cx="8.5" cy="8.5" r="1.5"></circle>
                <path d="m21 15-5-5L5 21"></path>
            </svg>
        }.into_any(),
        "plus" => view! {
            <svg class="ui-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M12 5v14"></path>
                <path d="M5 12h14"></path>
            </svg>
        }.into_any(),
        _ => ().into_any(),
    }
}

pub(super) fn close_icon() -> impl IntoView {
    view! {
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2"
            stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M18 6 6 18"></path>
            <path d="m6 6 12 12"></path>
        </svg>
    }
}

pub(super) fn html_to_text(html: &str) -> String {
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

pub(super) fn actor_image(value: Option<&Value>) -> Option<String> {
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

