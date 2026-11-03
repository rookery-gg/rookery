//! Die REST-API unter `/api/v1`.
//!
//! Zustandslos: alles, was zwischen zwei Anfragen bestehen bleibt, liegt im
//! Speicher hinter [`rookery_auth`]. Darum kann jede Instanz jede Anfrage
//! beantworten, und darum ist der Router ueber den Speicher generisch.
//!
//! Rollen, Zuweisungen und Kanal-Ueberschreibungen sind hier, die Pruefungen
//! dazu aber nicht: die stecken in `rookery_chat::Chat`, und ein Handler, der
//! selbst ein Recht prueft, waere eine zweite Stelle, an der ueber `403` und
//! `404` entschieden wird.
//!
//! Noch nicht hier, aus der Reihenfolge der Roadmap: Bearbeiten und
//! Loeschen von Nachrichten, Reaktionen, Anhaenge — und die Ratelimits. Die
//! Limits brauchen Redis, weil ein Token-Bucket je Instanz kein Limit ist,
//! sondern eines mal Zahl der Instanzen.
//!
//! Hinein in einen Server kommt man **nur** ueber
//! `POST /api/v1/invites/{code}`. Das `POST` auf
//! `/api/v1/guilds/{id}/members/@me` gab es bis zu den Einladungen und ist
//! mit ihnen weg: zwei Wege hinein sind keine Grenze. Die Begruendung steht
//! am Router.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod dto;
mod routes;
mod state;

pub use dto::{
    ChannelBody, ChannelPermissionsBody, CreateChannelBody, CreateGuildBody, CreateMessageBody,
    CreateRoleBody, GuildBody, GuildTemplateBody, LoginBody, LoginResponse, MemberBody,
    MessageBody, OverwriteBody, OverwriteKindQuery, PageQuery, PatchRoleBody, PermissionsBody,
    PutOverwriteBody, RegisterBody, RoleBody, RolePositionBody, RoleViewBody, TemplateCategoryBody,
    UserBody,
};
pub use routes::router;
pub use state::AppState;
