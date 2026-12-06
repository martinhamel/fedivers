use anyhow::Result;
use fedivers_client::Client;
use fedivers_core::keys::IdentityKey;
use fedivers_crypto;
use leptos::prelude::*;
use rexie::{ObjectStore, Rexie, TransactionMode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::spawn_local;

const DB_NAME: &str = "fedivers";
const STORE: &str = "vault";
const RECORD: &str = "session";
const LEGACY_KEY: &str = "fedivers.session";

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Session {
    relay: String,
    actor: String,
    key: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Vault {
    actor: String,
    relay: String,
    salt: String,
    nonce: String,
    ciphertext: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Loading,
    Setup,
    Locked,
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

async fn vault_load() -> Result<Option<Vault>> {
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
        Some(value) => Ok(Some(serde_wasm_bindgen::from_value(value)?)),
        None => Ok(None),
    }
}

async fn vault_save(vault: &Vault) -> Result<()> {
    let db = open_db().await?;
    let tx = db
        .transaction(&[STORE], TransactionMode::ReadWrite)
        .map_err(db_error)?;
    let store = tx.store(STORE).map_err(db_error)?;
    let value = serde_wasm_bindgen::to_value(vault)?;
    store
        .put(&value, Some(&JsValue::from_str(RECORD)))
        .await
        .map_err(db_error)?;
    tx.done().await.map_err(db_error)?;
    Ok(())
}

async fn vault_delete() -> Result<()> {
    let db = open_db().await?;
    let tx = db
        .transaction(&[STORE], TransactionMode::ReadWrite)
        .map_err(db_error)?;
    let store = tx.store(STORE).map_err(db_error)?;
    store
        .delete(JsValue::from_str(RECORD))
        .await
        .map_err(db_error)?;
    tx.done().await.map_err(db_error)?;
    Ok(())
}

fn seal_session(password: &str, session: &Session) -> Result<Vault> {
    let plaintext = serde_json::to_vec(session)?;
    let sealed = fedivers_crypto::seal(password, &plaintext)?;
    Ok(Vault {
        actor: session.actor.clone(),
        relay: session.relay.clone(),
        salt: sealed.salt,
        nonce: sealed.nonce,
        ciphertext: sealed.ciphertext,
    })
}

fn open_session(password: &str, vault: &Vault) -> Result<Session> {
    let plaintext = fedivers_crypto::open(password, &vault.salt, &vault.nonce, &vault.ciphertext)?;
    Ok(serde_json::from_slice(&*plaintext)?)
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
    let vault = RwSignal::new(None::<Vault>);
    let session = RwSignal::new(None::<Session>);

    let (relay, set_relay) = signal(default_relay());
    let (username, set_username) = signal(String::new());
    let (passphrase, set_passphrase) = signal(String::new());
    let (unlock_passphrase, set_unlock_passphrase) = signal(String::new());
    let (content, set_content) = signal(String::new());
    let (status, set_status) = signal(String::new());
    let (items, set_items) = signal(Vec::<Value>::new());
    let (import_actor, set_import_actor) = signal(String::new());
    let (follow_target, set_follow_target) = signal(String::new());
    let (import_key, set_import_key) = signal(String::new());

    Effect::new(move |_| {
        spawn_local(async move {
            if let Some(storage) = storage() {
                if storage.get_item(LEGACY_KEY).ok().flatten().is_some() {
                    let _ = storage.remove_item(LEGACY_KEY);
                    set_status.set(
                        "Ancienne session locale supprimée. Importe ta clé avec une phrase secrète."
                            .to_string(),
                    );
                }
            }
            match vault_load().await {
                Ok(Some(found)) => {
                    vault.set(Some(found));
                    screen.set(Screen::Locked);
                }
                Ok(None) => screen.set(Screen::Setup),
                Err(error) => {
                    set_status.set(format!("Coffre local indisponible : {error}"));
                    screen.set(Screen::Setup);
                }
            }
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
        let password = passphrase.get();
        if username.is_empty() {
            set_status.set("Choisis un nom d’utilisateur.".to_string());
            return;
        }
        if password.len() < 8 {
            set_status.set("Phrase secrète : 8 caractères minimum.".to_string());
            return;
        }
        set_status.set("Création et chiffrement…".to_string());
        spawn_local(async move {
            let identity = IdentityKey::generate();
            match Client::register_async(&relay, &username, identity).await {
                Ok(client) => {
                    let stored = Session {
                        relay: client.relay().to_string(),
                        actor: client.actor().to_string(),
                        key: client.identity_base64(),
                    };
                    match seal_session(&password, &stored) {
                        Ok(found) => {
                            if let Err(error) = vault_save(&found).await {
                                set_status.set(format!("Coffre non enregistré : {error}"));
                            } else {
                                vault.set(Some(found));
                                set_status.set(String::new());
                            }
                            session.set(Some(stored));
                            screen.set(Screen::Unlocked);
                        }
                        Err(error) => set_status.set(format!("Chiffrement : {error}")),
                    }
                }
                Err(error) => set_status.set(format!("Erreur : {error}")),
            }
        });
    };

    let on_import = move |_| {
        let actor = import_actor.get().trim().to_string();
        let key = import_key.get().trim().to_string();
        let password = passphrase.get();
        if actor.is_empty() || key.is_empty() {
            set_status.set("Acteur et clé sont requis.".to_string());
            return;
        }
        if password.len() < 8 {
            set_status.set("Phrase secrète : 8 caractères minimum.".to_string());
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
                Ok(items) => match seal_session(&password, &stored) {
                    Ok(found) => {
                        if let Err(error) = vault_save(&found).await {
                            set_status.set(format!("Coffre non enregistré : {error}"));
                        } else {
                            vault.set(Some(found));
                            set_status.set(String::new());
                        }
                        set_items.set(items);
                        session.set(Some(stored));
                        screen.set(Screen::Unlocked);
                    }
                    Err(error) => set_status.set(format!("Chiffrement : {error}")),
                },
                Err(error) => set_status.set(format!("Erreur : {error}")),
            }
        });
    };

    let on_unlock = move |_| {
        let Some(found) = vault.get() else {
            return;
        };
        let password = unlock_passphrase.get();
        set_status.set("Déverrouillage…".to_string());
        spawn_local(async move {
            match open_session(&password, &found) {
                Ok(stored) => {
                    set_unlock_passphrase.set(String::new());
                    set_status.set(String::new());
                    session.set(Some(stored));
                    screen.set(Screen::Unlocked);
                }
                Err(error) => set_status.set(format!("{error}")),
            }
        });
    };

    let on_lock = move |_| {
        session.set(None);
        set_items.set(Vec::new());
        set_status.set(String::new());
        screen.set(if vault.get().is_some() {
            Screen::Locked
        } else {
            Screen::Setup
        });
    };

    let on_delete = move |_| {
        let confirmed = web_sys::window()
            .and_then(|window| {
                window
                    .confirm_with_message(
                        "Supprimer le coffre local ? La clé sera perdue sans sauvegarde.",
                    )
                    .ok()
            })
            .unwrap_or(false);
        if !confirmed {
            return;
        }
        spawn_local(async move {
            let _ = vault_delete().await;
            vault.set(None);
            session.set(None);
            set_items.set(Vec::new());
            set_status.set("Coffre supprimé.".to_string());
            screen.set(Screen::Setup);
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
                Ok(client) => match client.follow(&target).await {
                    Ok(_) => {
                        set_follow_target.set(String::new());
                        set_status.set(
                            "Demande envoyée. La timeline inclura ses posts après acceptation."
                                .to_string(),
                        );
                        refresh(Some(stored), set_items, set_status);
                    }
                    Err(error) => set_status.set(format!("Erreur : {error}")),
                },
                Err(error) => set_status.set(format!("Erreur : {error}")),
            }
        });
    };

    let loading = view! {
        <main class="app">
            <section class="card">
                <p class="muted">"Chargement du coffre…"</p>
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
                    "La clé privée est chiffrée dans ce navigateur par ta phrase
                    secrète. Aucune récupération n’est possible : note-la."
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
                <label>"Phrase secrète (8 caractères minimum)" <input
                    type="password"
                    prop:value=move || passphrase.get()
                    on:input=move |ev| set_passphrase.set(event_target_value(&ev))
                /></label>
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
                    <p class="hint">"La phrase secrète ci-dessus chiffrera cette clé."</p>
                    <button on:click=on_import>"Importer"</button>
                </details>

                <p class="status">{move || status.get()}</p>
            </section>
        </main>
    }
    .into_any();

    let locked = view! {
        <main class="app">
            <header class="top">
                <div>
                    <strong>"fedivers"</strong>
                    <span class="muted">{move || vault.get().map(|v| v.actor).unwrap_or_default()}</span>
                </div>
            </header>
            <section class="card">
                <h1>"Coffre verrouillé"</h1>
                <p class="muted">"La clé est chiffrée localement. Entre ta phrase secrète."</p>
                <label>"Phrase secrète" <input
                    type="password"
                    prop:value=move || unlock_passphrase.get()
                    on:input=move |ev| set_unlock_passphrase.set(event_target_value(&ev))
                /></label>
                <button class="primary" on:click=on_unlock>"Déverrouiller"</button>
                <p class="status">{move || status.get()}</p>
                <button on:click=on_delete>"Supprimer le coffre"</button>
            </section>
        </main>
    }
    .into_any();

    let signed_in = view! {
        <main class="app">
            <header class="top">
                <div>
                    <strong>"fedivers"</strong>
                    <span class="muted">{move || session.get().map(|s| s.actor).unwrap_or_default()}</span>
                </div>
                <button on:click=on_lock>"Verrouiller"</button>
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
                    placeholder="https://mastodon.social/users/…"
                    prop:value=move || follow_target.get()
                    on:input=move |ev| set_follow_target.set(event_target_value(&ev))
                /></label>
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
                        let handle = author.rsplit('/').next().unwrap_or(author).to_string();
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
        </main>
    }
    .into_any();

    view! {
        <style>{CSS}</style>
        <div class="screen" class:hidden=move || screen.get() != Screen::Loading>{loading}</div>
        <div class="screen" class:hidden=move || screen.get() != Screen::Setup>{setup}</div>
        <div class="screen" class:hidden=move || screen.get() != Screen::Locked>{locked}</div>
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
.top { display: flex; align-items: center; justify-content: space-between; gap: 1rem; margin-bottom: 1.2rem; }
.top strong { font-size: 1.35rem; letter-spacing: -.02em; }
.muted { color: #7a6a58; font-size: .92rem; margin-left: .5rem; }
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
button:hover { filter: brightness(.97); }
details { margin-top: 1rem; color: #5d4e3e; }
summary { cursor: pointer; }
.hint { color: #7a6a58; font-size: .85rem; margin: -.3rem 0 .8rem; }
.status { min-height: 1.2rem; color: #8a4b1f; font-size: .9rem; }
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
