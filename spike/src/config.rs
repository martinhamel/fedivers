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
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let domain = env::var("SPIKE_DOMAIN").unwrap_or_else(|_| "relay.test".to_string());
        let base_url = env::var("SPIKE_BASE_URL").unwrap_or_else(|_| format!("https://{domain}"));
        let base_url = base_url.trim_end_matches('/').to_string();
        let bind = env::var("SPIKE_BIND")
            .unwrap_or_else(|_| "0.0.0.0:8080".to_string())
            .parse()
            .context("SPIKE_BIND invalide")?;
        let data_dir = env::var("SPIKE_DATA_DIR")
            .unwrap_or_else(|_| "./data".to_string())
            .into();
        let allow_private_network = env_flag("SPIKE_ALLOW_PRIVATE_NETWORK");
        let allow_http = env_flag("SPIKE_ALLOW_HTTP");
        let tls_insecure = env_flag("SPIKE_TLS_INSECURE");
        let ca_file = env::var("SPIKE_CA_FILE").ok().map(PathBuf::from);
        let delivery_attempts = env::var("SPIKE_DELIVERY_ATTEMPTS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(3);
        let delivery_timeout_secs = env::var("SPIKE_DELIVERY_TIMEOUT_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(10);
        let retention_secs = env::var("SPIKE_RETENTION_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(30 * 24 * 3600);

        if !base_url.starts_with("http://") && !base_url.starts_with("https://") {
            anyhow::bail!("SPIKE_BASE_URL doit commencer par http:// ou https://");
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
        })
    }

    /// Configuration minimale pour les tests.
    pub fn for_test(base_url: &str) -> Self {
        let url = Url::parse(base_url).expect("base_url de test invalide");
        Self {
            domain: url.host_str().unwrap_or("127.0.0.1").to_string(),
            base_url: base_url.trim_end_matches('/').to_string(),
            bind: "127.0.0.1:0".parse().unwrap(),
            data_dir: std::env::temp_dir().join("fedivers-spike-test"),
            allow_private_network: true,
            allow_http: true,
            tls_insecure: true,
            ca_file: None,
            delivery_attempts: 1,
            delivery_timeout_secs: 5,
            retention_secs: 30 * 24 * 3600,
        }
    }
}

fn env_flag(name: &str) -> bool {
    match env::var(name) {
        Ok(v) => matches!(v.as_str(), "1" | "true" | "TRUE" | "yes" | "YES"),
        Err(_) => false,
    }
}
