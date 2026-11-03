//! Die Pruefungen der Verwaltung: Regeln, Sperrgrund, Auszeit, Einladung.
//!
//! Sie stehen hier und nicht in `chat.rs`, weil sie noch keinen Aufrufer im
//! Dienst haben: `ban_member`, das Setzen einer Auszeit und die Einladungen
//! kommen mit den REST-Routen. Ungeprueft zu lassen, was es schon gibt, waere
//! das Gegenteil von „lieber eine sichtbare Luecke": die Funktionen sind da,
//! also ist auch zu zeigen, was sie zusagen — besonders die Grenzen, an denen
//! sich spaeter eine Route ausrichtet.

use std::collections::HashSet;

use rookery_chat::model::{
    check_invite_code, check_invite_limits, check_timeout, invite_code, normalize_ban_reason,
    normalize_guild_rules, Invite, BAN_REASON_MAX, GUILD_RULES_MAX, INVITE_CODE_LEN,
    INVITE_CODE_MAX, INVITE_MAX_AGE_MAX_S, INVITE_MAX_USES_MAX, TIMEOUT_MAX_MS,
};
use rookery_id::Snowflake;

fn id(n: u16) -> Snowflake {
    Snowflake::from_parts(1_767_225_600_000, 1, n).unwrap()
}

#[test]
fn serverregeln_werden_beschnitten_und_begrenzt() {
    assert_eq!(
        normalize_guild_rules("  Sei freundlich.  ").unwrap(),
        "Sei freundlich."
    );
    // Leer ist erlaubt und heisst „keine Regeln" — daran haengt in
    // `join_guild`, ob ueberhaupt eine Zustimmung verlangt wird.
    assert_eq!(normalize_guild_rules("   ").unwrap(), "");

    // Genau an der Grenze geht es noch, eines darueber nicht. Und gezaehlt
    // werden **Zeichen**, nicht Bytes: ein Text aus Umlauten waere sonst bei
    // der Haelfte zu Ende, und das waere eine Grenze, die niemand erklaeren
    // kann.
    assert_eq!(
        normalize_guild_rules(&"ä".repeat(GUILD_RULES_MAX))
            .unwrap()
            .chars()
            .count(),
        GUILD_RULES_MAX
    );
    let e = normalize_guild_rules(&"x".repeat(GUILD_RULES_MAX + 1)).unwrap_err();
    assert_eq!(e.status().as_u16(), 400, "{e}");

    // Unsichtbares wird abgewiesen und nicht entfernt: Regeln, die anders
    // aussehen als eingegeben, sind keine Regeln mehr.
    let e = normalize_guild_rules("Sei \u{202e}freundlich").unwrap_err();
    assert_eq!(e.status().as_u16(), 400, "{e}");
}

#[test]
fn ein_sperrgrund_darf_fehlen_aber_nicht_ausufern() {
    assert_eq!(normalize_ban_reason("  Spam  ").unwrap(), "Spam");
    // Keiner angegeben ist eine gueltige Angabe. Einen Grund zur Pflicht zu
    // machen ergibt „asdf".
    assert_eq!(normalize_ban_reason("").unwrap(), "");

    assert_eq!(
        normalize_ban_reason(&"ä".repeat(BAN_REASON_MAX))
            .unwrap()
            .chars()
            .count(),
        BAN_REASON_MAX
    );
    for roh in ["x".repeat(BAN_REASON_MAX + 1), "Spam\u{200b}".to_owned()] {
        let e = normalize_ban_reason(&roh).unwrap_err();
        assert_eq!(e.status().as_u16(), 400, "{e}");
    }
}

#[test]
fn eine_auszeit_liegt_in_der_zukunft_und_nicht_zu_weit() {
    let jetzt = 1_767_225_600_000;

    assert_eq!(check_timeout(jetzt + 1, jetzt).unwrap(), jetzt + 1);
    assert_eq!(
        check_timeout(jetzt + TIMEOUT_MAX_MS, jetzt).unwrap(),
        jetzt + TIMEOUT_MAX_MS
    );

    // Die Vergangenheit und das Jetzt werden **abgewiesen** und nicht als
    // „Auszeit aufheben" gelesen. Zwei Bedeutungen fuer einen Aufruf waeren
    // die Gelegenheit, mit einer falsch gerechneten Dauer versehentlich zu
    // entsperren.
    for bis in [0, jetzt - 1, jetzt] {
        let e = check_timeout(bis, jetzt).unwrap_err();
        assert_eq!(e.status().as_u16(), 400, "{bis}: {e}");
    }
    let e = check_timeout(jetzt + TIMEOUT_MAX_MS + 1, jetzt).unwrap_err();
    assert_eq!(e.status().as_u16(), 400, "{e}");
}

