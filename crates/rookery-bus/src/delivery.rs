//! Was auf dem Bus liegt.

use rookery_chat::model::{Channel, ChannelKind, Guild, Message, Overwrite, OverwriteKind, Role};
use rookery_chat::{Audience, Event};
use rookery_files::FileKey;
use rookery_proto::v1;

use crate::subject;

/// Ein Ereignis, wie es einen Knoten erreicht.
#[derive(Debug, Clone, PartialEq)]
pub struct Delivery {
    /// Wen es betrifft — aus dem Subject gelesen, nicht aus der Nutzlast.
    pub audience: Audience,
    /// Das Ereignis in Drahtform, ohne Sequenznummer.
    pub dispatch: v1::Dispatch,
}

/// Baut die Lieferung aus Subject und Nutzlast.
///
/// Beide Busse gehen hier durch, auch der im Arbeitsspeicher, der nichts
/// kodiert und nichts verschickt. Das ist Absicht und dieselbe Lehre wie
/// beim Resume-Puffer: so treffen sie **dieselbe** Entscheidung und nicht
/// zwei gleich gemeinte.
#[must_use]
pub fn delivery(subject: &str, dispatch: v1::Dispatch) -> Option<Delivery> {
    Some(Delivery {
        audience: subject::audience(subject)?,
        dispatch,
    })
}

/// Die Drahtform eines Ereignisses — ohne Sequenznummer.
///
/// Hier und nur hier treffen Domaenenmodell und Drahtform aufeinander. Die
/// Felder, die das Schema schon hat und der Dienst noch nicht fuellt —
/// Anhaenge, Embeds, Reaktionen, Erwaehnungen, `edited_at_ms` —, bleiben
/// leer; jedes davon ist ein eigener Schritt.
///
/// Die Nummer ist je Sitzung eine andere und entsteht erst, wenn das
/// Gateway den Rahmen fuer *seinen* Socket baut. Darum traegt der Bus
/// `Dispatch` und nicht `Frame`: in Drahtform gebracht wird ein Ereignis
/// einmal, beim Veroeffentlichen, und jede Sitzung setzt nur ihre Nummer
/// davor.
#[must_use]
pub fn dispatch(event: &Event) -> v1::Dispatch {
    // Ohne Wildcard-Zweig, auch wenn er kuerzer waere: ein neues Ereignis im
    // Domaenenmodell soll hier einen Uebersetzungsfehler ergeben und nicht
    // still unverschickt bleiben.
    let payload = match event {
        Event::MessageCreate(m) => v1::dispatch::Event::MessageCreate(message(m)),
        Event::GuildCreate(g) => v1::dispatch::Event::GuildCreate(guild(g)),
        Event::GuildUpdate(g) => v1::dispatch::Event::GuildUpdate(guild_update(g)),
        Event::GuildDelete(g) => v1::dispatch::Event::GuildDelete(guild_delete(g)),
        Event::ChannelCreate(c) => v1::dispatch::Event::ChannelCreate(channel(c)),
        Event::ChannelUpdate(c) => v1::dispatch::Event::ChannelUpdate(channel_update(c)),
        Event::ChannelDelete(c) => v1::dispatch::Event::ChannelDelete(channel_delete(c)),
        Event::RoleCreate(r) => v1::dispatch::Event::RoleCreate(role(r)),
        Event::RoleUpdate(r) => v1::dispatch::Event::RoleUpdate(role(r)),
        Event::RoleDelete { guild_id, role_id } => {
            v1::dispatch::Event::RoleDelete(v1::RoleDelete {
                guild_id: guild_id.raw(),
                id: role_id.raw(),
            })
        }
        Event::MemberRolesUpdate {
            guild_id,
            user_id,
            role_ids,
        } => v1::dispatch::Event::MemberRolesUpdate(v1::MemberRoles {
            guild_id: guild_id.raw(),
            user_id: user_id.raw(),
            role_ids: role_ids.iter().map(|id| id.raw()).collect(),
        }),
        Event::ChannelOverwritesUpdate {
            guild_id,
            channel_id,
            overwrites,
        } => v1::dispatch::Event::ChannelOverwritesUpdate(v1::ChannelOverwrites {
            guild_id: guild_id.raw(),
            channel_id: channel_id.raw(),
            overwrites: overwrites.iter().map(overwrite).collect(),
        }),
    };
    v1::Dispatch {
        event: Some(payload),
    }
}

