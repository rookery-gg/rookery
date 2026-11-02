//! Was auf dem Bus liegt.

use rookery_chat::model::{Channel, ChannelKind, Guild, Message};
use rookery_chat::relationship::{Relationship, RelationshipState};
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
/// Anhaenge, Embeds, Reaktionen, `edited_at_ms`, `reply_to`, `thread_id`,
/// `webhook_id` und `mention_roles` —, bleiben leer; jedes davon ist ein
/// eigener Schritt.
///
/// **Erwaehnungen und `flags` gehoeren nicht mehr dazu**: `mentions` (Feld
/// 12) und das Bit `MESSAGE_FLAG_PINNED` in `flags` (Feld 7) fuellt der
/// Dienst, und [`message`] traegt sie. Dass dort `..v1::Message::default()`
/// steht, heisst nicht, dass ein neues Feld sich von selbst fuellt — es
/// heisst das Gegenteil: es bleibt still leer. Wer hier ein Feld hinzufuegt,
/// muss es ausschreiben.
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
        // Beide tragen den **ganzen** Kanal und nicht `ChannelUpdate`: bei
        // einem Kanal ohne Server aendert sich auch die Teilnehmerliste, und
        // die traegt nur `Channel`. Dass es ueberhaupt zwei eigene Felder
        // sind und nicht `channel_create`/`channel_update`, steht am Oneof in
        // `gateway.proto`.
        Event::DmChannelCreate(c) => v1::dispatch::Event::DmChannelCreate(channel(c)),
        Event::DmChannelUpdate(c) => v1::dispatch::Event::DmChannelUpdate(channel(c)),
        Event::RelationshipUpdate(r) => {
            v1::dispatch::Event::RelationshipUpdate(relationship_update(r))
        }
        Event::RelationshipDelete { user_id, other_id } => {
            v1::dispatch::Event::RelationshipDelete(v1::RelationshipDelete {
                user_id: user_id.raw(),
                other_id: other_id.raw(),
            })
        }
        // Traegt nicht die ganze Nachricht: geaendert hat sich ein Bit. Die
        // Begruendung steht am Ereignis und an `MessagePinUpdate` in
        // `message.proto`.
        Event::MessagePinUpdate {
            message_id,
            channel_id,
            pinned,
        } => v1::dispatch::Event::MessagePinUpdate(v1::MessagePinUpdate {
            message_id: message_id.raw(),
            channel_id: channel_id.raw(),
            pinned: *pinned,
        }),
        // `user_id` faellt hier **weg**, und das ist kein Vergessen: dieses
        // Ereignis geht nur an den Nutzer selbst, seine ID steht also schon
        // im Subject (`user.<id>`). Im Domaenenereignis steht sie, damit
        // `subject()` das Subject daraus ableiten kann statt aus dem
        // Empfaengerkreis — die Begruendung steht an
        // `Event::ChannelSettingsUpdate`.
        Event::ChannelSettingsUpdate {
            channel_id, muted, ..
        } => v1::dispatch::Event::ChannelSettingsUpdate(v1::ChannelSettingsUpdate {
            channel_id: channel_id.raw(),
            muted: *muted,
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
        guild_id: server(m.guild_id),
        author_id: m.author_id.raw(),
        // Immer `Default`: Systemnachrichten gibt es nicht, und
        // `MESSAGE_KIND_PIN` erzeugt dieser Dienst nicht — die Begruendung
        // steht am Enum in `message.proto`.
        kind: v1::MessageKind::Default as i32,
        content: m.content.clone(),
        flags: flags(m),
        // In der Reihenfolge des Textes und ohne Doppelte, so wie der Dienst
        // sie gelesen hat. `mention_roles` (Feld 13) bleibt leer: Rollen
        // gibt es nicht, und `@everyone` ist ein Recht.
        mentions: m.mentions.iter().map(|id| id.raw()).collect(),
        nonce: m.nonce.clone(),
        ..v1::Message::default()
    }
}

