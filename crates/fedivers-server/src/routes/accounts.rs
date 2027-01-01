use super::*;

// ---------------------------------------------------------------------------
// Comptes et authentification client
// ---------------------------------------------------------------------------

pub(crate) async fn register(State(state): State<Arc<AppState>>, body: Bytes) -> ApiResult<Response> {
    let request: Value = serde_json::from_slice(&body)?;

    let username = request["username"]
        .as_str()
        .ok_or_else(|| AppError::bad("username manquant"))?
        .to_string();
    let also_known_as: Vec<String> = request["alsoKnownAs"]
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    crate::store::validate_username(&username).map_err(|error| AppError::bad(error.to_string()))?;
    let register_error = |error: anyhow::Error| {
        let message = error.to_string();
        if message.contains("déjà pris") {
            AppError::conflict(message)
        } else {
            AppError::internal(error)
        }
    };

    // Compte classique : le serveur génère et conserve la clé de signature.
    if request.get("publicKeyMultibase").is_none() {
        let signing = keys::IdentityKey::generate();
        let actor = state
            .register_with_key(&username, signing, also_known_as)
            .await
            .map_err(register_error)?;
        let actor_json = actor.lock().await.to_actor_json(&state.config.base_url);
        let actor_id = actor_json["id"].as_str().unwrap_or("").to_string();
        let (token, expires) = create_session(&state, &actor_id).await;
        return Ok((
            StatusCode::CREATED,
            Json(json!({
                "actor": actor_json,
                "token": token,
                "expiresAt": expires.to_rfc3339_opts(SecondsFormat::Secs, true),
            })),
        )
            .into_response());
    }

    // Ancien mode : clé fournie et preuve signée par le client.
    let multibase = request["publicKeyMultibase"]
        .as_str()
        .ok_or_else(|| AppError::bad("publicKeyMultibase manquant"))?;
    let identity = keys::parse_ed25519_multibase(multibase)?;
    let actor_id = format!("{}/users/{username}", state.config.base_url);
    let key_id = format!("{actor_id}#identity");
    let verified =
        proof::verify_document(&request, |method| (method == key_id).then_some(identity))
            .map_err(|error| AppError::bad(format!("preuve invalide : {error}")))?;
    if verified.proof_purpose != "assertionMethod" {
        return Err(AppError::bad("proofPurpose inattendu"));
    }

    let actor = state
        .register(&username, identity, also_known_as)
        .await
        .map_err(register_error)?;
    let json = actor.lock().await.to_actor_json(&state.config.base_url);
    Ok((StatusCode::CREATED, ap_json(json)).into_response())
}

#[derive(Deserialize)]
pub(crate) struct ChallengeRequest {
    pub(crate) actor: String,
}

pub(crate) async fn auth_challenge(
    State(state): State<Arc<AppState>>,
    Json(request): Json<ChallengeRequest>,
) -> ApiResult<Json<Value>> {
    let actor = state
        .actor_by_id(&request.actor)
        .await
        .ok_or_else(|| AppError::not_found("acteur"))?;
    let actor_id = actor.lock().await.id.clone();

    let nonce = uuid::Uuid::new_v4().to_string();
    let expires = Utc::now() + chrono::Duration::minutes(5);
    state.challenges.write().await.insert(
        nonce.clone(),
        crate::store::Challenge {
            actor_id,
            nonce: nonce.clone(),
            expires,
        },
    );

    Ok(Json(json!({
        "nonce": nonce,
        "expiresAt": expires.to_rfc3339_opts(SecondsFormat::Secs, true),
    })))
}

#[derive(Deserialize)]
pub(crate) struct SessionRequest {
    pub(crate) actor: String,
    pub(crate) nonce: String,
    pub(crate) signature: String,
}

