//! Der Router und die Handler.
//!
//! Ein Kanal haengt an der Gilde, Nachrichten am Kanal und nicht noch einmal
//! an der Gilde. Ein Kanal kennt seine Gilde, und ein zweites Mal `guild_id`
//! im Pfad waere eine Angabe, die der Server ohnehin pruefen muesste.

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, FromRequest as _, Multipart, Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use rookery_auth::clock::Clock;
use rookery_auth::store::{SessionStore, UserStore};
use rookery_auth::{Register, Session, User};
use rookery_chat::model::{
    ChannelAttrs, ChannelKind, ChannelPosition, NewAttachment, OverwriteKind, Page, RolePatch,
    ATTACHMENTS_MAX, ATTACHMENTS_REQUEST_MAX_BYTES,
};
use rookery_chat::Permissions;
use rookery_core::{ApiError, Error};
use rookery_files::{FileKey, FilePurpose};
use rookery_id::Snowflake;
use serde_json::{json, Value};

use crate::dto::OverwriteBody;
use crate::dto::{
    AttachmentUrlBody, BanBody, ChannelBody, ChannelPermissionsBody, ChannelPositionBody,
    ChannelSettingsBody, CreateBanBody, CreateChannelBody, CreateDmChannelBody, CreateGuildBody,
    CreateInviteBody, CreateMessageBody, CreateRelationshipBody, CreateRoleBody, DisplayNameBody,
    GuildBody, GuildRulesBody, GuildTemplateBody, InviteBody, InvitePreviewBody, LoginBody,
    LoginResponse, MemberBody, MessageBody, OverwriteKindQuery, PageQuery, PasswordBody,
    PatchRoleBody, PermissionsBody, PutOverwriteBody, RedeemInviteBody, RegisterBody,
    RelationshipBody, RoleBody, RolePositionBody, RoleViewBody, SessionBody, TimeoutBody,
    TransferOwnershipBody, UpdateChannelBody, UpdateChannelSettingsBody, UpdateGuildBody, UserBody,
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
        // Direktnachrichten: meine Kanaele ohne Server, und beide Arten,
        // einen anzulegen. Eine Route fuer 1:1 und Gruppe -- die
        // Begruendung steht an `CreateDmChannelBody`.
        .route(
            "/users/@me/channels",
            get(my_dm_channels::<U, S, C>).post(create_dm_channel::<U, S, C>),
        )
        // Freundschaften. Die eigene Liste und die Anfrage an einen
        // exakten Namen liegen auf demselben Pfad; die Uebergaenge an einer
        // einzelnen Beziehung haengen an der ID des anderen.
        .route(
            "/users/@me/relationships",
            get(relationships::<U, S, C>).post(request_relationship::<U, S, C>),
        )
        .route(
            "/users/@me/relationships/{user_id}",
            put(accept_relationship::<U, S, C>).delete(remove_relationship::<U, S, C>),
        )
        // Blocks liegen auf einem eigenen Pfad und nicht als Zustand unter
        // `relationships`: ein `PUT` mit `{"state": "blocked"}` waere eine
        // Route, auf der ein Client aus Versehen jeden Zustand setzen
        // koennte — auch `friend`, und damit eine Freundschaft ohne
        // Zustimmung des anderen.
        .route(
            "/users/@me/blocks/{user_id}",
            put(block_user::<U, S, C>).delete(unblock_user::<U, S, C>),
        )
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
        // **Hinein kommt man nur ueber eine Einladung.** Das `POST` auf
        // diesen Pfad gab es bis zu den Einladungen, und es ist mit ihnen
        // weg: ein Beitritt ueber die Server-ID waere der zweite Weg
        // hinein, und er ginge an jeder Grenze einer Einladung vorbei —
        // Ablauf, Verwendungen, Regelannahme. Eine Einladung mit „hoechstens
        // fuenf Verwendungen" ist wertlos, solange jeder mit der Server-ID
        // an ihr vorbeikommt. Ein Weg hinein ist eine Grenze; zwei sind
        // keine.
        //
        // `Chat::join_guild` bleibt als innerer Flaschenhals bestehen und
        // prueft Sperre und Regelannahme weiter selbst — nur erreicht ihn
        // keine Route mehr direkt, sondern allein
        // `POST /api/v1/invites/{code}`.
        //
        // `DELETE` bleibt: verlassen tut jeder fuer sich.
        .route(
            "/guilds/{guild_id}/members/@me",
            delete(leave_guild::<U, S, C>),
        )
        // `@me` steht neben `{user_id}`, und die Reihenfolge der beiden
        // Pfade entscheidet seit dem Kick zwischen zwei **Handlungen** und
        // nicht mehr nur zwischen einer Handlung und einem 404:
        // `DELETE .../members/@me` verlaesst den Server,
        // `DELETE .../members/{user_id}` wirft einen anderen hinaus. Ein
        // festes Stueck schlaegt in axum 0.8 den Platzhalter, also faengt
        // `@me` nie beim Einlesen einer Snowflake — und ein Nutzer kann
        // nicht `@me` heissen, denn `@` ist in einem Nutzernamen nicht
        // erlaubt, also verdeckt der feste Pfad kein Ziel. Ein Test haelt
        // beides fest, weil es hier nicht mehr beim 404 bleibt, wenn die
        // Sortierung je kippt.
        .route(
            "/guilds/{guild_id}/members/{user_id}",
            delete(kick_member::<U, S, C>),
        )
        .route(
            "/guilds/{guild_id}/members/{user_id}/timeout",
            put(timeout_member::<U, S, C>).delete(clear_timeout::<U, S, C>),
        )
        // Eigentum und Serverregeln je auf einem eigenen Pfad und nicht als
        // Felder in `PATCH /guilds/{id}`: dort aendert jeder mit
        // `MANAGE_GUILD`, die Uebergabe darf nur der Inhaber. Die
        // Begruendung steht an `TransferOwnershipBody`.
        .route(
            "/guilds/{guild_id}/owner",
            put(transfer_ownership::<U, S, C>),
        )
        .route("/guilds/{guild_id}/rules", put(set_guild_rules::<U, S, C>))
        // Sperren. Die Liste liegt auf dem Pfad, die Uebergaenge an der ID
        // des Nutzers — dieselbe Form wie bei den Pins und den Beziehungen:
        // `PUT` und `DELETE` auf dieselbe Ressource sind ein Zustand und
        // nicht zwei Vorgaenge. Dass eine Sperre an der **Nutzer-ID** haengt
        // und nicht an einer Mitgliedschaft, ist der Grund, aus dem man
        // jemanden sperren kann, der gar nicht drin ist.
        .route("/guilds/{guild_id}/bans", get(bans::<U, S, C>))
        .route(
            "/guilds/{guild_id}/bans/{user_id}",
            put(ban_member::<U, S, C>).delete(unban_member::<U, S, C>),
        )
        // Einladungen. Angelegt und aufgelistet werden sie **am Server**,
        // eingeloest und widerrufen **am Code** — und das ist kein
        // Schoenheitsfehler: wer einen Code hat, kennt die Server-ID nicht,
        // und ihn zu zwingen, sie mitzuschicken, hiesse ihm zu verraten,
        // wohin der Link fuehrt, bevor er ihn einloesen darf.
        .route(
            "/guilds/{guild_id}/invites",
            get(invites::<U, S, C>).post(create_invite::<U, S, C>),
        )
        .route(
            "/invites/{code}",
            get(invite_preview::<U, S, C>)
                .post(redeem_invite::<U, S, C>)
                .delete(revoke_invite::<U, S, C>),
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
        // Kanaele. Die Umsortierung ist ein `PATCH` auf die Sammlung und
        // nicht eine Reihe von `PATCH /channels/{id}`: einzeln waere es eine
        // Folge von Zustaenden, in denen zwei Kanaele dieselbe Stelle
        // beanspruchen — dasselbe Muster wie bei den Rollen weiter unten,
        // und aus demselben Grund.
        //
        // Sie setzt **auch** `parent_id`, obwohl `PATCH /channels/{id}` das
        // kann: einen Kanal in eine Kategorie zu ziehen ist fuer den Nutzer
        // dieselbe Handlung wie ihn zu verschieben, und sie aendert die
        // Stellen seiner neuen Nachbarn mit. Auf zwei Anfragen verteilt
        // stuende zwischen ihnen genau der Zustand, den diese Route
        // vermeidet. Dass es die Felder weiter an beiden Stellen gibt, ist
        // kein zweiter Weg zur Ordnung: hier die Anordnung mehrerer, dort
        // die Eigenschaften eines einzelnen, und beide gehen durch dieselbe
        // Pruefung im Dienst.
        .route(
            "/guilds/{guild_id}/channels",
            get(channels::<U, S, C>)
                .post(create_channel::<U, S, C>)
                .patch(reorder_channels::<U, S, C>),
        )
        .route(
            "/channels/{channel_id}",
            patch(update_channel::<U, S, C>).delete(delete_channel::<U, S, C>),
        )
        // Teilnehmer eines Kanals ohne Server. Zwei Pfade und nicht einer
        // mit `@me` als Sonderfall im Handler: `{user_id}` wird als
        // Snowflake eingelesen, und `@me` ist keine. Der statische Pfad
        // gewinnt gegen den Parameter, also faengt `recipients/@me` nicht
        // beim Einlesen einer ID.
        //
        // `DELETE` gibt es nur fuer `@me`: einen anderen hinauszuwerfen
        // waere eine Rechtepruefung, und eine Besitzerrolle fuer Gruppen
        // gibt es nicht.
        .route(
            "/channels/{channel_id}/recipients/@me",
            delete(leave_dm_channel::<U, S, C>),
        )
        .route(
            "/channels/{channel_id}/recipients/{user_id}",
            put(add_dm_recipient::<U, S, C>),
        )
        // Meine persoenlichen Kanaleinstellungen. Eigene Route unter
        // `@me` und nicht unter `/channels`: gefragt ist nicht, was an
        // einem Kanal haengt, sondern was an mir haengt -- und die Antwort
        // nennt Kanaele aus Servern und Direktnachrichten in einer Liste.
        .route(
            "/users/@me/channel-settings",
            get(my_channel_settings::<U, S, C>),
        )
        // Nachrichten
        //
        // Diese Route nimmt **zwei** Formen an, unterschieden am
        // `Content-Type`: `application/json` wie bisher, und seit den
        // Anhaengen `multipart/form-data`. Der JSON-Pfad bleibt
        // unangetastet — er ist der Normalfall, und eine Nachricht ohne
        // Anhang soll keinen multipart-Parser durchlaufen.
        //
        // Verworfen: **erst hochladen, dann die Schluessel im JSON-Koerper
        // nennen** (`POST /attachments` gibt einen Schluessel,
        // `POST /messages` nennt ihn). Das waere die sauberere Trennung und
        // ist trotzdem der schlechtere Weg, aus zwei Gruenden. Erstens
        // kostet es zwei Umlaeufe statt einem, und der zweite kann
        // fehlschlagen. Zweitens — und das ist der Ausschlag — liegen fuer
        // jede abgebrochene Nachricht Bytes ohne Verweis in `files`, und
        // aufgeraeumt wird nichts (siehe 0005_files.sql). Ein
        // „schwebender" Zustand mit Lebensdauer waere die Reparatur dafuer
        // und zugleich ein zweiter Lebenszyklus neben dem
        // inhaltsadressierten: eine Datei, die nach dem Hochladen wieder
        // verschwindet, obwohl ihr Schluessel ihr Inhalt ist.
        //
        // Die Groessengrenze steht wie bei Logo und Banner **je Route** und
        // nicht an der /api/v1-Ebene. Dass sie damit auch fuer den
        // JSON-Zweig dieser Route gilt, ist kein Loch: der Koerper ist
        // derselbe, und wer 50 MiB JSON schickt, haette sie genauso als
        // multipart schicken duerfen. Eine engere Grenze fuer den
        // JSON-Zweig kaufte hier also nichts — anders als an der Ebene, wo
        // sie /auth/register und jeden anderen JSON-Pfad mitgehoben haette.
        //
        // **Was diese Route ungeschuetzt laesst**, und keines davon ist ein
        // „kommt spaeter", sondern eine offene Flanke von heute:
        //
        //   * **Kein Kontingent und kein Ratelimit.** `DefaultBodyLimit`
        //     begrenzt eine Anfrage, nicht ihre Zahl: ein angemeldeter
        //     Nutzer mit `ATTACH_FILES` in einem einzigen Kanal kann je
        //     Nachricht 50 MiB in `files` legen, beliebig oft. Das ist die
        //     groesste offene Flanke dieses Pfads, und mit den Anhaengen
        //     wird sie zum ersten Mal teuer.
        //   * **Kein Aufraeumen.** `ON DELETE CASCADE` an
        //     `message_attachments` raeumt die Verweise, wenn eine
        //     Nachricht geht; die Zeile in `files` bleibt liegen, und
        //     `rookery_files::FileStore::delete` wartet weiter unbenutzt.
        //     Richtig waere ein Zaehler ueber die Verweise — die Tabelle
        //     dafuer steht jetzt, der Zaehler nicht.
        //   * **PostgreSQL als Bytespeicher ist hier am Ende.** Es wird
        //     nicht gestreamt: die Bytes stehen beim Annehmen wie beim
        //     Ausliefern vollstaendig im Arbeitsspeicher dieses Prozesses.
        //     Darum sind die 25 MiB je Datei nicht grosszuegig gewaehlt,
        //     sondern so klein, wie Postgres es verlangt. S3/Garage hinter
        //     derselben Naht (`FileStore`) ist der Weg nach oben und ein
        //     eigenes Vorhaben.
        .route(
            "/channels/{channel_id}/messages",
            get(messages::<U, S, C>)
                .post(create_message::<U, S, C>)
                .route_layer(DefaultBodyLimit::max(ATTACHMENTS_REQUEST_MAX_BYTES)),
        )
        // Die signierte Adresse **eines** Anhangs. Am Kanal und nicht an
        // der Nachricht, weil die Pruefung am Kanal haengt: wer den Kanal
        // sehen darf, darf jeden Anhang darin sehen, und die Nachricht
        // dazwischen waere ein zweiter Weg zur selben Antwort. Am Kanal und
        // nicht an `/files/{key}`, weil ein Schluessel allein nicht sagt,
        // wer ihn sehen darf -- derselbe Inhalt kann in zwei Kanaelen
        // haengen, und eine Route ohne Kanal muesste alle durchsehen.
        .route(
            "/channels/{channel_id}/attachments/{file_key}",
            get(attachment_url::<U, S, C>),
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
        )
        // Pins. Die Liste liegt auf dem Pfad, die Uebergaenge an der ID der
        // Nachricht -- dieselbe Form wie bei den Beziehungen, und aus
        // demselben Grund: `PUT` und `DELETE` auf dieselbe Ressource sind
        // ein Zustand und nicht zwei Vorgaenge.
        //
        // Beide Methoden in **einem** `.route()`: zwei Aufrufe auf denselben
        // Pfad fuehrt axum zwar zusammen, aber nur solange keine Methode
        // doppelt vorkommt -- dann ist es ein Panic beim Start und kein
        // Uebersetzungsfehler.
        .route("/channels/{channel_id}/pins", get(pins::<U, S, C>))
        .route(
            "/channels/{channel_id}/pins/{message_id}",
            put(pin_message::<U, S, C>).delete(unpin_message::<U, S, C>),
        )
        // Die Einstellungen **eines** Kanals. Eigener Pfad und kein Feld in
        // `PATCH /channels/{id}`: dort aendert der Aufrufer den Kanal fuer
        // alle, hier nur fuer sich. Ein `muted` neben `name` waere ein
        // Koerper, in dem zwei verschiedene Reichweiten nebeneinander
        // stehen.
        .route(
            "/channels/{channel_id}/settings",
            put(set_channel_settings::<U, S, C>),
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

// ── Serververwaltung ────────────────────────────────────────────────────
//
// Eigentum, Serverregeln, Timeout, Kick, Sperren und Einladungen. Wie bei
// den Rollen steckt **jede** Pruefung im Dienst: welches Recht eine
// Massnahme bewacht, wer wen anfassen darf und wann aus einem 403 ein 404
// wird, steht an `rookery_chat::Chat` und nirgends sonst. Diese Handler
// uebersetzen Pfad und Koerper in einen Aufruf und das Ergebnis in eine
// Antwortform. Ein zweites `verlangt` hier waere die Stelle, an der die
// beiden Entscheidungen auseinanderlaufen — und zwar still, weil beide
// dasselbe pruefen wollten.
//
// Die Fehler werden ausserdem **nicht** umgedeutet: `Error` wird ueber das
// vorhandene `From` zu `ApiError`, und das ist die ganze Abbildung. Dass ein
// Gesperrter 404 und kein 403 bekommt, entscheidet damit der Dienst, der
// weiss, ob er Mitglied ist.

/// Uebergibt den Server an ein anderes Mitglied.
///
/// `PUT` und nicht `POST`: der Pfad benennt eine Eigenschaft des Servers —
/// wer ihn besitzt —, und der Koerper sagt, wie sie danach lautet. Dass ein
/// zweiter, gleicher Aufruf scheitert, ist keine Verletzung davon: der
/// Aufrufer ist dann nicht mehr Inhaber und bekommt `403`. Ein `PUT`
/// verspricht denselben **Zustand** und nicht denselben Statuscode.
///
/// Antwortet mit dem ganzen Server und nicht mit `204`: der Aufrufer gibt
/// mit diesem Aufruf seine eigene Inhaberschaft ab und muss die neue
/// `owner_id` sehen, um seine Oberflaeche einzurichten — sonst zeigte er
/// weiter Knoepfe, die der Server ablehnt.
async fn transfer_ownership<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(guild_id): Path<Snowflake>,
    Json(body): Json<TransferOwnershipBody>,
) -> Result<Json<GuildBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let guild = state
        .chat
        .transfer_ownership(guild_id, user.id, body.user_id)
        .await?;
    Ok(Json(GuildBody::from(&guild)))
}

/// Setzt die Serverregeln; der Leerstring schafft sie ab.
///
/// Antwortet mit dem ganzen Server, wie [`set_guild_icon`] daneben und aus
/// demselben Grund: der Aufrufer bekommt den Stand, der danach gilt, und
/// muss nicht sofort wieder fragen.
///
/// Gesetzte Regeln wirken auf den **Beitritt** und auf nichts sonst. Von den
/// Mitgliedern, die schon drin sind, verlangt sie niemand erneut — dass das
/// eine benannte Luecke und kein Versehen ist, steht an
/// `Chat::set_guild_rules`.
async fn set_guild_rules<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(guild_id): Path<Snowflake>,
    Json(body): Json<GuildRulesBody>,
) -> Result<Json<GuildBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let guild = state
        .chat
        .set_guild_rules(guild_id, user.id, &body.rules)
        .await?;
    Ok(Json(GuildBody::from(&guild)))
}

