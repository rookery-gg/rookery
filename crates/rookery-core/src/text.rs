//! Pruefungen auf Zeichen, die eine Zeichenkette anders aussehen lassen, als
//! sie ist.
//!
//! Steht hier und nicht im jeweiligen Dienst, weil Namen in mindestens zwei
//! Domaenen vorkommen — Nutzer- und Anzeigenamen in `rookery-auth`, Gilden-
//! und Kanalnamen in `rookery-chat` — und zwei Kopien derselben Pruefung
//! irgendwann auseinanderlaufen.

/// Ob die Zeichenkette ein Steuer- oder Richtungszeichen enthaelt.
///
/// `char::is_control` deckt nur die Unicode-Kategorie Cc ab, also die alten
/// ASCII-Steuerzeichen. Die gefaehrlicheren Zeichen stehen in Cf: U+202E
/// dreht die Leserichtung um, sodass eine Zeichenkette als etwas voellig
/// anderes erscheint, als sie ist, und die Nullbreitenzeichen erlauben zwei
/// Namen, die identisch aussehen und verschieden sind. In einer
/// Mitglieder- oder Kanalliste ist beides eine Einladung zur Verwechslung.
///
/// Wie ernst das gemeint ist, zeigt der Compiler selbst: ein echtes U+202E
/// in diesem Kommentar laesst `rustc` die Uebersetzung mit
/// `text_direction_codepoint_in_literal` abbrechen.
///
/// **Nicht** fuer Nachrichtentext gedacht. U+200D verbindet
/// Emoji-Sequenzen; wer es dort verbietet, zerlegt jede Familie in
/// Einzelpersonen.
#[must_use]
pub fn has_invisible(s: &str) -> bool {
    s.chars().any(is_invisible)
}

/// Ob dieses einzelne Zeichen unsichtbar oder richtungsaendernd ist.
#[must_use]
pub fn is_invisible(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{200b}'..='\u{200f}'   // Nullbreite und Richtungsmarken
            | '\u{202a}'..='\u{202e}' // Einbettung und Ueberschreibung
            | '\u{2060}'..='\u{2064}' // Verbinder ohne Breite
            | '\u{2066}'..='\u{2069}' // isolierte Richtungswechsel
            | '\u{feff}'              // Byte-Order-Mark
        )
}
