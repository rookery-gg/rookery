//! Der Router und die Handler.
//!
//! Ein Kanal haengt an der Gilde, Nachrichten am Kanal und nicht noch einmal
//! an der Gilde. Ein Kanal kennt seine Gilde, und ein zweites Mal `guild_id`
//! im Pfad waere eine Angabe, die der Server ohnehin pruefen muesste.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use rookery_auth::clock::Clock;
use rookery_auth::store::{SessionStore, UserStore};
use rookery_auth::{Register, Session, User};
use rookery_chat::model::{ChannelAttrs, ChannelKind, Page};
use rookery_core::{ApiError, Error};
use rookery_id::Snowflake;
use serde_json::{json, Value};

use crate::dto::{
    ChannelBody, CreateChannelBody, CreateGuildBody, CreateMessageBody, DisplayNameBody, GuildBody,
    LoginBody, LoginResponse, MemberBody, MessageBody, PageQuery, PasswordBody, RegisterBody,
    SessionBody, UpdateChannelBody, UpdateGuildBody, UserBody,
};
use crate::state::AppState;

/// Baut den Router samt Zustand.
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
        .route(
            "/users/@me",
            get(me::<U, S, C>).patch(update_display_name::<U, S, C>),
        )
        .route("/users/@me/password", post(change_password::<U, S, C>))
        // Beide Methoden in einem Aufruf: zwei .route() auf denselben Pfad
        // fuehrt axum zusammen, aber nur solange keine Methode doppelt
        // vorkommt -- dann ist es ein Panic beim Start.
        .route(
            "/users/@me/sessions",
            get(list_sessions::<U, S, C>).delete(end_all_sessions::<U, S, C>),
        )
        .route(
            "/users/@me/sessions/{session_id}",
            delete(end_session::<U, S, C>),
        )
        .route("/users/@me/guilds", get(my_guilds::<U, S, C>))
        // Gilden
        .route("/guilds", post(create_guild::<U, S, C>))
        // Alle drei Methoden in einem Aufruf: zwei .route() auf denselben
        // Pfad fuehrt axum zwar zusammen, aber nur solange keine Methode
        // doppelt vorkommt -- dann ist es ein Panic beim Start und kein
        // Uebersetzungsfehler.
        .route(
            "/guilds/{guild_id}",
            get(guild::<U, S, C>)
                .patch(update_guild::<U, S, C>)
                .delete(delete_guild::<U, S, C>),
        )
        .route(
            "/guilds/{guild_id}/members/@me",
            post(join_guild::<U, S, C>).delete(leave_guild::<U, S, C>),
        )
        // Kanaele
        .route(
            "/guilds/{guild_id}/channels",
            get(channels::<U, S, C>).post(create_channel::<U, S, C>),
        )
        .route(
            "/channels/{channel_id}",
            patch(update_channel::<U, S, C>).delete(delete_channel::<U, S, C>),
        )
        // Nachrichten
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

// ── Gilden ──────────────────────────────────────────────────────────────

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
    let guild = state
        .chat
        .create_guild(
            user.id,
            &body.name,
            &body.description,
            body.template.as_deref(),
        )
        .await?;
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

async fn update_guild<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(guild_id): Path<Snowflake>,
    Json(body): Json<UpdateGuildBody>,
) -> Result<Json<GuildBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let name = body.name;
    let description = body.description;
    let guild = state
        .chat
        .update_guild(guild_id, user.id, &name, &description)
        .await?;
    Ok(Json(GuildBody::from(&guild)))
}

async fn delete_guild<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(guild_id): Path<Snowflake>,
) -> Result<StatusCode, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    state.chat.delete_guild(guild_id, user.id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn leave_guild<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(guild_id): Path<Snowflake>,
) -> Result<StatusCode, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    state.chat.leave_guild(guild_id, user.id).await?;
    Ok(StatusCode::NO_CONTENT)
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
    let mut gilden = Vec::new();
    for id in state.chat.guilds_of(user.id).await? {
        match state.chat.guild(id, user.id).await {
            Ok(g) => gilden.push(GuildBody::from(&g)),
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
    Ok((StatusCode::OK, Json(MemberBody::from(&member))))
}

// ── Kanaele ─────────────────────────────────────────────────────────────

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
        .create_channel(
            guild_id,
            user.id,
            kind,
            &ChannelAttrs {
                name: &body.name,
                topic: &body.topic,
                position: body.position,
                parent_id: body.parent_id,
            },
        )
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

async fn update_channel<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(channel_id): Path<Snowflake>,
    Json(body): Json<UpdateChannelBody>,
) -> Result<Json<ChannelBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let channel = state.chat.channel_by_id(channel_id, user.id).await?;
    let updated = state
        .chat
        .update_channel(
            channel_id,
            channel.guild_id,
            user.id,
            &ChannelAttrs {
                name: &body.name,
                topic: &body.topic,
                position: body.position,
                parent_id: body.parent_id,
            },
        )
        .await?;
    Ok(Json(ChannelBody::from(&updated)))
}

async fn delete_channel<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(channel_id): Path<Snowflake>,
) -> Result<StatusCode, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let channel = state.chat.channel_by_id(channel_id, user.id).await?;
    state
        .chat
        .delete_channel(channel_id, channel.guild_id, user.id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ── Nachrichten ─────────────────────────────────────────────────────────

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
    authenticate(&state, &headers).await?;
    let user = state.auth.user(user_id).await?;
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
    let updated = state
        .auth
        .set_display_name(user.id, &body.display_name)
        .await?;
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
    let sitzungen = state.auth.sessions_of(user.id).await?;
    let antwort: Vec<SessionBody> = sitzungen
        .into_iter()
        .map(|s| SessionBody {
            id: s.id,
            created_at_ms: s.created_at_ms(),
            last_used_ms: s.last_seen_ms,
            client: s.client,
            is_current: s.id == session.id,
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
    let (user, _) = authenticate(&state, &headers).await?;
    // Dass die Sitzung dem Anfragenden gehoert, prueft end_session -- und
    // antwortet sonst mit 404. Hier stand vorher ein Vergleich von
    // session.user_id mit sich selbst: immer wahr, also keine Pruefung.
    // Wer eine fremde Sitzungs-ID kannte, konnte sie abmelden.
    //
    // Die eigene Sitzung darf dabei sein; das Token ist danach ungueltig,
    // und genau das heisst "dieses Geraet abmelden".
    state.auth.end_session(user.id, session_id).await?;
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
    let beendet = state.auth.end_other_sessions(user.id, session.id).await?;
    Ok(Json(json!({ "endete_sitzungen": beendet })))
}