/// Wirft ein Mitglied hinaus.
///
/// `204` und nicht die Mitgliederliste: was sich geaendert hat, ist eine
/// Zeile, die der Client kennt, und eine Liste zurueckzuschicken waere eine
/// zweite Quelle fuer sie. Die offenen Sitzungen erfahren es ueber
/// `MemberRemove`.
///
/// Der Gekickte kommt mit einer gueltigen Einladung sofort wieder herein —
/// das ist der ganze Unterschied zur Sperre, und er ist gewollt. Wer ihn
/// draussen halten will, nimmt
/// `PUT /api/v1/guilds/{guild_id}/bans/{user_id}`.
async fn kick_member<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path((guild_id, user_id)): Path<(Snowflake, Snowflake)>,
) -> Result<StatusCode, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    state.chat.kick_member(guild_id, user.id, user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Stellt ein Mitglied bis zu einem Zeitpunkt stumm.
///
/// `PUT` und nicht `POST`: ein Timeout ist der Zustand „dieses Mitglied ist
/// bis dahin stumm" und nicht eine Reihe von Massnahmen. Zweimal derselbe
/// Zeitpunkt ergibt dieselbe Lage.
///
/// **Durchgesetzt wird er nicht hier.** Dieser Aufruf setzt einen
/// Zeitstempel; wirksam wird er in `rookery_chat::permissions::effective`
/// und damit auf jedem Schreibpfad — `POST /channels/{id}/messages` gibt
/// danach `403`. Wer das fuer eine Sache der Oberflaeche haelt, hat die
/// Richtung verwechselt, und ein Test haelt es darum ueber die
/// Nachrichtenroute fest und nicht ueber diese.
async fn timeout_member<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path((guild_id, user_id)): Path<(Snowflake, Snowflake)>,
    Json(body): Json<TimeoutBody>,
) -> Result<Json<MemberBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let member = state
        .chat
        .timeout_member(guild_id, user.id, user_id, body.until_ms)
        .await?;
    rollen_dazu(&state, &member).await
}

