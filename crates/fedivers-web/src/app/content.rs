use super::common::*;
use super::helpers::*;
use super::navigation::*;

pub(super) fn safe_image_url(raw: &str) -> Option<String> {
    let url = url::Url::parse(raw).ok()?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return None;
    }
    Some(url.to_string())
}

pub(super) fn value_media_url(value: &Value) -> Option<String> {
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

pub(super) fn image_dedup_key(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(parsed) => format!(
            "{}{}",
            parsed.host_str().unwrap_or(""),
            parsed.path().trim_end_matches('/')
        ),
        Err(_) => url.to_string(),
    }
}

pub(super) fn push_image(images: &mut Vec<(String, String)>, url: String, alt: String) {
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
pub(super) fn without_inline_images(html: &str) -> String {
    ammonia::Builder::default()
        .rm_tags(&["img"])
        .add_tag_attributes("a", &["target"])
        .clean(html)
        .to_string()
}

pub(super) fn content_images(html: &str) -> Vec<(String, String)> {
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

pub(super) fn post_images(object: &Value) -> Vec<(String, String)> {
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

pub(super) fn safe_html(html: &str) -> String {
    ammonia::clean(html)
}

pub(super) fn shorten_url(raw: &str) -> String {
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

pub(super) fn shorten_links(html: &str, mentions: Option<&Value>) -> String {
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

pub(super) fn display_html(html: &str, mentions: Option<&Value>) -> String {
    shorten_links(&safe_html(html), mentions)
}

#[component]
pub(super) fn PostContent(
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

fn is_peertube_embed(embed: &str) -> bool {
    let Ok(url) = url::Url::parse(embed) else {
        return false;
    };
    if url.scheme() != "https" && url.scheme() != "http" {
        return false;
    }
    let segments: Vec<&str> = url
        .path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    matches!(segments.as_slice(), ["videos", "embed", id]
        if (6..=64).contains(&id.len())
            && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
}

#[component]
pub(super) fn LinkPreview(
    preview: Value,
    #[prop(optional)] compact: bool,
) -> impl IntoView {
    let url = preview["url"].as_str().unwrap_or("").to_string();
    let title = preview["title"].as_str().map(str::to_string);
    let description = preview["description"].as_str().map(str::to_string);
    let image = preview["image"].as_str().map(str::to_string);
    let site = preview["site"].as_str().map(str::to_string);
    let embed = preview["embed"]
        .as_str()
        .filter(|embed| {
            embed.starts_with("https://www.youtube-nocookie.com/embed/") || is_peertube_embed(embed)
        })
        .map(str::to_string);
    if let Some(embed) = embed {
        let (playing, set_playing) = signal(false);
        let embed_src = embed.clone();
        let provider = if embed.contains("youtube") {
            "YouTube".to_string()
        } else {
            preview["site"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| "PeerTube".to_string())
        };
        let iframe_title = title.clone().unwrap_or_else(|| format!("Vidéo {provider}"));
        let thumb_image = image.clone();
        let thumb_title = title.clone();
        let watch_url = url.clone();
        let provider_watch = provider.clone();
        if compact {
            let compact_provider = provider.clone();
            let compact_title = title.clone();
            let compact_url = url.clone();
            let compact_embed = embed.clone();
            let compact_iframe_title = iframe_title.clone();
            return view! {
                <div class="youtube-embed" on:click=|ev| ev.stop_propagation()>
                    {move || if playing.get() {
                        view! {
                            <iframe
                                class="youtube-player"
                                src=compact_embed.clone()
                                title=compact_iframe_title.clone()
                                allow="accelerometer; autoplay; clipboard-write; encrypted-media; gyroscope; picture-in-picture; web-share"
                                allowfullscreen=""
                            ></iframe>
                        }
                        .into_any()
                    } else {
                        view! {
                            <div class="video-compact">
                                <button
                                    type="button"
                                    class="video-compact-play"
                                    title=format!("Lire la vidéo {compact_provider}")
                                    aria-label=format!("Lire la vidéo {compact_provider}")
                                    on:click=move |_| set_playing.set(true)
                                >"▶"</button>
                                <span class="video-compact-info">
                                    <span class="site">{compact_provider.clone()}</span>
                                    {compact_title.clone().map(|title| view! { <strong>{title}</strong> })}
                                </span>
                                <a
                                    class="youtube-watch"
                                    href=compact_url.clone()
                                    target="_blank"
                                    rel="noreferrer"
                                    on:click=|ev| ev.stop_propagation()
                                >"Ouvrir"</a>
                            </div>
                        }
                        .into_any()
                    }}
                </div>
            }
            .into_any();
        }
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
                                title=format!("Lire la vidéo {provider}")
                                on:click=move |_| set_playing.set(true)
                            >
                                {thumb_image.clone().map(|src| view! {
                                    <img src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                                })}
                                <span class="youtube-play" aria-hidden="true">"▶"</span>
                                <span class="youtube-info">
                                    <span class="site">{provider.clone()}</span>
                                    {thumb_title.clone().map(|title| view! { <strong>{title}</strong> })}
                                </span>
                            </button>
                            <a
                                class="youtube-watch"
                                href=watch_url.clone()
                                target="_blank"
                                rel="noreferrer"
                                on:click=|ev| ev.stop_propagation()
                            >{format!("Ouvrir sur {provider_watch}")}</a>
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

