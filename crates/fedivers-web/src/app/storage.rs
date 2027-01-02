use super::common::*;
use super::helpers::*;

pub(super) fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

pub(super) fn db_error(error: rexie::Error) -> anyhow::Error {
    anyhow::anyhow!("IndexedDB : {error:?}")
}

pub(super) async fn open_db() -> Result<Rexie> {
    Rexie::builder(DB_NAME)
        .version(1)
        .add_object_store(ObjectStore::new(STORE))
        .build()
        .await
        .map_err(db_error)
}

pub(super) async fn session_load() -> Result<Option<Session>> {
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

pub(super) async fn identities_load() -> Result<Vec<Session>> {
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

pub(super) async fn identities_save(list: &[Session]) -> Result<()> {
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

pub(super) async fn remember_identity(session: &Session) -> Result<()> {
    let mut list = identities_load().await.unwrap_or_default();
    if let Some(existing) = list.iter_mut().find(|item| item.actor == session.actor) {
        *existing = session.clone();
    } else {
        list.push(session.clone());
    }
    identities_save(&list).await
}

pub(super) async fn session_save(session: &Session) -> Result<()> {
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

pub(super) async fn session_delete(_actor: Option<&str>) -> Result<()> {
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

pub(super) fn download_key(actor: &str, key: &str) {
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

pub(super) fn copy_icons() -> impl IntoView {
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

pub(super) async fn copy_with_clipboard(code: &str) -> bool {
    let Some(window) = web_sys::window() else {
        return false;
    };
    let clipboard = window.navigator().clipboard();
    JsFuture::from(clipboard.write_text(code)).await.is_ok()
}

pub(super) fn copy_text(text: String, set_status: WriteSignal<String>) {
    spawn_local(async move {
        let copied = copy_with_clipboard(&text).await;
        set_status.set(if copied {
            "Copié".to_string()
        } else {
            "Copie impossible".to_string()
        });
    });
}

