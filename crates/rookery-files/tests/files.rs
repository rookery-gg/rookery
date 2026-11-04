//! Der Dateidienst gegen den Speicher im Arbeitsspeicher.
//!
//! Hier geht es um die Regeln: welche Bytes durchkommen, welche nicht, und
//! welcher Name dabei herauskommt. Dieselben Methoden laufen in
//! `rookery-store/tests/pg.rs` gegen ein echtes PostgreSQL — dort geht es um
//! die Abfragen.

use std::sync::Arc;

use rookery_files::sign::{SignatureError, UrlSigner, MIN_SECRET_LEN, TTL_MS};
use rookery_files::{
    sniff, FileKey, FileKind, FilePurpose, FileStore, Files, MemoryFileStore, StoredFile,
};

/// Ein Geheimnis, das lang genug ist, und ein zweites daneben.
///
/// Ausgeschrieben und nicht gewuerfelt: ein Test mit Zufall, der einmal in
/// tausend Laeufen fehlschlaegt, wird abgeschaltet und nicht repariert.
fn geheimnis() -> Vec<u8> {
    b"0123456789abcdef0123456789abcdef".to_vec()
}

fn fremdes_geheimnis() -> Vec<u8> {
    b"fedcba9876543210fedcba9876543210".to_vec()
}

/// Ein Dienst mit frischem Speicher.
fn files() -> Files {
    Files::new(Arc::new(MemoryFileStore::new()))
}

/// Die kuerzeste Bytefolge, die als die jeweilige Art durchgeht.
///
/// Mehr ist nicht noetig: geprueft wird die Kennung und nicht, ob ein
/// Dekoder daraus ein Bild macht. Dass das so ist, steht im Kommentar von
/// `sniff` — und dieser Test haelt es fest.
fn png() -> Vec<u8> {
    let mut b = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    b.extend_from_slice(b"IHDR");
    b
}

fn jpeg() -> Vec<u8> {
    vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10]
}

fn gif(fassung: &[u8]) -> Vec<u8> {
    let mut b = fassung.to_vec();
    b.extend_from_slice(&[0x01, 0x00, 0x01, 0x00]);
    b
}

fn webp() -> Vec<u8> {
    let mut b = b"RIFF".to_vec();
    // Vier Bytes Laenge. Absichtlich unsinnig: sie wird nicht geprueft.
    b.extend_from_slice(&[0xAA, 0xBB, 0xCC, 0xDD]);
    b.extend_from_slice(b"WEBPVP8 ");
    b
}

#[test]
fn jede_erlaubte_art_wird_an_ihren_bytes_erkannt() {
    assert_eq!(sniff(&png()).unwrap(), FileKind::Png);
    assert_eq!(sniff(&jpeg()).unwrap(), FileKind::Jpeg);
    assert_eq!(sniff(&webp()).unwrap(), FileKind::Webp);
    assert_eq!(sniff(&gif(b"GIF87a")).unwrap(), FileKind::Gif);
    assert_eq!(sniff(&gif(b"GIF89a")).unwrap(), FileKind::Gif);

    assert_eq!(FileKind::Png.as_mime(), "image/png");
    assert_eq!(FileKind::Jpeg.as_mime(), "image/jpeg");
    assert_eq!(FileKind::Webp.as_mime(), "image/webp");
    assert_eq!(FileKind::Gif.as_mime(), "image/gif");
}

#[test]
fn ein_svg_kommt_nicht_durch() {
    // Der Grund steht bei `FileKind`: ein SVG ist ein Dokument mit Skript,
    // und ausgeliefert unter unserer Adresse waere es XSS. Beide
    // Schreibweisen — mit und ohne XML-Vorspann —, weil beide gueltige
    // SVG-Dateien sind.
    for roh in [
        &br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#[..],
        &br#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg"/>"#[..],
    ] {
        let err = sniff(roh).unwrap_err();
        assert_eq!(err.status().as_u16(), 400);
        assert_eq!(err.to_problem().field.as_deref(), Some("file"));
        // Die Meldung soll sagen, was erlaubt ist — sonst raet der
        // Hochladende.
        assert!(err.to_string().contains("PNG"), "{err}");
    }
}

#[test]
fn ein_html_dokument_kommt_nicht_durch() {
    let err = sniff(b"<!DOCTYPE html><html><body>hallo</body></html>").unwrap_err();
    assert_eq!(err.status().as_u16(), 400);
    assert_eq!(err.to_problem().field.as_deref(), Some("file"));
}

