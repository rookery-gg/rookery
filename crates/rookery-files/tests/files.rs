//! Der Dateidienst gegen den Speicher im Arbeitsspeicher.
//!
//! Hier geht es um die Regeln: welche Bytes durchkommen, welche nicht, und
//! welcher Name dabei herauskommt. Dieselben Methoden laufen in
//! `rookery-store/tests/pg.rs` gegen ein echtes PostgreSQL — dort geht es um
//! die Abfragen.

use std::sync::Arc;

use rookery_files::{
    sniff, FileKey, FileKind, FilePurpose, FileStore, Files, MemoryFileStore, StoredFile,
    MAX_UPLOAD_BYTES,
};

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
fn ein_banner_darf_mehr_als_ein_logo_und_beides_passt_in_die_routergrenze() {
    assert_eq!(FilePurpose::Icon.max_bytes(), 2 * 1024 * 1024);
    assert_eq!(FilePurpose::Banner.max_bytes(), 8 * 1024 * 1024);

    // MAX_UPLOAD_BYTES ist die Grenze am Router und muss darum das Maximum
    // ueber alle Zwecke sein — waere sie kleiner, waere der grosszuegigste
    // Zweck nicht erreichbar.
    assert_eq!(MAX_UPLOAD_BYTES, 8 * 1024 * 1024);
    for zweck in FilePurpose::ALL.iter().copied() {
        assert!(zweck.max_bytes() <= MAX_UPLOAD_BYTES, "{zweck:?}");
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
    };
    speicher.put(datei.clone()).await.unwrap();
    speicher.put(datei.clone()).await.unwrap();
    assert_eq!(speicher.by_key(&datei.key).await.unwrap(), Some(datei));
}
