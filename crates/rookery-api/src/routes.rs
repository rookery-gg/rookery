//! Der Router und die Handler.
//!
//! Ein Kanal haengt an der Gilde, Nachrichten am Kanal und nicht noch einmal
//! an der Gilde. Ein Kanal kennt seine Gilde, und ein zweites Mal `guild_id`
//! im Pfad waere eine Angabe, die der Server ohnehin pruefen muesste.

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use rookery_auth::clock::Clock;
use rookery_auth::store::{SessionStore, UserStore};
use rookery_auth::{Register, Session, User};
use rookery_chat::model::{ChannelAttrs, ChannelKind, OverwriteKind, Page, RolePatch};
use rookery_chat::Permissions;
use rookery_core::{ApiError, Error};
use rookery_files::{FileKey, FilePurpose};
use rookery_id::Snowflake;
use serde_json::{json, Value};

use crate::dto::OverwriteBody;
use crate::dto::{
    ChannelBody, ChannelPermissionsBody, CreateChannelBody, CreateGuildBody, CreateMessageBody,
    CreateRoleBody, DisplayNameBody, GuildBody, GuildTemplateBody, LoginBody, LoginResponse,
    MemberBody, MessageBody, OverwriteKindQuery, PageQuery, PasswordBody, PatchRoleBody,
    PermissionsBody, PutOverwriteBody, RegisterBody, RoleBody, RolePositionBody, RoleViewBody,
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
        // Die Vorlagen, mit denen ein Server angelegt werden kann. Nur
        // angemeldet und ohne weitere Pruefung: die Liste steht im Programm
        // und haengt an keinem Server.
        .route("/guild-templates", get(guild_templates::<U, S, C>))
        // Serverlogo und Serverbanner.
        //
        // Der Rumpf ist **die Bildbytes roh**, kein `multipart/form-data`.
        // Verworfen, obwohl multipart die uebliche Form eines Uploads ist:
        // fuer genau eine Datei ohne Begleitfelder braeuchte es einen
        // weiteren Parser und eine weitere Abhaengigkeit (`multer`, ueber
        // das axum-Merkmal `multipart`), und im Browser ist
        // `fetch(url, { method: "PUT", body: datei })` genau so kurz.
        // Faellig wird multipart, sobald eine Anfrage mehrere Dateien
        // **und** Felder tragen muss — also bei den Nachrichtenanhaengen.
        //
        // Die Groessengrenze steht **je Route** und nicht an der
        // /api/v1-Ebene. An der Ebene haette sie auch /auth/register und
        // jeden anderen JSON-Pfad von axums 2 MiB auf 8 MiB gehoben, und
        // ein 8-MiB-JSON-Koerper in den Arbeitsspeicher zu lesen ist genau
        // das, was eine Grenze verhindern soll. Hier greift sie mit der
        // Grenze des jeweiligen Zwecks, bevor eine Zeile gelesen wird;
        // `Files::store` prueft sie danach noch einmal gegen die wirkliche
        // Laenge, weil ein Aufrufer ohne Router daran nicht vorbeikommen
        // darf.
        //
        // Bewusste Luecke dabei: dieser 413 kommt von axum und nicht von
        // `ApiError`, ist also **kein** `problem+json` — anders als der
        // 413, den `Files::store` erzeugt, wenn der Koerper die Grenze
        // seines Zwecks erst nach dem Lesen ueberschreitet. Beide zu
        // vereinheitlichen braucht einen eigenen Extraktor, der die
        // Ablehnung von `Bytes` abfaengt; das ist eine eigene Entscheidung
        // und gehoert dorthin, wo noch mehr Routen Dateien annehmen.
        .route(
            "/guilds/{guild_id}/icon",
            put(set_guild_icon::<U, S, C>)
                .delete(clear_guild_icon::<U, S, C>)
                .route_layer(DefaultBodyLimit::max(FilePurpose::Icon.max_bytes())),
        )
        .route(
            "/guilds/{guild_id}/banner",
            put(set_guild_banner::<U, S, C>)
                .delete(clear_guild_banner::<U, S, C>)
                .route_layer(DefaultBodyLimit::max(FilePurpose::Banner.max_bytes())),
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
        )
        // Rollen und Rechte. Die Umsortierung ist ein `PATCH` auf die
        // Sammlung und nicht eine Reihe von Einzelaenderungen: einzeln waere
        // es eine Folge von Zustaenden, in denen zwei Rollen dieselbe
        // Position haben.
        .route(
            "/guilds/{guild_id}/roles",
            get(roles::<U, S, C>)
                .post(create_role::<U, S, C>)
                .patch(reorder_roles::<U, S, C>),
        )
        .route(
            "/guilds/{guild_id}/roles/{role_id}",
            patch(update_role::<U, S, C>).delete(delete_role::<U, S, C>),
        )
        .route(
            "/guilds/{guild_id}/roles/{role_id}/view",
            get(view_as_role::<U, S, C>),
        )
        .route("/guilds/{guild_id}/members", get(members::<U, S, C>))
        .route(
            "/guilds/{guild_id}/members/{user_id}/roles/{role_id}",
            put(assign_role::<U, S, C>).delete(unassign_role::<U, S, C>),
        )
        .route(
            "/guilds/{guild_id}/permissions/@me",
            get(my_permissions::<U, S, C>),
        )
        .route(
            "/channels/{channel_id}/permissions",
            get(channel_overwrites::<U, S, C>),
        )
        // `@me` steht **vor** `{target_id}` an derselben Stelle, und das geht:
        // ein festes Stueck schlaegt einen Platzhalter, wie bei
        // `members/@me` neben `members/{user_id}` weiter oben. Ein Nutzer
        // kann nicht `@me` heissen — `@` ist in einem Nutzernamen nicht
        // erlaubt —, also verdeckt die Route kein Ziel.
        .route(
            "/channels/{channel_id}/permissions/@me",
            get(my_channel_permissions::<U, S, C>),
        )
        .route(
            "/channels/{channel_id}/permissions/{target_id}",
            put(set_overwrite::<U, S, C>).delete(delete_overwrite::<U, S, C>),
        );

    // Oeffentliche Nutzerauskunft: sichtbar fuer Angemeldete.
    let v1 = v1.route("/users/{user_id}", get(user_info::<U, S, C>));

    // Dateien ausliefern. Ohne Anmeldung; die Begruendung steht am Handler.
    let v1 = v1.route("/files/{key}", get(file::<U, S, C>));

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
    // Die Rollen werden nachgelesen und nicht als leer angenommen: wer
    // gerade beigetreten ist, hat nur `@everyone` — aber der zweite,
    // idempotente Aufruf trifft ein Mitglied, das welche haben kann, und
    // eine Antwort, die sie dann verschweigt, luegt.
    let rollen = state.chat.member_roles(guild_id, user.id).await?;
    // 200 und nicht 201: Beitreten ist idempotent, und ein zweiter Aufruf
    // legt nichts an. Welcher der beiden Faelle vorlag, sagt joined_at_ms.
    Ok((StatusCode::OK, Json(MemberBody::new(&member, rollen))))
}