/// Hebt einen Timeout auf.
///
/// Antwortet mit der Mitgliedschaft und nicht mit `204` — anders als
/// [`unpin_message`], das denselben Gegensatz anders entscheidet. Dort hat
/// der Client die Nachricht und weiss, welches Bit fiel; hier ist die
/// Mitgliedschaft die Form, die er in seinem Zustand fuehrt, und beide
/// Timeout-Routen dieselbe Antwort geben zu lassen erspart ihm zwei
/// Lesestellen fuer eine Zeile. Dass `timeout_until_ms` darin **fehlt**,
/// ist die Aussage.
///
/// Idempotent: einen Timeout aufzuheben, den es nicht gibt, ist kein
/// Fehler.
async fn clear_timeout<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path((guild_id, user_id)): Path<(Snowflake, Snowflake)>,
) -> Result<Json<MemberBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let member = state.chat.clear_timeout(guild_id, user.id, user_id).await?;
    rollen_dazu(&state, &member).await
}

/// Die Sperrliste eines Servers, neueste zuerst.
///
/// Nur mit `BAN_MEMBERS`, und das ist nicht Formsache: in dieser Liste steht
/// neben jedem Namen ein Grund, den jemand im Vertrauen auf diese Grenze
/// geschrieben hat.
async fn bans<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(guild_id): Path<Snowflake>,
) -> Result<Json<Vec<BanBody>>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let sperren = state.chat.bans(guild_id, user.id).await?;
    Ok(Json(sperren.iter().map(BanBody::from).collect()))
}

/// Sperrt einen Nutzer und entfernt ihn, falls er Mitglied war.
///
/// `PUT` und nicht `POST`, mit der Nutzer-ID im Pfad: eine Sperre ist das
/// Paar aus Server und Nutzer, der Aufrufer benennt die Ressource also
/// selbst. Ein zweiter Aufruf ersetzt den Grund und legt keine zweite
/// Sperre an — dieselbe Form wie bei den Kanal-Ueberschreibungen.
///
/// Gesperrt wird **an der Nutzer-ID**, auch wenn der Genannte gar nicht
/// Mitglied ist: so laesst sich jemand aussperren, bevor er mit einer
/// Einladung hereinkommt. Dass es **kein** Feld fuer eine IP gibt, ist eine
/// Entscheidung mit Begruendung an `rookery_chat::Ban`.
async fn ban_member<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path((guild_id, user_id)): Path<(Snowflake, Snowflake)>,
    Json(body): Json<CreateBanBody>,
) -> Result<Json<BanBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let ban = state
        .chat
        .ban_member(guild_id, user.id, user_id, &body.reason)
        .await?;
    Ok(Json(BanBody::from(&ban)))
}

/// Hebt eine Sperre auf.
///
/// Idempotent: eine Sperre zu loesen, die es nicht gibt, ist kein Fehler,
/// und `204` sagt beide Male dasselbe. Der Entsperrte wird dadurch **nicht**
/// wieder Mitglied — er darf nur wieder herein, und dafuer braucht er eine
/// Einladung.
async fn unban_member<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path((guild_id, user_id)): Path<(Snowflake, Snowflake)>,
) -> Result<StatusCode, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    state.chat.unban_member(guild_id, user.id, user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Die Einladungslinks eines Servers, neueste zuerst.
///
/// Eine aufgebrauchte Einladung steht weiter darin, mit
/// `uses == max_uses` — so sieht ein Verwalter, dass sein Link benutzt
/// wurde, statt dass er verschwindet.
async fn invites<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(guild_id): Path<Snowflake>,
) -> Result<Json<Vec<InviteBody>>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let einladungen = state.chat.invites(guild_id, user.id).await?;
    Ok(Json(einladungen.iter().map(InviteBody::from).collect()))
}

/// Legt einen Einladungslink an.
///
/// `POST` und `201`, anders als bei den Sperren einen Pfad darueber: dort
/// benennt der Aufrufer die Ressource selbst (die Nutzer-ID), hier entsteht
/// ein Code, den er nicht nennen kann und nicht erraten koennen soll. Jeder
/// Aufruf legt damit wirklich etwas Neues an, und zwei Aufrufe ergeben zwei
/// Links — das ist gewollt: ein Verwalter will einen Link fuer eine Messe
/// und einen fuer die Stammgaeste.
async fn create_invite<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(guild_id): Path<Snowflake>,
    Json(body): Json<CreateInviteBody>,
) -> Result<(StatusCode, Json<InviteBody>), ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let invite = state
        .chat
        .create_invite(guild_id, user.id, body.max_uses, body.max_age_s)
        .await?;
    Ok((StatusCode::CREATED, Json(InviteBody::from(&invite))))
}

