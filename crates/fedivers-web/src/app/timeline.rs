use super::common::*;
use super::storage::*;
use super::helpers::*;

pub(super) const SELECTED_LIST_KEY: &str = "fedivers-selected-list";

pub(super) fn current_timeline_list() -> Option<i64> {
    TIMELINE_LIST.with(|slot| slot.borrow().and_then(|signal| signal.get_untracked()))
}

pub(super) fn persist_selected_list(list: Option<i64>) {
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

pub(super) fn read_selected_list() -> Option<i64> {
    storage()?
        .get_item(SELECTED_LIST_KEY)
        .ok()
        .flatten()
        .and_then(|value| value.parse::<i64>().ok())
}

pub(super) fn load_lists(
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
pub(super) fn sync_state(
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

pub(super) fn load_profile(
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

pub(super) fn refresh(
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

pub(super) fn load_notifications(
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

pub(super) fn load_notifications_count(session: Option<Session>, set_unread: WriteSignal<u64>) {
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

pub(super) fn scroll_to_top() {
    if let Some(window) = web_sys::window() {
        let _ = window.scroll_to_with_x_and_y(0.0, 0.0);
    }
}