#[test]
fn ein_einladungscode_ist_kurz_lesbar_und_nicht_erratbar() {
    let code = invite_code().unwrap();
    assert_eq!(code.chars().count(), INVITE_CODE_LEN);
    // Was die Erzeugung ausgibt, muss die Pruefung annehmen — sonst waere
    // eine Einladung erzeugbar und nicht einloesbar.
    check_invite_code(&code).unwrap();

    // Die verwechselbaren Zeichen fehlen, und zwar in jedem Code: `l` neben
    // `1`, `O` neben `0`. Ein Code wird vorgelesen und abgetippt.
    //
    // Hundert Codes und nicht einer: bei acht Zeichen aus 32 trifft ein
    // einzelner Code ein bestimmtes Zeichen nur mit rund 22 Prozent, und ein
    // Alphabet, in das jemand ein `l` zurueckschreibt, soll hier auffallen
    // und nicht beim Support.
    let mut gesehen = HashSet::new();
    let mut codes = HashSet::new();
    for _ in 0..100 {
        let code = invite_code().unwrap();
        for c in code.chars() {
            assert!(
                c.is_ascii_lowercase() || c.is_ascii_digit(),
                "nur Kleinbuchstaben und Ziffern: {code}"
            );
            assert!(!"l1o0i".contains(c) || c == 'i', "verwechselbar: {code}");
            gesehen.insert(c);
        }
        codes.insert(code);
    }
    assert!(!gesehen.contains(&'l'));
    assert!(!gesehen.contains(&'o'));
    assert!(!gesehen.contains(&'0'));
    assert!(!gesehen.contains(&'1'));
    // Und die Codes wiederholen sich nicht: ein Zaehler oder eine Uhr an
    // dieser Stelle faellt hier auf, denn beide ergaeben Nachbarn.
    assert_eq!(codes.len(), 100, "zwei gleiche Codes aus 100 Zuegen");
}

#[test]
fn ein_fremder_code_kommt_nicht_bis_zur_abfrage() {
    // Die Pruefung steht **vor** der Datenbank: `code` kommt aus einem
    // URL-Segment, und ein langes Segment soll nicht zum
    // Primaerschluesselvergleich einer Tabelle werden.
    for roh in [
        String::new(),
        "x".repeat(INVITE_CODE_MAX + 1),
        "ABCDEFGH".to_owned(),
        "abcd efg".to_owned(),
        "abcd-efg".to_owned(),
        "abcdefgö".to_owned(),
        // Genau die Zeichen, die das Alphabet weglaesst: sie sind kein
        // gueltiger Code, auch wenn sie wie einer aussehen.
        "abcdefgl".to_owned(),
        "abcdefg0".to_owned(),
    ] {
        let e = check_invite_code(&roh).unwrap_err();
        assert_eq!(e.status().as_u16(), 400, "{roh:?}: {e}");
    }

    // Kuerzer als die Erzeugung ist in Ordnung: die Grenze der Pruefung ist
    // nicht die Laenge der Erzeugung, damit ein Code aus einer frueheren
    // Laenge einloesbar bleibt.
    check_invite_code("abcd").unwrap();
}

#[test]
fn die_grenzen_einer_einladung_fangen_den_zahlendreher() {
    check_invite_limits(0, 0).unwrap();
    check_invite_limits(INVITE_MAX_USES_MAX, INVITE_MAX_AGE_MAX_S).unwrap();

    for (uses, age) in [(INVITE_MAX_USES_MAX + 1, 0), (0, INVITE_MAX_AGE_MAX_S + 1)] {
        let e = check_invite_limits(uses, age).unwrap_err();
        assert_eq!(e.status().as_u16(), 400, "{uses}/{age}: {e}");
    }
}

#[test]
fn eine_einladung_gilt_bis_zur_grenze_und_nicht_darueber() {
    let jetzt = 1_767_225_600_000;
    let einladung = |max_uses: u32, uses: u32, expires_at_ms: Option<u64>| Invite {
        code: "abcdefgh".to_owned(),
        guild_id: id(3),
        inviter_id: id(7),
        max_uses,
        uses,
        expires_at_ms,
        created_at_ms: jetzt,
    };

    // `max_uses == 0` heisst unbegrenzt und nicht „null Mal". Das ist die
    // Lesart, die man falsch herum einbauen kann, und sie steht hier fest.
    assert!(einladung(0, 1_000_000, None).valid_at(jetzt));

    assert!(einladung(2, 1, None).valid_at(jetzt));
    assert!(!einladung(2, 2, None).valid_at(jetzt));

    // Der Ablauf ist der Augenblick, in dem sie **nicht** mehr gilt.
    assert!(einladung(0, 0, Some(jetzt + 1)).valid_at(jetzt));
    assert!(!einladung(0, 0, Some(jetzt)).valid_at(jetzt));
}