/// Was hinter einem Einladungscode steckt, **vor** dem Beitritt.
///
/// Gibt den knappen Auszug aus [`crate::dto::InviteGuildBody`] und nicht
/// die volle [`GuildBody`] — `owner_id` und `banner` gehoeren dem, der drin
/// ist. Die Begruendung steht an dem Typ.
///
/// `{code}` kommt als `String` herein und wird hier **nicht** geprueft.
/// `model::check_invite_code` steht im Dienst an genau einer Stelle
/// (`Chat::einladung`), und zwar **vor** der Abfrage, damit ein langes
/// Pfadsegment nicht zum Primaerschluesselvergleich wird. Dieselbe Pruefung
/// hier ein zweites Mal waere die zweite Stelle, an der sie sich aendern
/// kann. Eine Laengengrenze von Hand steht hier auch nicht: axum begrenzt
/// das Segment nicht von sich aus — die Grenze ist die Zeilenlaenge, die
/// hyper beim Lesen der Anfrage zulaesst —, und der Dienst prueft, bevor er
/// fragt.
///
/// Ein Gesperrter bekommt `404` auf die **Einladung** und nicht `403`: fuer
/// ihn gibt es diesen Server nicht, und ein `403` verriete ihm, dass er noch
/// da ist.
async fn invite_preview<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(code): Path<String>,
) -> Result<Json<InvitePreviewBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let vorschau = state.chat.invite_preview(&code, user.id).await?;
    Ok(Json(InvitePreviewBody::from(&vorschau)))
}

/// Loest eine Einladung ein: der Beitritt.
///
/// **Die einzige Tuer hinein.** `POST /api/v1/guilds/{id}/members/@me` gab
/// es bis zu den Einladungen; die Begruendung fuer sein Verschwinden steht
/// am Router.
///
/// `POST` und nicht `PUT`: ein Beitritt verbraucht eine Verwendung, ist also
/// nicht „derselbe Zustand, egal wie oft". Dass ein **zweiter** Aufruf keine
/// zweite verbraucht, ist eine Eigenschaft des Dienstes — er sieht die
/// Mitgliedschaft und ist fertig — und kein Grund fuer `PUT`: ein Client
/// darf sich darauf nicht als Zusage der Methode verlassen.
///
/// `200` und nicht `201`: angelegt wird eine Mitgliedschaft, und ob sie
/// gerade entstand, unterscheidet diese Antwort nicht — dieselbe
/// Begruendung wie bei [`create_dm_channel`].
///
/// Antwortet mit der **Mitgliedschaft** und nicht mit dem Server, obwohl der
/// Dienst beides herausgibt. Das ist die bewusste Verengung: der Server
/// kommt beim Beitretenden ueber `GuildCreate` am Gateway an, und ein
/// Client ohne Gateway holt ihn mit der `guild_id`, die in dieser Antwort
/// steht. Beides zu schicken waere eine zweite Quelle fuer denselben
/// Server, und die beiden liefen beim naechsten Feld auseinander.
async fn redeem_invite<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(code): Path<String>,
    Json(body): Json<RedeemInviteBody>,
) -> Result<Json<MemberBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let (_, member) = state
        .chat
        .redeem_invite(&code, user.id, body.rules_accepted)
        .await?;
    rollen_dazu(&state, &member).await
}

/// Widerruft eine Einladung.
///
/// Am Code und nicht am Server, obwohl nur ein Verwalter des Servers darf:
/// der Code ist der Primaerschluessel, und eine zweite Angabe im Pfad waere
/// eine, die der Dienst ohnehin gegen die erste pruefen muesste. Wer kein
/// Verwalter ist, bekommt `404` auf die Einladung — ein `403` sagte ihm,
/// dass der Code zu einem Server gehoert, den er nicht verwalten darf, und
/// damit, dass er gilt.
///
/// Idempotent: ein zweiter Widerruf findet nichts mehr und sagt dasselbe.
async fn revoke_invite<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(code): Path<String>,
) -> Result<StatusCode, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    state.chat.revoke_invite(&code, user.id).await?;
    Ok(StatusCode::NO_CONTENT)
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

/// Sortiert die Kanalliste eines Servers um.
///
/// Antwortet mit der ganzen Liste, auf die der Aufrufer sehen darf, und
/// nicht nur mit den verschobenen Kanaelen: wer umsortiert, zeichnet danach
/// die Liste neu, und zwei Teilantworten zusammenzufuehren waere eine
/// Rechnung im Client, die der Server schon gemacht hat.
async fn reorder_channels<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(guild_id): Path<Snowflake>,
    Json(body): Json<Vec<ChannelPositionBody>>,
) -> Result<Json<Vec<ChannelBody>>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let positionen: Vec<ChannelPosition> = body
        .iter()
        .map(|p| ChannelPosition {
            id: p.id,
            position: p.position,
            parent_id: p.parent_id,
        })
        .collect();
    let channels = state
        .chat
        .reorder_channels(guild_id, user.id, &positionen)
        .await?;
    Ok(Json(channels.iter().map(ChannelBody::from).collect()))
}

/// Aendert einen Kanal — mit Server seine Felder, ohne Server den
/// Gruppennamen.
///
/// Die **eine** Verzweigung an `channel.guild_id` in dieser Schicht, und sie
/// steht hier, wo vorher `server_des_kanals` mit einem `Error::internal` als
/// Platzhalter stand: der Fall war nicht erreichbar, solange kein Weg einen
/// Kanal ohne Server anlegte. Jetzt ist er erreichbar, und es ist derselbe
/// REST-Pfad fuer dieselbe Absicht („dieser Kanal soll anders heissen") mit
/// zwei Wegen dahinter. Eine eigene Route fuer den Gruppennamen waere ein
/// zweiter Name fuer eine Sache, die der Client ohnehin an der Antwort
/// unterscheidet — `guild_id` fehlt dort.
///
/// Dass der Dienst dabei **nicht** mit einer 0 als Server weiterlaeuft, ist
/// der ganze Punkt: `Chat::update_channel` nimmt eine Gilde, prueft
/// Mitgliedschaft darin und verteilt an sie; mit einer 0 waere das
/// Mitgliedschaft im Server 0 und ein Subject `guild.0.meta`.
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
    let updated = match channel.guild_id {
        Some(guild_id) => {
            state
                .chat
                .update_channel(
                    channel_id,
                    guild_id,
                    user.id,
                    &ChannelAttrs {
                        name: &body.name,
                        topic: &body.topic,
                        position: body.position,
                        parent_id: body.parent_id,
                    },
                )
                .await?
        }
        // Von den vier Feldern wirkt hier nur `name`. Die anderen drei
        // stillschweigend zu uebernehmen waere die schlechtere Variante:
        // ein Kanal ohne Server hat kein Thema, steht in keiner Kategorie
        // und in keiner sortierten Liste, und ein `position`, das irgendwo
        // steht, waere eine Zusage, die keine Liste einloest.
        None => {
            state
                .chat
                .rename_group_dm(channel_id, user.id, &body.name)
                .await?
        }
    };
    Ok(Json(ChannelBody::from(&updated)))
}

/// Loescht einen Kanal in einem Server.
///
/// Ein Kanal **ohne** Server wird hier abgelehnt, und zwar mit `400` statt
/// mit dem `Error::internal`, das hier als Platzhalter stand: der Client
/// macht nichts falsch an seiner Technik, er nimmt den falschen Weg. Die
/// Abfrage darueber ist der Grund fuer dieses `400` und nicht Zierde:
/// [`Chat::delete_channel`] bekommt eine Gilden-ID genannt und vergleicht
/// sie, also antwortete es von sich aus `404` und der Hinweis auf den
/// richtigen Pfad fiele weg. Wer sie hier entfernt, nimmt den Hinweis mit.
/// Einen
/// Gruppen-DM **loescht** niemand — jeder Teilnehmer kann nur fuer sich
/// gehen, und das ist `DELETE /api/v1/channels/{id}/recipients/@me`. Ein
/// Loeschen durch einen Teilnehmer waere das Entfernen aller anderen mit,
/// also eine Rechtepruefung ohne Rechtesystem; geht der Letzte, raeumt der
/// Dienst den Kanal von selbst weg.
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
    let Some(guild_id) = channel.guild_id else {
        return Err(Error::invalid(
            "channel_id",
            "ein Kanal ohne Server wird nicht geloescht, sondern verlassen: \
             DELETE /api/v1/channels/{channel_id}/recipients/@me",
        )
        .into());
    };
    state
        .chat
        .delete_channel(channel_id, guild_id, user.id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ── Direktnachrichten ───────────────────────────────────────────────────

/// Meine Kanaele ohne Server, aeltester zuerst.
///
/// Eigene Route und nicht Teil von `GET /api/v1/users/@me/guilds`: diese
/// Kanaele gehoeren in keine Gilde, und sie unter einer einzusortieren waere
/// genau die Null-Server-ID, gegen die der ganze Schritt gebaut ist.
async fn my_dm_channels<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
) -> Result<Json<Vec<ChannelBody>>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let kanaele = state.chat.dm_channels_of(user.id).await?;
    Ok(Json(kanaele.iter().map(ChannelBody::from).collect()))
}

