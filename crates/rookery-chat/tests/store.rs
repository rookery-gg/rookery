//! Die Speicher im Arbeitsspeicher — dort, wo sie etwas zusagen.
//!
//! Dasselbe Verhalten laeuft in `rookery-store/tests/pg.rs` gegen ein echtes
//! PostgreSQL. Dass es hier **auch** steht, ist kein Doppel: die
//! PostgreSQL-Tests brauchen eine Datenbank und laufen auf einem Rechner ohne
//! Containerwerkzeug gar nicht. Ein Speicher, dessen beide Umsetzungen sich
//! verschieden verhalten, bringt jede Pruefung im Dienst zum Luegen — und
//! genau das soll hier auffallen.
//!
//! Die Reihenfolgen sind Teil der Zusage und darum behauptet, nicht
//! beobachtet.

use rookery_chat::store::{
    BanStore as _, ChannelStore as _, GuildStore as _, InviteStore as _, MemoryBanStore,
    MemoryChannelStore, MemoryGuildStore, MemoryInviteStore, MemoryOverwriteStore, MemoryRoleStore,
    OverwriteStore as _, RoleStore as _,
};
use rookery_chat::{
    Ban, Channel, ChannelKind, ChannelPosition, Guild, Invite, Overwrite, OverwriteKind,
    Permissions, Role,
};
use rookery_id::{Generator, Snowflake};

fn ids() -> Generator {
    Generator::new(7).unwrap()
}

/// Eine Rolle mit allem, was das Modell hergibt.
fn rolle(id: Snowflake, guild_id: Snowflake, name: &str, position: i32) -> Role {
    Role {
        id,
        guild_id,
        name: name.to_owned(),
        color: 0x00FF_8800,
        position,
        permissions: Permissions::MANAGE_ROLES.union(Permissions::VIEW_CHANNEL),
    }
}

#[tokio::test]
async fn rolle_schreiben_lesen_aendern_loeschen() {
    let g = ids();
    let gilde_id = g.next_id();
    let store = MemoryRoleStore::new();

    store.insert(Role::everyone(gilde_id)).await.unwrap();
    let everyone = store
        .by_id(gilde_id, gilde_id)
        .await
        .unwrap()
        .expect("@everyone");
    assert!(everyone.is_everyone());
    assert_eq!(everyone.permissions, Permissions::EVERYONE_DEFAULT);

    let mut r = rolle(g.next_id(), gilde_id, "Hueter", 3);
    store.insert(r.clone()).await.unwrap();
    assert_eq!(store.by_id(gilde_id, r.id).await.unwrap(), Some(r.clone()));

    // Dieselbe ID zweimal ist ein Konflikt, kein Serverfehler.
    let err = store.insert(r.clone()).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 409, "{err}");

    // Eine Rollen-ID aus einem anderen Server darf hier nicht treffen —
    // weder beim Lesen noch beim Aendern oder Loeschen.
    let fremde_gilde = g.next_id();
    assert!(store.by_id(fremde_gilde, r.id).await.unwrap().is_none());
    assert!(!store.delete(fremde_gilde, r.id).await.unwrap());

    r.name = "Waechter".to_owned();
    r.color = 0;
    r.position = 7;
    r.permissions = Permissions::ALL;
    store.update(r.clone()).await.unwrap();
    assert_eq!(store.by_id(gilde_id, r.id).await.unwrap(), Some(r.clone()));

    let err = store
        .update(Role {
            id: g.next_id(),
            ..r.clone()
        })
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 404, "{err}");

    assert!(store.delete(gilde_id, r.id).await.unwrap());
    assert!(!store.delete(gilde_id, r.id).await.unwrap());
}

#[tokio::test]
async fn die_rollenliste_steht_nach_position_und_dann_nach_id() {
    let g = ids();
    let gilde_id = g.next_id();
    let store = MemoryRoleStore::new();
    store.insert(Role::everyone(gilde_id)).await.unwrap();

    let oben = rolle(g.next_id(), gilde_id, "oben", 5);
    let mitte = rolle(g.next_id(), gilde_id, "mitte", 1);
    let auch_mitte = rolle(g.next_id(), gilde_id, "auch mitte", 1);
    // In anderer Gilde: darf in keiner Liste auftauchen.
    let fremd = rolle(g.next_id(), g.next_id(), "fremd", 0);
    for r in [&oben, &mitte, &auch_mitte, &fremd] {
        store.insert(r.clone()).await.unwrap();
    }

    assert_eq!(
        store
            .for_guild(gilde_id)
            .await
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        vec![gilde_id, mitte.id, auch_mitte.id, oben.id],
    );
    assert!(store.for_guild(g.next_id()).await.unwrap().is_empty());
}