/// Das Bitfeld einer Nachricht — heute traegt es genau ein Bit.
///
/// Eigene Funktion und nicht ein `if` in [`message`], aus demselben Grund,
/// aus dem [`server`] und [`eltern`] eigene sind: das ist die **eine**
/// Umrechnungsstelle nach draussen. Das naechste Bit —
/// `MESSAGE_FLAG_EDITED`, sobald es ein Bearbeiten gibt — kommt hier dazu
/// und nirgends sonst, und ein zweiter Ort fuer dasselbe Feld waere der Weg,
/// auf dem ein `|` das andere Bit wegnimmt.
///
/// `as u32` auf den Enum-Wert und nicht die Zahl 1 ausgeschrieben: der Wert
/// steht in `message.proto`, und eine zweite Quelle dafuer waere eine
/// Konstante, die sich davon loest.
fn flags(m: &Message) -> u32 {
    let mut bits = 0_u32;
    if m.pinned {
        bits |= v1::MessageFlag::Pinned as u32;
    }
    bits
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
        guild_id: server(c.guild_id),
        kind: channel_kind(c.kind) as i32,
        name: c.name.clone(),
        topic: c.topic.clone(),
        parent_id: eltern(c),
        position: c.position,
        // Bei einem Server-Kanal ist die Liste leer, und das ist die
        // Aussage: dieser Kanal hat keine eigenen Teilnehmer, er hat die
        // Mitglieder seines Servers.
        recipient_ids: c.recipients.iter().map(|id| id.raw()).collect(),
    }
}

/// Ein geaenderter Kanal in der Drahtform.
fn channel_update(c: &Channel) -> v1::ChannelUpdate {
    v1::ChannelUpdate {
        id: c.id.raw(),
        guild_id: server(c.guild_id),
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
        guild_id: server(c.guild_id),
    }
}

/// Eine Beziehung in der Drahtform.
///
/// `user_id` ist der Empfaenger, und das ist nicht nur Konvention: eine
/// Beziehung ist zwei Zeilen, eine pro Richtung, und jede Seite bekommt
/// **ihre**. Wer das Feld als „der eine" liest und `other_id` als „der
/// andere", zeigt dem Fragenden eine eingehende Anfrage an sich selbst.
fn relationship_update(r: &Relationship) -> v1::RelationshipUpdate {
    v1::RelationshipUpdate {
        user_id: r.user_id.raw(),
        other_id: r.other_id.raw(),
        state: relationship_state(r.state) as i32,
        created_at_ms: r.created_at_ms,
    }
}