/// Legt einen Kanal ohne Server an: 1:1 oder Gruppe.
///
/// Genau **eines** der beiden Felder muss gesetzt sein. Beide zusammen sind
/// zwei Absichten in einem Koerper, und keines ist keine — in beiden Faellen
/// `400` mit dem Feldnamen, damit der Client weiss, welches er meinte.
///
/// `200` und nicht `201`, und zwar in **beiden** Faellen: der Aufruf ist
/// idempotent, und ob der Kanal gerade entstand oder schon bestand,
/// unterscheidet diese Antwort nicht. Ein `201` nur beim ersten Mal waere
/// ehrlicher, setzte aber voraus, dass der Handler es weiss — er muesste
/// die ID des Kanals gegen den Zeitpunkt dieser Anfrage rechnen, also eine
/// Snowflake auf Millisekunden auslegen, um einen Statuscode zu waehlen. Was
/// der Client braucht, ist der Kanal, und der steht in der Antwort.
async fn create_dm_channel<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Json(body): Json<CreateDmChannelBody>,
) -> Result<Json<ChannelBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let channel = match (body.recipient_id, body.recipient_ids.as_deref()) {
        (Some(_), Some(_)) => {
            return Err(Error::invalid(
                "recipient_id",
                "entweder recipient_id oder recipient_ids, nicht beides",
            )
            .into())
        }
        (Some(other), None) => state.chat.open_dm(user.id, other).await?,
        (None, Some(others)) => {
            state
                .chat
                .create_group_dm(user.id, others, &body.name)
                .await?
        }
        (None, None) => {
            return Err(Error::invalid(
                "recipient_id",
                "recipient_id fuer einen 1:1-Kanal oder recipient_ids fuer eine Gruppe",
            )
            .into())
        }
    };
    Ok(Json(ChannelBody::from(&channel)))
}

/// Nimmt einen eigenen Freund in einen Gruppenkanal auf.
///
/// `PUT` und nicht `POST`: der Aufruf ist idempotent — wer schon dabei ist,
/// bleibt dabei, und der Kanal kommt unveraendert zurueck.
///
/// Darf jeder Teilnehmer. Eine Besitzerrolle fuer Gruppen gibt es nicht:
/// Rollen gibt es nur in einem Server, und dieser Kanal hat keinen.
async fn add_dm_recipient<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path((channel_id, user_id)): Path<(Snowflake, Snowflake)>,
) -> Result<Json<ChannelBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let channel = state
        .chat
        .add_dm_recipient(channel_id, user.id, user_id)
        .await?;
    Ok(Json(ChannelBody::from(&channel)))
}

/// Verlaesst einen Gruppenkanal.
///
/// Nur `@me`: einen anderen hinauszuwerfen waere eine Rechtepruefung. Geht
/// der letzte Teilnehmer, loescht der Dienst den Kanal — an einen Kanal ohne
/// Teilnehmer kommt niemand mehr heran.
async fn leave_dm_channel<U, S, C>(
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
    state.chat.leave_dm(channel_id, user.id).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ── Nachrichten ─────────────────────────────────────────────────────────

/// Was eine Schreibanfrage traegt — egal, in welcher Form sie kam.
///
/// Die eine Stelle, an der JSON und multipart zusammenlaufen. Darunter gibt
/// es keinen Unterschied mehr: `Chat::send_message` sieht nicht, wie die
/// Anfrage aussah, und darf es nicht sehen — sonst entstuende dort je Form
/// ein eigener Pfad mit eigenen Pruefungen.
struct Schreibanfrage {
    content: String,
    nonce: String,
    attachments: Vec<NewAttachment>,
}

/// Schreibt eine Nachricht, mit oder ohne Anhaenge.
///
/// Zwei Formen, unterschieden am `Content-Type`; die Begruendung steht an
/// der Route. Warum der Fehlertyp hier `Response` ist und nicht wie sonst
/// `ApiError`: die Ablehnungen der beiden Extraktoren — unbrauchbares JSON,
/// ein multipart-Koerper ohne Begrenzung, ein Koerper ueber dem
/// `DefaultBodyLimit` — gehoeren axum, und sie bleiben es. Sie in
/// `problem+json` zu uebersetzen braucht einen eigenen Extraktor, der jede
/// Ablehnung abfaengt und auf Deutsch benennt; das ist die Entscheidung, die
/// an den Logo-Routen als bewusste Luecke steht, und sie wird hier nicht
/// nebenbei getroffen. Alles, was **dieser** Pfad und der Dienst darunter
/// ablehnen, ist weiter `problem+json`.
// `result_large_err`: eine `Response` ist 128 Byte, und clippy haette lieber
// eine `Box` darum. Nicht hier — der Fehlerweg eines Handlers *ist* eine
// Antwort, und eine zweite Belegung auf dem Weg nach draussen kauft nichts:
// axum legt die `Response` ohnehin gleich wieder aus.
#[allow(clippy::result_large_err)]
async fn create_message<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(channel_id): Path<Snowflake>,
    // `Request` muss der letzte Parameter sein: er verbraucht den Koerper,
    // und alles davor liest nur die Kopfzeilen.
    request: Request,
) -> Result<(StatusCode, Json<MessageBody>), Response>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let fehler = |e: Error| ApiError::from(e).into_response();

    // **Vor** dem Lesen des Koerpers. Ein Unangemeldeter soll keine 50 MiB
    // hochladen duerfen, nur damit danach `401` dasteht — die Rechte prueft
    // erst der Dienst, aber die Anmeldung kostet hier nichts.
    let (user, _) = authenticate(&state, &headers).await.map_err(fehler)?;

    let anfrage = if ist_multipart(&headers) {
        aus_multipart(request).await?
    } else {
        let Json(body) = Json::<CreateMessageBody>::from_request(request, &())
            .await
            .map_err(IntoResponse::into_response)?;
        Schreibanfrage {
            content: body.content,
            nonce: body.nonce,
            attachments: Vec::new(),
        }
    };

    let message = state
        .chat
        .send_message(
            channel_id,
            user.id,
            &anfrage.content,
            &anfrage.nonce,
            anfrage.attachments,
        )
        .await
        .map_err(fehler)?;
    Ok((StatusCode::CREATED, Json(MessageBody::from(&message))))
}

/// Ob der Koerper ein `multipart/form-data` ist.
///
/// Gefragt wird am `Content-Type` und nicht daran, ob der Koerper mit `--`
/// anfaengt: die Begrenzung (`boundary`) steht im Kopf, ohne sie ist ein
/// multipart-Koerper nicht zerlegbar. Das ist die **einzige** Stelle im
/// Projekt, an der ein vom Client behaupteter `Content-Type` etwas
/// entscheidet, und das ist kein Widerspruch zu „geprueft wird an den
/// magischen Bytes": hier entscheidet er ueber die **Form der Anfrage**,
/// nicht ueber die Art einer Datei. Wer `multipart` behauptet und JSON
/// schickt, bekommt einen Fehler und keinen Vorteil.
fn ist_multipart(headers: &HeaderMap) -> bool {
    headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|wert| wert.to_str().ok())
        // `starts_with` und nicht `==`: nach dem Medientyp folgt die
        // Begrenzung (`multipart/form-data; boundary=...`). Klein
        // geschrieben, weil ein Medientyp ohne Ruecksicht auf Gross- und
        // Kleinschreibung verglichen wird.
        .is_some_and(|wert| {
            wert.trim_start()
                .to_ascii_lowercase()
                .starts_with("multipart/form-data")
        })
}

