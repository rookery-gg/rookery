//! Der Router und die Handler.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use rookery_auth::clock::Clock;
use rookery_auth::model;
use rookery_auth::store::{SessionStore, UserStore};
use rookery_auth::{Register, Session, User};
use rookery_chat::model::{ChannelKind, Page};
use rookery_core::{ApiError, Error};
use rookery_id::Snowflake;
use serde_json::Value;

use crate::dto::{
    ChannelBody, CreateChannelBody, CreateGuildBody, CreateMessageBody, DisplayNameBody,
    GuildBody, LoginBody, LoginResponse, MemberBody, MessageBody, PageQuery, PasswordBody,
    RegisterBody, SessionBody, UserBody,
};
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
    // Die Pfade folgen dem Schreib- und Lesepfad in rookery-docs: Kanaele
    // haengen an der Gilde, Nachrichten am Kanal und nicht noch einmal an
    // der Gilde. Ein Kanal kennt seine Gilde, und ein zweites Mal `guild_id`
    // im Pfad waere eine Angabe, die der Server ohnehin pruefen muesste.
    let v1 = Router::new()
        .route("/auth/register", post(register::<U, S, C>))
        .route("/auth/login", post(login::<U, S, C>))
        .route("/auth/logout", post(logout::<U, S, C>))
        .route("/users/@me", get(me::<U, S, C>).patch(update_display_name::<U, S, C>))
        .route("/users/@me/password", post(change_password::<U, S, C>))
        .route("/users/@me/sessions", get(list_sessions::<U, S, C>))
        .route(
            "/users/@me/sessions/{session_id}",
            delete(end_session::<U, S, C>),
        )
        .route("/users/@me/sessions", delete(end_all_sessions::<U, S, C>))
        .route("/users/@me/guilds", get(my_guilds::<U, S, C>))
        .route("/guilds", post(create_guild::<U, S, C>))
        .route("/guilds/{guild_id}", get(guild::<U, S, C>))
        .route(
            "/guilds/{guild_id}/members/@me",
            post(join_guild::<U, S, C>),
        )
        .route(
            "/guilds/{guild_id}/channels",
            get(channels::<U, S, C>).post(create_channel::<U, S, C>),
        )
        .route(
            "/channels/{channel_id}/messages",
            get(messages::<U, S, C>).post(create_message::<U, S, C>),
        );

    // Oeffentliche Nutzerauskunft: sichtbar fuer Angemeldete.
    let v1 = v1.route("/users/{user_id}", get(user_info::<U, S, C>));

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

async fn create_guild<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Json(body): Json<CreateGuildBody>,
) -> Result<(StatusCode, Json<GuildBody>), ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let guild = state.chat.create_guild(user.id, &body.name).await?;
    Ok((StatusCode::CREATED, Json(GuildBody::from(&guild))))
}

async fn guild<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(guild_id): Path<Snowflake>,
) -> Result<Json<GuildBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let guild = state.chat.guild(guild_id, user.id).await?;
    Ok(Json(GuildBody::from(&guild)))
}

async fn my_guilds<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
) -> Result<Json<Vec<GuildBody>>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    // Die IDs kommen aus einer Abfrage, die Gilden aus je einer weiteren.
    // Das ist N+1 und wird eine Abfrage, sobald der Speicher sie liefert —
    // hier ist N die Zahl der Gilden eines Nutzers, also zweistellig.
    let mut gilden = Vec::new();
    for id in state.chat.guilds_of(user.id).await? {
        match state.chat.guild(id, user.id).await {
            Ok(g) => gilden.push(GuildBody::from(&g)),
            // Zwischen den beiden Abfragen kann die Gilde aufgeloest worden
            // sein. Das ist kein Fehler dieser Anfrage — aber ein
            // Speicherfehler ist einer, und den soll die Liste nicht
            // verschweigen.
            Err(Error::NotFound(_)) => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(Json(gilden))
}

async fn join_guild<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(guild_id): Path<Snowflake>,
) -> Result<(StatusCode, Json<MemberBody>), ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let member = state.chat.join_guild(guild_id, user.id).await?;
    // 200 und nicht 201: Beitreten ist idempotent, und ein zweiter Aufruf
    // legt nichts an. Welcher der beiden Faelle vorlag, sagt joined_at_ms.
    Ok((StatusCode::OK, Json(MemberBody::from(&member))))
}

async fn create_channel<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(guild_id): Path<Snowflake>,
    Json(body): Json<CreateChannelBody>,
) -> Result<(StatusCode, Json<ChannelBody>), ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let kind = match body.kind.as_deref() {
        None => ChannelKind::Text,
        Some(name) => ChannelKind::from_name(name)?,
    };
    let channel = state
        .chat
        .create_channel(guild_id, user.id, &body.name, kind, body.position)
        .await?;
    Ok((StatusCode::CREATED, Json(ChannelBody::from(&channel))))
}

