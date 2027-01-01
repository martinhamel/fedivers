use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use ed25519_dalek::VerifyingKey;
use rsa::RsaPrivateKey;
use serde_json::{json, Value};
use tokio::sync::{Mutex, RwLock};

use crate::{config::Config, db::Db, keys};

#[derive(Debug, Clone)]
pub struct Follower {
    pub actor_id: String,
    pub inbox: String,
    pub shared_inbox: Option<String>,
    pub follow_id: Option<String>,
}

impl Follower {
    pub fn preferred_inbox(&self) -> &str {
        self.shared_inbox.as_deref().unwrap_or(&self.inbox)
    }
}

#[derive(Debug, Clone)]
pub struct ActivityRecord {
    pub id: String,
    pub at: DateTime<Utc>,
    pub activity: Value,
}

pub struct Actor {
    pub username: String,
    pub id: String,
    pub identity: VerifyingKey,
    pub signing: Option<keys::IdentityKey>,
    pub transport: Arc<RsaPrivateKey>,
    pub public_pem: String,
    pub also_known_as: Vec<String>,
    pub moved_to: Option<String>,
    pub display_name: Option<String>,
    pub summary: Option<String>,
    pub avatar_url: Option<String>,
    pub header_url: Option<String>,
    pub published: DateTime<Utc>,
    pub followers: BTreeMap<String, Follower>,
    pub following: BTreeSet<String>,
    pub outbox: Vec<ActivityRecord>,
    pub inbox: Vec<ActivityRecord>,
}

impl Actor {
    pub fn key_id(&self) -> String {
        format!("{}#main-key", self.id)
    }

    pub fn identity_key_id(&self) -> String {
        format!("{}#identity", self.id)
    }

    pub fn to_actor_json(&self, base_url: &str) -> Value {
        let name = self.display_name.as_deref().unwrap_or(&self.username);
        let summary = self.summary.as_deref().unwrap_or("Compte fedivers");
        json!({
            "@context": [
                "https://www.w3.org/ns/activitystreams",
                "https://w3id.org/security/v1",
                "https://www.w3.org/ns/cid/v1"
            ],
            "id": self.id,
            "type": "Person",
            "preferredUsername": self.username,
            "name": name,
            "summary": summary,
            "icon": self.avatar_url.as_ref().map(|url| json!({
                "type": "Image",
                "url": url,
            })),
            "image": self.header_url.as_ref().map(|url| json!({
                "type": "Image",
                "url": url,
            })),
            "url": self.id,
            "inbox": format!("{}/inbox", self.id),
            "outbox": format!("{}/outbox", self.id),
            "followers": format!("{}/followers", self.id),
            "following": format!("{}/following", self.id),
            "manuallyApprovesFollowers": false,
            "discoverable": true,
            "published": self.published.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            "publicKey": {
                "id": self.key_id(),
                "owner": self.id,
                "publicKeyPem": self.public_pem,
            },
            "assertionMethod": [{
                "id": self.identity_key_id(),
                "type": "Multikey",
                "controller": self.id,
                "publicKeyMultibase": keys::ed25519_multibase(&self.identity),
            }],
            "alsoKnownAs": self.also_known_as,
            "movedTo": self.moved_to,
            "endpoints": {
                "sharedInbox": format!("{base_url}/inbox"),
            },
        })
    }
}

#[derive(Debug, Clone)]
pub struct PublicKey {
    pub id: String,
    pub key: rsa::RsaPublicKey,
}

#[derive(Debug, Clone)]
pub struct RemoteActor {
    pub id: String,
    pub inbox: String,
    pub shared_inbox: Option<String>,
    pub public_key: Option<PublicKey>,
    pub ed25519_keys: HashMap<String, VerifyingKey>,
    pub also_known_as: Vec<String>,
    pub username: Option<String>,
    pub name: Option<String>,
    pub icon: Option<String>,
    pub summary: Option<String>,
    pub header: Option<String>,
    pub outbox: Option<String>,
    pub followers: Option<String>,
    pub following: Option<String>,
}

impl RemoteActor {
    pub fn preferred_inbox(&self) -> &str {
        self.shared_inbox.as_deref().unwrap_or(&self.inbox)
    }

    pub fn ed25519_key(&self, id: &str) -> Option<VerifyingKey> {
        self.ed25519_keys.get(id).copied()
    }
}

#[derive(Debug, Clone)]
pub struct CachedRemote {
    pub at: Instant,
    pub actor: RemoteActor,
}

#[derive(Debug, Clone)]
pub struct Pairing {
    pub at: Instant,
    pub salt: String,
    pub nonce: String,
    pub ciphertext: String,
}

