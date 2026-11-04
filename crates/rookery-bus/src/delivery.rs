//! Was auf dem Bus liegt.

use rookery_chat::model::{
    Attachment, Channel, ChannelKind, Guild, GuildMember, Message, Overwrite, OverwriteKind, Role,
};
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
/// Embeds, Reaktionen, `edited_at_ms`, `reply_to`, `thread_id`,
/// `webhook_id` und `mention_roles` —, bleiben leer; jedes davon ist ein
/// eigener Schritt.
///
/// **Erwaehnungen, `flags` und Anhaenge gehoeren nicht mehr dazu**:
/// `mentions` (Feld 12), das Bit `MESSAGE_FLAG_PINNED` in `flags` (Feld 7)
/// und `attachments` (Feld 14) fuellt der Dienst, und [`message`] traegt
/// sie. Dass dort `..v1::Message::default()` steht, heisst nicht, dass ein
/// neues Feld sich von selbst fuellt — es heisst das Gegenteil: es bleibt
/// still leer. Wer hier ein Feld hinzufuegt, muss es ausschreiben. Genau
/// darum schreibt [`attachment`] auch die Felder aus, die leer bleiben
/// **sollen**.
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
        Event::MemberAdd(m) => v1::dispatch::Event::MemberAdd(guild_member(m)),
        Event::MemberUpdate(m) => v1::dispatch::Event::MemberUpdate(guild_member(m)),
        Event::MemberRemove { guild_id, user_id } => {
            v1::dispatch::Event::MemberRemove(v1::GuildMemberRemove {
                guild_id: guild_id.raw(),
                user_id: user_id.raw(),
            })
        }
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
        // In der Reihenfolge, in der sie hochgeladen wurden. Die traegt der
        // Speicher (`message_attachments.position`), nicht diese Stelle.
        attachments: m.attachments.iter().map(attachment).collect(),
        ..v1::Message::default()
    }
}

/// Ein Anhang in der Drahtform.
///
/// **Jedes** Feld ist ausgeschrieben, auch die leeren, und das ist der
/// ganze Punkt dieser Funktion: `..v1::Attachment::default()` waere kuerzer
/// und wuerde genau das verbergen, was hier zu sagen ist — dass fuenf
/// Felder des Schemas absichtlich leer bleiben und nicht aus Vergessen.
///
/// * `width`, `height`, `duration_ms`, `blurhash`, `waveform` bleiben 0 bzw.
///   leer. Jedes davon braeuchte einen Dekoder im Annahmepfad; der Server
///   prueft die magischen Bytes und sonst nichts, und `11-datei-uploads.md`
///   §11.4 verweigert den Dekoder mit Begruendung. Ein Wert, den wir hier
///   erfinden, waere eine Angabe, auf die eine Oberflaeche ihr Layout baut.
/// * `url` bleibt leer, und das ist eine Entscheidung und kein Mangel: seit
///   Schritt 4.3 ist jede Adresse einer privaten Datei kurzlebig signiert
///   (`exp`, `sig`). Eine in dieses Ereignis gebackene Adresse waere beim
///   Lesen aus dem Resume-Puffer schon abgelaufen — der Puffer haelt
///   Ereignisse laenger, als eine Signatur gilt, und ein Client, der nach
///   einer Trennung nachholt, bekaeme lauter toten Verweise. Der Client
///   baut die Adresse aus `file_key`, wie er es beim Serverlogo tut.
fn attachment(a: &Attachment) -> v1::Attachment {
    v1::Attachment {
        id: a.id.raw(),
        filename: a.filename.clone(),
        content_type: a.content_type.clone(),
        size: a.size,
        width: 0,
        height: 0,
        duration_ms: 0,
        blurhash: String::new(),
        waveform: Vec::new(),
        url: String::new(),
        file_key: a.file_key.as_str().to_owned(),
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
        rules: g.rules.clone(),
    }
}

/// Eine Mitgliedschaft in der Drahtform.
///
/// Hier steht die **eine** Umrechnungsstelle fuer den Timeout nach draussen,
/// wie [`server`] fuer die Server-ID und [`eltern`] fuer die Kategorie: im
/// Modell ein `Option<u64>`, auf dem Draht eine 0 fuer „kein Timeout". Eine
/// zweite Stelle waere der Weg, auf dem ein fehlender Timeout als
/// `1970-01-01` beim Client ankommt — also als einer, der eben ablief.
fn guild_member(m: &GuildMember) -> v1::GuildMember {
    v1::GuildMember {
        guild_id: m.guild_id.raw(),
        user_id: m.user_id.raw(),
        joined_at_ms: m.joined_at_ms,
        timeout_until_ms: m.timeout_until_ms.unwrap_or(0),
    }
}

