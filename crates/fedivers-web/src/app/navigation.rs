use super::common::*;
use super::helpers::*;

pub(super) fn thread_query() -> Option<String> {
    let search = web_sys::window()?.location().search().ok()?;
    url::form_urlencoded::parse(search.trim_start_matches('?').as_bytes())
        .find(|(key, _)| key == "thread")
        .map(|(_, value)| value.into_owned())
}

pub(super) fn thread_href(id: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("thread", id)
        .finish();
    format!("?{query}")
}

pub(super) fn thread_server_href(id: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("id", id)
        .finish();
    format!("{}/discussion?{query}", default_relay().trim_end_matches('/'))
}

pub(super) fn push_thread_url(id: &str) {
    let href = thread_href(id);
    if let Some(window) = web_sys::window() {
        if let Ok(history) = window.history() {
            let _ = history.push_state_with_url(&JsValue::NULL, "", Some(&href));
        }
    }
}

pub(super) fn replace_app_url() {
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

pub(super) fn close_thread(set_open: WriteSignal<bool>, set_pushed: WriteSignal<bool>, pushed: bool) {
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

pub(super) fn profile_query() -> Option<String> {
    let search = web_sys::window()?.location().search().ok()?;
    url::form_urlencoded::parse(search.trim_start_matches('?').as_bytes())
        .find(|(key, _)| key == "profile")
        .map(|(_, value)| value.into_owned())
}

pub(super) fn push_profile_url(actor: &str) {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("profile", actor)
        .finish();
    if let Some(window) = web_sys::window() {
        if let Ok(history) = window.history() {
            let _ = history.push_state_with_url(&JsValue::NULL, "", Some(&format!("?{query}")));
        }
    }
}

pub(super) fn close_profile(set_open: WriteSignal<bool>, set_pushed: WriteSignal<bool>, pushed: bool) {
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
pub(super) fn open_profile(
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

pub(super) fn is_actor_link(href: &str) -> bool {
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
        || (segments.len() == 3
            && matches!(segments[0], "ap" | "activitypub")
            && matches!(segments[1], "users" | "actors" | "accounts" | "profile"))
        || (segments.len() == 1
            && (segments[0].starts_with('@') || segments[0].starts_with('~')))
}

pub(super) fn first_url(text: &str) -> Option<String> {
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

pub(super) fn hashtag_href(tag: &str) -> String {
    let raw = tag.trim_start_matches('#');
    let encoded: String = url::form_urlencoded::byte_serialize(raw.as_bytes()).collect();
    format!("{}/tags/{encoded}", default_relay().trim_end_matches('/'))
}

pub(super) fn is_local_hashtag_href(href: &str) -> bool {
    href.starts_with(&format!("{}/tags/", default_relay().trim_end_matches('/')))
}

pub(super) fn hashtag_query() -> Option<String> {
    let search = web_sys::window()?.location().search().ok()?;
    url::form_urlencoded::parse(search.trim_start_matches('?').as_bytes())
        .find(|(key, _)| key == "hashtag")
        .map(|(_, value)| value.into_owned())
}

pub(super) fn html_to_edit_text(html: &str) -> String {
    let prepared = html
        .replace("</p>", "\n\n")
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n");
    html_to_text(&prepared).trim().to_string()
}

pub(super) fn hashtag_from_link(href: &str) -> Option<String> {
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

pub(super) fn link_from_event(event: &web_sys::MouseEvent) -> Option<String> {
    let target = event.target()?;
    let element = target.dyn_into::<web_sys::Element>().ok()?;
    let anchor = element.closest("a").ok().flatten()?;
    anchor.get_attribute("href")
}

pub(super) async fn sleep_ms(ms: i32) {
    let promise = js_sys::Promise::new(&mut |resolve, _reject| {
        if let Some(window) = web_sys::window() {
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
        }
    });
    let _ = JsFuture::from(promise).await;
}

