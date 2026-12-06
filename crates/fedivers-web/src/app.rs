use anyhow::{anyhow, Result};
use fedivers_client::Client;
use fedivers_core::keys::IdentityKey;
use leptos::prelude::*;
use rexie::{ObjectStore, Rexie, TransactionMode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use wasm_bindgen::{prelude::*, JsCast};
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

#[component]
fn App() -> impl IntoView {
    let screen = RwSignal::new(Screen::Loading);
    let session = RwSignal::new(None::<Session>);

    let (relay, set_relay) = signal(default_relay());
    let (username, set_username) = signal(String::new());
    let (content, set_content) = signal(String::new());
    let (status, set_status) = signal(String::new());
    let (items, set_items) = signal(Vec::<Value>::new());
    let (import_actor, set_import_actor) = signal(String::new());
    let (follow_target, set_follow_target) = signal(String::new());
    let (import_key, set_import_key) = signal(String::new());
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
        if let Some(stored) = session.get() {
            refresh(Some(stored), set_items, set_status);
        }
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

    let on_post = move |_| {
        let Some(stored) = session.get() else {
            return;
        };
        let text = content.get();
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        set_status.set("Publication…".to_string());
        spawn_local(async move {
            match Client::from_stored(&stored.relay, &stored.actor, &stored.key) {
                Ok(client) => match client.post(&text).await {
                    Ok(_) => {
                        set_content.set(String::new());
                        refresh(Some(stored), set_items, set_status);
                    }
                    Err(error) => set_status.set(format!("Erreur : {error}")),
                },
                Err(error) => set_status.set(format!("Erreur : {error}")),
            }
        });
    };

    let on_follow = move |_| {
        let Some(stored) = session.get() else {
            return;
        };
        let target = follow_target.get().trim().to_string();
        if target.is_empty() {
            set_status.set("Indique l’acteur à suivre (https://…/users/…).".to_string());
            return;
        }
        set_status.set("Envoi de la demande…".to_string());
        spawn_local(async move {
            match Client::from_stored(&stored.relay, &stored.actor, &stored.key) {
                Ok(mut client) => match client.resolve(&target).await {
                    Ok(canonical) => match client.follow(&canonical).await {
                        Ok(_) => {
                            set_follow_target.set(String::new());
                            set_status.set(format!(
                                "Demande envoyée à {}. La timeline inclura ses posts après acceptation.",
                                actor_address(&canonical)
                            ));
                            refresh(Some(stored), set_items, set_status);
                        }
                        Err(error) => set_status.set(format!("Erreur : {error}")),
                    },
                    Err(error) => set_status.set(format!("Erreur : {error}")),
                },
                Err(error) => set_status.set(format!("Erreur : {error}")),
            }
        });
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

            <section class="card">
                <label>"Nouveau message" <textarea
                    rows="3"
                    placeholder="Quoi de neuf ?"
                    prop:value=move || content.get()
                    on:input=move |ev| set_content.set(event_target_value(&ev))
                ></textarea></label>
                <button class="primary" on:click=on_post>"Publier"</button>
                <p class="status">{move || status.get()}</p>
            </section>

            <section class="card">
                <label>"Suivre un acteur" <input
                    placeholder="@MartinNHamel@mastodon.social"
                    prop:value=move || follow_target.get()
                    on:input=move |ev| set_follow_target.set(event_target_value(&ev))
                /></label>
                <p class="hint">"Handle @utilisateur@instance, URL profil ou URL d’acteur."</p>
                <button on:click=on_follow>"Suivre"</button>
            </section>

            <section class="timeline">
                {move || {
                    items.get().into_iter().filter_map(|item| {
                        if item.get("type").and_then(Value::as_str) != Some("Create") {
                            return None;
                        }
                        let object = item.get("object")?;
                        let raw = object.get("content").and_then(Value::as_str).unwrap_or("");
                        let content = html_to_text(raw);
                        let author = object
                            .get("attributedTo")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let handle = actor_handle(author);
                        let url = object
                            .get("url")
                            .and_then(Value::as_str)
                            .unwrap_or(author)
                            .to_string();
                        let published = object.get("published").and_then(Value::as_str).unwrap_or("");
                        Some(view! {
                            <article class="post">
                                <header class="post-head">
                                    <a class="author" href=url target="_blank" rel="noreferrer">
                                        {format!("@{handle}")}
                                    </a>
                                    <time>{published.to_string()}</time>
                                </header>
                                <p>{content}</p>
                            </article>
                        })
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
:root { color-scheme: light dark; }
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
details { margin-top: 1rem; color: #5d4e3e; }
summary { cursor: pointer; }
.hint { color: #7a6a58; font-size: .85rem; margin: -.3rem 0 .8rem; }
.status { min-height: 1.2rem; color: #8a4b1f; font-size: .9rem; }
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
.post-head { display: flex; align-items: baseline; justify-content: space-between; gap: .6rem; margin-bottom: .35rem; }
.author { color: #8a4b1f; font-weight: 600; text-decoration: none; overflow-wrap: anywhere; }
.author:hover { text-decoration: underline; }
.post p { margin: 0; white-space: pre-wrap; overflow-wrap: anywhere; }
.post time { color: #8b7b69; font-size: .78rem; white-space: nowrap; }
"#;

#[wasm_bindgen(start)]
pub fn start() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
}
