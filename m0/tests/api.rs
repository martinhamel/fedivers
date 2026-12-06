use std::sync::Arc;

use axum::{
    body::{Body, Bytes},
    extract::State,
    http::{HeaderMap, Request, StatusCode},
    routing::post,
    Router,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use fedivers_m0::{
    config::Config,
    httpsig,
    keys::{self, IdentityKey},
    proof, routes,
    store::{AppState, Follower},
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tower::ServiceExt;

const BASE: &str = "http://127.0.0.1:8080";
const ACTOR: &str = "http://127.0.0.1:8080/users/alice";

fn state() -> Arc<AppState> {
    AppState::new(Config::for_test(BASE)).unwrap()
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

fn signed_note(actor: &str, key: &IdentityKey, content: &str) -> Value {
    let identity = format!("{actor}#identity");
    let published = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);

    let mut note = json!({
        "@context": [
            "https://www.w3.org/ns/activitystreams",
            "https://w3id.org/security/data-integrity/v2"
        ],
        "id": format!("{BASE}/objects/{}", ulid::Ulid::new()),
        "type": "Note",
        "attributedTo": actor,
        "content": content,
        "published": &published,
        "to": ["https://www.w3.org/ns/activitystreams#Public"],
        "cc": [format!("{actor}/followers")],
    });
    proof::sign_document(&mut note, key, &identity).unwrap();

    let mut create = json!({
        "@context": [
            "https://www.w3.org/ns/activitystreams",
            "https://w3id.org/security/data-integrity/v2"
        ],
        "id": format!("{BASE}/activities/{}", ulid::Ulid::new()),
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

#[tokio::test]
async fn webfinger_and_actor_document() {
    let state = state();
    let key = IdentityKey::generate();
    state
        .register("alice", key.verifying(), vec![])
        .await
        .unwrap();
    let app = routes::router(state);

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/.well-known/webfinger?resource=acct:alice@127.0.0.1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let value = body_json(response).await;
    assert_eq!(value["subject"], "acct:alice@127.0.0.1");
    assert_eq!(value["links"][0]["href"], ACTOR);

    let response = app
        .oneshot(
            Request::builder()
                .uri("/users/alice")
                .header("accept", "application/activity+json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap(),
        "application/activity+json"
    );
    let value = body_json(response).await;
    assert_eq!(value["id"], ACTOR);
    assert_eq!(
        value["assertionMethod"][0]["publicKeyMultibase"],
        key.multibase()
    );
    assert!(value["publicKey"]["publicKeyPem"]
        .as_str()
        .unwrap()
        .contains("BEGIN PUBLIC KEY"));
}

#[tokio::test]
async fn register_publish_and_read_inbox() {
    let state = state();
    let app = routes::router(state.clone());
    let key = IdentityKey::generate();

    let mut request = json!({
        "username": "alice",
        "publicKeyMultibase": key.multibase(),
        "alsoKnownAs": [],
    });
    proof::sign_document(&mut request, &key, &format!("{ACTOR}#identity")).unwrap();

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/accounts")
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_vec(&request).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);

    let create = signed_note(ACTOR, &key, "Bonjour");
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/outbox")
                .header("content-type", "application/activity+json")
                .body(Body::from(serde_json::to_vec(&create).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let value = body_json(response).await;
    assert_eq!(value["delivered"], 0);

    let object_id = create["object"]["id"].as_str().unwrap();
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(object_id.replace(BASE, ""))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["content"], "Bonjour");

    // Authentification challenge → session → lecture de l'outbox.
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/challenge")
                .header("content-type", "application/json")
                .body(Body::from(json!({ "actor": ACTOR }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let challenge = body_json(response).await;
    let nonce = challenge["nonce"].as_str().unwrap();

    let message = format!("fedivers-auth:{ACTOR}:{nonce}");
    let signature = STANDARD.encode(key.sign(message.as_bytes()).to_bytes());
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/session")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "actor": ACTOR, "nonce": nonce, "signature": signature }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let session = body_json(response).await;
    let token = session["token"].as_str().unwrap();

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/outbox")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let feed = body_json(response).await;
    assert_eq!(feed["items"].as_array().unwrap().len(), 1);
    assert_eq!(feed["items"][0]["type"], "Create");

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/timeline")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let timeline = body_json(response).await;
    assert_eq!(timeline["items"].as_array().unwrap().len(), 1);
    assert_eq!(timeline["items"][0]["type"], "Create");
    assert_eq!(timeline["items"][0]["object"]["content"], "Bonjour");

    let response = app
        .oneshot(
            Request::builder()
                .uri("/api/timeline")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn rejects_unsigned_activity() {
    let state = state();
    let key = IdentityKey::generate();
    state
        .register("alice", key.verifying(), vec![])
        .await
        .unwrap();
    let app = routes::router(state);

    let activity = json!({
        "@context": [
            "https://www.w3.org/ns/activitystreams",
            "https://w3id.org/security/data-integrity/v2"
        ],
        "id": format!("{BASE}/activities/{}", ulid::Ulid::new()),
        "type": "Create",
        "actor": ACTOR,
        "object": {
            "id": format!("{BASE}/objects/{}", ulid::Ulid::new()),
            "type": "Note",
            "attributedTo": ACTOR,
            "content": "non signé",
        },
    });

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/outbox")
                .header("content-type", "application/activity+json")
                .body(Body::from(activity.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

async fn mock_inbox(
    State(tx): State<mpsc::Sender<(HeaderMap, Bytes)>>,
    headers: HeaderMap,
    body: Bytes,
) -> StatusCode {
    let _ = tx.send((headers, body)).await;
    StatusCode::ACCEPTED
}

#[tokio::test]
async fn delivers_signed_activity_to_follower_inbox() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (tx, mut rx) = mpsc::channel(4);
    let mock = Router::new()
        .route("/inbox", post(mock_inbox))
        .with_state(tx);
    tokio::spawn(async move {
        axum::serve(listener, mock).await.unwrap();
    });

    let state = state();
    let key = IdentityKey::generate();
    let alice = state
        .register("alice", key.verifying(), vec![])
        .await
        .unwrap();
    let public_pem = alice.lock().await.public_pem.clone();
    alice.lock().await.followers.insert(
        format!("http://{address}/users/bob"),
        Follower {
            actor_id: format!("http://{address}/users/bob"),
            inbox: format!("http://{address}/inbox"),
            shared_inbox: None,
            follow_id: None,
        },
    );

    let app = routes::router(state);
    let create = signed_note(ACTOR, &key, "livraison");
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/outbox")
                .header("content-type", "application/activity+json")
                .body(Body::from(create.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["delivered"], 1);

    let (headers, body) = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
        .await
        .expect("la livraison a expiré")
        .expect("inbox mock fermée");

    let delivered: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(delivered["type"], "Create");
    assert_eq!(delivered["object"]["content"], "livraison");

    let digest = headers.get("digest").unwrap().to_str().unwrap();
    assert_eq!(digest, httpsig::digest_header(&body));
    assert!(headers.get("signature").is_some());

    let public = keys::transport_from_public_pem(&public_pem).unwrap();
    let parsed =
        httpsig::parse_signature_header(headers.get("signature").unwrap().to_str().unwrap())
            .unwrap();
    httpsig::verify_request(&public, "POST", "/inbox", &headers, &parsed).unwrap();
}
