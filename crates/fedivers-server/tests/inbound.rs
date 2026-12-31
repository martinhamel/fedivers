use axum::{
    body::{Body, Bytes},
    extract::State,
    http::{HeaderMap, Request, StatusCode},
    response::Json,
    routing::{get, post},
    Router,
};
use fedivers_server::{
    config::Config,
    httpsig,
    keys::{self, IdentityKey},
    routes,
    store::AppState,
};
use rsa::RsaPrivateKey;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tower::ServiceExt;
use url::Url;

const BASE: &str = "http://127.0.0.1:8080";
const ACTOR: &str = "http://127.0.0.1:8080/users/alice";

#[derive(Clone)]
struct RemoteState {
    actor: Value,
    tx: mpsc::Sender<(HeaderMap, Bytes)>,
}

async fn remote_actor(State(state): State<RemoteState>) -> Json<Value> {
    Json(state.actor.clone())
}

async fn remote_inbox(
    State(state): State<RemoteState>,
    headers: HeaderMap,
    body: Bytes,
) -> StatusCode {
    let _ = state.tx.send((headers, body)).await;
    StatusCode::ACCEPTED
}

async fn start_remote(
    private: &RsaPrivateKey,
) -> (String, mpsc::Receiver<(HeaderMap, Bytes)>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let base = format!("http://{address}");
    let (tx, rx) = mpsc::channel(4);

    let actor = json!({
        "id": format!("{base}/users/bob"),
        "type": "Person",
        "preferredUsername": "bob",
        "inbox": format!("{base}/inbox"),
        "endpoints": { "sharedInbox": format!("{base}/inbox") },
        "publicKey": {
            "id": format!("{base}/users/bob#main-key"),
            "owner": format!("{base}/users/bob"),
            "publicKeyPem": keys::transport_public_pem(private).unwrap(),
        },
    });

    let state = RemoteState { actor, tx };
    let app = Router::new()
        .route("/users/bob", get(remote_actor))
        .route("/inbox", post(remote_inbox))
        .with_state(state);
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    (base, rx)
}

#[tokio::test]
async fn accepts_follow_and_sends_accept() {
    let bob_key = keys::generate_transport_key().unwrap();
    let (remote_base, mut rx) = start_remote(&bob_key).await;
    let bob_actor = format!("{remote_base}/users/bob");

    let state = AppState::new(Config::for_test(BASE)).unwrap();
    let alice_key = IdentityKey::generate();
    state
        .register("alice", alice_key.verifying(), vec![])
        .await
        .unwrap();
    let app = routes::router(state.clone());

    let follow = json!({
        "@context": ["https://www.w3.org/ns/activitystreams"],
        "id": format!("{remote_base}/activities/1"),
        "type": "Follow",
        "actor": &bob_actor,
        "object": ACTOR,
        "to": [ACTOR],
    });
    let body = serde_json::to_vec(&follow).unwrap();

    let inbox = Url::parse(&format!("{ACTOR}/inbox")).unwrap();
    let headers = httpsig::sign_request(
        &bob_key,
        &format!("{bob_actor}#main-key"),
        "POST",
        &inbox,
        &body,
        &httpsig::http_date_now(),
    )
    .unwrap();

    let request = Request::builder()
        .method("POST")
        .uri("/users/alice/inbox")
        .body(Body::from(body.clone()))
        .unwrap();
    let mut request = request;
    *request.headers_mut() = headers.clone();

    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);

    let (accept_headers, accept_body) =
        tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
            .await
            .expect("Accept non reçu")
            .expect("mock fermé");
    let accept: Value = serde_json::from_slice(&accept_body).unwrap();
    assert_eq!(accept["type"], "Accept");
    assert_eq!(accept["actor"], ACTOR);
    assert_eq!(accept["object"]["type"], "Follow");
    assert!(accept_headers.get("signature").is_some());

    let alice = state.actor_by_name("alice").await.unwrap();
    assert!(alice.lock().await.followers.contains_key(&bob_actor));

    // Le même corps signé rejoué doit être refusé.
    let mut replay = Request::builder()
        .method("POST")
        .uri("/users/alice/inbox")
        .body(Body::from(body))
        .unwrap();
    *replay.headers_mut() = headers;
    let response = app.oneshot(replay).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn rejects_bad_http_signature() {
    let bob_key = keys::generate_transport_key().unwrap();
    let (remote_base, _rx) = start_remote(&bob_key).await;
    let bob_actor = format!("{remote_base}/users/bob");

    let state = AppState::new(Config::for_test(BASE)).unwrap();
    let alice_key = IdentityKey::generate();
    state
        .register("alice", alice_key.verifying(), vec![])
        .await
        .unwrap();
    let app = routes::router(state);

    let follow = json!({
        "@context": ["https://www.w3.org/ns/activitystreams"],
        "id": format!("{remote_base}/activities/2"),
        "type": "Follow",
        "actor": &bob_actor,
        "object": ACTOR,
    });
    let body = serde_json::to_vec(&follow).unwrap();

    let inbox = Url::parse(&format!("{ACTOR}/inbox")).unwrap();
    let mut headers = httpsig::sign_request(
        &bob_key,
        &format!("{bob_actor}#main-key"),
        "POST",
        &inbox,
        &body,
        &httpsig::http_date_now(),
    )
    .unwrap();
    headers.insert("date", "Thu, 01 Jan 1970 00:00:00 GMT".parse().unwrap());

    let mut request = Request::builder()
        .method("POST")
        .uri("/users/alice/inbox")
        .body(Body::from(body))
        .unwrap();
    *request.headers_mut() = headers;

    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn rejects_tampered_body() {
    let bob_key = keys::generate_transport_key().unwrap();
    let (remote_base, _rx) = start_remote(&bob_key).await;
    let bob_actor = format!("{remote_base}/users/bob");

    let state = AppState::new(Config::for_test(BASE)).unwrap();
    let alice_key = IdentityKey::generate();
    state
        .register("alice", alice_key.verifying(), vec![])
        .await
        .unwrap();
    let app = routes::router(state);

    let follow = json!({
        "@context": ["https://www.w3.org/ns/activitystreams"],
        "id": format!("{remote_base}/activities/3"),
        "type": "Follow",
        "actor": &bob_actor,
        "object": ACTOR,
    });
    let signed_body = serde_json::to_vec(&follow).unwrap();
    let tampered_body = serde_json::to_vec(&json!({
        "@context": ["https://www.w3.org/ns/activitystreams"],
        "id": format!("{remote_base}/activities/4"),
        "type": "Follow",
        "actor": &bob_actor,
        "object": ACTOR,
    }))
    .unwrap();

    let inbox = Url::parse(&format!("{ACTOR}/inbox")).unwrap();
    let headers = httpsig::sign_request(
        &bob_key,
        &format!("{bob_actor}#main-key"),
        "POST",
        &inbox,
        &signed_body,
        &httpsig::http_date_now(),
    )
    .unwrap();

    let mut request = Request::builder()
        .method("POST")
        .uri("/users/alice/inbox")
        .body(Body::from(tampered_body))
        .unwrap();
    *request.headers_mut() = headers;

    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}