/// Die Vorlagen, mit denen ein Server angelegt werden kann.
///
/// Angemeldet, aber ohne weitere Pruefung: die Liste steht im Programm und
/// gehoert zu keinem Server. Damit kann ein Client die Auswahl anbieten,
/// ohne die Namen zu doppeln — `POST /api/v1/guilds` liest dieselbe Liste.
async fn guild_templates<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
) -> Result<Json<Vec<GuildTemplateBody>>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    authenticate(&state, &headers).await?;
    Ok(Json(
        rookery_chat::guild_templates()
            .iter()
            .map(GuildTemplateBody::from)
            .collect(),
    ))
}

// ── Serverlogo und Serverbanner ─────────────────────────────────────────

/// Setzt das Serverlogo.
///
/// Der Rumpf sind die Bildbytes roh. Der `Content-Type` der Anfrage wird
/// **ignoriert** — die Art kommt aus `rookery_files::sniff`, also aus den
/// ersten Bytes: den Kopf setzt der Hochladende, und wer eine HTML-Datei
/// als `image/png` ankuendigt, hat damit kein PNG gemacht.
///
/// Antwortet mit `200` und dem ganzen Server, nicht mit `204`: der Aufrufer
/// braucht den neuen Schluessel, um das Bild anzuzeigen, und muesste sonst
/// sofort wieder fragen.
async fn set_guild_icon<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(guild_id): Path<Snowflake>,
    bytes: Bytes,
) -> Result<Json<GuildBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let guild = state
        .chat
        .set_guild_icon(guild_id, user.id, bytes.to_vec())
        .await?;
    Ok(Json(GuildBody::from(&guild)))
}

