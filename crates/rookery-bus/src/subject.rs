//! Subjects: aus "wen betrifft das" wird "wohin geht das".
//!
//! Die Formen stehen in `rookery-docs/docs/03-gateway-protokoll.md`, §3.4.
//! Dass sie hier und nicht im Chat-Dienst stehen, ist die Trennung, um die
//! es geht: ein Ereignis weiss, wen es angeht, aber nicht, wie der
//! Transport heisst.

use rookery_chat::{Audience, Envelope, Event};
use rookery_id::Snowflake;

/// Das Subject, unter dem ein Ereignis veroeffentlicht wird.
///
/// Fein geschnitten, obwohl heute niemand so fein abonniert: ein Knoten
/// folgt [`guild_pattern`] und bekommt damit alles einer Gilde. Der
/// Schnitt kostet jetzt nichts und ist genau die Stelle, an der `SUBSCRIBE`
/// spaeter eingrenzt — Mitgliederlisten und Presence eines Kanals sind der
/// teuerste Ereignistyp, und sie sollen nur dorthin, wo die Liste
/// tatsaechlich offen ist. Haette das Subject nur `guild.<id>`, waere diese
/// Eingrenzung nicht mehr moeglich, ohne die Drahtform zu aendern.
#[must_use]
pub fn subject(envelope: &Envelope) -> String {
    match (envelope.audience, &envelope.event) {
        // Direktnachrichten und alles, was einen Nutzer persoenlich
        // angeht, laufen ueber sein eigenes Subject. Beitritte auch: wer
        // beitritt, hoert die Gilde ja noch nicht.
        (Audience::User(id), _) => user(id),
        (Audience::Guild(id), Event::MessageCreate(m)) => channel(id, m.channel_id),
        // Alles, was an der Struktur der Gilde dreht, geht auf ihr
        // Meta-Subject: Beschreibung, Kanalliste, Kategorien. Auch das
        // Loeschen eines Kanals -- wer ihn offen hat, erfaehrt es hier und
        // nicht auf dem Kanal-Subject, das es danach nicht mehr gibt.
        (
            Audience::Guild(id),
            Event::GuildCreate(_)
            | Event::GuildUpdate(_)
            | Event::GuildDelete(_)
            | Event::ChannelCreate(_)
            | Event::ChannelUpdate(_)
            | Event::ChannelDelete(_),
        ) => meta(id),
    }
}

/// Alles, was einen Nutzer persoenlich betrifft, auf allen seinen Geraeten.
#[must_use]
pub fn user(id: Snowflake) -> String {
    format!("user.{id}")
}

/// Was in einem Kanal passiert: Nachrichten, spaeter Typing und Reaktionen.
#[must_use]
pub fn channel(guild_id: Snowflake, channel_id: Snowflake) -> String {
    format!("guild.{guild_id}.channel.{channel_id}")
}

/// Was die Struktur einer Gilde aendert: Kanaele, Rollen, Mitglieder.
#[must_use]
pub fn meta(id: Snowflake) -> String {
    format!("guild.{id}.meta")
}

/// Alles einer Gilde, als Muster fuer ein Abonnement.
///
/// `>` ist in NATS "ein Token oder mehr" und deckt damit `meta` wie jeden
/// Kanal ab. Ein Knoten abonniert das **einmal**, egal wie viele seiner
/// Clients in dieser Gilde sind — darum geht es bei der ganzen Uebung.
#[must_use]
pub fn guild_pattern(id: Snowflake) -> String {
    format!("guild.{id}.>")
}

