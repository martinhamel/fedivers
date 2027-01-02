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

