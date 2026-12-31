use fedivers_core::{client::Client, keys::IdentityKey};
use fedivers_server::{config::Config, routes, store::AppState};

async fn spawn_relay() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let base = format!("http://{address}");
    let state = AppState::new(Config::for_test(&base)).unwrap();
    let app = routes::router(state);
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    base
}

#[tokio::test]
async fn searches_local_actors() {
    let relay = spawn_relay().await;
    let identity = IdentityKey::generate();
    let mut client = Client::register_async(&relay, "alice", identity)
        .await
        .unwrap();

    let results = client.search("ali").await.unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["actor"], format!("{relay}/users/alice"));
    assert_eq!(results[0]["handle"], "@alice@127.0.0.1");
}

#[tokio::test]
async fn resolves_canonical_actor() {
    let relay = spawn_relay().await;
    let identity = IdentityKey::generate();
    let mut client = Client::register_async(&relay, "alice", identity)
        .await
        .unwrap();

    let actor = format!("{relay}/users/alice");
    let resolved = client.resolve(&actor).await.unwrap();
    assert_eq!(resolved, actor);
}

#[tokio::test]
async fn pairing_offer_is_claimed_once() {
    let relay = spawn_relay().await;
    let identity = IdentityKey::generate();
    let mut client = Client::register_async(&relay, "alice", identity)
        .await
        .unwrap();

    let code_id = "a".repeat(64);
    client
        .pair_offer(&code_id, "sel", "nonce", "chiffre")
        .await
        .unwrap();

    let blob = Client::pair_fetch(&relay, &code_id).await.unwrap();
    assert_eq!(blob["salt"], "sel");
    assert_eq!(blob["nonce"], "nonce");
    assert_eq!(blob["ciphertext"], "chiffre");
    assert!(Client::pair_fetch(&relay, &code_id).await.is_err());
}

#[tokio::test]
async fn register_post_and_read_outbox() {
    let relay = spawn_relay().await;
    let identity = IdentityKey::generate();
    let mut client = Client::register_async(&relay, "alice", identity)
        .await
        .unwrap();
    assert_eq!(client.actor(), format!("{relay}/users/alice"));

    let result = client.post("Bonjour depuis le client").await.unwrap();
    assert_eq!(result["delivered"], 0);

    let outbox = client.outbox().await.unwrap();
    assert_eq!(outbox.len(), 1);
    assert_eq!(outbox[0]["type"], "Create");
    assert!(outbox[0]["object"]["content"]
        .as_str()
        .unwrap()
        .contains("Bonjour depuis le client"));
}

#[tokio::test]
async fn follow_builds_signed_activity() {
    let relay = spawn_relay().await;
    let identity = IdentityKey::generate();
    let client = Client::register_async(&relay, "alice", identity)
        .await
        .unwrap();
    let result = client
        .follow("https://mastodon.example/users/bob")
        .await
        .unwrap();
    // Aucun abonné : la livraison ne peut pas aboutir, mais l'activité
    // est acceptée et stockée dans l'outbox.
    assert!(result["id"].as_str().is_some());
}
