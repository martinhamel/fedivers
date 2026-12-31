use std::sync::Arc;

use fedivers_server::{config::Config, keys::IdentityKey, proof, routes, store::AppState};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use url::Url;

async fn spawn_relay() -> (String, Arc<AppState>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let base = format!("http://{address}");
    let state = AppState::new(Config::for_test(&base)).unwrap();
    let app = routes::router(state.clone());
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (base, state)
}

fn origin(actor: &str) -> String {
    Url::parse(actor).unwrap().origin().ascii_serialization()
}

fn signed_follow(actor: &str, target: &str, key: &IdentityKey) -> Value {
    let mut follow = json!({
        "@context": [
            "https://www.w3.org/ns/activitystreams",
            "https://w3id.org/security/data-integrity/v2"
        ],
        "id": format!("{}/activities/{}", origin(actor), ulid::Ulid::new()),
        "type": "Follow",
        "actor": actor,
        "object": target,
        "to": [target],
    });
    proof::sign_document(&mut follow, key, &format!("{actor}#identity")).unwrap();
    follow
}

fn signed_note(actor: &str, key: &IdentityKey, content: &str) -> Value {
    let base = origin(actor);
    let identity = format!("{actor}#identity");
    let published = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let context = json!([
        "https://www.w3.org/ns/activitystreams",
        "https://w3id.org/security/data-integrity/v2"
    ]);

    let mut note = json!({
        "@context": context,
        "id": format!("{base}/objects/{}", ulid::Ulid::new()),
        "type": "Note",
        "attributedTo": actor,
        "content": content,
        "published": &published,
        "to": ["https://www.w3.org/ns/activitystreams#Public"],
        "cc": [format!("{actor}/followers")],
    });
    proof::sign_document(&mut note, key, &identity).unwrap();

    let mut create = json!({
        "@context": context,
        "id": format!("{base}/activities/{}", ulid::Ulid::new()),
        "type": "Create",
        "actor": actor,
        "published": &published,
        "to": ["https://www.w3.org/ns/activitystreams#Public"],
        "cc": [format!("{actor}/followers")],
        "object": note,
    });
    proof::sign_document(&mut create, key, &identity).unwrap();
    create
}

async fn post_activity(base: &str, activity: &Value) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("{base}/api/outbox"))
        .header("content-type", "application/activity+json")
        .body(activity.to_string())
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn two_relays_follow_and_public_post() {
    let (base_a, state_a) = spawn_relay().await;
    let (base_b, state_b) = spawn_relay().await;

    let alice_key = IdentityKey::generate();
    let bob_key = IdentityKey::generate();
    state_a
        .register("alice", alice_key.verifying(), vec![])
        .await
        .unwrap();
    state_b
        .register("bob", bob_key.verifying(), vec![])
        .await
        .unwrap();

    let alice = format!("{base_a}/users/alice");
    let bob = format!("{base_b}/users/bob");

    // Alice suit Bob : A résout l'acteur sur B, signe le Follow, B vérifie la
    // signature HTTP et renvoie un Accept.
    let response = post_activity(&base_a, &signed_follow(&alice, &bob, &alice_key)).await;
    assert!(
        response.status().is_success(),
        "Follow refusé : {}",
        response.text().await.unwrap()
    );

    let bob_actor = state_b.actor_by_name("bob").await.unwrap();
    let alice_actor = state_a.actor_by_name("alice").await.unwrap();

    // La livraison du Follow est asynchrone : attendre l'Accept côté Alice.
    let mut accepted = false;
    for _ in 0..60 {
        let inbox = alice_actor.lock().await.inbox.clone();
        if inbox.iter().any(|record| record.activity["type"] == "Accept") {
            accepted = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(accepted, "Alice n'a pas reçu l'Accept");
    assert!(bob_actor.lock().await.followers.contains_key(&alice));
    assert!(alice_actor.lock().await.following.contains(&bob));

    // Bob publie publiquement : B livre à l'inbox partagée de A, qui doit
    // retrouver Alice via la relation de suivi.
    let response = post_activity(&base_b, &signed_note(&bob, &bob_key, "Bonjour Alice")).await;
    let status = response.status();
    let text = response.text().await.unwrap();
    assert!(status.is_success(), "publication refusée : {text}");
    let _result: Value = serde_json::from_str(&text).unwrap();

    let mut received = false;
    for _ in 0..60 {
        let inbox = alice_actor.lock().await.inbox.clone();
        if inbox.iter().any(|record| {
            record.activity["type"] == "Create"
                && record.activity["object"]["content"] == "Bonjour Alice"
        }) {
            received = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(received, "Alice n'a pas reçu le post public");
}