/// Liest Text, Kennung und Dateien aus einem `multipart/form-data`.
///
/// Ein Teil ist ein **Anhang**, wenn er einen Dateinamen traegt, und sonst
/// ein Feld. Nicht am Feldnamen erkannt, und das ist Absicht: `file`,
/// `files`, `files[]` und `files[0]` sind vier Schreibweisen derselben
/// Sache, je nachdem, welche Bibliothek den Koerper gebaut hat. Ein Client,
/// der eine fuenfte waehlt, soll nicht an einer Namensliste scheitern.
///
/// Die Reihenfolge der Teile ist die Reihenfolge der Anhaenge. Eine
/// Nummerierung im Feldnamen auszuwerten waere die Alternative und eine
/// zweite Quelle fuer dieselbe Angabe — mit der Frage, was bei einer Luecke
/// in der Nummerierung gilt.
///
/// Die Zahl der Anhaenge wird hier **mitgezaehlt** und beim elften
/// abgebrochen, bevor seine Bytes gelesen werden. Die verbindliche Pruefung
/// steht trotzdem im Dienst (`Chat::send_message`): ein Aufrufer ohne Router
/// darf daran nicht vorbeikommen. Hier geht es nur darum, 50 MiB nicht
/// einzulesen, um sie danach wegzuwerfen.
// `result_large_err`: siehe [`create_message`].
#[allow(clippy::result_large_err)]
async fn aus_multipart(request: Request) -> Result<Schreibanfrage, Response> {
    let fehler = |e: Error| ApiError::from(e).into_response();

    let mut teile = Multipart::from_request(request, &())
        .await
        .map_err(IntoResponse::into_response)?;

    let mut content = String::new();
    let mut nonce = String::new();
    let mut attachments: Vec<NewAttachment> = Vec::new();

    while let Some(teil) = teile
        .next_field()
        .await
        .map_err(IntoResponse::into_response)?
    {
        let feld = teil.name().unwrap_or_default().to_owned();
        let dateiname = teil.file_name().map(ToOwned::to_owned);

        match dateiname {
            Some(dateiname) => {
                if attachments.len() >= ATTACHMENTS_MAX {
                    return Err(fehler(Error::invalid(
                        "attachments",
                        format!("hoechstens {ATTACHMENTS_MAX} Anhaenge"),
                    )));
                }
                let bytes = teil
                    .bytes()
                    .await
                    .map_err(IntoResponse::into_response)?
                    .to_vec();
                // Der `Content-Type` des Teils wird **nicht** gelesen. Die
                // Art kommt aus `rookery_files::sniff`, also aus den ersten
                // Bytes; ein Kopf, den der Hochladende setzt, hat damit
                // nichts zu sagen.
                attachments.push(NewAttachment {
                    filename: dateiname,
                    bytes,
                });
            }
            // Ein Feld ohne Dateinamen. Unbekannte Namen werden **still
            // uebergangen** und nicht abgelehnt: ein Browser-`FormData`
            // traegt gern ein Feld mehr mit, und eine Nachricht an einem
            // zusaetzlichen Formularfeld scheitern zu lassen hilft
            // niemandem. Was zaehlt, sind diese zwei.
            None => match feld.as_str() {
                "content" => {
                    content = teil.text().await.map_err(IntoResponse::into_response)?;
                }
                "nonce" => {
                    nonce = teil.text().await.map_err(IntoResponse::into_response)?;
                }
                _ => {}
            },
        }
    }

    Ok(Schreibanfrage {
        content,
        nonce,
        attachments,
    })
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

// ── Pins und Stummschalten ──────────────────────────────────────────────
//
// Alle fuenf Routen hier gelten fuer **Server-Kanaele genauso wie fuer
// Kanaele ohne Server**, und zwar ohne eine Verzweigung in diesem Modul: der
// Dienst prueft den Zugang mit `Chat::channel_access`, und die traegt beide
// Faelle schon. Das ist kein zusaetzliches Versprechen, sondern dieselbe
// Funktion an einer Stelle.

/// Pinnt eine Nachricht an.
///
/// `PUT` und nicht `POST`: der Aufruf ist idempotent — wer eine schon
/// angepinnte Nachricht anpinnt, bekommt sie unveraendert zurueck, und es
/// gibt kein zweites Ereignis.
///
/// Darf jeder, der den Kanal sehen darf: `VIEW_CHANNEL`, und mehr nicht.
/// Dass in einem Server eigentlich `MANAGE_MESSAGES` davorgehoerte, ist eine
/// benannte Luecke — die Begruendung steht an `Chat::pin_message`.
///
/// Dass die Nachricht wirklich in **diesem** Kanal liegt, prueft
/// `Chat::pin_message`, und die Antwort darauf ist 404. Die Begruendung steht
/// dort; hier genuegt: der Kanal im Pfad ist keine Zierde.
async fn pin_message<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path((channel_id, message_id)): Path<(Snowflake, Snowflake)>,
) -> Result<Json<MessageBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let message = state
        .chat
        .pin_message(channel_id, message_id, user.id, true)
        .await?;
    Ok(Json(MessageBody::from(&message)))
}

/// Loest einen Pin.
///
/// `204` und nicht die Nachricht: der Client hat sie, und was sich geaendert
/// hat, ist ein Bit, das er schon gesetzt hat. Das ist der Unterschied zum
/// Anpinnen — dort kommt die Nachricht zurueck, weil der Aufrufer sie
/// moeglicherweise aus der Pin-Liste gar nicht kennt.
///
/// Idempotent wie das Anpinnen: einen Pin zu loesen, den es nicht gibt, ist
/// kein Fehler.
async fn unpin_message<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path((channel_id, message_id)): Path<(Snowflake, Snowflake)>,
) -> Result<StatusCode, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    state
        .chat
        .pin_message(channel_id, message_id, user.id, false)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Die angepinnten Nachrichten eines Kanals, neueste zuerst.
///
/// Ohne Seitenangabe, anders als `GET /channels/{id}/messages`: die Pins
/// eines Kanals sind eine Handvoll und werden als Ganzes angezeigt. Kaeme
/// eine Grenze dafuer, stuende sie im Modell und nicht hier.
///
/// Derselben Zugangspruefung unterworfen wie die Nachrichten selbst, und das
/// ist der Punkt: sonst waere diese Route der zweite Weg, den Inhalt eines
/// fremden Kanals zu lesen.
async fn pins<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(channel_id): Path<Snowflake>,
) -> Result<Json<Vec<MessageBody>>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let gepinnt = state.chat.pins(channel_id, user.id).await?;
    Ok(Json(gepinnt.iter().map(MessageBody::from).collect()))
}

/// Setzt die persoenlichen Einstellungen des Anfragenden zu einem Kanal.
///
/// `PUT` und nicht `PATCH`: der Koerper sagt, wie es danach sein soll, und
/// bei genau einer Einstellung ist das dasselbe. Idempotent.
///
/// Zugang ueber `Chat::channel_access`, also 404 fuer jeden, der den Kanal
/// nicht sehen darf — und das ist nicht Formsache: sonst waere
/// „stummgeschaltet, ja/nein" eine Auskunft darueber, ob der Kanal
/// ueberhaupt existiert.
///
/// **Was das heute bewirkt, und was nicht:** es speichert eine Zeile. Es
/// gibt keine Push-Benachrichtigungen und keine Ungelesen-Zaehler, also
/// serverseitig nichts, was eine Stummschaltung unterdruecken koennte.
/// Wirksam wird sie allein dadurch, dass der Client den Kanal leiser
/// darstellt. Die ausfuehrliche Begruendung steht an
/// `Chat::set_channel_muted`.
async fn set_channel_settings<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(channel_id): Path<Snowflake>,
    Json(body): Json<UpdateChannelSettingsBody>,
) -> Result<Json<ChannelSettingsBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let einstellungen = state
        .chat
        .set_channel_muted(channel_id, user.id, body.muted)
        .await?;
    Ok(Json(ChannelSettingsBody::from(&einstellungen)))
}

/// Meine stummgeschalteten Kanaele, je als Dezimalstring.
///
/// Eine Liste von **IDs** und nicht von `ChannelSettingsBody`: gespeichert
/// sind hier nur die stummen Kanaele, `muted` waere also in jeder Zeile
/// `true` — ein Feld, das immer dasselbe sagt, ist schlechter als keines.
/// Die Einzelantwort auf `PUT .../settings` traegt es, weil dort beide Werte
/// vorkommen.
///
/// Die Liste mischt Kanaele aus Servern und Kanaele ohne Server, und das ist
/// richtig: die Einstellung gehoert dem Nutzer, nicht dem Server. Woher ein
/// Kanal kommt, weiss der Client aus seiner eigenen Kanalliste.
///
/// Ohne Zugangspruefung je Kanal — die Begruendung und die Luecke, die das
/// offen laesst, stehen an `Chat::muted_channels_of`.
async fn my_channel_settings<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
) -> Result<Json<Vec<Snowflake>>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    Ok(Json(state.chat.muted_channels_of(user.id).await?))
}

// ── Freundschaften ──────────────────────────────────────────────────────