#[test]
fn abgeschnittene_und_leere_dateien_kommen_nicht_durch() {
    // Kuerzer als die Kennung: `starts_with` darf dabei nicht in Panik
    // geraten und `&bytes[8..12]` nicht aus dem Rahmen laufen.
    let vollstaendig = png();
    for laenge in 0..vollstaendig.len().min(8) {
        let err = sniff(&vollstaendig[..laenge]).unwrap_err();
        assert_eq!(err.status().as_u16(), 400, "{laenge} Bytes");
    }

    // RIFF ohne die Behaelterart ist genau der Fall, der ohne
    // Laengenpruefung ein Panic waere.
    let err = sniff(b"RIFF\x00\x00\x00\x00WEB").unwrap_err();
    assert_eq!(err.status().as_u16(), 400);

    let err = sniff(&[]).unwrap_err();
    assert_eq!(err.status().as_u16(), 400);
}

#[tokio::test]
async fn zu_grosse_dateien_nennen_groesse_und_grenze() {
    let files = files();

    for zweck in FilePurpose::ALL.iter().copied() {
        let grenze = zweck.max_bytes();
        // Ein Byte zu viel. Der Inhalt ist ein gueltiges PNG — die
        // Groesse wird vor der Erkennung geprueft, und das soll der Test
        // nicht verdecken.
        let mut zu_gross = png();
        zu_gross.resize(grenze + 1, 0);

        let err = files.store(zweck, zu_gross).await.unwrap_err();
        assert_eq!(err.status().as_u16(), 413, "{zweck:?}");
        let text = err.to_string();
        assert!(text.contains(&grenze.to_string()), "{text}");
        assert!(text.contains(&(grenze + 1).to_string()), "{text}");

        // Genau an der Grenze geht es noch.
        let mut gerade_so = png();
        gerade_so.resize(grenze, 0);
        files.store(zweck, gerade_so).await.unwrap();
    }
}

#[tokio::test]
async fn die_groesse_wird_vor_der_art_geprueft() {
    // Sonst haette ein Riesen-Upload erst Hash und Erkennung bezahlt, bevor
    // er abgelehnt wird. Unbrauchbare Bytes **und** zu gross: der Fehler
    // muss 413 sein und nicht 400.
    let files = files();
    let zu_gross = vec![0x00; FilePurpose::Icon.max_bytes() + 1];
    let err = files.store(FilePurpose::Icon, zu_gross).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 413, "{err}");
}

#[test]
fn ein_banner_darf_mehr_als_ein_logo() {
    assert_eq!(FilePurpose::Icon.max_bytes(), 2 * 1024 * 1024);
    assert_eq!(FilePurpose::Banner.max_bytes(), 8 * 1024 * 1024);

    // Die Zahlen stehen hier ausgeschrieben, damit ein Tippfehler in
    // `max_bytes` auffaellt und nicht nur eine Beziehung zwischen zwei
    // Werten, die beide falsch sein koennen. Und kein Zweck darf 0 sein:
    // das waere eine Grenze, an der jeder Upload scheitert.
    for zweck in FilePurpose::ALL.iter().copied() {
        assert!(zweck.max_bytes() > 0, "{zweck:?}");
    }
}

#[test]
fn ein_schluessel_aus_dem_pfad_wird_geprueft() {
    // Der Grund, warum es `FileKey::parse` gibt: der Schluessel kommt aus
    // einem URL-Pfad.
    for roh in [
        "../../etc/passwd",
        "..",
        "/etc/passwd",
        // 64 Zeichen, aber nicht hexadezimal: die Laenge allein genuegt
        // nicht.
        &"z".repeat(64),
        // Grossbuchstaben: derselbe Inhalt haette sonst zwei Adressen und
        // damit zwei Eintraege in jedem Zwischenspeicher.
        &"A".repeat(64),
        &"0123456789ABCDEF".repeat(4),
        // 63 und 65 Zeichen.
        &"a".repeat(63),
        &"a".repeat(65),
        "",
    ] {
        let err = FileKey::parse(roh).unwrap_err();
        assert_eq!(err.status().as_u16(), 400, "{roh:?}");
        assert_eq!(err.to_problem().field.as_deref(), Some("key"), "{roh:?}");
    }

    let gut = "e".repeat(64);
    assert_eq!(FileKey::parse(&gut).unwrap().as_str(), gut);
}