/// Wen ein Subject betrifft.
///
/// Die Umkehrung von [`subject`], und der Grund, warum der Empfaengerkreis
/// nicht noch einmal in der Nutzlast stehen muss: er steht im Subject, und
/// NATS liefert das Subject mit.
///
/// `None` heisst: nicht von uns. Das kann passieren, wenn jemand auf
/// demselben NATS andere Subjects fuehrt und ein Muster zu weit greift.
#[must_use]
pub fn audience(subject: &str) -> Option<Audience> {
    let (art, rest) = subject.split_once('.')?;
    let id = rest
        .split('.')
        .next()?
        .parse::<u64>()
        .ok()
        .map(Snowflake::from_raw)?;
    match art {
        "user" => Some(Audience::User(id)),
        "guild" => Some(Audience::Guild(id)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use rookery_chat::model::{Channel, ChannelKind, Guild, Message};

    use super::*;

    fn id(n: u16) -> Snowflake {
        Snowflake::from_parts(1_767_225_600_000, 1, n).unwrap()
    }

    #[test]
    fn nachrichten_gehen_an_ihren_kanal() {
        let m = Message {
            id: id(1),
            channel_id: id(2),
            guild_id: Some(id(3)),
            author_id: id(4),
            content: "hallo".to_owned(),
            nonce: String::new(),
        };
        let s = subject(&Envelope::to_guild(id(3), Event::MessageCreate(m)));
        assert_eq!(s, format!("guild.{}.channel.{}", id(3), id(2)));
        // Und das Gildenmuster muss es treffen, sonst sieht es niemand.
        assert!(s.starts_with(guild_pattern(id(3)).trim_end_matches('>')));
    }

    #[test]
    fn struktur_geht_an_meta() {
        let c = Channel {
            id: id(2),
            guild_id: Some(id(3)),
            kind: ChannelKind::Text,
            name: "allgemein".to_owned(),
            topic: String::new(),
            parent_id: None,
            position: 0,
            recipients: Vec::new(),
        };
        assert_eq!(
            subject(&Envelope::to_guild(id(3), Event::ChannelCreate(c))),
            format!("guild.{}.meta", id(3))
        );
    }

    #[test]
    fn ein_beitritt_geht_an_den_nutzer_nicht_an_die_gilde() {
        // Wer beitritt, hoert die Gilde noch nicht: das Ereignis ist
        // gerade das, was ihn dazu bringt, sie zu abonnieren.
        let g = Guild {
            id: id(3),
            name: "Die Kraehen".to_owned(),
            owner_id: id(1),
            description: String::new(),
            icon: None,
            banner: None,
        };
        assert_eq!(
            subject(&Envelope::to_user(id(7), Event::GuildCreate(g))),
            format!("user.{}", id(7))
        );
    }

    #[test]
    fn jedes_subject_sagt_wieder_her_wen_es_betrifft() {
        for (s, erwartet) in [
            (user(id(7)), Audience::User(id(7))),
            (meta(id(3)), Audience::Guild(id(3))),
            (channel(id(3), id(2)), Audience::Guild(id(3))),
        ] {
            assert_eq!(audience(&s), Some(erwartet), "{s}");
        }
    }

    #[test]
    fn eine_nachricht_ohne_server_ergibt_nie_ein_subject_mit_null() {
        // Die Falle, auf die es bei Direktnachrichten ankommt: eine
        // Server-ID, die stillschweigend auf 0 laeuft, und ein Subject
        // `guild.0.channel.<id>`, das ein Knoten mit `guild.0.>` abonnieren
        // koennte. Geprueft, nicht geglaubt.
        let m = Message {
            id: id(1),
            channel_id: id(2),
            guild_id: None,
            author_id: id(4),
            content: "hallo".to_owned(),
            nonce: String::new(),
        };
        let s = subject(&Envelope::to_user(id(7), Event::MessageCreate(m)));
        assert_eq!(s, format!("user.{}", id(7)));
        assert_eq!(audience(&s), Some(Audience::User(id(7))));

        // Und keine einzige ID in irgendeinem Subject ist 0. `guild.0.`
        // wuerde die Form treffen, `.0` am Ende auch — beides ausgeschlossen.
        for s in [
            user(id(7)),
            meta(id(3)),
            channel(id(3), id(2)),
            guild_pattern(id(3)),
        ] {
            for teil in s.split('.') {
                assert_ne!(teil, "0", "{s}");
            }
        }
    }

    #[test]
    fn fremde_subjects_gehoeren_nicht_uns() {
        for s in ["", "user", "user.x", "voice.42", "guild", "guild.x.meta"] {
            assert_eq!(audience(s), None, "{s:?}");
        }
    }
}
