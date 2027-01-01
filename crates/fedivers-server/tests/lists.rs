use std::sync::Arc;

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use fedivers_server::{
    config::Config,
    keys::IdentityKey,
    proof, routes,
    store::AppState,
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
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

async fn request(
    app: &axum::Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    let body = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            Body::from(serde_json::to_vec(&value).unwrap())
        }
        None => Body::empty(),
    };
    let response = app.clone().oneshot(builder.body(body).unwrap()).await.unwrap();
    let status = response.status();
    let value = body_json(response).await;
    (status, value)
}

async fn login(app: &axum::Router, key: &IdentityKey) -> String {
    let (_, challenge) = request(
        app,
        "POST",
        "/api/auth/challenge",
        None,
        Some(json!({ "actor": ACTOR })),
    )
    .await;
    let nonce = challenge["nonce"].as_str().unwrap();
    let message = format!("fedivers-auth:{ACTOR}:{nonce}");
    let signature = STANDARD.encode(key.sign(message.as_bytes()).to_bytes());
    let (status, session) = request(
        app,
        "POST",
        "/api/auth/session",
        None,
        Some(json!({ "actor": ACTOR, "nonce": nonce, "signature": signature })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    session["token"].as_str().unwrap().to_string()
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
async fn lists_crud_and_filtered_timeline() {
    let state = state();
    let app = routes::router(state.clone());
    let key = IdentityKey::generate();
    let mut account = json!({
        "username": "alice",
        "publicKeyMultibase": key.multibase(),
        "alsoKnownAs": [],
    });
    proof::sign_document(&mut account, &key, &format!("{ACTOR}#identity")).unwrap();
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/accounts")
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_vec(&account).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);

    let token = login(&app, &key).await;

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

    let (status, created) = request(
        &app,
        "POST",
        "/api/lists",
        Some(&token),
        Some(json!({ "name": "Vélos" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let list_id = created["id"].as_i64().unwrap();

    let (status, _) = request(
        &app,
        "POST",
        &format!("/api/lists/{list_id}/accounts/add"),
        Some(&token),
        Some(json!({ "actor": ACTOR })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _) = request(
        &app,
        "POST",
        &format!("/api/lists/{list_id}/rename"),
        Some(&token),
        Some(json!({ "name": "Québec" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, lists) = request(&app, "GET", "/api/lists", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    let lists = lists["lists"].as_array().unwrap();
    assert_eq!(lists.len(), 1);
    assert_eq!(lists[0]["name"], "Québec");
    assert_eq!(lists[0]["count"], 1);
    assert_eq!(lists[0]["accounts"][0]["actor"], ACTOR);

    let (status, timeline) = request(
        &app,
        "GET",
        &format!("/api/timeline?list={list_id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let items = timeline["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["object"]["content"], "Bonjour");

    let (status, empty) = request(
        &app,
        "POST",
        "/api/lists",
        Some(&token),
        Some(json!({ "name": "Vide" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let empty_id = empty["id"].as_i64().unwrap();
    let (status, timeline) = request(
        &app,
        "GET",
        &format!("/api/timeline?list={empty_id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(timeline["items"].as_array().unwrap().is_empty());

    let (status, _) = request(
        &app,
        "POST",
        &format!("/api/lists/{empty_id}/delete"),
        Some(&token),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, lists) = request(&app, "GET", "/api/lists", Some(&token), None).await;
    assert_eq!(lists["lists"].as_array().unwrap().len(), 1);
    // Le chemin de refresh manuel répond sans lancer de réseau pour une liste locale.
    let (status, refreshed) = request(
        &app,
        "POST",
        "/api/timeline/refresh",
        Some(&token),
        Some(json!({ "list_id": list_id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(refreshed["queued"], 1);
}