pub(crate) async fn auth_session(
    State(state): State<Arc<AppState>>,
    Json(request): Json<SessionRequest>,
) -> ApiResult<Json<Value>> {
    let actor = state
        .actor_by_id(&request.actor)
        .await
        .ok_or_else(|| AppError::not_found("acteur"))?;

    let challenge = state
        .challenges
        .read()
        .await
        .get(&request.nonce)
        .cloned()
        .ok_or_else(|| AppError::unauthorized("challenge absent"))?;
    if challenge.actor_id != request.actor
        || challenge.nonce != request.nonce
        || challenge.expires <= Utc::now()
    {
        return Err(AppError::unauthorized("challenge invalide ou expiré"));
    }
    state.challenges.write().await.remove(&request.nonce);

    let signature_bytes = base64_decode(&request.signature)?;
    let signature: [u8; 64] = signature_bytes
        .try_into()
        .map_err(|_| AppError::bad("signature : 64 octets attendus"))?;
    let signature = Signature::from_bytes(&signature);

    let message = format!("fedivers-auth:{}:{}", request.actor, request.nonce);
    actor
        .lock()
        .await
        .identity
        .verify_strict(message.as_bytes(), &signature)
        .map_err(|_| AppError::unauthorized("signature invalide"))?;

    let token = uuid::Uuid::new_v4().to_string();
    let expires = if state.config.session_ttl_hours <= 0 {
        DateTime::parse_from_rfc3339("9999-12-31T23:59:59Z")
            .expect("date de session lointaine valide")
            .with_timezone(&Utc)
    } else {
        Utc::now() + chrono::Duration::hours(state.config.session_ttl_hours)
    };
    if let Err(error) = state.db.upsert_session(&token, &request.actor, expires) {
        tracing::warn!(%error, "persistance de la session impossible");
    }
    state.sessions.write().await.insert(
        token.clone(),
        Session {
            actor_id: request.actor,
            expires,
        },
    );

    Ok(Json(json!({
        "token": token,
        "expiresAt": expires.to_rfc3339_opts(SecondsFormat::Secs, true),
    })))
}

pub(crate) fn base64_decode(value: &str) -> ApiResult<Vec<u8>> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    STANDARD
        .decode(value)
        .map_err(|_| AppError::bad("base64 invalide"))
}

// ---------------------------------------------------------------------------
// API client
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(crate) struct FeedQuery {
    pub(crate) since: Option<String>,
    pub(crate) limit: Option<usize>,
}

pub(crate) fn normalize_email(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let raw = if trimmed.contains("i.delta.chat") {
        let url = url::Url::parse(trimmed).ok()?;
        let fragment = url.fragment()?;
        url::form_urlencoded::parse(fragment.as_bytes())
            .find(|(key, _)| key == "a")
            .map(|(_, value)| value.into_owned())?
    } else {
        trimmed
            .strip_prefix("mailto:")
            .unwrap_or(trimmed)
            .to_string()
    };
    let email = raw.trim().to_lowercase();
    let mut parts = email.split('@');
    let local = parts.next()?;
    let domain = parts.next()?;
    if parts.next().is_some()
        || local.is_empty()
        || domain.is_empty()
        || !domain.contains('.')
        || email.chars().any(char::is_whitespace)
        || email.len() > 254
    {
        return None;
    }
    Some(email)
}

pub(crate) async fn create_session(state: &Arc<AppState>, actor_id: &str) -> (String, DateTime<Utc>) {
    let token = uuid::Uuid::new_v4().to_string();
    let expires = Utc::now() + chrono::Duration::hours(24);
    if let Err(error) = state.db.upsert_session(&token, actor_id, expires) {
        tracing::warn!(%error, "persistance de la session impossible");
    }
    state.sessions.write().await.insert(
        token.clone(),
        Session {
            actor_id: actor_id.to_string(),
            expires,
        },
    );
    (token, expires)
}

#[derive(Deserialize)]
pub(crate) struct EmailRequest {
    pub(crate) address: String,
}

pub(crate) async fn email_login_request(
    State(state): State<Arc<AppState>>,
    Json(request): Json<EmailRequest>,
) -> ApiResult<Json<Value>> {
    let email = normalize_email(&request.address)
        .ok_or_else(|| AppError::bad("adresse DeltaChat ou courriel invalide"))?;
    let actor_id = state
        .db
        .actors_for_email(&email)
        .map_err(AppError::internal)?
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("aucun compte lié à cette adresse"))?;
    let token = uuid::Uuid::new_v4().simple().to_string();
    let code = format!("{:06}", uuid::Uuid::new_v4().as_u128() % 1_000_000);
    let browser_token = uuid::Uuid::new_v4().simple().to_string();
    let expires = Utc::now() + chrono::Duration::minutes(15);
    let expires_at = expires.to_rfc3339_opts(SecondsFormat::Secs, true);
    state
        .db
        .insert_email_login(
            &token,
            &email,
            Some(&actor_id),
            "login",
            &code,
            &browser_token,
            &expires_at,
        )
        .map_err(|error| AppError::internal(error))?;
    let link = format!(
        "{}/confirm.html?email_login={token}",
        state.config.base_url.trim_end_matches('/')
    );
    let body = format!(
        "Bonjour,\n\nPour vous connecter à fedivers, ouvrez ce lien de confirmation (valable 15 minutes) :\n{link}\n\nCode de confirmation (si le lien est ouvert sur un autre appareil) : {code}\n\nSi vous n’êtes pas à l’origine de cette demande, ignorez ce message.\n"
    );
    state
        .db
        .enqueue_mail(&email, "Connexion à fedivers.veloinfo.quebec", &body)
        .map_err(|error| AppError::internal(error))?;
    Ok(Json(json!({
        "sent": true,
        "token": token,
        "code": code,
        "browser_token": browser_token,
    })))
}