/// Entfernt das Serverlogo.
///
/// Entfernt nur den Verweis; die Bytes bleiben liegen. Der Grund steht im
/// Modulkommentar von `rookery_files::store`.
async fn clear_guild_icon<U, S, C>(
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
    let guild = state.chat.clear_guild_icon(guild_id, user.id).await?;
    Ok(Json(GuildBody::from(&guild)))
}

/// Setzt das Serverbanner. Wie [`set_guild_icon`], nur mit der groesseren
/// Grenze.
async fn set_guild_banner<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(guild_id): Path<Snowflake>,
    bytes: Bytes,
) -> Result<Json<GuildBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let guild = state
        .chat
        .set_guild_banner(guild_id, user.id, bytes.to_vec())
        .await?;
    Ok(Json(GuildBody::from(&guild)))
}

/// Entfernt das Serverbanner. Wie [`clear_guild_icon`].
async fn clear_guild_banner<U, S, C>(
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
    let guild = state.chat.clear_guild_banner(guild_id, user.id).await?;
    Ok(Json(GuildBody::from(&guild)))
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

// ── Dateien ──────────────────────────────────────────────────────────────

/// Liefert eine hochgeladene Datei aus.
///
/// **Ohne Anmeldung**, und das ist eine Entscheidung und kein Versehen: ein
/// `<img src="...">` schickt keinen `Authorization`-Kopf, und ein Cookie gibt
/// es nicht — Rookery authentifiziert mit Bearer-Token. Ein Logo hinter einer
/// Anmeldung muesste der Client also selbst laden, in Bytes verwandeln und
/// als `blob:`-Adresse einsetzen; das kostet den Zwischenspeicher des
/// Browsers und bringt nichts ein.
///
/// Was Zugriff gibt, ist die Kenntnis des 256-Bit-Inhalts-Hashes — zu raten
/// ist der nicht —, und ein Serverlogo sieht ohnehin jeder, der den Server
/// sieht. Fuer Anhaenge, die wirklich privat sind, braucht es kurzlebig
/// signierte Adressen und eine eigene Domaene, damit ein ausgeliefertes
/// Dokument nicht im Ursprung der Anwendung landet
/// (`rookery-docs/docs/08-sicherheit-recht.md`, §8.3). Das ist dann eine
/// eigene Entscheidung und keine Verschaerfung dieser.
async fn file<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    use axum::http::header::{
        CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_SECURITY_POLICY, CONTENT_TYPE, ETAG,
        X_CONTENT_TYPE_OPTIONS,
    };
    use axum::http::HeaderValue;

    // Ein unbrauchbarer Schluessel gibt 404 und nicht 400. Beides heisst
    // "diese Datei gibt es nicht", und 400 wuerde einem Suchenden sagen,
    // dass seine Zeichenkette die richtige Form hatte.
    let key = FileKey::parse(&raw).map_err(|_| Error::not_found("Datei"))?;
    // Geholt wird immer, auch wenn gleich ein 304 herauskommt. Das ist eine
    // bewusste Luecke: der ETag ist der Schluessel, man koennte also vor dem
    // Holen antworten — dann aber auch fuer eine Datei, die es nicht mehr
    // gibt, und dieser Unterschied soll nicht vom Zwischenspeicher des
    // Clients abhaengen. Billiger wird es erst mit einer Abfrage, die nur
    // die Existenz prueft; die gehoert ins Trait und lohnt sich bei
    // Anhaengen, nicht bei einem Logo.
    let datei = state
        .files
        .fetch(&key)
        .await?
        .ok_or_else(|| Error::not_found("Datei"))?;

    // Der ETag **ist** der Schluessel, also der Hash des Inhalts. Ein
    // schwacher ETag oder ein Zeitstempel waere hier schlechter: beides
    // sagt weniger genau, ob sich etwas geaendert hat.
    let etag = format!("\"{key}\"");
    let etag_wert =
        HeaderValue::from_str(&etag).map_err(|e| Error::internal(format!("ETag: {e}")))?;

    let unveraendert = if_none_match_trifft(&headers, &etag);
    let status = if unveraendert {
        StatusCode::NOT_MODIFIED
    } else {
        StatusCode::OK
    };

    let mut res = Response::builder()
        .status(status)
        .body(if unveraendert {
            // 304 traegt keinen Rumpf; genau das ist der Sinn.
            axum::body::Body::empty()
        } else {
            axum::body::Body::from(datei.bytes)
        })
        .map_err(|e| Error::internal(format!("Antwort: {e}")))?;

    let koepfe = res.headers_mut();

    // Die Adresse ist der Inhalt: aendert sich das Bild, aendert sich die
    // Adresse. Darum darf jeder Zwischenspeicher die Antwort unbegrenzt
    // halten — ein Jahr ist das Hoechste, was RFC 9111 fuer `max-age`
    // empfiehlt, `immutable` erspart zusaetzlich die Rueckfrage beim
    // Neuladen der Seite.
    koepfe.insert(
        CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    // Dazu der ETag, damit ein Client mit `If-None-Match` 304 bekommt, wenn
    // sein Zwischenspeicher doch abgelaufen ist.
    koepfe.insert(ETAG, etag_wert);

    if unveraendert {
        return Ok(res);
    }

    // Der **selbst erkannte** Medientyp, nie der vom Client behauptete: der
    // kommt vom Hochladenden, und eine als `image/png` angekuendigte
    // HTML-Datei waere damit ausfuehrbar.
    koepfe.insert(CONTENT_TYPE, HeaderValue::from_static(datei.kind.as_mime()));
    // Und der Browser soll auch nicht selbst raten: ohne `nosniff` darf er
    // den Inhalt beschnueffeln und eine Datei als HTML behandeln, obwohl
    // der Typ etwas anderes sagt.
    koepfe.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    // Auch wenn hier nur Bilder herauskommen: Pruefung und Ausliefern
    // duerfen nicht voneinander abhaengen, damit eine Luecke in der einen
    // nicht die andere mitreisst. `default-src 'none'` verbietet jedes
    // Nachladen, `sandbox` nimmt dem Dokument Skripte, Formulare und den
    // eigenen Ursprung — ein als Bild getarntes HTML kann damit nichts
    // anfangen, selbst wenn es durch `sniff` gekommen waere.
    koepfe.insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    // `inline` und nicht `attachment`: ein Logo soll im `<img>` erscheinen
    // und nicht im Download-Ordner landen. Ohne Dateinamen — der Schluessel
    // ist keiner, und einen zu erfinden waere eine Angabe ohne Deckung.
    koepfe.insert(CONTENT_DISPOSITION, HeaderValue::from_static("inline"));

    Ok(res)
}

/// Ob der `If-None-Match`-Kopf der Anfrage auf diesen ETag passt.
///
/// Verglichen wird schwach, so steht es in RFC 9110 §13.1.2: `W/"x"` trifft
/// `"x"`. `*` heisst "jede vorhandene Darstellung" und trifft darum immer —
/// an dieser Stelle ist die Darstellung schon gefunden.
fn if_none_match_trifft(headers: &HeaderMap, etag: &str) -> bool {
    let Some(roh) = headers
        .get(axum::http::header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    roh.split(',').map(str::trim).any(|kandidat| {
        kandidat == "*" || kandidat == etag || kandidat.strip_prefix("W/") == Some(etag)
    })
}

// ── Rollen und Rechte ────────────────────────────────────────────────────────
//
// Die Pruefungen stecken samt ihrer Begruendung im Dienst und nicht hier: ein
// Handler, der selbst ein Recht prueft, ist eine zweite Stelle, an der ueber
// 403 und 404 entschieden wird. Diese Handler uebersetzen nur Pfad und
// Koerper in einen Aufruf und das Ergebnis in eine Antwortform.

async fn roles<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(guild_id): Path<Snowflake>,
) -> Result<Json<Vec<RoleBody>>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let rollen = state.chat.roles(guild_id, user.id).await?;
    Ok(Json(rollen.iter().map(RoleBody::from).collect()))
}