#[test]
fn gleicher_inhalt_ergibt_gleichen_schluessel() {
    let a = FileKey::from_content(b"dieselben Bytes");
    let b = FileKey::from_content(b"dieselben Bytes");
    let c = FileKey::from_content(b"andere Bytes");
    assert_eq!(a, b);
    assert_ne!(a, c);

    // Der SHA-256 der leeren Eingabe ist eine bekannte Zahl; damit haengt
    // dieser Test an der Festlegung "SHA-256, hexadezimal, klein" und nicht
    // nur an sich selbst.
    assert_eq!(
        FileKey::from_content(b"").as_str(),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
    );

    // Und was `from_content` baut, nimmt `parse` an.
    let aus_pfad = FileKey::parse(a.as_str()).unwrap();
    assert_eq!(aus_pfad, a);
}

#[tokio::test]
async fn derselbe_inhalt_zweimal_ist_kein_konflikt() {
    let files = files();
    let erst = files.store(FilePurpose::Icon, png()).await.unwrap();
    let nochmal = files.store(FilePurpose::Icon, png()).await.unwrap();

    // Gleicher Schluessel, gleiche Art, gleiche Bytes — und kein Fehler.
    // Ein Konflikt waere hier falsch: zwei Server duerfen dasselbe Logo
    // haben.
    assert_eq!(erst, nochmal);
    assert_eq!(erst.key, FileKey::from_content(&png()));
    assert_eq!(erst.kind, FileKind::Png);

    // Und auch ueber einen anderen Zweck, mit anderer Grenze.
    let als_banner = files.store(FilePurpose::Banner, png()).await.unwrap();
    assert_eq!(als_banner.key, erst.key);
}

#[tokio::test]
async fn abgelegtes_laesst_sich_holen_und_loeschen() {
    let speicher = Arc::new(MemoryFileStore::new());
    let files = Files::new(Arc::clone(&speicher) as Arc<dyn FileStore>);

    let unbekannt = FileKey::from_content(b"nie abgelegt");
    assert!(files.fetch(&unbekannt).await.unwrap().is_none());
    assert!(!speicher.delete(&unbekannt).await.unwrap());

    let abgelegt = files.store(FilePurpose::Icon, webp()).await.unwrap();
    let geholt = files.fetch(&abgelegt.key).await.unwrap().unwrap();
    assert_eq!(geholt, abgelegt);
    assert_eq!(geholt.kind, FileKind::Webp);

    assert!(speicher.delete(&abgelegt.key).await.unwrap());
    assert!(files.fetch(&abgelegt.key).await.unwrap().is_none());
    // Zweimal loeschen ist kein Fehler, sondern `false`.
    assert!(!speicher.delete(&abgelegt.key).await.unwrap());
}

#[tokio::test]
async fn der_speicher_nimmt_was_der_dienst_gebaut_hat() {
    // Der Speicher selbst prueft nichts: er ist die Ablage, nicht das Tor.
    // Dieser Test haelt das fest, damit niemand die Pruefung dorthin
    // verschiebt und sie im Dienst entfernt.
    let speicher = MemoryFileStore::new();
    let datei = StoredFile {
        key: FileKey::from_content(&jpeg()),
        kind: FileKind::Jpeg,
        bytes: jpeg(),
        public_delivery: true,
    };
    speicher.put(datei.clone()).await.unwrap();
    speicher.put(datei.clone()).await.unwrap();
    assert_eq!(speicher.by_key(&datei.key).await.unwrap(), Some(datei));
}

// ── Zweck und Auslieferung ───────────────────────────────────────────────

#[test]
fn jeder_zweck_sagt_ausdruecklich_ob_er_oeffentlich_ist() {
    // Hier stand `jeder_heutige_zweck_ist_oeffentlich`, eine Schleife ueber
    // `FilePurpose::ALL` mit einem einzigen `assert!`. Das ging, solange
    // alle Zwecke oeffentlich waren; mit dem Anhang gibt es den ersten
    // privaten, und eine Schleife mit einer Erwartung kann das nicht mehr
    // sagen.
    //
    // Also eine ausgeschriebene Tabelle. Sie ist mehr als die Umkehrung von
    // `public_delivery`: sie ist die Zusage, dass Logo und Banner die
    // signierte Auslieferung **nicht** mitbekommen haben — ein Logo, das nur
    // mit kurzlebiger Signatur laedt, bricht jede Einladungsseite, und das
    // faellt ohne diesen Test erst jemandem auf, der eine Einladung
    // oeffnet.
    for (zweck, erwartet) in [
        (FilePurpose::Icon, true),
        (FilePurpose::Banner, true),
        (FilePurpose::Attachment, false),
    ] {
        assert_eq!(zweck.public_delivery(), erwartet, "{zweck:?}");
    }
}