/// Der Beziehungszustand in der Drahtform.
///
/// Wie [`channel_kind`] ausgeschrieben, obwohl die Zahlen auf beiden Seiten
/// dieselben sind: ein neuer Wert in einem der beiden Enums soll einen
/// Uebersetzungsfehler ergeben und nicht eine stille Falschabbildung. Der
/// unbesetzte Wert 0 der Drahtform kommt hier nicht vor — es gibt keine
/// Beziehung „kein Zustand", es gibt nur keine Zeile.
const fn relationship_state(state: RelationshipState) -> v1::RelationshipState {
    match state {
        RelationshipState::PendingOutgoing => v1::RelationshipState::PendingOutgoing,
        RelationshipState::PendingIncoming => v1::RelationshipState::PendingIncoming,
        RelationshipState::Friend => v1::RelationshipState::Friend,
        RelationshipState::Blocked => v1::RelationshipState::Blocked,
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

/// Der Server in Drahtform: 0 bedeutet kein Server.
///
/// Dieselbe Konvention wie bei [`eltern`], und darum steht sie daneben: eine
/// Snowflake ist nie 0, also ist die Null eindeutig und kostet kein
/// zusaetzliches Feld. `optional guild_id` waere drahtkompatibel, aber eine
/// zweite Konvention fuer dieselbe Sache in derselben Nachricht.
///
/// Das ist die **eine** Umrechnungsstelle nach draussen. Jede weitere waere
/// der Weg, auf dem eine Server-ID stillschweigend auf 0 laeuft und eine
/// Nachricht im Subject `guild.0.…` landet. Dass das nicht passiert, prueft
/// `subject::tests`.
fn server(guild_id: Option<rookery_id::Snowflake>) -> u64 {
    guild_id.map_or(0, |id| id.raw())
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
        ChannelKind::Dm => v1::ChannelKind::Dm,
        ChannelKind::Voice => v1::ChannelKind::Voice,
        ChannelKind::GroupDm => v1::ChannelKind::GroupDm,
        ChannelKind::Category => v1::ChannelKind::Category,
    }
}

#[cfg(test)]
mod tests {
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
    fn erwaehnungen_und_das_pin_bit_kommen_auf_den_draht() {
        // `..v1::Message::default()` in `message()` fuellt nichts von selbst
        // -- es laesst still leer. Dass diese beiden Felder trotzdem
        // ankommen, ist geprueft und nicht geglaubt.
        let m = Message {
            id: id(1),
            channel_id: id(2),
            guild_id: Some(id(3)),
            author_id: id(4),
            content: format!("hallo <@{}> und <@{}>", id(7), id(8)),
            nonce: String::new(),
            mentions: vec![id(7), id(8)],
            pinned: true,
        };
        let v1::Dispatch {
            event: Some(v1::dispatch::Event::MessageCreate(draht)),
        } = dispatch(&Event::MessageCreate(m))
        else {
            panic!("MessageCreate erwartet");
        };
        // Die Reihenfolge ist die des Textes und wird nicht sortiert.
        assert_eq!(draht.mentions, vec![id(7).raw(), id(8).raw()]);
        assert_eq!(draht.flags, v1::MessageFlag::Pinned as u32);
        // Rollen gibt es nicht, `@everyone` ist ein Recht: Feld 13 bleibt
        // leer, und das soll so bleiben, bis es Rollen gibt.
        assert!(draht.mention_roles.is_empty());
    }

    #[test]
    fn eine_nachricht_ohne_erwaehnung_und_ohne_pin_traegt_leere_felder() {
        // Keine Erwaehnung heisst leere Liste und nicht etwas anderes, und
        // kein Pin heisst, dass **kein** Bit gesetzt ist -- nicht, dass
        // irgendein Standardwert dasteht.
        let m = Message {
            id: id(1),
            channel_id: id(2),
            guild_id: None,
            author_id: id(4),
            content: "hallo".to_owned(),
            nonce: String::new(),
            mentions: Vec::new(),
            pinned: false,
        };
        let v1::Dispatch {
            event: Some(v1::dispatch::Event::MessageCreate(draht)),
        } = dispatch(&Event::MessageCreate(m))
        else {
            panic!("MessageCreate erwartet");
        };
        assert!(draht.mentions.is_empty());
        assert_eq!(draht.flags, 0);
        // Kein Server heisst 0 auf dem Draht -- die eine Konvention, und
        // hier steht sie neben den neuen Feldern, damit sie nicht
        // verrutscht.
        assert_eq!(draht.guild_id, 0);
    }

    #[test]
    fn eine_stummschaltung_laesst_den_nutzer_auf_dem_draht_weg() {
        // Im Domaenenereignis steht `user_id`, damit `subject()` das
        // Subject daraus ableiten kann; auf dem Draht nicht, weil der
        // Empfaenger es ist. Dass das kein Vergessen ist, steht in
        // `dispatch()` -- und hier, dass es wirklich so herauskommt.
        let v1::Dispatch {
            event: Some(v1::dispatch::Event::ChannelSettingsUpdate(draht)),
        } = dispatch(&Event::ChannelSettingsUpdate {
            user_id: id(7),
            channel_id: id(2),
            muted: true,
        })
        else {
            panic!("ChannelSettingsUpdate erwartet");
        };
        assert_eq!(draht.channel_id, id(2).raw());
        assert!(draht.muted);
    }

    #[test]
    fn ein_pin_traegt_nicht_die_ganze_nachricht() {
        let v1::Dispatch {
            event: Some(v1::dispatch::Event::MessagePinUpdate(draht)),
        } = dispatch(&Event::MessagePinUpdate {
            message_id: id(1),
            channel_id: id(2),
            pinned: true,
        })
        else {
            panic!("MessagePinUpdate erwartet");
        };
        assert_eq!(draht.message_id, id(1).raw());
        assert_eq!(draht.channel_id, id(2).raw());
        assert!(draht.pinned);
    }

    #[test]
    fn ein_fremdes_subject_ergibt_keine_lieferung() {
        assert!(delivery("etwas.anderes", v1::Dispatch::default()).is_none());
    }
}