/// Eine Nachricht in der Drahtform.
fn message(m: &Message) -> v1::Message {
    v1::Message {
        id: m.id.raw(),
        channel_id: m.channel_id.raw(),
        guild_id: m.guild_id.raw(),
        author_id: m.author_id.raw(),
        kind: v1::MessageKind::Default as i32,
        content: m.content.clone(),
        nonce: m.nonce.clone(),
        ..v1::Message::default()
    }
}

/// Eine Gilde in der Drahtform.
fn guild(g: &Guild) -> v1::Guild {
    v1::Guild {
        id: g.id.raw(),
        name: g.name.clone(),
        owner_id: g.owner_id.raw(),
        description: g.description.clone(),
        icon: bild(g.icon.as_ref()),
        banner: bild(g.banner.as_ref()),
    }
}

/// Eine geaenderte Gilde in der Drahtform.
///
/// Eigene Nachricht und nicht `Guild`, weil eine Aenderung nur die Felder
/// traegt, die sich aendern koennen: `owner_id` gehoert nicht dazu, solange
/// es keine Eigentumsuebergabe gibt. Eine volle `Guild` zu schicken waere
/// die Zusage, dass jedes Feld darin aktuell ist.
///
/// Logo und Banner gehoeren dagegen hierher: sie aendern sich, und es gibt
/// darum kein eigenes Ereignis fuer sie — die Begruendung steht an den
/// Feldern in `gateway.proto`.
fn guild_update(g: &Guild) -> v1::GuildUpdate {
    v1::GuildUpdate {
        id: g.id.raw(),
        name: g.name.clone(),
        description: g.description.clone(),
        icon: bild(g.icon.as_ref()),
        banner: bild(g.banner.as_ref()),
    }
}

/// Ein Dateischluessel in Drahtform: der Leerstring heisst „keiner".
///
/// Vergleichbar mit [`eltern`], wo 0 „keine Kategorie" heisst — aber mit
/// dem Leerstring und nicht mit einer Null, weil ein Schluessel kein
/// Zahlenwert ist. Er ist 64 Hexzeichen lang, und der Leerstring ist keine
/// gueltige Form davon; `optional` auf dem Draht waere darum ein
/// zusaetzliches Feld fuer eine Unterscheidung, die die Form schon traegt.
fn bild(key: Option<&FileKey>) -> String {
    key.map(FileKey::as_str).unwrap_or_default().to_owned()
}

/// Eine geloeschte Gilde in der Drahtform — nur die ID.
fn guild_delete(g: &Guild) -> v1::GuildDelete {
    v1::GuildDelete { id: g.id.raw() }
}

/// Ein Kanal in der Drahtform.
fn channel(c: &Channel) -> v1::Channel {
    v1::Channel {
        id: c.id.raw(),
        guild_id: c.guild_id.raw(),
        kind: channel_kind(c.kind) as i32,
        name: c.name.clone(),
        topic: c.topic.clone(),
        parent_id: eltern(c),
        position: c.position,
    }
}

/// Ein geaenderter Kanal in der Drahtform.
fn channel_update(c: &Channel) -> v1::ChannelUpdate {
    v1::ChannelUpdate {
        id: c.id.raw(),
        guild_id: c.guild_id.raw(),
        kind: channel_kind(c.kind) as i32,
        name: c.name.clone(),
        topic: c.topic.clone(),
        parent_id: eltern(c),
        position: c.position,
    }
}

/// Ein geloeschter Kanal in der Drahtform.
///
/// Die Gilde steht mit dabei, obwohl das Subject sie schon nennt: ein
/// Client, der das Ereignis aus dem Resume-Puffer liest, hat das Subject
/// nicht mehr zur Hand.
fn channel_delete(c: &Channel) -> v1::ChannelDelete {
    v1::ChannelDelete {
        id: c.id.raw(),
        guild_id: c.guild_id.raw(),
    }
}

