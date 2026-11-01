//! Der Router und die Handler.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use rookery_auth::clock::Clock;
use rookery_auth::store::{SessionStore, UserStore};
use rookery_auth::{Register, Session, User};
use rookery_core::{ApiError, Error};

use crate::dto::{LoginBody, LoginResponse, RegisterBody, UserBody};
use crate::state::AppState;

/// Baut den Router samt Zustand.
///
/// `/healthz` liegt absichtlich ausserhalb von `/api/v1`: es ist keine API,
/// sondern die Frage des Lastverteilers, ob dieser Prozess Anfragen annehmen
/// soll.
pub fn router<U, S, C>(state: AppState<U, S, C>) -> Router
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let v1 = Router::new()
        .route("/auth/register", post(register::<U, S, C>))
        .route("/auth/login", post(login::<U, S, C>))
        .route("/auth/logout", post(logout::<U, S, C>))
        .route("/users/@me", get(me::<U, S, C>));

    Router::new()
        .route("/healthz", get(healthz))
        .nest("/api/v1", v1)
        .with_state(state)
}

async fn healthz() -> &'static str {
    "ok"
}

async fn register<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    Json(body): Json<RegisterBody>,
) -> Result<(StatusCode, Json<UserBody>), ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let user = state
        .auth
        .register(Register {
            username: body.username,
            display_name: body.display_name,
            email: body.email,
            password: body.password,
        })
        .await?;
    Ok((StatusCode::CREATED, Json(UserBody::private(&user))))
}

async fn login<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Json(body): Json<LoginBody>,
) -> Result<Json<LoginResponse>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let client = headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("unbekannt");

    let (user, token) = state
        .auth
        .login(&body.identifier, &body.password, client)
        .await?;

    Ok(Json(LoginResponse {
        token: token.expose().to_owned(),
        user: UserBody::private(&user),
    }))
}

async fn logout<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (_, session) = authenticate(&state, &headers).await?;
    state.auth.logout(session.id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn me<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
) -> Result<Json<UserBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    Ok(Json(UserBody::private(&user)))
}

/// Liest das Token aus dem `Authorization`-Kopf und prueft es.
///
/// Absichtlich eine Funktion und kein Extraktor: ein Extraktor ueber
/// generischen Zustand kostet mehr Typen, als er hier spart.
async fn authenticate<U, S, C>(
    state: &AppState<U, S, C>,
    headers: &HeaderMap,
) -> Result<(User, Session), Error>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let fehlt = || Error::Unauthenticated("Authorization-Kopf fehlt".to_owned());

    let raw = headers
        .get(axum::http::header::AUTHORIZATION)
        .ok_or_else(fehlt)?
        .to_str()
        .map_err(|_| fehlt())?;

    // Das Schema ist ohne Ruecksicht auf Gross- und Kleinschreibung zu
    // lesen, so steht es in RFC 9110.
    let token = raw
        .split_once(' ')
        .filter(|(schema, _)| schema.eq_ignore_ascii_case("bearer"))
        .map(|(_, rest)| rest.trim())
        .ok_or_else(|| Error::Unauthenticated("Bearer-Token erwartet".to_owned()))?;

    state.auth.authenticate(token).await
}
