use fedivers_client::Client;
use fedivers_core::keys::IdentityKey;
use leptos::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::spawn_local;

const SESSION_KEY: &str = "fedivers.session";

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Session {
    relay: String,
    actor: String,
    key: String,
}

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

fn load_session() -> Option<Session> {
    let raw = storage()?.get_item(SESSION_KEY).ok().flatten()?;
    serde_json::from_str(&raw).ok()
}

fn save_session(session: &Session) {
    if let Some(storage) = storage() {
        let _ = storage.set_item(
            SESSION_KEY,
            &serde_json::to_string(session).unwrap_or_default(),
        );
    }
}

fn clear_session() {
    if let Some(storage) = storage() {
        let _ = storage.remove_item(SESSION_KEY);
    }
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
            let mut client =
                Client::from_stored(&session.relay, &session.actor, &session.key)?;
            client.outbox().await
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
    let session = RwSignal::new(load_session());
    let (relay, set_relay) = signal(default_relay());
    let (username, set_username) = signal(String::new());
    let (content, set_content) = signal(String::new());
    let (status, set_status) = signal(String::new());
    let (items, set_items) = signal(Vec::<Value>::new());
    let (import_actor, set_import_actor) = signal(String::new());
    let (import_key, set_import_key) = signal(String::new());

    let on_create = move |_| {
        let relay = relay.get();
        let username = slugify(&username.get());
        if username.is_empty() {
            set_status.set("Choisis un nom d’utilisateur.".to_string());
            return;
        }
        set_status.set("Création de l’identité…".to_string());
        spawn_local(async move {
            let identity = IdentityKey::generate();
            match Client::register_async(&relay, &username, identity).await {
                Ok(client) => {
                    let stored = Session {
                        relay: client.relay().to_string(),
                        actor: client.actor().to_string(),
                        key: client.identity_base64(),
                    };
                    save_session(&stored);
                    set_status.set("Compte créé. Sauvegarde ta clé !".to_string());
                    session.set(Some(stored));
                }
                Err(error) => set_status.set(format!("Erreur : {error}")),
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
        let relay = url.origin().ascii_serialization();
        let stored = Session {
            relay,
            actor,
            key,
        };
        set_status.set("Vérification…".to_string());
        spawn_local(async move {
            let result = async {
                let mut client =
                    Client::from_stored(&stored.relay, &stored.actor, &stored.key)?;
                client.outbox().await
            }
            .await;
            match result {
                Ok(items) => {
                    set_items.set(items);
                    save_session(&stored);
                    session.set(Some(stored));
                    set_status.set(String::new());
                }
                Err(error) => set_status.set(format!("Erreur : {error}")),
            }
        });
    };

    let on_post = move |_| {
        let Some(session) = session.get() else {
            return;
        };
        let text = content.get();
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        set_status.set("Publication…".to_string());
        spawn_local(async move {
            match Client::from_stored(&session.relay, &session.actor, &session.key) {
                Ok(client) => match client.post(&text).await {
                    Ok(_) => {
                        set_content.set(String::new());
                        refresh(Some(session.clone()), set_items, set_status);
                    }
                    Err(error) => set_status.set(format!("Erreur : {error}")),
                },
                Err(error) => set_status.set(format!("Erreur : {error}")),
            }
        });
    };

    let on_logout = move |_| {
        clear_session();
        session.set(None);
        set_items.set(Vec::new());
        set_status.set(String::new());
    };

    Effect::new(move |_| {
        if let Some(session) = session.get() {
            refresh(Some(session), set_items, set_status);
        }
    });

    let onboarding = view! {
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
                    "La clé privée reste dans ce navigateur. Aucune récupération
                    n’est possible : exporte-la ensuite."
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
                    <button on:click=on_import>"Importer"</button>
                </details>

                <p class="status">{move || status.get()}</p>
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
                <button on:click=on_logout>"Se déconnecter"</button>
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

            <section class="timeline">
                {move || {
                    items.get().into_iter().filter_map(|item| {
                        if item.get("type").and_then(Value::as_str) != Some("Create") {
                            return None;
                        }
                        let object = item.get("object")?;
                        let content = object.get("content").and_then(Value::as_str).unwrap_or("");
                        let published = object.get("published").and_then(Value::as_str).unwrap_or("");
                        Some(view! {
                            <article class="post">
                                <p>{content.to_string()}</p>
                                <time>{published.to_string()}</time>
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
        <div class="screen" class:hidden=move || session.get().is_some()>
            {onboarding}
        </div>
        <div class="screen" class:hidden=move || session.get().is_none()>
            {signed_in}
        </div>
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
.screen { display: block; }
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
.post p { margin: 0 0 .4rem; white-space: pre-wrap; }
.post time { color: #8b7b69; font-size: .78rem; }
"#;

#[wasm_bindgen(start)]
pub fn start() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
}