/// Die Kategorie in Drahtform: 0 bedeutet keine.
///
/// Auf dem Draht steht `fixed64` und nicht `optional`, weil eine ID nie 0
/// sein kann — der Snowflake traegt immer einen Zeitanteil. Die Null ist
/// damit eindeutig und kostet kein zusaetzliches Feld.
fn eltern(c: &Channel) -> u64 {
    c.parent_id.map_or(0, |id| id.raw())
}

/// Eine Rolle in der Drahtform.
///
/// `created_at_ms` gibt es auf dem Draht nicht: der Zeitpunkt steckt in der
/// Snowflake, und zweimal dasselbe zu uebertragen heisst, zwei Wahrheiten zu
/// haben.
fn role(r: &Role) -> v1::Role {
    v1::Role {
        id: r.id.raw(),
        guild_id: r.guild_id.raw(),
        name: r.name.clone(),
        color: r.color,
        position: r.position,
        permissions: r.permissions.bits(),
    }
}

/// Eine Kanal-Ueberschreibung in der Drahtform.
fn overwrite(o: &Overwrite) -> v1::PermissionOverwrite {
    v1::PermissionOverwrite {
        channel_id: o.channel_id.raw(),
        kind: overwrite_kind(o.kind) as i32,
        target_id: o.target_id.raw(),
        allow: o.allow.bits(),
        deny: o.deny.bits(),
    }
}

/// Die Art einer Ueberschreibung in der Drahtform.
///
/// Wie bei [`channel_kind`]: die Zahlen sind auf beiden Seiten dieselben, die
/// Umrechnung steht trotzdem ausgeschrieben da, damit ein neuer Wert in einem
/// der beiden Enums einen Uebersetzungsfehler ergibt und nicht eine stille
/// Falschabbildung. Hier waere eine Falschabbildung besonders teuer — sie
/// liesse eine Ueberschreibung auf das falsche Ziel wirken, also Rechte auf
/// einen Nutzer statt auf eine Rolle oder umgekehrt.
const fn overwrite_kind(kind: OverwriteKind) -> v1::OverwriteKind {
    match kind {
        OverwriteKind::Role => v1::OverwriteKind::Role,
        OverwriteKind::Member => v1::OverwriteKind::Member,
    }
}

/// Die Kanalart in der Drahtform.
///
/// Die Zahlen sind auf beiden Seiten dieselben; die Umrechnung steht
/// trotzdem ausgeschrieben da, damit ein neuer Wert in einem der beiden
/// Enums einen Uebersetzungsfehler ergibt und nicht eine stille
/// Falschabbildung.
const fn channel_kind(kind: ChannelKind) -> v1::ChannelKind {
    match kind {
        ChannelKind::Text => v1::ChannelKind::Text,
        ChannelKind::Voice => v1::ChannelKind::Voice,
        ChannelKind::Category => v1::ChannelKind::Category,
    }
}

#[cfg(test)]
mod tests {
    use rookery_chat::Permissions;
    use rookery_id::Snowflake;

    use super::*;

    fn id(n: u16) -> Snowflake {
        Snowflake::from_parts(1_767_225_600_000, 1, n).unwrap()
    }

    #[test]
    fn eine_lieferung_nimmt_den_empfaengerkreis_aus_dem_subject() {
        let d = dispatch(&Event::GuildCreate(Guild {
            id: id(3),
            name: "Die Kraehen".to_owned(),
            owner_id: id(1),
            description: String::new(),
            icon: None,
            banner: None,
        }));
        let geliefert = delivery(&subject::meta(id(3)), d.clone()).unwrap();
        assert_eq!(geliefert.audience, Audience::Guild(id(3)));
        assert_eq!(geliefert.dispatch, d);
    }

    #[test]
    fn ein_fremdes_subject_ergibt_keine_lieferung() {
        assert!(delivery("etwas.anderes", v1::Dispatch::default()).is_none());
    }