#[test]
fn die_liste_aller_zwecke_ist_vollstaendig() {
    // `FilePurpose::ALL` ist die eine bewusste Luecke von `model.rs`: ein
    // neuer Zweck faellt in `public_delivery` als Uebersetzungsfehler auf,
    // in dieser Liste aber nicht — wer ihn vergisst, nimmt ihn nur still
    // aus jeder Pruefung heraus, die ueber sie laeuft. Dieser Test ist das
    // Gegengewicht: er nennt jeden Zweck ausgeschrieben, also faellt ein
    // fehlender Eintrag hier auf.
    let mut alle = FilePurpose::ALL.to_vec();
    let mut erwartet = vec![
        FilePurpose::Icon,
        FilePurpose::Banner,
        FilePurpose::Attachment,
    ];
    // Ueber die Zahl und den Inhalt, nicht ueber die Reihenfolge: in welcher
    // Folge die Zwecke stehen, ist keine Zusage.
    alle.sort_by_key(|z| format!("{z:?}"));
    erwartet.sort_by_key(|z| format!("{z:?}"));
    assert_eq!(alle, erwartet);
}

#[test]
fn ein_anhang_darf_mehr_als_ein_banner() {
    // 25 MiB, und die Zahl steht hier ausgeschrieben, damit ein Tippfehler
    // in `max_bytes` auffaellt. Sie ist **nicht** grosszuegig gewaehlt: die
    // Bytes liegen in PostgreSQL und werden nicht gestreamt, also steht
    // jede Datei beim Annehmen wie beim Ausliefern vollstaendig im
    // Arbeitsspeicher.
    assert_eq!(FilePurpose::Attachment.max_bytes(), 25 * 1024 * 1024);
    assert!(FilePurpose::Attachment.max_bytes() > FilePurpose::Banner.max_bytes());
}

#[tokio::test]
async fn der_zweck_wandert_mit_in_die_zeile() {
    // Beim Ausliefern ist nur der Schluessel bekannt, und der sagt nichts
    // darueber, wozu er gehoert. Also muss es die Zeile sagen.
    let files = files();
    let abgelegt = files.store(FilePurpose::Icon, png()).await.unwrap();
    let geholt = files.fetch(&abgelegt.key).await.unwrap().unwrap();
    assert!(geholt.public_delivery);
}

#[tokio::test]
async fn oeffentlich_gewinnt_beim_zweiten_ablegen() {
    // Der Schluessel ist der Inhalt, also teilen zwei Zwecke eine Zeile.
    // Die Richtung ist die Entscheidung: umgekehrt koennte jemand einem
    // Serverlogo die oeffentliche Auslieferung nehmen, indem er dieselben
    // Bytes privat ablegt — und jede Einladungsseite waere kaputt, ohne
    // dass von aussen zu sehen ist, warum.
    //
    // Durch den **Speicher** und nicht durch den Dienst, obwohl es mit dem
    // Anhang inzwischen einen privaten Zweck gibt: die Regel gehoert
    // `FileStore::put`, und sie soll auch dann gelten, wenn ein Aufrufer
    // ohne `Files` schreibt. Dass derselbe Weg ueber den Dienst dasselbe
    // ergibt, prueft `ein_anhang_nimmt_einem_logo_nicht_die_auslieferung`
    // darunter.
    let speicher = MemoryFileStore::new();
    let privat = StoredFile {
        key: FileKey::from_content(&png()),
        kind: FileKind::Png,
        bytes: png(),
        public_delivery: false,
    };
    let oeffentlich = StoredFile {
        public_delivery: true,
        ..privat.clone()
    };

    // Privat, dann oeffentlich: die Zeile wird oeffentlich.
    speicher.put(privat.clone()).await.unwrap();
    assert_eq!(
        speicher.by_key(&privat.key).await.unwrap(),
        Some(privat.clone())
    );
    speicher.put(oeffentlich.clone()).await.unwrap();
    assert_eq!(
        speicher.by_key(&privat.key).await.unwrap(),
        Some(oeffentlich.clone())
    );

    // Und oeffentlich, dann privat: die Zeile bleibt oeffentlich.
    speicher.put(privat).await.unwrap();
    assert_eq!(
        speicher.by_key(&oeffentlich.key).await.unwrap(),
        Some(oeffentlich)
    );
}