#[tokio::test]
async fn set_positions_setzt_alles_in_einem_zug() {
    let g = ids();
    let gilde_id = g.next_id();
    let store = MemoryRoleStore::new();

    let a = rolle(g.next_id(), gilde_id, "a", 1);
    let b = rolle(g.next_id(), gilde_id, "b", 2);
    for r in [&a, &b] {
        store.insert(r.clone()).await.unwrap();
    }

    let fremde = g.next_id();
    store
        .set_positions(gilde_id, &[(a.id, 2), (b.id, 1), (fremde, 99)])
        .await
        .unwrap();
    assert_eq!(
        store
            .for_guild(gilde_id)
            .await
            .unwrap()
            .iter()
            .map(|r| (r.id, r.position))
            .collect::<Vec<_>>(),
        vec![(b.id, 1), (a.id, 2)],
    );

    // Eine ID, die es nicht gibt, wird uebergangen und reisst den Aufruf
    // nicht mit.
    assert!(store.by_id(gilde_id, fremde).await.unwrap().is_none());
    store.set_positions(gilde_id, &[]).await.unwrap();
}

/// Ein Server-Kanal mit allem, was die Liste eines Servers braucht.
fn kanal(
    id: Snowflake,
    guild_id: Snowflake,
    kind: ChannelKind,
    name: &str,
    position: i32,
) -> Channel {
    Channel {
        id,
        guild_id: Some(guild_id),
        kind,
        name: name.to_owned(),
        topic: String::new(),
        parent_id: None,
        position,
        recipients: Vec::new(),
    }
}

#[tokio::test]
async fn kanalstellen_setzen_nimmt_die_kategorie_mit() {
    let g = ids();
    let gilde_id = g.next_id();
    let andere = g.next_id();
    let store = MemoryChannelStore::new();

    let kategorie = kanal(g.next_id(), gilde_id, ChannelKind::Category, "Dach", 0);
    let a = kanal(g.next_id(), gilde_id, ChannelKind::Text, "a", 1);
    let b = kanal(g.next_id(), gilde_id, ChannelKind::Text, "b", 2);
    // Derselbe Name in einem anderen Server, damit die Bedingung auf
    // `guild_id` etwas zu tun hat.
    let fremd = kanal(g.next_id(), andere, ChannelKind::Text, "a", 7);
    for k in [&kategorie, &a, &b, &fremd] {
        store.insert(k.clone()).await.unwrap();
    }

    let unbekannt = g.next_id();
    store
        .set_positions(
            gilde_id,
            &[
                ChannelPosition {
                    id: b.id,
                    position: 1,
                    parent_id: Some(kategorie.id),
                },
                ChannelPosition {
                    id: a.id,
                    position: 2,
                    parent_id: Some(kategorie.id),
                },
                // Ein Kanal eines anderen Servers und eine ID, die es nicht
                // gibt: beide werden uebergangen und reissen den Aufruf
                // nicht mit. Der Dienst hat vorher geprueft, dass es die
                // genannten gibt.
                ChannelPosition {
                    id: fremd.id,
                    position: 99,
                    parent_id: None,
                },
                ChannelPosition {
                    id: unbekannt,
                    position: 99,
                    parent_id: None,
                },
            ],
        )
        .await
        .unwrap();

    assert_eq!(
        store
            .for_guild(gilde_id)
            .await
            .unwrap()
            .iter()
            .map(|k| (k.id, k.position, k.parent_id))
            .collect::<Vec<_>>(),
        vec![
            (kategorie.id, 0, None),
            (b.id, 1, Some(kategorie.id)),
            (a.id, 2, Some(kategorie.id)),
        ],
    );
    // Der fremde Kanal steht unberuehrt da: eine Kanal-ID aus einem anderen
    // Server darf dieser Aufruf nicht treffen.
    assert_eq!(store.by_id(fremd.id).await.unwrap().unwrap().position, 7);

    // Und wieder heraus: `None` heisst „in keiner Kategorie" und wird
    // geschrieben, nicht uebergangen.
    store
        .set_positions(
            gilde_id,
            &[ChannelPosition {
                id: b.id,
                position: 3,
                parent_id: None,
            }],
        )
        .await
        .unwrap();
    assert_eq!(store.by_id(b.id).await.unwrap().unwrap().parent_id, None);

    store.set_positions(gilde_id, &[]).await.unwrap();
}

