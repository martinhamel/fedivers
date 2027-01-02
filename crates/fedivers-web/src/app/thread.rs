use super::common::*;
use super::helpers::*;
use super::content::*;
use super::time::*;
use super::navigation::*;
use super::timeline::*;

pub(super) fn post_object_from_items(items: &[Value], id: &str) -> Option<Value> {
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

pub(super) fn css_attr_escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

pub(super) fn capture_thread_scroll_anchor() -> Option<(String, f64)> {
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

pub(super) fn restore_thread_scroll_anchor(anchor: &(String, f64)) {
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

pub(super) fn animate_new_thread_posts(ids: HashSet<String>) {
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

pub(super) fn load_thread(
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

pub(super) fn refresh_thread_in_place(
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

pub(super) fn open_lightbox(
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

pub(super) fn embedded_post(
    quote: Value,
    label: &'static str,
    open_profile: Callback<String>,
    open_hashtag: Callback<String>,
    set_lightbox_images: WriteSignal<Vec<(String, String)>>,
    set_lightbox_index: WriteSignal<usize>,
) -> AnyView {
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
    let profile_for_nested = open_profile.clone();
    let hashtag_for_nested = open_hashtag.clone();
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
            {quote.get("_quote").cloned().map(|nested| embedded_post(
                nested,
                "Citation",
                profile_for_nested.clone(),
                hashtag_for_nested.clone(),
                set_lightbox_images,
                set_lightbox_index,
            ))}
            {quote.get("_preview").filter(|preview| preview["url"].as_str().map(|url| !is_actor_link(url)).unwrap_or(true)).cloned().map(|preview| view! { <LinkPreview preview=preview compact=!images.is_empty() /> })}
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
    .into_any()
}

pub(super) fn post_visibility(object: &Value) -> &'static str {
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

pub(super) fn show_meta_detail(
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
pub(super) fn load_reactions(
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

pub(super) fn cancel_reaction_hover_timer(timer: RwSignal<Option<i32>>) {
    if let Some(id) = timer.get_untracked() {
        timer.set(None);
        if let Some(window) = web_sys::window() {
            let _ = window.clear_timeout_with_handle(id);
        }
    }
}

pub(super) fn schedule_reaction_hover_hide(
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

pub(super) fn load_reaction_hover(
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

pub(super) fn reaction_hover_panel(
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
pub(super) fn PostMeta(
    object: Value,
    session: RwSignal<Option<Session>>,
    set_items: WriteSignal<Vec<Value>>,
    open_profile: Callback<String>,
    open_thread: Callback<String>,
    open_reply: Callback<(String, String, String, Option<String>, Vec<String>)>,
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
        .cloned()
        .or_else(|| {
            object
                .get("language")
                .and_then(Value::as_str)
                .map(str::to_string)
        });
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
    let open_edit = use_context::<Callback<(String, String, Option<String>)>>();
    let edit_object_id = object_id.clone();
    let edit_content = object
        .get("content")
        .and_then(Value::as_str)
        .map(html_to_edit_text)
        .unwrap_or_default();
    let edit_language = language.clone();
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
    let reply_language = language.clone();
    let mut reply_mentions: Vec<String> = Vec::new();
    if let Some(tags) = object.get("tag").and_then(Value::as_array) {
        for tag in tags {
            if tag["type"].as_str() == Some("Mention") {
                if let Some(href) = tag["href"].as_str() {
                    if !reply_mentions.iter().any(|item| item == href) {
                        reply_mentions.push(href.to_string());
                    }
                }
            }
        }
    }
    if let Some(mentions) = object.get("_mentions").and_then(Value::as_object) {
        for href in mentions.keys() {
            if !reply_mentions.iter().any(|item| item == href) {
                reply_mentions.push(href.clone());
            }
        }
    }
    let on_reply = move |_| {
        open_reply.run((
            reply_object.clone(),
            reply_author.clone(),
            reply_visibility.clone(),
            reply_language.clone(),
            reply_mentions.clone(),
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
                    if !hover_supported() {
                        return;
                    }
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
                    if !hover_supported() {
                        return;
                    }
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
                let edit_language_for_btn = edit_language.clone();
                view! {
                <button
                    class="post-action edit"
                    disabled=!can_act
                    title="Modifier"
                    aria-label="Modifier"
                    on:click=move |_| {
                        if let Some(callback) = open_edit.clone() {
                            callback.run((
                                edit_id_for_btn.clone(),
                                edit_content_for_btn.clone(),
                                edit_language_for_btn.clone(),
                            ));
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
                            <button
                                class="overlay-close"
                                title="Fermer"
                                aria-label="Fermer"
                                on:click=move |_| set_detail_open.set(false)
                            >{close_icon()}</button>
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

pub(super) fn popularity(object: &Value, loaded_replies: &HashMap<String, u64>) -> u64 {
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

pub(super) fn thread_branch(
    object: Value,
    children: &HashMap<String, Vec<Value>>,
    focus: &str,
    open_profile: Callback<String>,
    open_hashtag: Callback<String>,
    open_thread: Callback<String>,
    open_reply: Callback<(String, String, String, Option<String>, Vec<String>)>,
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
                {object.get("_preview").filter(|preview| preview["url"].as_str().map(|url| !is_actor_link(url)).unwrap_or(true)).cloned().map(|preview| view! { <LinkPreview preview=preview compact=!images.is_empty() /> })}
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

pub(super) fn thread_items_view(
    items: Vec<Value>,
    focus: &str,
    open_profile: Callback<String>,
    open_hashtag: Callback<String>,
    open_thread: Callback<String>,
    open_reply: Callback<(String, String, String, Option<String>, Vec<String>)>,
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