#[tokio::test]
async fn ein_anhang_nimmt_einem_logo_nicht_die_auslieferung() {
    // Derselbe Vorgang wie darueber, aber durch den **Dienst** und mit
    // echten Zwecken — das geht erst, seit es einen privaten gibt. Der Fall
    // ist der, der im Betrieb eintritt: jemand haengt dieselben Bytes an
    // eine Nachricht, die irgendwo schon ein Serverlogo sind.
    let files = files();
    files.store(FilePurpose::Icon, png()).await.unwrap();
    let anhang = files.store(FilePurpose::Attachment, png()).await.unwrap();

    // Die Zeile bleibt oeffentlich. Die Einladungsseite laedt das Logo
    // weiter ohne Signatur.
    let zeile = files.fetch(&anhang.key).await.unwrap().unwrap();
    assert!(zeile.public_delivery);

    // Und das ist der benannte Preis dieser Richtung, nicht ein Versehen:
    // genau dieser Anhang ist damit ohne Signatur lesbar. Er ist es, weil
    // dieselben Bytes schon oeffentlich in dieser Rookery liegen — wer das
    // ausnutzen will, muss sie vorher haben und erfaehrt also nichts, was
    // er nicht schon weiss. Die andere Richtung waere die schlimmere: sie
    // koennte jedem Logo die oeffentliche Auslieferung nehmen.
    //
    // Was der Dienst **zurueckgibt**, sagt trotzdem "privat": `store`
    // antwortet mit dem, was der Aufrufer uebergeben hat, und nicht mit der
    // Zeile. Die Begruendung steht an `Files::store`.
    assert!(!anhang.public_delivery);
}

#[tokio::test]
async fn ein_anhang_wird_nur_mit_signatur_ausgeliefert() {
    // Die Zusage, auf der die ganze Auslieferung eines Anhangs steht: ein
    // Anhang haengt in einem Kanal, den eine Ueberschreibung verbergen
    // kann, und die Auslieferungsroute hat nur den Schluessel. Also muss
    // der Zweck in die Zeile.
    let files = files();
    let anhang = files.store(FilePurpose::Attachment, jpeg()).await.unwrap();
    let zeile = files.fetch(&anhang.key).await.unwrap().unwrap();
    assert!(!zeile.public_delivery);
}

// ── Signierte Adressen ───────────────────────────────────────────────────

#[test]
fn eine_frische_signatur_gilt_und_eine_alte_nicht() {
    let signer = UrlSigner::new(&geheimnis()).unwrap();
    let key = FileKey::from_content(b"ein Anhang");

    let jetzt = 1_800_000_000_000;
    let exp = jetzt + TTL_MS;
    let sig = signer.sign(&key, exp);

    // Waehrend des Fensters, am letzten erlaubten Millisekundenwert, und
    // einen danach. Die Grenze gehoert in den Test, weil ein `>` statt
    // `>=` sonst niemandem auffaellt.
    signer.verify(&key, exp, &sig, jetzt).unwrap();
    signer.verify(&key, exp, &sig, exp).unwrap();
    assert_eq!(
        signer.verify(&key, exp, &sig, exp + 1),
        Err(SignatureError::Expired {
            exp_ms: exp,
            now_ms: exp + 1,
        }),
    );

    // Und eine Signatur, die vor dem Ausstellen geprueft wird, gilt auch:
    // die Uhren zweier Knoten liegen ein paar Millisekunden auseinander,
    // und ein `now < ausgestellt` gibt es in der Signatur gar nicht — sie
    // traegt nur den Ablauf.
    signer.verify(&key, exp, &sig, 0).unwrap();
}