/// Eine geaenderte Gilde in der Drahtform.
///
/// Eigene Nachricht und nicht `Guild`, weil eine Aenderung nur die Felder
/// traegt, die sich aendern koennen — und inzwischen gehoert `owner_id` dazu:
/// bis zu diesem Schritt stand hier, sie gehoere nicht hierher, solange es
/// keine Eigentumsuebergabe gibt. Genau die gibt es jetzt.
///
/// Dass die Nachricht damit jedes Feld von `Guild` traegt und trotzdem nicht
/// `Guild` **ist**, bleibt richtig: `Guild` ist, was es gibt, `GuildUpdate`
/// ist, was sich aendern kann. Faellt spaeter ein Feld dazu, das nur beim
/// Anlegen gesetzt wird, steht die Grenze schon.
///
/// Logo, Banner und Regeln gehoeren aus demselben Grund hierher: sie aendern
/// sich, und es gibt darum kein eigenes Ereignis fuer sie — die Begruendung
/// steht an den Feldern in `gateway.proto`.
fn guild_update(g: &Guild) -> v1::GuildUpdate {
    v1::GuildUpdate {
        id: g.id.raw(),
        name: g.name.clone(),
        description: g.description.clone(),
        icon: bild(g.icon.as_ref()),
        banner: bild(g.banner.as_ref()),
        owner_id: g.owner_id.raw(),
        rules: g.rules.clone(),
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
            rules: String::new(),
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
            attachments: Vec::new(),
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
            attachments: Vec::new(),
        };
        let v1::Dispatch {
            event: Some(v1::dispatch::Event::MessageCreate(draht)),
        } = dispatch(&Event::MessageCreate(m))
        else {
            panic!("MessageCreate erwartet");
        };
        assert!(draht.mentions.is_empty());
        assert_eq!(draht.flags, 0);
        assert!(draht.attachments.is_empty());
        // Kein Server heisst 0 auf dem Draht -- die eine Konvention, und
        // hier steht sie neben den neuen Feldern, damit sie nicht
        // verrutscht.
        assert_eq!(draht.guild_id, 0);
    }

    #[test]
    fn ein_anhang_traegt_den_schluessel_und_keine_adresse() {
        // Der Test, der die beiden Entscheidungen von [`attachment`]
        // festhaelt. Beide sind von aussen nicht zu sehen, und genau darum
        // stehen sie hier: ohne diesen Test fuellt irgendwann jemand `url`
        // mit einer signierten Adresse, und die Nachricht laedt aus dem
        // Resume-Puffer mit lauter abgelaufenen Verweisen.
        let m = Message {
            id: id(1),
            channel_id: id(2),
            guild_id: Some(id(3)),
            author_id: id(4),
            content: String::new(),
            nonce: String::new(),
            mentions: Vec::new(),
            pinned: false,
            attachments: vec![
                Attachment {
                    id: id(10),
                    file_key: FileKey::from_content(b"erst"),
                    filename: "eins.png".to_owned(),
                    content_type: "image/png".to_owned(),
                    size: 4,
                },
                Attachment {
                    id: id(11),
                    file_key: FileKey::from_content(b"dann"),
                    filename: "zwei.png".to_owned(),
                    content_type: "image/png".to_owned(),
                    size: 4,
                },
            ],
        };
        let v1::Dispatch {
            event: Some(v1::dispatch::Event::MessageCreate(draht)),
        } = dispatch(&Event::MessageCreate(m))
        else {
            panic!("MessageCreate erwartet");
        };

        assert_eq!(draht.attachments.len(), 2);
        // Die Reihenfolge ist die der Liste und wird nicht umgestellt.
        let namen: Vec<&str> = draht
            .attachments
            .iter()
            .map(|a| a.filename.as_str())
            .collect();
        assert_eq!(namen, vec!["eins.png", "zwei.png"]);

        let erst = &draht.attachments[0];
        assert_eq!(erst.id, id(10).raw());
        assert_eq!(erst.content_type, "image/png");
        assert_eq!(erst.size, 4);
        assert_eq!(erst.file_key, FileKey::from_content(b"erst").to_string());

        // **Keine Adresse.** Sie ist kurzlebig signiert; der Client baut sie
        // aus `file_key`.
        assert!(erst.url.is_empty());
        // Und keine Masse, keine Dauer, kein Platzhalter, keine
        // Huellkurve: jedes davon braeuchte einen Dekoder im Annahmepfad.
        assert_eq!(erst.width, 0);
        assert_eq!(erst.height, 0);
        assert_eq!(erst.duration_ms, 0);
        assert!(erst.blurhash.is_empty());
        assert!(erst.waveform.is_empty());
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
