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
        // Beziehungen gehen **immer** an den, dem die Zeile gehoert, und das
        // steht im Ereignis selbst: eine Beziehung sind zwei Zeilen, eine je
        // Richtung, und jede gehoert ihrem `user_id`. Darum wird das Subject
        // hier aus dem Ereignis abgeleitet und nicht aus dem
        // Empfaengerkreis — den gaebe es als `Audience::Guild` auch, und ein
        // Subject `guild.<id>.…` wuerde eine Freundschaft allen Mitgliedern
        // eines Servers zeigen, mit dem sie nichts zu tun hat. So ist diese
        // Verwechslung nicht moeglich, statt nur unwahrscheinlich.
        //
        // Die Zweige stehen vor dem naechsten, weil `Audience::User(id)`
        // sonst zuerst trifft. Fuer einen richtig gebauten Umschlag kommt
        // dasselbe heraus; fuer einen falsch gebauten die Zeile des
        // Besitzers und nicht die eines Fremden.
        (_, Event::RelationshipUpdate(r)) => user(r.user_id),
        (_, Event::RelationshipDelete { user_id, .. }) => user(*user_id),
        // Eine Stummschaltung steht aus demselben Grund hier oben wie eine
        // Beziehung: sie gehoert **einem** Nutzer, und das Ereignis nennt
        // ihn. Darum kommt das Subject aus dem Ereignis und nicht aus dem
        // Empfaengerkreis — ein `Audience::Guild` wuerde sonst allen
        // Mitgliedern eines Servers zeigen, wer welchen Kanal nicht liest,
        // und das ist eine Preisgabe ohne Zweck. So ist diese Verwechslung
        // nicht moeglich, statt nur unwahrscheinlich.
        //
        // Der Unterschied zum Pin darunter ist genau der: ein Pin passiert
        // **in** einem Kanal und gehoert allen, die ihn sehen; eine
        // Stummschaltung gehoert einem.
        (_, Event::ChannelSettingsUpdate { user_id, .. }) => user(*user_id),
        // Direktnachrichten und alles, was einen Nutzer persoenlich
        // angeht, laufen ueber sein eigenes Subject. Beitritte auch: wer
        // beitritt, hoert die Gilde ja noch nicht.
        (Audience::User(id), _) => user(id),
        (Audience::Guild(id), Event::MessageCreate(m)) => channel(id, m.channel_id),
        // Ein Pin geht auf das Subject des Kanals, in dem er passiert —
        // dieselbe Form wie eine Nachricht, und aus demselben Grund: wer den
        // Kanal offen hat, soll ihn sehen, und wer den Server nur hoert,
        // braucht ihn nicht. Bei einem Kanal **ohne** Server gibt es dieses
        // Subject nicht; dann steht der Umschlag auf `Audience::User`, und
        // der Zweig darueber faengt ihn.
        (Audience::Guild(id), Event::MessagePinUpdate { channel_id, .. }) => {
            channel(id, *channel_id)
        }
        // Ein DM-Kanal-Ereignis kommt **nicht** aus dem Ereignis zu seinem
        // Subject, anders als eine Beziehung — und das ist kein Versehen,
        // sondern der Unterschied zwischen den beiden Formen: eine
        // Beziehungszeile gehoert genau einem Nutzer und nennt ihn, ein
        // `Channel` gehoert allen seinen Teilnehmern und nennt keinen
        // besonders. Welcher gemeint ist, steht darum nur im Umschlag, und
        // genau deshalb geht je **ein** Umschlag an jeden Teilnehmer. Der
        // richtig gebaute Fall `Audience::User` faengt der Zweig darueber.
        //
        // Bleibt der falsch gebaute: ein `Audience::Guild` an einem Kanal,
        // der keinen Server hat. Das waere ein Programmierfehler, und die
        // Frage ist nur, welcher Ausgang der schadloseste ist. `meta(id)`
        // waere der schlimmste — dann saehe jedes Mitglied eines Servers
        // einen Kanal, mit dem es nichts zu tun hat. Also das persoenliche
        // Subject dieser ID: Snowflakes sind ueber alle Arten hinweg
        // eindeutig, eine Gilden-ID gehoert also keinem Nutzer, und dort
        // hoert niemand zu. Lieber niemand als alle Falschen.
        (Audience::Guild(id), Event::DmChannelCreate(_) | Event::DmChannelUpdate(_)) => user(id),
        // Alles, was an der Struktur der Gilde dreht, geht auf ihr
        // Meta-Subject: Beschreibung, Kanalliste, Kategorien. Auch das
        // Loeschen eines Kanals -- wer ihn offen hat, erfaehrt es hier und
        // nicht auf dem Kanal-Subject, das es danach nicht mehr gibt.
        //
        // Rollen, Zuweisungen und Ueberschreibungen aendern die Struktur
        // einer Gilde und nicht den Inhalt eines Kanals: §3.4 nennt fuer
        // `meta` ausdruecklich „Kanaele, Rollen, Emojis, Member". Eine
        // Kanal-Ueberschreibung gehoert dazu, obwohl sie einen Kanal nennt —
        // sie entscheidet, wer den Kanal ueberhaupt sieht, und wer ihn nicht
        // sieht, hoert sein feines Subject auch nicht.
        (
            Audience::Guild(id),
            Event::GuildCreate(_)
            | Event::GuildUpdate(_)
            | Event::GuildDelete(_)
            | Event::ChannelCreate(_)
            | Event::ChannelUpdate(_)
            | Event::ChannelDelete(_)
            | Event::RoleCreate(_)
            | Event::RoleUpdate(_)
            | Event::RoleDelete { .. }
            | Event::MemberRolesUpdate { .. }
            | Event::ChannelOverwritesUpdate { .. }
            // Die Mitgliedschaft gehoert dazu: §3.4 nennt fuer `meta`
            // ausdruecklich „Kanaele, Rollen, Emojis, Member".
            //
            // `MemberRemove` ist dabei der eine Fall in dieser Funktion, der
            // **beide** Empfaengerkreise richtig findet, und darum steht er
            // hier unten und nicht oben bei den Beziehungen: an die Gilde,
            // damit die Mitgliederliste stimmt, und an den Betroffenen,
            // damit er den Server aus seiner Liste nimmt — den zweiten
            // Umschlag faengt `(Audience::User(id), _)` weiter oben. Das
            // Subject kommt hier also absichtlich aus dem **Empfaengerkreis**
            // und nicht aus dem Ereignis: bei einer Beziehung und bei einer
            // Stummschaltung ist genau einer richtig und jeder andere ein
            // Fehler, hier sind beide gewollt.
            | Event::MemberAdd(_)
            | Event::MemberUpdate(_)
            | Event::MemberRemove { .. },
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
    use rookery_chat::model::{
        Channel, ChannelKind, Guild, GuildMember, Message, Overwrite, OverwriteKind, Role,
    };
    use rookery_chat::Permissions;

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
            mentions: Vec::new(),
            pinned: false,
            attachments: Vec::new(),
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
    fn rollen_und_rechte_gehen_an_meta() {
        // Alle fuenf, weil hier der Uebersetzungsfehler sitzen wuerde: ein
        // Ereignis auf dem falschen Subject kommt bei niemandem an, und das
        // sieht man im Betrieb nur daran, dass eine Oberflaeche veraltet.
        let rolle = Role::everyone(id(3));
        let ereignisse = [
            Event::RoleCreate(rolle.clone()),
            Event::RoleUpdate(rolle),
            Event::RoleDelete {
                guild_id: id(3),
                role_id: id(5),
            },
            Event::MemberRolesUpdate {
                guild_id: id(3),
                user_id: id(7),
                role_ids: vec![id(5)],
            },
            Event::ChannelOverwritesUpdate {
                guild_id: id(3),
                channel_id: id(2),
                overwrites: vec![Overwrite {
                    channel_id: id(2),
                    kind: OverwriteKind::Role,
                    target_id: id(5),
                    allow: Permissions::NONE,
                    deny: Permissions::VIEW_CHANNEL,
                }],
            },
        ];
        for e in ereignisse {
            let s = subject(&Envelope::to_guild(id(3), e.clone()));
            assert_eq!(s, meta(id(3)), "{e:?}");
            // Und das Gildenmuster muss es treffen, sonst sieht es niemand.
            assert!(
                s.starts_with(guild_pattern(id(3)).trim_end_matches('>')),
                "{e:?}"
            );
        }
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
            rules: String::new(),
        };
        assert_eq!(
            subject(&Envelope::to_user(id(7), Event::GuildCreate(g))),
            format!("user.{}", id(7))
        );
    }

    #[test]
    fn mitgliederereignisse_gehen_an_meta() {
        let m = GuildMember {
            guild_id: id(3),
            user_id: id(7),
            joined_at_ms: 1_767_225_600_000,
            timeout_until_ms: None,
        };
        for e in [Event::MemberAdd(m.clone()), Event::MemberUpdate(m)] {
            let s = subject(&Envelope::to_guild(id(3), e.clone()));
            assert_eq!(s, meta(id(3)), "{e:?}");
            // Und das Gildenmuster muss es treffen, sonst sieht es niemand.
            assert!(
                s.starts_with(guild_pattern(id(3)).trim_end_matches('>')),
                "{e:?}"
            );
        }
    }

    #[test]
    fn eine_entzogene_mitgliedschaft_geht_an_beide_und_das_ist_gewollt() {
        // Der eine Fall, in dem **zwei** Empfaengerkreise richtig sind: die
        // Gilde braucht es fuer ihre Mitgliederliste, der Betroffene fuer
        // seine Serverliste -- und er hoert die Gilde in dem Moment nicht
        // mehr, in dem er sie verliert. Darum darf das Subject hier nicht
        // aus dem Ereignis kommen, wie es bei einer Beziehung muss; dieser
        // Test ist die Stelle, an der das auffaellt, wenn jemand den Zweig
        // nach oben zu den Beziehungen schiebt.
        let e = Event::MemberRemove {
            guild_id: id(3),
            user_id: id(7),
        };

        let an_gilde = subject(&Envelope::to_guild(id(3), e.clone()));
        assert_eq!(an_gilde, meta(id(3)));
        assert_eq!(audience(&an_gilde), Some(Audience::Guild(id(3))));
        assert!(an_gilde.starts_with(guild_pattern(id(3)).trim_end_matches('>')));

        let an_nutzer = subject(&Envelope::to_user(id(7), e));
        assert_eq!(an_nutzer, format!("user.{}", id(7)));
        assert_eq!(audience(&an_nutzer), Some(Audience::User(id(7))));
        assert_ne!(an_nutzer, an_gilde);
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
            mentions: Vec::new(),
            pinned: false,
            attachments: Vec::new(),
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
    fn ein_beziehungsereignis_geht_an_den_nutzer_und_nirgends_sonst() {
        use rookery_chat::relationship::{Relationship, RelationshipState};

        // Eine Freundschaft hat keinen Server. Das Subject darf darum nie
        // mit `guild.` beginnen — sonst saehe sie jedes Mitglied eines
        // Servers, mit dem sie nichts zu tun hat.
        let r = Relationship {
            user_id: id(7),
            other_id: id(8),
            state: RelationshipState::PendingOutgoing,
            created_at_ms: 1_767_225_600_000,
        };
        for e in [
            Event::RelationshipUpdate(r),
            Event::RelationshipDelete {
                user_id: id(7),
                other_id: id(8),
            },
        ] {
            let s = subject(&Envelope::to_user(id(7), e.clone()));
            assert_eq!(s, format!("user.{}", id(7)));
            assert_eq!(audience(&s), Some(Audience::User(id(7))));
            assert!(!s.starts_with("guild."), "{s}");

            // Und selbst mit einem falsch gebauten Umschlag: das Subject
            // kommt aus dem Ereignis, also aus dem Besitzer der Zeile, und
            // nicht aus dem Empfaengerkreis. Ein `Audience::Guild` darf eine
            // Beziehung nicht in ein Gilden-Subject tragen.
            let verdreht = subject(&Envelope::to_guild(id(3), e));
            assert_eq!(verdreht, format!("user.{}", id(7)));
        }
    }

    #[test]
    fn ein_dm_kanal_ereignis_geht_an_den_nutzer_und_nie_an_eine_gilde() {
        // Ein Kanal ohne Server hat kein Gilden-Subject, unter dem er
        // verteilt werden koennte -- und darf keines bekommen: wer nicht
        // teilnimmt, soll nicht einmal erfahren, dass zwei Leute
        // miteinander schreiben. Geprueft, nicht geglaubt.
        let c = Channel {
            id: id(50),
            guild_id: None,
            kind: ChannelKind::GroupDm,
            name: "Die Kraehen vom Dach".to_owned(),
            topic: String::new(),
            parent_id: None,
            position: 0,
            recipients: vec![id(7), id(8), id(9)],
        };
        for e in [Event::DmChannelCreate(c.clone()), Event::DmChannelUpdate(c)] {
            // Der richtig gebaute Umschlag: je einer an jeden Teilnehmer,
            // und jeder geht auf sein persoenliches Subject.
            for wer in [id(7), id(8), id(9)] {
                let s = subject(&Envelope::to_user(wer, e.clone()));
                assert_eq!(s, format!("user.{wer}"));
                assert_eq!(audience(&s), Some(Audience::User(wer)));
                assert!(!s.starts_with("guild."), "{s}");
            }
            // Und selbst ein falsch gebauter: niemals ein Gilden-Subject.
            // Anders als bei einer Beziehung kann das Subject hier nicht aus
            // dem Ereignis kommen -- ein Kanal gehoert mehreren --, also
            // bleibt nur, dass das Falsche bei niemandem landet statt bei
            // allen Mitgliedern eines Servers.
            let verdreht = subject(&Envelope::to_guild(id(3), e));
            assert!(!verdreht.starts_with("guild."), "{verdreht}");
        }
    }

    #[test]
    fn ein_pin_geht_dorthin_wo_er_passiert() {
        // Ein Pin passiert **in** einem Kanal, also auf dessen Subject --
        // dieselbe Form wie eine Nachricht. Und bei einem Kanal ohne Server
        // gibt es dieses Subject nicht, also an den Teilnehmer persoenlich,
        // ohne eine 0 im Routing.
        let e = Event::MessagePinUpdate {
            message_id: id(1),
            channel_id: id(2),
            pinned: true,
        };

        // Server-Kanal: das Kanal-Subject, und das Gildenmuster muss es
        // treffen -- sonst sieht den Pin niemand.
        let s = subject(&Envelope::to_guild(id(3), e.clone()));
        assert_eq!(s, format!("guild.{}.channel.{}", id(3), id(2)));
        assert_eq!(audience(&s), Some(Audience::Guild(id(3))));
        assert!(s.starts_with(guild_pattern(id(3)).trim_end_matches('>')));

        // Kanal ohne Server: je ein Umschlag an jeden Teilnehmer, jeder auf
        // sein persoenliches Subject. Nie ein `guild.`-Subject, und
        // besonders nie `guild.0.…`.
        for wer in [id(7), id(8)] {
            let s = subject(&Envelope::to_user(wer, e.clone()));
            assert_eq!(s, format!("user.{wer}"));
            assert_eq!(audience(&s), Some(Audience::User(wer)));
            assert!(!s.starts_with("guild."), "{s}");
        }
    }

    #[test]
    fn eine_stummschaltung_geht_nur_an_ihren_nutzer() {
        // Eine Stummschaltung ist persoenlich. Sie allen Mitgliedern eines
        // Servers zuzustellen waere eine Preisgabe ohne Zweck -- sie
        // verriete, wer welchen Kanal nicht liest. Darum kommt das Subject
        // aus dem **Ereignis** und nicht aus dem Empfaengerkreis, wie bei
        // einer Beziehung.
        let e = Event::ChannelSettingsUpdate {
            user_id: id(7),
            channel_id: id(2),
            muted: true,
        };

        let s = subject(&Envelope::to_user(id(7), e.clone()));
        assert_eq!(s, format!("user.{}", id(7)));
        assert_eq!(audience(&s), Some(Audience::User(id(7))));
        assert!(!s.starts_with("guild."), "{s}");

        // Und selbst mit einem falsch gebauten Umschlag: ein
        // `Audience::Guild` darf sie nicht in ein Gilden-Subject tragen --
        // auch dann nicht, wenn der Kanal einen Server hat. Das ist der
        // Unterschied zum Pin darueber, und er ist geprueft, nicht
        // geglaubt.
        let verdreht = subject(&Envelope::to_guild(id(3), e));
        assert_eq!(verdreht, format!("user.{}", id(7)));
        assert!(!verdreht.starts_with("guild."), "{verdreht}");
    }

    #[test]
    fn fremde_subjects_gehoeren_nicht_uns() {
        for s in ["", "user", "user.x", "voice.42", "guild", "guild.x.meta"] {
            assert_eq!(audience(s), None, "{s:?}");
        }
    }
}