#[tokio::test]
async fn zuweisung_ist_idempotent_und_sagt_beim_abnehmen_bescheid() {
    let g = ids();
    let gilde_id = g.next_id();
    let mitglied = g.next_id();
    let store = MemoryRoleStore::new();
    store.insert(Role::everyone(gilde_id)).await.unwrap();

    let hoch = rolle(g.next_id(), gilde_id, "hoch", 5);
    let tief = rolle(g.next_id(), gilde_id, "tief", 1);
    for r in [&hoch, &tief] {
        store.insert(r.clone()).await.unwrap();
    }

    store.assign(gilde_id, mitglied, hoch.id).await.unwrap();
    store
        .assign(gilde_id, mitglied, hoch.id)
        .await
        .expect("zweimal zuweisen ist dasselbe wie einmal");
    store.assign(gilde_id, mitglied, tief.id).await.unwrap();

    // Aufsteigend nach position und **ohne** @everyone.
    assert_eq!(
        store
            .of_member(gilde_id, mitglied)
            .await
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        vec![tief.id, hoch.id],
    );

    let mut erwartet = vec![(mitglied, hoch.id), (mitglied, tief.id)];
    erwartet.sort_unstable();
    assert_eq!(store.assignments(gilde_id).await.unwrap(), erwartet);
    assert!(store.assignments(g.next_id()).await.unwrap().is_empty());

    assert!(store.unassign(gilde_id, mitglied, hoch.id).await.unwrap());
    assert!(!store.unassign(gilde_id, mitglied, hoch.id).await.unwrap());

    // Eine geloeschte Rolle nimmt ihre Zuweisungen mit. In PostgreSQL traegt
    // das der Fremdschluessel von member_roles; hier steht es von Hand, und
    // dieser Test ist der Grund, warum es nicht fehlen darf.
    assert!(store.delete(gilde_id, tief.id).await.unwrap());
    assert!(store.assignments(gilde_id).await.unwrap().is_empty());
    assert!(store
        .of_member(gilde_id, mitglied)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn ueberschreibung_setzen_ersetzen_loeschen() {
    let g = ids();
    let kanal_id = g.next_id();
    let rolle_id = g.next_id();
    let store = MemoryOverwriteStore::new();

    let fuer_rolle = Overwrite {
        channel_id: kanal_id,
        kind: OverwriteKind::Role,
        target_id: rolle_id,
        allow: Permissions::NONE,
        deny: Permissions::VIEW_CHANNEL,
    };
    // Dieselbe ID als Mitglied: Art und Ziel zusammen bilden den Schluessel,
    // das sind zwei Ueberschreibungen.
    let fuer_mitglied = Overwrite {
        kind: OverwriteKind::Member,
        allow: Permissions::VIEW_CHANNEL,
        deny: Permissions::NONE,
        ..fuer_rolle.clone()
    };
    store.put(fuer_rolle.clone()).await.unwrap();
    store.put(fuer_mitglied.clone()).await.unwrap();

    // Nach Art und Ziel geordnet: Rolle (1) vor Mitglied (2).
    assert_eq!(
        store.for_channel(kanal_id).await.unwrap(),
        vec![fuer_rolle.clone(), fuer_mitglied.clone()],
    );

    let ersetzt = Overwrite {
        allow: Permissions::SEND_MESSAGES,
        deny: Permissions::NONE,
        ..fuer_rolle.clone()
    };
    store.put(ersetzt.clone()).await.unwrap();
    assert_eq!(
        store.for_channel(kanal_id).await.unwrap(),
        vec![ersetzt, fuer_mitglied],
        "ersetzt und legt nicht dazu"
    );

    assert!(store
        .delete(kanal_id, OverwriteKind::Role, rolle_id)
        .await
        .unwrap());
    assert!(!store
        .delete(kanal_id, OverwriteKind::Role, rolle_id)
        .await
        .unwrap());
    assert_eq!(store.for_channel(kanal_id).await.unwrap().len(), 1);
    assert!(store.for_channel(g.next_id()).await.unwrap().is_empty());

    // Aufraeumen nach Ziel: beide Kanaele, aber nur diese Art.
    let zweiter_kanal = g.next_id();
    store
        .put(Overwrite {
            channel_id: zweiter_kanal,
            ..fuer_rolle.clone()
        })
        .await
        .unwrap();
    store.put(fuer_rolle.clone()).await.unwrap();
    let gilde_id = g.next_id();
    assert_eq!(
        store
            .delete_for_target(gilde_id, OverwriteKind::Role, rolle_id)
            .await
            .unwrap(),
        2,
    );
    assert_eq!(
        store.for_channel(kanal_id).await.unwrap().len(),
        1,
        "die Ueberschreibung auf das Mitglied bleibt"
    );
    assert_eq!(
        store
            .delete_for_target(gilde_id, OverwriteKind::Role, rolle_id)
            .await
            .unwrap(),
        0,
        "nichts zu tun ist kein Fehler"
    );
}

#[tokio::test]
async fn die_mitgliederliste_ist_nach_user_id_sortiert() {
    let g = ids();
    let store = MemoryGuildStore::new();
    let gilde_id = g.next_id();
    let andere = g.next_id();
    for id in [gilde_id, andere] {
        store
            .insert(Guild {
                id,
                name: "Die Kraehen".to_owned(),
                owner_id: g.next_id(),
                description: String::new(),
                icon: None,
                banner: None,
                rules: String::new(),
            })
            .await
            .unwrap();
    }

    let mut erwartet = Vec::new();
    for _ in 0..3 {
        let nutzer = g.next_id();
        store.add_member(gilde_id, nutzer).await.unwrap();
        erwartet.push(nutzer);
    }
    store.add_member(andere, g.next_id()).await.unwrap();
    erwartet.sort_unstable();

    assert_eq!(
        store
            .members(gilde_id)
            .await
            .unwrap()
            .iter()
            .map(|m| m.user_id)
            .collect::<Vec<_>>(),
        erwartet,
    );
    assert_eq!(store.members(andere).await.unwrap().len(), 1);
    assert!(store.members(g.next_id()).await.unwrap().is_empty());
}

// ── Verwaltung: Inhaber, Regeln, Auszeit, Sperren, Einladungen ───────────────

/// Ein Server mit genau diesem Inhaber, sonst leer.
///
/// `guild` und nicht `gilde`: kein neuer Code heisst so, auch kein
/// Testhelfer. Die `gilde_id`-Namen darueber sind der Bestand dieser Datei
/// und werden nicht in einem Durchgang mitgezogen -- das waere ein Diff
/// quer durch jede parallele Arbeit an ihr.
fn guild(id: Snowflake, owner_id: Snowflake) -> Guild {
    Guild {
        id,
        name: "Die Kraehen".to_owned(),
        owner_id,
        description: String::new(),
        icon: None,
        banner: None,
        rules: String::new(),
    }
}

#[tokio::test]
async fn inhaber_und_regeln_werden_gesetzt_und_nicht_erfunden() {
    let g = ids();
    let alt = g.next_id();
    let neu = g.next_id();
    let gilde_id = g.next_id();
    let store = MemoryGuildStore::new();
    store.insert(guild(gilde_id, alt)).await.unwrap();

    let nach = store.set_owner(gilde_id, neu).await.unwrap();
    assert_eq!(nach.owner_id, neu);
    assert_eq!(store.by_id(gilde_id).await.unwrap().unwrap().owner_id, neu);

    let nach = store.set_rules(gilde_id, "Sei freundlich.").await.unwrap();
    assert_eq!(nach.rules, "Sei freundlich.");
    // Und leer heisst wieder „keine Regeln" und nicht „ein leerer Absatz":
    // an dieser Unterscheidung haengt in `join_guild`, ob ueberhaupt eine
    // Zustimmung verlangt wird.
    assert!(store
        .set_rules(gilde_id, "")
        .await
        .unwrap()
        .rules
        .is_empty());

    // Auf eine Gilde, die es nicht gibt, 404 — und nicht stillschweigend
    // eine anlegen.
    for e in [
        store.set_owner(g.next_id(), neu).await.unwrap_err(),
        store.set_rules(g.next_id(), "x").await.unwrap_err(),
    ] {
        assert_eq!(e.status().as_u16(), 404, "{e}");
    }
}

#[tokio::test]
async fn eine_auszeit_steht_in_der_mitgliedschaft_und_legt_keine_an() {
    let g = ids();
    let besitzer = g.next_id();
    let fremder = g.next_id();
    let gilde_id = g.next_id();
    let store = MemoryGuildStore::new();
    store.insert(guild(gilde_id, besitzer)).await.unwrap();
    store.add_member(gilde_id, besitzer).await.unwrap();

    let bis = 1_767_225_600_000 + 60_000;
    let member = store
        .set_timeout(gilde_id, besitzer, Some(bis))
        .await
        .unwrap();
    assert_eq!(member.timeout_until_ms, Some(bis));
    assert!(member.timed_out_at(bis - 1));
    // Genau zum Ablauf ist sie vorbei und nicht erst danach: `>` und nicht
    // `>=`, damit „bis jetzt" nicht noch eine Millisekunde laenger gilt.
    assert!(!member.timed_out_at(bis));

    // Der Beitrittszeitpunkt bleibt, was er war — eine Auszeit ist keine
    // neue Mitgliedschaft. Genau darum ist sie ein Zeitstempel in der Zeile
    // und nicht ein Hinauswurf mit Wiederaufnahme: so behaelt sie Rollen und
    // Beitrittsdatum.
    let gelesen = store.member(gilde_id, besitzer).await.unwrap().unwrap();
    assert_eq!(gelesen, member);

    // Aufheben heisst `None` und nicht „in die Vergangenheit setzen".
    let frei = store.set_timeout(gilde_id, besitzer, None).await.unwrap();
    assert_eq!(frei.timeout_until_ms, None);
    assert!(!frei.timed_out_at(0));

    // Und auf eine Mitgliedschaft, die es nicht gibt: 404, und danach ist
    // sie auch nicht da. Eine Auszeit, die ein Mitglied **anlegt**, waere
    // ein Beitritt durch die Hintertuer.
    let e = store
        .set_timeout(gilde_id, fremder, Some(bis))
        .await
        .unwrap_err();
    assert_eq!(e.status().as_u16(), 404, "{e}");
    assert!(store.member(gilde_id, fremder).await.unwrap().is_none());
}

#[tokio::test]
async fn sperren_ersetzen_sich_und_entbannen_ist_idempotent() {
    let g = ids();
    let gilde_id = g.next_id();
    let urheber = g.next_id();
    let erster = g.next_id();
    let zweiter = g.next_id();
    let store = MemoryBanStore::new();

    let ban = |user_id: Snowflake, grund: &str, zeit: u64| Ban {
        guild_id: gilde_id,
        user_id,
        banned_by: urheber,
        reason: grund.to_owned(),
        created_at_ms: zeit,
    };

    store.insert(ban(erster, "Spam", 1_000)).await.unwrap();
    store.insert(ban(zweiter, "", 2_000)).await.unwrap();

    assert_eq!(
        store.by_id(gilde_id, erster).await.unwrap(),
        Some(ban(erster, "Spam", 1_000))
    );
    assert!(store.by_id(gilde_id, g.next_id()).await.unwrap().is_none());
    // Eine Sperre gilt je Server. Dieselbe Nutzer-ID in einer anderen Gilde
    // ist eine andere Zeile — sonst sperrte ein Server fuer alle.
    assert!(store.by_id(g.next_id(), erster).await.unwrap().is_none());

    // Neueste zuerst: das ist die Reihenfolge, die die Liste zusagt.
    let liste = store.for_guild(gilde_id).await.unwrap();
    assert_eq!(
        liste.iter().map(|b| b.user_id).collect::<Vec<_>>(),
        vec![zweiter, erster]
    );

    // Zweimal sperren ist ein Ersetzen und kein Konflikt: der Aufrufer
    // kennt den Unterschied nicht und soll ihn nicht kennen muessen.
    store
        .insert(ban(erster, "weiter Spam", 3_000))
        .await
        .unwrap();
    assert_eq!(
        store.by_id(gilde_id, erster).await.unwrap(),
        Some(ban(erster, "weiter Spam", 3_000))
    );
    assert_eq!(store.for_guild(gilde_id).await.unwrap().len(), 2);

    assert!(store.delete(gilde_id, erster).await.unwrap());
    // Und noch einmal: `false`, kein Fehler. Wer nicht gesperrt war, ist
    // danach genauso frei.
    assert!(!store.delete(gilde_id, erster).await.unwrap());
    assert!(store.by_id(gilde_id, erster).await.unwrap().is_none());
}

#[tokio::test]
async fn eine_einladung_wird_genau_so_oft_verbraucht_wie_sie_erlaubt() {
    let g = ids();
    let gilde_id = g.next_id();
    let einlader = g.next_id();
    let store = MemoryInviteStore::new();

    let jetzt = 1_767_225_600_000;
    let einladung = |code: &str, max_uses: u32, expires_at_ms: Option<u64>| Invite {
        code: code.to_owned(),
        guild_id: gilde_id,
        inviter_id: einlader,
        max_uses,
        uses: 0,
        expires_at_ms,
        created_at_ms: jetzt,
    };

    store.insert(einladung("zweimal", 2, None)).await.unwrap();
    store.insert(einladung("endlos", 0, None)).await.unwrap();
    store
        .insert(einladung("abgelaufen", 0, Some(jetzt)))
        .await
        .unwrap();

    assert_eq!(
        store.by_code("zweimal").await.unwrap().map(|i| i.uses),
        Some(0)
    );
    assert!(store.by_code("gibtsnicht").await.unwrap().is_none());

    // Zweimal heisst zweimal, und das dritte Mal ist `None` und kein
    // dritter Beitritt. Hier sitzt die Regel, auf die es ankommt: zwei
    // gleichzeitige Beitritte duerfen aus einer Einladung mit einer
    // Verwendung nicht zwei machen, und darum zaehlt `consume` im selben
    // Zug, in dem es prueft.
    assert_eq!(
        store
            .consume("zweimal", jetzt)
            .await
            .unwrap()
            .map(|i| i.uses),
        Some(1)
    );
    assert_eq!(
        store
            .consume("zweimal", jetzt)
            .await
            .unwrap()
            .map(|i| i.uses),
        Some(2)
    );
    assert!(store.consume("zweimal", jetzt).await.unwrap().is_none());
    // Und die Zeile bleibt stehen, verbraucht: wer den Code eintippt, soll
    // „aufgebraucht" lesen koennen und nicht „gibt es nicht".
    assert_eq!(
        store.by_code("zweimal").await.unwrap().map(|i| i.uses),
        Some(2)
    );

    // `max_uses == 0` ist unbegrenzt und nicht „null Mal".
    for erwartet in 1..=3 {
        assert_eq!(
            store
                .consume("endlos", jetzt)
                .await
                .unwrap()
                .map(|i| i.uses),
            Some(erwartet)
        );
    }

    // Die Grenze des Ablaufs, genau an der Millisekunde: `expires_at_ms`
    // ist der Augenblick, in dem sie **nicht** mehr gilt.
    assert_eq!(
        store
            .consume("abgelaufen", jetzt - 1)
            .await
            .unwrap()
            .map(|i| i.uses),
        Some(1)
    );
    assert!(store.consume("abgelaufen", jetzt).await.unwrap().is_none());
    assert!(store.consume("gibtsnicht", jetzt).await.unwrap().is_none());

    assert_eq!(store.for_guild(gilde_id).await.unwrap().len(), 3);

    assert!(store.delete("endlos").await.unwrap());
    assert!(!store.delete("endlos").await.unwrap());
    assert!(store.by_code("endlos").await.unwrap().is_none());
}
