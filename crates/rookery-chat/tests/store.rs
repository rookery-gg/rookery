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
    GuildStore as _, MemoryGuildStore, MemoryOverwriteStore, MemoryRoleStore, OverwriteStore as _,
    RoleStore as _,
};
use rookery_chat::{Guild, Overwrite, OverwriteKind, Permissions, Role};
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