/// Die eigenen Beziehungen: Freunde, ausstehende Anfragen, Blocks.
///
/// Alle vier Zustaende in einer Antwort, weil der Client sie ohnehin
/// zusammen anzeigt und drei Routen dieselben Zeilen dreimal lesen wuerden.
/// Welcher Reiter eine Zeile zeigt, entscheidet ihr `state`.
async fn relationships<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
) -> Result<Json<Vec<RelationshipBody>>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let beziehungen = state.chat.relationships_of(user.id).await?;
    Ok(Json(
        beziehungen.iter().map(RelationshipBody::from).collect(),
    ))
}

/// Stellt eine Freundschaftsanfrage an einen **exakten** Benutzernamen.
///
/// **Es gibt hier keine Suche**, und das ist Absicht und keine fehlende
/// Funktion: eine Namenssuche macht jeden Nutzer auffindbar, und wer den
/// Namen nicht genau kennt, soll niemanden finden. Kein Praefix, keine
/// Aehnlichkeit, keine Vorschlaege — nur der ganze Name.
///
/// Dass die Route einen Namen nimmt und der Dienst zwei IDen, ist der
/// Grund, warum dieser Handler laenger aussieht als die anderen:
/// `rookery_chat::Chat` kennt keine Nutzer, nur IDs, und das soll so
/// bleiben. Also wird hier nachgeschlagen und dort nur noch verglichen.
///
/// Ein unbekannter Name und ein Block geben **dieselbe** Antwort: 404 mit
/// demselben Text. Wer blockiert wurde, soll es nicht an einer anderen
/// Antwort merken.
async fn request_relationship<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Json(body): Json<CreateRelationshipBody>,
) -> Result<(StatusCode, Json<RelationshipBody>), ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let andere = state.auth.user_by_username(&body.username).await?;
    let beziehung = state.chat.request_friendship(user.id, andere.id).await?;
    Ok((
        StatusCode::CREATED,
        Json(RelationshipBody::from(&beziehung)),
    ))
}

/// Nimmt eine Freundschaftsanfrage an.
///
/// `PUT` und nicht `POST`: der Aufruf ist idempotent — zweimal annehmen
/// ergibt dieselbe Freundschaft und keinen Fehler.
async fn accept_relationship<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(user_id): Path<Snowflake>,
) -> Result<Json<RelationshipBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let beziehung = state.chat.accept_friendship(user.id, user_id).await?;
    Ok(Json(RelationshipBody::from(&beziehung)))
}

/// Lehnt eine Anfrage ab, nimmt eine eigene zurueck oder beendet eine
/// Freundschaft.
///
/// Alle drei auf **einer** Route, weil es alle drei derselbe Vorgang sind:
/// die Beziehung gibt es danach nicht mehr. Drei Routen dafuer waeren drei
/// Namen fuer eine Wirkung, und der Client muesste erst in seiner Liste
/// nachsehen, welche er nehmen darf.
///
/// Einen **Block** hebt diese Route nicht auf — dafuer gibt es
/// `DELETE /api/v1/users/@me/blocks/{user_id}`.
async fn remove_relationship<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(user_id): Path<Snowflake>,
) -> Result<StatusCode, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    state.chat.decline_friendship(user.id, user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Blockiert einen Nutzer.
///
/// Beendet eine bestehende Freundschaft und ausstehende Anfragen in beide
/// Richtungen. Der Blockierte erfaehrt es nicht: er bekommt kein Ereignis
/// ueber den Block, nur das Verschwinden der Beziehung, wenn eine bestand.
async fn block_user<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(user_id): Path<Snowflake>,
) -> Result<Json<RelationshipBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    let beziehung = state.chat.block_user(user.id, user_id).await?;
    Ok(Json(RelationshipBody::from(&beziehung)))
}

/// Hebt einen eigenen Block auf.
///
/// Eine Freundschaft, die vor dem Block bestand, kommt dadurch **nicht**
/// zurueck: danach ist zwischen den beiden nichts, und wer wieder befreundet
/// sein will, fragt neu.
async fn unblock_user<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    headers: HeaderMap,
    Path(user_id): Path<Snowflake>,
) -> Result<StatusCode, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    state.chat.unblock_user(user.id, user_id).await?;
    Ok(StatusCode::NO_CONTENT)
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

/// Stellt eine kurzlebig signierte Adresse fuer einen Anhang aus.
///
/// Das ist die Route, die `rookery_files::UrlSigner::sign` seit Schritt 4.3
/// erwartet hat. Ohne sie waere ein Anhang hochladbar und nicht lesbar:
/// `FilePurpose::Attachment` liefert nicht oeffentlich aus, also antwortet
/// `GET /files/{key}` ohne `exp` und `sig` mit `404` — und signieren kann
/// nur, wer das Geheimnis hat, also dieser Prozess und nicht der Client.
///
/// # Hier wird geprueft, nicht beim Ausliefern
///
/// Die ganze Rechtepruefung eines Anhangs steht in
/// `rookery_chat::Chat::attachment_access` und wird **hier** aufgerufen.
/// Das ist kein Zufall der Aufteilung, sondern die Bauart signierter
/// Adressen: die Adresse ist weitergebbar, wer sie hat, liest die Datei bis
/// zum Ablauf. Die Auslieferungsroute prueft darum nur die Signatur und
/// fragt nie nach Mitgliedschaft; sie koennte es auch nicht, denn sie
/// kennt den Kanal nicht.
///
/// # Warum der Client nicht einfach die Adresse aus der Nachricht bekommt
///
/// Weil sie dann im Ereignis stuende und im Resume-Puffer altern wuerde.
/// `rookery.v1.Attachment.url` bleibt genau deshalb leer; die Begruendung
/// steht dort und in `rookery-bus/src/delivery.rs`. Der Client haelt den
/// Schluessel, holt sich die Adresse, wenn er das Bild zeigen will, und
/// holt sie neu, wenn `expires_at_ms` vorbei ist.
///
/// # Was hier fehlt
///
/// **Kein Sammelweg.** Eine Nachrichtenliste mit zwanzig Bildern macht
/// zwanzig Anfragen. Richtig waere ein `POST` mit einer Liste von
/// Schluesseln oder ein Feld an der Nachrichtenliste, das die Adressen
/// mitbringt; beides ist eine Entscheidung ueber die Form der
/// Nachrichtenantwort und gehoert nicht in denselben Schritt wie die
/// Anhaenge selbst. Benannte Luecke, und bei fuenf Minuten Gueltigkeit
/// traegt der Zwischenspeicher des Clients sie fuer die Dauer eines
/// Blicks.
///
/// **Kein Ratelimit**, wie nirgends in Rookery. Hier faellt es besonders
/// auf: die Route ist billig, aber sie ist auch ein Weg, aus einem
/// Schluessel beliebig viele gueltige Adressen zu machen.
async fn attachment_url<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    Path((channel_id, raw_key)): Path<(Snowflake, String)>,
    headers: HeaderMap,
) -> Result<Json<AttachmentUrlBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let (user, _) = authenticate(&state, &headers).await?;
    // Ein unbrauchbarer Schluessel gibt `404` und nicht `400`, genau wie an
    // der Auslieferungsroute: beides heisst "diesen Anhang gibt es hier
    // nicht", und ein `400` saete die Auskunft, dass die Zeichenkette die
    // richtige Form hatte.
    let key = FileKey::parse(&raw_key).map_err(|_| Error::not_found("Datei"))?;
    state
        .chat
        .attachment_access(channel_id, &key, user.id)
        .await?;

    // Dieselbe Uhr wie beim Pruefen der Signatur und aus demselben Grund:
    // die eingesteckte `C` gehoert dem Anmeldedienst. Stimmten die beiden
    // nicht, waere jede frisch ausgestellte Adresse sofort abgelaufen oder
    // unbegrenzt gueltig.
    let expires_at_ms = rookery_auth::SystemClock
        .now_ms()
        .saturating_add(rookery_files::sign::TTL_MS);
    let sig = state.file_signer.sign(&key, expires_at_ms);
    Ok(Json(AttachmentUrlBody {
        url: format!("/files/{key}?exp={expires_at_ms}&sig={sig}"),
        expires_at_ms,
    }))
}

/// Die beiden Angaben, die eine Adresse zu einer signierten machen.
///
/// Beide als `String` und nicht als Zahl: ein `exp=heute` soll nicht die
/// Extraktion scheitern lassen, sonst antwortete die Route auf eine
/// unbrauchbare Signatur mit `400` und auf eine fehlende mit `404` — und
/// dieser Unterschied waere wieder ein Hinweis darauf, dass es die Datei
/// gibt. Umgerechnet wird im Handler, und jeder Fehler dabei fuehrt in
/// denselben `404` wie alles andere.
#[derive(serde::Deserialize)]
struct FileSignatureQuery {
    #[serde(default)]
    exp: Option<String>,
    #[serde(default)]
    sig: Option<String>,
}