#[derive(Debug, Clone)]
pub struct CachedPreview {
    pub at: Instant,
    pub value: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct ThreadProgress {
    pub items: Vec<Value>,
    pub complete: bool,
    pub error: Option<String>,
    pub started: Instant,
}

pub struct CachedTimeline {
    pub at: Instant,
    pub items: Vec<Value>,
}

#[derive(Debug, Clone)]
pub struct Session {
    pub actor_id: String,
    pub expires: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct Challenge {
    pub actor_id: String,
    pub nonce: String,
    pub expires: DateTime<Utc>,
}

pub struct AppState {
    pub config: Config,
    pub http: reqwest::Client,
    pub db: Arc<Db>,
    pub actors: RwLock<HashMap<String, Arc<Mutex<Actor>>>>,
    pub remotes: RwLock<HashMap<String, CachedRemote>>,
    pub timelines: RwLock<HashMap<String, CachedTimeline>>,
    pub timeline_views: RwLock<HashMap<String, HashMap<String, (Value, Value)>>>,
    pub timeline_offsets: RwLock<HashMap<String, usize>>,
    pub timeline_refreshing: RwLock<HashSet<String>>,
    pub announce_retries: RwLock<HashMap<String, Instant>>,
    pub thread_progress: RwLock<HashMap<String, Arc<RwLock<ThreadProgress>>>>,
    pub pairings: RwLock<HashMap<String, Pairing>>,
    pub previews: RwLock<HashMap<String, CachedPreview>>,
    pub sessions: RwLock<HashMap<String, Session>>,
    pub challenges: RwLock<HashMap<String, Challenge>>,
    pub replays: RwLock<HashMap<String, Instant>>,
}

impl AppState {
    pub fn new(config: Config) -> Result<Arc<Self>> {
        std::fs::create_dir_all(&config.data_dir)
            .with_context(|| format!("création de {}", config.data_dir.display()))?;

        let mut builder = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::limited(3))
            .user_agent(concat!("fedivers/", env!("CARGO_PKG_VERSION")));

        if let Some(ca_file) = &config.ca_file {
            let pem = std::fs::read(ca_file)
                .with_context(|| format!("lecture de la CA {}", ca_file.display()))?;
            builder = builder.add_root_certificate(reqwest::Certificate::from_pem(&pem)?);
        }
        if config.tls_insecure {
            builder = builder.danger_accept_invalid_certs(true);
        }

        let http = builder.build().context("client HTTP")?;

        let db = Arc::new(Db::open(&config.data_dir.join("relay.db"))?);
        let mut loaded = db.load_actors()?;
        for actor in &mut loaded {
            if actor.signing.is_some() {
                continue;
            }
            // Migration : récupère la clé privée historique du compte si elle a
            // été déposée dans le volume, sinon le serveur en génère une.
            let key_path = config
                .data_dir
                .join(format!("{}.identity.key", actor.username));
            let imported = std::fs::read_to_string(&key_path)
                .ok()
                .and_then(|text| keys::IdentityKey::from_base64(text.trim()).ok())
                .filter(|key| key.verifying() == actor.identity);
            let key = match imported {
                Some(key) => key,
                None => {
                    let key = keys::IdentityKey::generate();
                    actor.identity = key.verifying();
                    key
                }
            };
            actor.signing = Some(key);
            if let Err(error) = db.upsert_actor(actor) {
                tracing::warn!(user = %actor.username, %error, "migration de la clé de signature impossible");
            }
        }
        let actors: HashMap<_, _> = loaded
            .into_iter()
            .map(|actor| (actor.username.clone(), Arc::new(Mutex::new(actor))))
            .collect();
        if config.session_ttl_hours <= 0 {
            if let Err(error) = db.make_sessions_non_expiring() {
                tracing::warn!(%error, "extension des sessions existantes impossible");
            }
        }
        let now = Utc::now();
        let sessions: HashMap<_, _> = db
            .load_sessions()?
            .into_iter()
            .filter(|(_, _, expires)| *expires > now)
            .map(|(token, actor_id, expires)| {
                (
                    token,
                    Session {
                        actor_id,
                        expires,
                    },
                )
            })
            .collect();

        Ok(Arc::new(Self {
            config,
            http,
            db,
            actors: RwLock::new(actors),
            remotes: RwLock::new(HashMap::new()),
            timelines: RwLock::new(HashMap::new()),
            timeline_views: RwLock::new(HashMap::new()),
            timeline_offsets: RwLock::new(HashMap::new()),
            timeline_refreshing: RwLock::new(HashSet::new()),
            announce_retries: RwLock::new(HashMap::new()),
            thread_progress: RwLock::new(HashMap::new()),
            pairings: RwLock::new(HashMap::new()),
            previews: RwLock::new(HashMap::new()),
            sessions: RwLock::new(sessions),
            challenges: RwLock::new(HashMap::new()),
            replays: RwLock::new(HashMap::new()),
        }))
    }