    #[test]
    fn eine_rolle_kommt_vollstaendig_in_die_drahtform() {
        let mut r = Role::everyone(id(3));
        r.permissions = Permissions::VIEW_CHANNEL.union(Permissions::SEND_MESSAGES);
        let Some(v1::dispatch::Event::RoleCreate(w)) =
            dispatch(&Event::RoleCreate(r.clone())).event
        else {
            panic!("falsche Drahtform");
        };
        assert_eq!(w.id, r.id.raw());
        assert_eq!(w.guild_id, r.guild_id.raw());
        assert_eq!(w.name, r.name);
        assert_eq!(w.color, r.color);
        assert_eq!(w.position, r.position);
        // Die Rechte sind eine Zahl und keine Liste: ginge hier ein Bit
        // verloren, hiesse das stillschweigend weniger Rechte.
        assert_eq!(w.permissions, r.permissions.bits());
    }

    #[test]
    fn eine_geloeschte_rolle_traegt_nur_ihre_beiden_ids() {
        let Some(v1::dispatch::Event::RoleDelete(w)) = dispatch(&Event::RoleDelete {
            guild_id: id(3),
            role_id: id(5),
        })
        .event
        else {
            panic!("falsche Drahtform");
        };
        assert_eq!(w.guild_id, id(3).raw());
        assert_eq!(w.id, id(5).raw());
    }

    #[test]
    fn die_rollen_eines_mitglieds_gehen_vollstaendig_und_in_der_reihenfolge() {
        let Some(v1::dispatch::Event::MemberRolesUpdate(w)) = dispatch(&Event::MemberRolesUpdate {
            guild_id: id(3),
            user_id: id(7),
            role_ids: vec![id(5), id(6)],
        })
        .event
        else {
            panic!("falsche Drahtform");
        };
        assert_eq!(w.guild_id, id(3).raw());
        assert_eq!(w.user_id, id(7).raw());
        assert_eq!(w.role_ids, vec![id(5).raw(), id(6).raw()]);
    }

    #[test]
    fn eine_ueberschreibung_behaelt_ihr_ziel_und_ihre_drei_zustaende() {
        let o = Overwrite {
            channel_id: id(2),
            kind: OverwriteKind::Member,
            target_id: id(7),
            allow: Permissions::SEND_MESSAGES,
            deny: Permissions::VIEW_CHANNEL,
        };
        let Some(v1::dispatch::Event::ChannelOverwritesUpdate(w)) =
            dispatch(&Event::ChannelOverwritesUpdate {
                guild_id: id(3),
                channel_id: id(2),
                overwrites: vec![o.clone()],
            })
            .event
        else {
            panic!("falsche Drahtform");
        };
        assert_eq!(w.guild_id, id(3).raw());
        assert_eq!(w.channel_id, id(2).raw());
        let [eine] = w.overwrites.as_slice() else {
            panic!("genau eine erwartet");
        };
        assert_eq!(eine.target_id, o.target_id.raw());
        // Die Art entscheidet, auf wen die Ueberschreibung wirkt: Rolle und
        // Mitglied zu verwechseln hiesse, Rechte am falschen Ziel zu aendern.
        assert_eq!(eine.kind, v1::OverwriteKind::Member as i32);
        assert_eq!(eine.allow, o.allow.bits());
        assert_eq!(eine.deny, o.deny.bits());
    }

    #[test]
    fn jede_art_einer_ueberschreibung_hat_ihre_eigene_zahl() {
        // Ausgeschrieben, damit ein Dreher zwischen den beiden auffaellt und
        // nicht erst dann, wenn jemand Rechte am falschen Ziel bekommt.
        assert_eq!(overwrite_kind(OverwriteKind::Role), v1::OverwriteKind::Role);
        assert_eq!(
            overwrite_kind(OverwriteKind::Member),
            v1::OverwriteKind::Member
        );
        // Dieselben Zahlen wie in der Datenbankspalte — das ist die Zusage,
        // auf die sich `OverwriteKind::as_db` beruft.
        assert_eq!(
            i32::from(OverwriteKind::Role.as_db()),
            v1::OverwriteKind::Role as i32
        );
        assert_eq!(
            i32::from(OverwriteKind::Member.as_db()),
            v1::OverwriteKind::Member as i32
        );
    }
}
