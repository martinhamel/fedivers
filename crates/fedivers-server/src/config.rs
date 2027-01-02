use std::{env, net::SocketAddr, path::PathBuf};

use anyhow::{Context, Result};
use url::Url;

#[derive(Clone, Debug)]
pub struct Config {
    /// Domaine public de l'acteur, sans schéma (ex. `relay.test`).
    pub domain: String,
    /// Base URL complète, sans slash final (ex. `https://relay.test`).
    pub base_url: String,
    pub bind: SocketAddr,
    pub data_dir: PathBuf,
    /// Autorise les adresses privées (réseau Docker de développement).
    pub allow_private_network: bool,
    /// Autorise `http://` pour les acteurs distants (tests, jamais en prod).
    pub allow_http: bool,
    /// Accepte les certificats TLS invalides (CA locale de dev).
    pub tls_insecure: bool,
    /// CA supplémentaire à faire confiance (PEM).
    pub ca_file: Option<PathBuf>,
    pub delivery_attempts: u32,
    pub delivery_timeout_secs: u64,
    /// Rétention des files inbox/outbox, en secondes (30 jours par défaut).
    pub retention_secs: u64,
    /// Rétention des caches distants (timeline, objets, index FTS), en secondes.
    pub cache_retention_secs: u64,
    /// Durée de vie des sessions PWA, en heures (0 = pas d'expiration).
    pub session_ttl_hours: i64,
    /// Domaines d'adresses considérées comme DeltaChat/chatmail.
    pub delta_chat_domains: Vec<String>,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let domain = env_string("FEDIVERS_DOMAIN", "relay.test");
        let base_url = env_string("FEDIVERS_BASE_URL", &format!("https://{domain}"));
        let base_url = base_url.trim_end_matches('/').to_string();
        let bind = env_string("FEDIVERS_BIND", "0.0.0.0:8080")
            .parse()
            .context("FEDIVERS_BIND invalide")?;
        let data_dir = env_string("FEDIVERS_DATA_DIR", "./data").into();
        let allow_private_network = env_flag("FEDIVERS_ALLOW_PRIVATE_NETWORK");
        let allow_http = env_flag("FEDIVERS_ALLOW_HTTP");
        let tls_insecure = env_flag("FEDIVERS_TLS_INSECURE");
        let ca_file = env_var("FEDIVERS_CA_FILE").map(PathBuf::from);
        let delivery_attempts = env_parse("FEDIVERS_DELIVERY_ATTEMPTS").unwrap_or(3);
        let delivery_timeout_secs = env_parse("FEDIVERS_DELIVERY_TIMEOUT_SECS").unwrap_or(10);
        let retention_secs = env_parse("FEDIVERS_RETENTION_SECS").unwrap_or(30 * 24 * 3600);
        let cache_retention_days =
            env_parse("FEDIVERS_CACHE_RETENTION_DAYS").unwrap_or(90u64);
        let cache_retention_secs = cache_retention_days.saturating_mul(24 * 3600);
        let session_ttl_hours = env_parse("FEDIVERS_SESSION_TTL_HOURS").unwrap_or(0);
        let delta_chat_domains = env_var("FEDIVERS_DELTACHAT_DOMAINS")
            .or_else(|| env_var("MAIL_BOT_DOMAINS"))
            .unwrap_or_else(|| "e2ee.wang".to_string())
            .split(',')
            .map(|domain| domain.trim().to_lowercase())
            .filter(|domain| !domain.is_empty())
            .collect::<Vec<_>>();

        if !base_url.starts_with("http://") && !base_url.starts_with("https://") {
            anyhow::bail!("FEDIVERS_BASE_URL doit commencer par http:// ou https://");
        }

        Ok(Self {
            domain,
            base_url,
            bind,
            data_dir,
            allow_private_network,
            allow_http,
            tls_insecure,
            ca_file,
            delivery_attempts,
            delivery_timeout_secs,
            retention_secs,
            cache_retention_secs,
            session_ttl_hours,
            delta_chat_domains,
        })
    }

    /// Configuration minimale pour les tests.
    pub fn for_test(base_url: &str) -> Self {
        let url = Url::parse(base_url).expect("base_url de test invalide");
        Self {
            domain: url.host_str().unwrap_or("127.0.0.1").to_string(),
            base_url: base_url.trim_end_matches('/').to_string(),
            bind: "127.0.0.1:0".parse().unwrap(),
            data_dir: std::env::temp_dir()
                .join(format!("fedivers-test-{}", uuid::Uuid::new_v4())),
            allow_private_network: true,
            allow_http: true,
            tls_insecure: true,
            ca_file: None,
            delivery_attempts: 1,
            delivery_timeout_secs: 5,
            retention_secs: 30 * 24 * 3600,
            cache_retention_secs: 90 * 24 * 3600,
            session_ttl_hours: 0,
            delta_chat_domains: vec!["e2ee.wang".to_string()],
        }
    }
}

fn env_var(name: &str) -> Option<String> {
    env::var(name).ok()
}

fn env_string(name: &str, default: &str) -> String {
    env_var(name).unwrap_or_else(|| default.to_string())
}

fn env_parse<T: std::str::FromStr>(name: &str) -> Option<T> {
    env_var(name).and_then(|value| value.parse().ok())
}

fn env_flag(name: &str) -> bool {
    env_var(name)
        .map(|value| matches!(value.as_str(), "1" | "true" | "TRUE" | "yes" | "YES"))
        .unwrap_or(false)
}
