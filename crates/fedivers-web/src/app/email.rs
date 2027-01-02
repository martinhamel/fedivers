use super::common::*;
use super::storage::*;
use super::navigation::*;
use super::helpers::*;
use super::timeline::*;

pub(super) fn close_confirmation_window() {
    if let Some(window) = web_sys::window() {
        let _ = window.close();
        // Certains navigateurs refusent window.close() sur un onglet ouvert par
        // un lien ; ce second essai suffit souvent à fermer la fenêtre.
        let _ = js_sys::eval("window.open('', '_self'); window.close();");
    }
}

pub(super) fn email_confirm_query() -> Option<(String, String)> {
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

pub(super) async fn apply_email_confirmation(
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

pub(super) fn email_confirmation_key(token: &str) -> String {
    format!("fedivers-email-confirmed-{token}")
}

pub(super) fn publish_email_confirmation(token: &str, value: &Value) {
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
pub(super) async fn confirm_and_apply_email(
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
pub(super) fn start_email_confirmation_poll(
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