async fn create_role<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(guild_id): Path<Snowflake>,
    Json(body): Json<CreateRoleBody>,
) -> Result<(StatusCode, Json<RoleBody>), ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let role = state
        .chat
        .create_role(
            guild_id,
            user.id,
            &body.name,
            body.color,
            body.permissions.unwrap_or(Permissions::NONE),
            // Ohne Angabe direkt ueber `@everyone`. Nicht „oben": eine neue
            // Rolle soll nicht ueber allem sitzen, was es schon gibt, und
            // der Handelnde duerfte sie dort ohnehin meist nicht anlegen.
            body.position.unwrap_or(1),
        )
        .await?;
    Ok((StatusCode::CREATED, Json(RoleBody::from(&role))))
}

async fn update_role<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path((guild_id, role_id)): Path<(Snowflake, Snowflake)>,
    Json(body): Json<PatchRoleBody>,
) -> Result<Json<RoleBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let role = state
        .chat
        .update_role(
            guild_id,
            user.id,
            role_id,
            RolePatch {
                name: body.name,
                color: body.color,
                permissions: body.permissions,
                position: body.position,
            },
        )
        .await?;
    Ok(Json(RoleBody::from(&role)))
}

async fn reorder_roles<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(guild_id): Path<Snowflake>,
    Json(body): Json<Vec<RolePositionBody>>,
) -> Result<Json<Vec<RoleBody>>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let positionen: Vec<(Snowflake, i32)> = body.iter().map(|p| (p.id, p.position)).collect();
    let rollen = state
        .chat
        .reorder_roles(guild_id, user.id, &positionen)
        .await?;
    Ok(Json(rollen.iter().map(RoleBody::from).collect()))
}