#[test]
fn eine_verdrehte_signatur_gilt_nicht() {
    let signer = UrlSigner::new(&geheimnis()).unwrap();
    let key = FileKey::from_content(b"ein Anhang");
    let andere = FileKey::from_content(b"ein anderer Anhang");
    let exp = 1_800_000_000_000;
    let sig = signer.sign(&key, exp);
    let jetzt = exp - 1;

    // Ein anderer Schluessel mit derselben Signatur: sonst oeffnete eine
    // Adresse jede Datei.
    assert_eq!(
        signer.verify(&andere, exp, &sig, jetzt),
        Err(SignatureError::Mismatch)
    );
    // Ein spaeterer Ablauf mit derselben Signatur: sonst verlaengerte sich
    // jede Adresse durch Umschreiben.
    assert_eq!(
        signer.verify(&key, exp + 1, &sig, jetzt),
        Err(SignatureError::Mismatch)
    );

    for kaputt in [
        // Ein Zeichen anders, und zwar im **letzten** Byte: ein Vergleich,
        // der vorne abbricht, wuerde das zwar auch merken — er verraet
        // dabei aber ueber die Laufzeit, wie weit er gekommen ist. Das ist
        // der Grund fuer `subtle::ConstantTimeEq`, und dieser Test kann
        // nur das Ergebnis festhalten, nicht die Laufzeit messen.
        format!(
            "{}{}",
            &sig[..sig.len() - 1],
            if sig.ends_with('0') { '1' } else { '0' }
        ),
        // Dieselbe Signatur in Grossbuchstaben: abgelehnt und nicht
        // umgeschrieben, sonst haette dieselbe Datei im selben Fenster
        // mehrere gueltige Adressen.
        sig.to_uppercase(),
        // Zu kurz, zu lang, leer, kein Hex.
        sig[..sig.len() - 1].to_owned(),
        format!("{sig}0"),
        String::new(),
        "nicht einmal hexadezimal".to_owned(),
    ] {
        assert_eq!(
            signer.verify(&key, exp, &kaputt, jetzt),
            Err(SignatureError::Mismatch),
            "{kaputt}",
        );
    }
}

#[test]
fn ein_fremdes_geheimnis_signiert_nicht_fuer_uns() {
    // Das ist der Fall, der im Betrieb wirklich auftritt: zwei Knoten mit
    // verschiedenen Geheimnissen. Dass es nicht geht, ist der Grund, warum
    // der Wert aus der Konfiguration kommt und nicht je Prozess erzeugt
    // wird.
    let unser = UrlSigner::new(&geheimnis()).unwrap();
    let fremder = UrlSigner::new(&fremdes_geheimnis()).unwrap();
    let key = FileKey::from_content(b"ein Anhang");
    let exp = 1_800_000_000_000;

    let sig = fremder.sign(&key, exp);
    assert_ne!(sig, unser.sign(&key, exp));
    assert_eq!(
        unser.verify(&key, exp, &sig, exp - 1),
        Err(SignatureError::Mismatch)
    );
}

#[test]
fn ein_zu_kurzes_geheimnis_wird_abgelehnt() {
    // Die Regel steht nur hier und nicht zusaetzlich in `Config`: zwei
    // Stellen mit derselben Regel laufen auseinander.
    let err = UrlSigner::new(&[b'x'; MIN_SECRET_LEN - 1]).unwrap_err();
    assert_eq!(err.status().as_u16(), 400);
    assert_eq!(
        err.to_problem().field.as_deref(),
        Some("file_url_secret"),
        "der Aufrufer haengt den Namen der Variablen davor",
    );

    UrlSigner::new(&[b'x'; MIN_SECRET_LEN]).unwrap();
}

#[test]
fn eine_signatur_ist_64_zeichen_kleines_hex() {
    // Die Form steht in der Adresse, also gehoert sie in einen Test: ein
    // Wechsel auf base64 oder auf Grossbuchstaben wuerde jede
    // ausgestellte Adresse entwerten, und das soll nicht nebenbei
    // passieren.
    let signer = UrlSigner::new(&geheimnis()).unwrap();
    let sig = signer.sign(&FileKey::from_content(b"ein Anhang"), 1);
    assert_eq!(sig.len(), 64, "{sig}");
    assert!(
        sig.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "{sig}",
    );

    // Und dieselbe Eingabe ergibt dieselbe Signatur — sonst koennte ein
    // zweiter Knoten sie nicht nachrechnen.
    assert_eq!(sig, signer.sign(&FileKey::from_content(b"ein Anhang"), 1));

    // Das Geheimnis steht nicht in der Debug-Ausgabe.
    assert_eq!(format!("{signer:?}"), "UrlSigner(…)");
}

#[test]
fn die_lebensdauer_ist_kurz_und_nicht_null() {
    // Null hiesse: jede Adresse ist beim Ausstellen schon abgelaufen.
    // Stunden hiessen: eine weitergegebene Adresse ist stundenlang
    // brauchbar. Die Zahl steht ausgeschrieben, damit ein Tippfehler
    // auffaellt.
    assert_eq!(TTL_MS, 5 * 60 * 1000);
}