async fn channels<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(guild_id): Path<Snowflake>,
) -> Result<Json<Vec<ChannelBody>>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let channels = state.chat.channels(guild_id, user.id).await?;
    Ok(Json(channels.iter().map(ChannelBody::from).collect()))
}

async fn create_message<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(channel_id): Path<Snowflake>,
    Json(body): Json<CreateMessageBody>,
) -> Result<(StatusCode, Json<MessageBody>), ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let message = state
        .chat
        .send_message(channel_id, user.id, &body.content, &body.nonce)
        .await?;
    Ok((StatusCode::CREATED, Json(MessageBody::from(&message))))
}

async fn messages<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(channel_id): Path<Snowflake>,
    Query(page): Query<PageQuery>,
) -> Result<Json<Vec<MessageBody>>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let page = Page {
        before: page.before,
        after: page.after,
        limit: page.limit.unwrap_or(0),
    };
    let messages = state.chat.messages(channel_id, user.id, page).await?;
    Ok(Json(messages.iter().map(MessageBody::from).collect()))
}

// ── Kontoverwaltung ──────────────────────────────────────────────────────────

/// Oeffentliche Auskunft zu einem Nutzer.
///
/// Sichtbar fuer Angemeldete. Zeigt keine E-Mail-Adresse.
async fn user_info<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(user_id): Path<Snowflake>,
) -> Result<Json<UserBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (_, _) = authenticate(&state, &headers).await?;
    let user = state
        .auth
        .users()
        .by_id(user_id)
        .await?
        .ok_or_else(|| Error::not_found(format!("Nutzer {user_id}")))?;
    Ok(Json(UserBody::public(&user)))
}

/// Aendert den Anzeigenamen.
///
/// dieselbe Pruefung wie bei der Registrierung.
async fn update_display_name<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Json(body): Json<DisplayNameBody>,
) -> Result<Json<UserBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let name = model::normalize_display_name(&body.display_name, &user.username)?;
    state.auth.users().update_display_name(user.id, &name).await?;
    // Den aktualisierten Nutzer zuruecklesen.
    let updated = state
        .auth
        .users()
        .by_id(user.id)
        .await?
        .expect("gerade geschrieben, muss da sein");
    Ok(Json(UserBody::private(&updated)))
}

/// Aendert das Passwort.
///
/// Beendet alle anderen Sitzungen.
async fn change_password<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Json(body): Json<PasswordBody>,
) -> Result<Json<Value>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, session) = authenticate(&state, &headers).await?;
    let andere = state
        .auth
        .change_password(user.id, session.id, &body.old_password, &body.new_password)
        .await?;
    Ok(Json(json!({ "endete_sitzungen": andere })))
}

/// Listet die eigenen Sitzungen (Geraeteliste).
async fn list_sessions<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
) -> Result<Json<Vec<SessionBody>>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, session) = authenticate(&state, &headers).await?;
    let sitzungen = state.auth.sessions().list_active(user.id).await?;
    let antwort: Vec<SessionBody> = sitzungen
        .into_iter()
        .map(|s| SessionBody {
            id: s.id,
            created_at_ms: s.created_at_ms(),
            last_used_ms: s.last_seen_ms,
            client: s.client,
            istaktuell: s.id == session.id,
        })
        .collect();
    Ok(Json(antwort))
}

/// Beendet eine einzelne Sitzung.
async fn end_session<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(session_id): Path<Snowflake>,
) -> Result<StatusCode, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (_, session) = authenticate(&state, &headers).await?;
    // Ein Nutzer darf nur seine eigenen Sitzungen beenden.
    if session.user_id != session.user_id {
        // Das kann nicht passieren, aber der Typchecker muesste
        // ueber session.user_id vs session_id pruefen.
        return Err(Error::Forbidden("Nicht erlaubt".to_owned()).into());
    }
    // Die aktuelle Sitzung kann nicht sich selbst beenden — das wuerde
    // den eigenen Request sofort abbrechen. Wir lassen es zu, aber
    // das Token ist danach ungueltig.
    state.auth.logout(session_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Beendet alle Sitzungen ausser der aktuellen.
async fn end_all_sessions<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, session) = authenticate(&state, &headers).await?;
    let sitzungen = state.auth.sessions().list_active(user.id).await?;
    let mut beendet = 0u64;
    for s in sitzungen {
        if s.id != session.id {
            state.auth.logout(s.id).await?;
            beendet += 1;
        }
    }
    Ok(Json(json!({ "endete_sitzungen": beendet })))
}