async fn delete_role<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path((guild_id, role_id)): Path<(Snowflake, Snowflake)>,
) -> Result<StatusCode, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    state.chat.delete_role(guild_id, user.id, role_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn view_as_role<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path((guild_id, role_id)): Path<(Snowflake, Snowflake)>,
) -> Result<Json<RoleViewBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let (permissions, kanaele) = state.chat.view_as_role(guild_id, user.id, role_id).await?;
    Ok(Json(RoleViewBody {
        role_id,
        permissions,
        channels: kanaele
            .into_iter()
            .map(|(channel_id, permissions)| ChannelPermissionsBody::new(channel_id, permissions))
            .collect(),
    }))
}

async fn my_channel_permissions<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(channel_id): Path<Snowflake>,
) -> Result<Json<ChannelPermissionsBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let permissions = state.chat.channel_permissions(channel_id, user.id).await?;
    Ok(Json(ChannelPermissionsBody::new(channel_id, permissions)))
}

async fn members<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(guild_id): Path<Snowflake>,
) -> Result<Json<Vec<MemberBody>>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let mitglieder = state.chat.members(guild_id, user.id).await?;
    Ok(Json(
        mitglieder
            .iter()
            .map(|(m, rollen)| MemberBody::new(m, rollen.clone()))
            .collect(),
    ))
}