pub(crate) async fn email_link_request(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(request): Json<EmailRequest>,
) -> ApiResult<Json<Value>> {
    let token = bearer(&headers).ok_or_else(|| AppError::unauthorized("jeton absent"))?;
    let actor = state
        .session_actor(token)
        .await
        .ok_or_else(|| AppError::unauthorized("jeton invalide ou expiré"))?;
    let actor_id = actor.lock().await.id.clone();
    let email = normalize_email(&request.address)
        .ok_or_else(|| AppError::bad("adresse DeltaChat ou courriel invalide"))?;
    let token = uuid::Uuid::new_v4().simple().to_string();
    let code = format!("{:06}", uuid::Uuid::new_v4().as_u128() % 1_000_000);
    let browser_token = uuid::Uuid::new_v4().simple().to_string();
    let expires = Utc::now() + chrono::Duration::minutes(15);
    let expires_at = expires.to_rfc3339_opts(SecondsFormat::Secs, true);
    state
        .db
        .insert_email_login(
            &token,
            &email,
            Some(&actor_id),
            "link",
            &code,
            &browser_token,
            &expires_at,
        )
        .map_err(|error| AppError::internal(error))?;
    let link = format!(
        "{}/confirm.html?email_link={token}",
        state.config.base_url.trim_end_matches('/')
    );
    let body = format!(
        "Bonjour,\n\nPour confirmer la liaison de cette adresse à votre compte fedivers, ouvrez ce lien (valable 15 minutes) :\n{link}\n\nCode de confirmation (si le lien est ouvert sur un autre appareil) : {code}\n\nSi vous n’êtes pas à l’origine de cette demande, ignorez ce message.\n"
    );
    state
        .db
        .enqueue_mail(&email, "Confirmation de votre adresse pour fedivers", &body)
        .map_err(|error| AppError::internal(error))?;
    Ok(Json(json!({
        "sent": true,
        "token": token,
        "code": code,
        "browser_token": browser_token,
    })))
}

#[derive(Deserialize)]
pub(crate) struct EmailConfirmRequest {
    pub(crate) token: String,
    #[serde(default)]
    pub(crate) code: Option<String>,
    #[serde(default)]
    pub(crate) browser_token: Option<String>,
}

pub(crate) async fn email_confirm(
    State(state): State<Arc<AppState>>,
    Json(request): Json<EmailConfirmRequest>,
) -> ApiResult<Json<Value>> {
    match state
        .db
        .confirm_email_login(
            request.token.trim(),
            request.code.as_deref(),
            request.browser_token.as_deref(),
        )
        .map_err(|error| AppError::internal(error))?
    {
        crate::db::EmailLoginOutcome::Confirmed {
            email,
            actor_id,
            purpose,
        } => {
            let (token, expires) = match actor_id.as_deref() {
                Some(actor_id) => {
                    let (token, expires) = create_session(&state, actor_id).await;
                    (Some(token), Some(expires))
                }
                None => (None, None),
            };
            Ok(Json(json!({
                "email": email,
                "actor": actor_id,
                "purpose": purpose,
                "token": token,
                "expiresAt": expires.map(|value| value.to_rfc3339_opts(SecondsFormat::Secs, true)),
            })))
        }
        crate::db::EmailLoginOutcome::CodeRequired => {
            Err(AppError::bad("code de confirmation requis"))
        }
        crate::db::EmailLoginOutcome::Invalid => {
            Err(AppError::bad("lien invalide, expiré ou déjà utilisé"))
        }
    }
}