    pub async fn register(
        &self,
        username: &str,
        identity: VerifyingKey,
        also_known_as: Vec<String>,
    ) -> Result<Arc<Mutex<Actor>>> {
        self.register_with_identity(username, identity, None, also_known_as)
            .await
    }

    pub async fn register_with_key(
        &self,
        username: &str,
        signing: keys::IdentityKey,
        also_known_as: Vec<String>,
    ) -> Result<Arc<Mutex<Actor>>> {
        let identity = signing.verifying();
        self.register_with_identity(username, identity, Some(signing), also_known_as)
            .await
    }

    async fn register_with_identity(
        &self,
        username: &str,
        identity: VerifyingKey,
        signing: Option<keys::IdentityKey>,
        also_known_as: Vec<String>,
    ) -> Result<Arc<Mutex<Actor>>> {
        validate_username(username)?;

        let mut actors = self.actors.write().await;
        if actors.contains_key(username) {
            bail!("le nom d'utilisateur « {username} » est déjà pris");
        }

        // La clé de transport RSA est persistée pour rester stable entre les
        // redémarrages : Mastodon met les clés d'acteurs en cache.
        let key_path = self
            .config
            .data_dir
            .join(format!("{username}.transport.pem"));
        let transport = if key_path.exists() {
            let pem = std::fs::read_to_string(&key_path)
                .with_context(|| format!("lecture de {}", key_path.display()))?;
            keys::transport_from_private_pem(&pem)?
        } else {
            let transport = keys::generate_transport_key()?;
            let pem = keys::transport_private_pem(&transport)?;
            std::fs::write(&key_path, pem)
                .with_context(|| format!("écriture de {}", key_path.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut permissions = std::fs::metadata(&key_path)?.permissions();
                permissions.set_mode(0o600);
                std::fs::set_permissions(&key_path, permissions)?;
            }
            transport
        };
        let public_pem = keys::transport_public_pem(&transport)?;
        let actor_id = format!("{}/users/{}", self.config.base_url, username);

        let actor = Actor {
            username: username.to_string(),
            id: actor_id,
            identity,
            signing,
            transport: Arc::new(transport),
            public_pem,
            also_known_as,
            moved_to: None,
            display_name: None,
            summary: None,
            avatar_url: None,
            header_url: None,
            published: Utc::now(),
            followers: BTreeMap::new(),
            following: BTreeSet::new(),
            outbox: Vec::new(),
            inbox: Vec::new(),
        };

        self.db
            .upsert_actor(&actor)
            .context("persistance de l'acteur")?;

        let handle = Arc::new(Mutex::new(actor));
        actors.insert(username.to_string(), handle.clone());
        Ok(handle)
    }

    pub async fn actor_by_name(&self, username: &str) -> Option<Arc<Mutex<Actor>>> {
        self.actors.read().await.get(username).cloned()
    }

    pub async fn actor_by_id(&self, id: &str) -> Option<Arc<Mutex<Actor>>> {
        let candidates: Vec<_> = self.actors.read().await.values().cloned().collect();
        for candidate in candidates {
            if candidate.lock().await.id == id {
                return Some(candidate);
            }
        }
        None
    }

    pub async fn all_actors(&self) -> Vec<Arc<Mutex<Actor>>> {
        self.actors.read().await.values().cloned().collect()
    }

    pub async fn session_actor(&self, token: &str) -> Option<Arc<Mutex<Actor>>> {
        let actor_id = {
            let sessions = self.sessions.read().await;
            sessions
                .get(token)
                .filter(|session| session.expires > Utc::now())
                .map(|session| session.actor_id.clone())?
        };
        self.actor_by_id(&actor_id).await
    }

    /// Purge les données expirées. Appelée périodiquement par le binaire.
    pub async fn prune(&self) {
        let now = Utc::now();
        self.sessions.write().await.retain(|_, s| s.expires > now);
        if let Err(error) = self.db.prune_sessions(now) {
            tracing::warn!(error = %error, "purge des sessions SQLite impossible");
        }
        if let Err(error) = self
            .db
            .prune_thread_cache(now - chrono::Duration::days(7))
        {
            tracing::warn!(error = %error, "purge du cache des fils impossible");
        }
        self.challenges.write().await.retain(|_, c| c.expires > now);
        self.replays
            .write()
            .await
            .retain(|_, at| at.elapsed() < Duration::from_secs(600));
        self.remotes
            .write()
            .await
            .retain(|_, cached| cached.at.elapsed() < Duration::from_secs(3600));
        self.pairings
            .write()
            .await
            .retain(|_, pairing| pairing.at.elapsed() < Duration::from_secs(600));
        self.previews
            .write()
            .await
            .retain(|_, preview| preview.at.elapsed() < Duration::from_secs(3600));
        self.thread_progress
            .write()
            .await
            .retain(|_, progress| {
                progress
                    .try_read()
                    .map(|value| value.started.elapsed() < Duration::from_secs(180))
                    .unwrap_or(true)
            });

        let cutoff = now - chrono::Duration::seconds(self.config.retention_secs as i64);
        if let Err(error) = self.db.prune(cutoff) {
            tracing::warn!(error = %error, "purge SQLite impossible");
        }
        let cache_cutoff =
            now - chrono::Duration::seconds(self.config.cache_retention_secs as i64);
        let local_prefix = format!("{}/", self.config.base_url);
        match self.db.prune_caches(cache_cutoff, &local_prefix) {
            Ok(removed) if removed > 0 => {
                tracing::info!(removed, "caches distants purgés");
            }
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(error = %error, "purge des caches SQLite impossible");
            }
        }
        let stamp_path = self.config.data_dir.join(".vacuum");
        let vacuum_due = std::fs::metadata(&stamp_path)
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .map(|elapsed| elapsed >= Duration::from_secs(7 * 24 * 3600))
            .unwrap_or(true);
        if vacuum_due {
            if let Err(error) = self.db.vacuum() {
                tracing::warn!(error = %error, "VACUUM SQLite impossible");
            } else {
                let _ = std::fs::write(&stamp_path, b"ok");
            }
        }
        for actor in self.all_actors().await {
            let mut actor = actor.lock().await;
            actor.inbox.retain(|record| record.at > cutoff);
            actor.outbox.retain(|record| record.at > cutoff);
        }
    }
}

pub fn validate_username(username: &str) -> Result<()> {
    if username.is_empty() || username.len() > 30 {
        bail!("nom d'utilisateur : 1 à 30 caractères");
    }
    if !username
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        bail!("nom d'utilisateur : minuscules, chiffres et _ uniquement");
    }
    if matches!(
        username,
        "inbox" | "outbox" | "followers" | "following" | "api" | "objects" | "activities"
    ) {
        bail!("nom d'utilisateur réservé");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::IdentityKey;

    #[tokio::test]
    async fn register_and_lookup() {
        let state = AppState::new(Config::for_test("http://127.0.0.1:8080")).unwrap();
        let key = IdentityKey::generate();
        let actor = state
            .register("alice", key.verifying(), vec![])
            .await
            .unwrap();

        let id = actor.lock().await.id.clone();
        assert_eq!(id, "http://127.0.0.1:8080/users/alice");
        assert!(state.actor_by_name("alice").await.is_some());
        assert!(state.actor_by_id(&id).await.is_some());
        assert!(state.actor_by_name("bob").await.is_none());
    }

    #[tokio::test]
    async fn restart_loads_actor_follower_and_activity() {
        let config = Config::for_test("http://127.0.0.1:8080");
        let state = AppState::new(config.clone()).unwrap();
        let key = IdentityKey::generate();
        let actor = state
            .register("alice", key.verifying(), vec![])
            .await
            .unwrap();
        let (id, public_pem) = {
            let actor = actor.lock().await;
            (actor.id.clone(), actor.public_pem.clone())
        };

        let follower = Follower {
            actor_id: "https://remote.example/users/bob".to_string(),
            inbox: "https://remote.example/inbox".to_string(),
            shared_inbox: None,
            follow_id: Some("https://remote.example/activities/1".to_string()),
        };
        state.db.upsert_follower(&id, &follower).unwrap();
        state
            .db
            .insert_activity(
                &id,
                "out",
                &ActivityRecord {
                    id: "https://relay.example/activities/1".to_string(),
                    at: Utc::now(),
                    activity: json!({"type": "Create"}),
                },
            )
            .unwrap();
        drop(state);

        let state = AppState::new(config).unwrap();
        let actor = state.actor_by_name("alice").await.unwrap();
        let actor = actor.lock().await;
        assert_eq!(actor.id, id);
        assert_eq!(actor.public_pem, public_pem);
        assert!(actor
            .followers
            .contains_key("https://remote.example/users/bob"));
        assert_eq!(actor.outbox.len(), 1);
    }

    #[tokio::test]
    async fn rejects_duplicate_and_invalid_names() {
        let state = AppState::new(Config::for_test("http://127.0.0.1:8080")).unwrap();
        let key = IdentityKey::generate();
        state
            .register("alice", key.verifying(), vec![])
            .await
            .unwrap();
        assert!(state
            .register("alice", key.verifying(), vec![])
            .await
            .is_err());
        assert!(state
            .register("Alice", key.verifying(), vec![])
            .await
            .is_err());
        assert!(state
            .register("inbox", key.verifying(), vec![])
            .await
            .is_err());
    }
}