/// Liefert eine hochgeladene Datei aus.
///
/// # Oeffentlich oder signiert — und warum das an der Datei haengt
///
/// Diese **eine** Route liefert beides aus. Ein Serverlogo und ein
/// Serverbanner gehen **ohne Anmeldung und ohne Signatur** heraus, und das
/// ist eine Entscheidung und kein Versehen: ein `<img src="...">` schickt
/// keinen `Authorization`-Kopf, Cookies gibt es in Rookery nicht, und ein
/// Logo sieht ohnehin jeder, der den Server sieht — auf der
/// Einladungsseite auch, wer ihn nicht sieht.
///
/// Alles andere braucht `?exp=<ms>&sig=<hmac>`. Ob eine Datei zu „alles
/// andere" gehoert, steht an der Datei und nicht an der Route
/// (`rookery_files::FilePurpose::public_delivery`). Die Route
/// signaturpflichtig zu machen waere kein Fortschritt: ein Logo, das nur
/// mit einer Adresse laedt, die in Minuten ablaeuft, bricht jede
/// Einladungsseite und jeden Zwischenspeicher.
///
/// # Was die Signatur kostet und was sie nicht kauft
///
/// Das gehoert hierher und nicht in einen Werbetext, weil es sonst als
/// „Rechtepruefung" gelesen wird:
///
/// * **Sie ist weitergebbar.** Wer die Adresse hat, liest die Datei bis zum
///   Ablauf, auch ohne Mitgliedschaft. Geprueft wird dort, wo die Adresse
///   ausgegeben wird, nicht hier. Dieselbe Zusage macht Discord auch.
/// * **`immutable` bleibt richtig, kostet aber je Zeitfenster eine Kopie.**
///   Der Inhalt unter einem Schluessel kann sich nicht aendern, die Adresse
///   aendert sich aber mit `exp` — ein Zwischenspeicher haelt damit je
///   Fenster einen Eintrag fuer dieselben Bytes. Der Tausch ist bewusst:
///   kurzes Fenster heisst wenig Schaden bei einer weitergegebenen Adresse
///   und viele Eintraege, langes umgekehrt.
/// * **Die eigene, Cookie-lose Auslieferungsdomaene fehlt.** Sie gehoert
///   zur Entscheidung (`rookery-docs/docs/08-sicherheit-recht.md`, §8.3):
///   eine ausgelieferte Datei soll nicht im Ursprung der Anwendung landen.
///   Das ist aber eine Betriebsfrage — zweites Zertifikat, zweiter Name im
///   Compose-Stack, CORS — und auf der Maschine, auf der dieser Schritt
///   entstand, nicht pruefbar, weil dort keine Container-Laufzeit laeuft.
///   Benannte Luecke; solange sie offen ist, traegt
///   `default-src 'none'; sandbox` den Rest.
/// * **Kein Orakel mehr fuer private Dateien, weiter eines fuer
///   oeffentliche.** Weil der Schluessel der Inhalt ist, konnte bisher
///   jeder, der eine Datei besitzt, pruefen, ob sie in dieser Rookery schon
///   einmal hochgeladen wurde. Fuer Logos bleibt das so — die sind
///   oeffentlich.
///
/// **Verworfen: die Datei durch eine gepruefte Route mit Bearer-Token
/// ausliefern.** Ehrlicher, weil dann wirklich Rechte gelten und die
/// Adresse nicht weitergebbar ist. Aber `<img src>` kann sie nicht
/// aufrufen: der Client muesste jedes Bild per `fetch` holen, in einen Blob
/// legen und eine `blob:`-Adresse setzen. Das bricht den Zwischenspeicher
/// des Browsers vollstaendig und laedt jedes Bild bei jedem Seitenaufbau
/// neu — bei einer Bildergalerie in einem Kanal der Unterschied zwischen
/// benutzbar und nicht.
///
/// # Warum `404` und nicht `403`
///
/// Eine fehlende, abgelaufene oder falsche Signatur gibt **genau dieselbe**
/// Antwort wie ein Schluessel, den niemand abgelegt hat: `404` mit
/// demselben `problem+json` und demselben `code`. Das ist nicht nur die
/// Hausregel „404 statt 403, damit die Antwort nicht verraet, dass es die
/// Sache gibt" — hier ist es der halbe Zweck der Uebung. Wer einen
/// Schluessel bilden kann, hat die Bytes; was ein `403` ihm sagen wuerde,
/// ist „diese Bytes liegen in dieser Rookery", und genau diese Frage soll
/// unbeantwortbar werden. Ein eigener Fehlercode fuer „Signatur
/// abgelaufen" waere dasselbe Orakel in hoeflicher Form.
///
/// Der Client braucht die Auskunft auch nicht: `exp` steht in der Adresse,
/// die er selbst haelt — er sieht am eigenen Wert, dass sie alt ist, und
/// holt eine neue. Warum eine Signatur wirklich scheiterte, steht im
/// Protokoll des Servers.
async fn file<U, S, C>(
    State(state): State<AppState<U, S, C>>,
    Path(raw): Path<String>,
    Query(signatur): Query<FileSignatureQuery>,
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

    // Die Signaturpruefung steht **vor** dem ETag und dem 304: sonst
    // bekaeme eine Anfrage ohne Signatur mit passendem `If-None-Match` ein
    // 304, und damit die Auskunft, dass die Datei existiert und sich nicht
    // geaendert hat.
    if !datei.public_delivery {
        // Die Uhr ist hier die des Systems und nicht die eingesteckte `C`:
        // die gehoert dem Anmeldedienst, und sie von aussen erreichbar zu
        // machen waere eine Aenderung an `rookery-auth` fuer eine Zeile.
        // Was damit nicht pruefbar ist, ist das Ablaufen in der Zukunft —
        // das prueft der Test der Signatur selbst, dem die Zeit ein
        // Parameter ist.
        let jetzt = rookery_auth::SystemClock.now_ms();
        let gueltig = match (signatur.exp.as_deref(), signatur.sig.as_deref()) {
            (Some(exp), Some(sig)) => match exp.parse::<u64>() {
                Ok(exp) => state.file_signer.verify(&key, exp, sig, jetzt),
                // Ein `exp`, das keine Zahl ist, ist keine abgelaufene
                // Signatur, sondern gar keine.
                Err(_) => Err(rookery_files::SignatureError::Mismatch),
            },
            // Nur eine der beiden Angaben ist dasselbe wie keine.
            _ => Err(rookery_files::SignatureError::Mismatch),
        };
        if let Err(e) = gueltig {
            // Auf `debug` und nicht auf `warn`: eine abgelaufene Adresse ist
            // der Normalfall eines Clients, der sie zu lange gehalten hat,
            // und ein Protokoll, das bei jedem alten Bild warnt, wird nicht
            // gelesen.
            tracing::debug!(
                key = %key,
                fehler = %e,
                "Datei ohne gueltige Signatur angefragt",
            );
            return Err(Error::not_found("Datei").into());
        }
    }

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

/// Die Mitgliedschaft samt ihren Rollen, wenn der Dienst die Mitgliedschaft
/// schon herausgegeben hat.
///
/// Das Gegenstueck zu [`mitgliedsantwort`], und genau in der anderen
/// Richtung: dort kommt die Rollenliste aus dem Aufruf und die
/// Mitgliedschaft aus dem Speicher, hier umgekehrt. `timeout_member`,
/// `clear_timeout` und `redeem_invite` geben eine `GuildMember` zurueck und
/// keine Rollen, weil sie an den Rollen nichts geaendert haben — und
/// `MemberBody` traegt beide Haelften, weil das die Form ist, die der Client
/// in seinem Zustand fuehrt.
///
/// Zwei Helfer und nicht einer mit zwei `Option`-Parametern: der waere eine
/// Verzweigung an der Aufrufstelle, nur unsichtbar, und er laedt in jedem
/// Fall die Haelfte nach, die der Aufrufer schon hatte.
///
/// Die Rollen werden nachgelesen und nicht als leer angenommen: ein frisch
/// Beigetretener hat nur `@everyone` und damit eine leere Liste — aber der
/// zweite, idempotente Aufruf von `redeem_invite` trifft ein Mitglied, das
/// welche haben kann, und eine Antwort, die sie dann verschweigt, luegt.
async fn rollen_dazu<U, S, C>(
    state: &AppState<U, S, C>,
    member: &rookery_chat::GuildMember,
) -> Result<Json<MemberBody>, ApiError>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let role_ids = state
        .chat
        .member_roles(member.guild_id, member.user_id)
        .await?;
    Ok(Json(MemberBody::new(member, role_ids)))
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