async fn assign_role<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path((guild_id, member_id, role_id)): Path<(Snowflake, Snowflake, Snowflake)>,
) -> Result<Json<MemberBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let role_ids = state
        .chat
        .assign_role(guild_id, user.id, member_id, role_id)
        .await?;
    mitgliedsantwort(&state, guild_id, member_id, role_ids).await
}

async fn unassign_role<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path((guild_id, member_id, role_id)): Path<(Snowflake, Snowflake, Snowflake)>,
) -> Result<Json<MemberBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let role_ids = state
        .chat
        .unassign_role(guild_id, user.id, member_id, role_id)
        .await?;
    mitgliedsantwort(&state, guild_id, member_id, role_ids).await
}

/// Die Mitgliedschaft samt ihren Rollen, nach einer Zuweisung.
///
/// Der Beitrittszeitpunkt kommt aus dem Speicher: `assign_role` gibt die
/// Rollen zurueck und nicht die Mitgliedschaft, weil der Dienst dort nur die
/// Rollen geaendert hat. Eine Mitgliedschaft, die beide Haelften traegt, ist
/// aber die Form, die der Client in seinem Zustand fuehrt.
async fn mitgliedsantwort<U, S, C>(
    state: &AppState<U, S, C>,
    guild_id: Snowflake,
    member_id: Snowflake,
    role_ids: Vec<Snowflake>,
) -> Result<Json<MemberBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let Some(member) = state.chat.guild_store().member(guild_id, member_id).await? else {
        // Zwischen der Zuweisung und dieser Abfrage kann das Mitglied die
        // Gilde verlassen haben. Die Zuweisung ist geschehen; dass die
        // Antwort sie nicht mehr belegen kann, ist kein Fehler des
        // Aufrufers, aber auch nichts, was sich erfinden laesst.
        return Err(Error::not_found("Mitglied").into());
    };
    Ok(Json(MemberBody::new(&member, role_ids)))
}

async fn my_permissions<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(guild_id): Path<Snowflake>,
) -> Result<Json<PermissionsBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let permissions = state.chat.permissions(guild_id, user.id).await?;
    Ok(Json(PermissionsBody {
        guild_id,
        permissions,
        names: permissions
            .names()
            .into_iter()
            .map(ToOwned::to_owned)
            .collect(),
    }))
}

async fn channel_overwrites<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(channel_id): Path<Snowflake>,
) -> Result<Json<Vec<OverwriteBody>>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let regeln = state.chat.channel_overwrites(channel_id, user.id).await?;
    Ok(Json(regeln.iter().map(OverwriteBody::from).collect()))
}

async fn set_overwrite<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path((channel_id, target_id)): Path<(Snowflake, Snowflake)>,
    Json(body): Json<PutOverwriteBody>,
) -> Result<Json<OverwriteBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let overwrite = state
        .chat
        .set_overwrite(
            channel_id,
            user.id,
            OverwriteKind::from_name(&body.kind)?,
            target_id,
            body.allow.unwrap_or(Permissions::NONE),
            body.deny.unwrap_or(Permissions::NONE),
        )
        .await?;
    // 200 und nicht 201: eine Ueberschreibung ist der Zustand „hier gilt
    // das" und nicht eine Reihe von Anlagen. Ein `PUT` darauf ersetzt oder
    // legt an, und den Client interessiert der Unterschied nicht.
    Ok(Json(OverwriteBody::from(&overwrite)))
}

async fn delete_overwrite<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path((channel_id, target_id)): Path<(Snowflake, Snowflake)>,
    Query(query): Query<OverwriteKindQuery>,
) -> Result<StatusCode, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    state
        .chat
        .delete_overwrite(
            channel_id,
            user.id,
            OverwriteKind::from_name(&query.kind)?,
            target_id,
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
