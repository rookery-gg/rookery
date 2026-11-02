//! Rechte als Bitfeld — und, sobald der naechste Schritt da ist, ihre
//! Auswertung.
//!
//! Hier steht heute nur [`Permissions`]: die Bits, ihre Namen und die
//! Mengenoperationen. Die Auswertung — aus @everyone, den Rollen eines
//! Mitglieds und den Ueberschreibungen eines Kanals ein wirksames Recht zu
//! rechnen — gehoert ebenfalls in diese Datei und steht am Ende als benannte
//! Luecke. Eine Rechteberechnung an zwei Stellen ist eine
//! Rechteberechnung, die an einer von beiden falsch ist.

use std::fmt;
use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, Not};

use rookery_core::Error;

/// Ein Satz Rechte als Bitfeld.
///
/// Die Bitnummern sind Drahtkodierung und aendern sich **nie**; der JSON-Name
/// jedes Rechts ist Teil der oeffentlichen API. Beides steht in
/// [`Permissions::all_named`] an genau einer Stelle, damit Name und Bit nicht
/// auseinanderlaufen koennen.
///
/// `u64` mit 18 belegten Bits. In JSON ist das ein **Dezimalstring**, auf dem
/// Draht ein `fixed64`, in PostgreSQL ein `bigint`.
///
/// `02-datenmodell.md` §2.4 raet, „von Anfang an als u128/Bytes" zu
/// serialisieren, um Discords Migration nicht zu wiederholen. Die Migration,
/// vor der die Zeile warnt, war die von der JSON-**Zahl** zur Zeichenkette,
/// und die ist hier von Anfang an vermieden. Fuer die anderen beiden Formen
/// ist der Wachstumspfad offen und kostet nichts: auf dem Draht haengt ein
/// zweites `fixed64` hinten an — Feldnummern werden nie verschoben —, in der
/// Datenbank kommt eine zweite Spalte dazu. Bei 18 belegten und 46 freien
/// Bits ist das nicht die naechste Entscheidung.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Permissions(u64);

// Die Bitliste. Zwei Rechte stehen nicht in der Featureliste und sind
// trotzdem da, weil die Auswertung aus 02-datenmodell.md §2.4 ohne sie nicht
// aufschreibbar ist:
//
//   * VIEW_CHANNEL — Schritt 5 der Rechnung. Ohne es sind alle anderen Rechte
//     in diesem Kanal wirkungslos, und ohne es haette eine
//     Kanal-Ueberschreibung nichts, womit sie einen Kanal verbergen koennte.
//   * ADMINISTRATOR — Schritt 3. Umgeht die Ueberschreibungen; ohne es gaebe
//     es die "Administratoren ueber Rollen" aus Abschnitt 2 der Featureliste
//     nicht.
//
// Die sechs Sprachrechte (SPEAK, VIDEO, SCREENSHARE, MOVE_MEMBERS,
// MUTE_MEMBERS, PRIORITY_SPEAKER) sind definiert und werden von **niemandem
// geprueft**: es gibt keine Sprachuebertragung. Das Recht ist da, die
// Uebertragung nicht. Sie stehen hier, weil ihre Bitnummern Drahtkodierung
// sind und sich spaeter nicht mehr verschieben lassen.
impl Permissions {
    /// Kein Recht.
    pub const NONE: Self = Self(0);

    /// Server verwalten: Name und Einstellungen.
    pub const MANAGE_GUILD: Self = Self(1 << 0);
    /// Rollen verwalten, zuweisen und Ueberschreibungen setzen.
    pub const MANAGE_ROLES: Self = Self(1 << 1);
    /// Kanaele anlegen, aendern und loeschen.
    pub const MANAGE_CHANNELS: Self = Self(1 << 2);
    /// Mitglieder kicken.
    pub const KICK_MEMBERS: Self = Self(1 << 3);
    /// Mitglieder bannen.
    pub const BAN_MEMBERS: Self = Self(1 << 4);
    /// Kanal ansehen. Fehlt es, sind alle anderen Rechte dort wirkungslos.
    pub const VIEW_CHANNEL: Self = Self(1 << 5);
    /// Nachrichten senden.
    pub const SEND_MESSAGES: Self = Self(1 << 6);
    /// Nachrichten anderer loeschen.
    pub const MANAGE_MESSAGES: Self = Self(1 << 7);
    /// Anhaenge senden.
    pub const ATTACH_FILES: Self = Self(1 << 8);
    /// Links einbetten.
    pub const EMBED_LINKS: Self = Self(1 << 9);
    /// Reaktionen hinzufuegen.
    pub const ADD_REACTIONS: Self = Self(1 << 10);
    /// Sprechen. Geprueft wird es von niemandem: es gibt keine
    /// Sprachuebertragung.
    pub const SPEAK: Self = Self(1 << 11);
    /// Video senden. Geprueft wird es von niemandem.
    pub const VIDEO: Self = Self(1 << 12);
    /// Bildschirm teilen. Geprueft wird es von niemandem.
    pub const SCREENSHARE: Self = Self(1 << 13);
    /// Nutzer zwischen Sprachkanaelen verschieben. Geprueft wird es von
    /// niemandem.
    pub const MOVE_MEMBERS: Self = Self(1 << 14);
    /// Nutzer stummschalten. Geprueft wird es von niemandem.
    pub const MUTE_MEMBERS: Self = Self(1 << 15);
    /// Prioritaetssprecher. Geprueft wird es von niemandem.
    pub const PRIORITY_SPEAKER: Self = Self(1 << 16);
    /// Administrator: hat jedes Recht und umgeht die Ueberschreibungen.
    pub const ADMINISTRATOR: Self = Self(1 << 17);

    /// Genau die 18 bekannten Bits.
    ///
    /// Nicht `u64::MAX`: eine Menge, die Bits enthaelt, die dieser Prozess
    /// nicht kennt, koennte sie weitergeben — siehe
    /// [`Permissions::from_bits_truncate`].
    pub const ALL: Self = Self((1 << 18) - 1);

    /// Die Vorgabe der Standardrolle `@everyone`.
    ///
    /// Lesen, schreiben, reagieren, anhaengen, einbetten und die drei
    /// Sprachrechte, die ein Teilnehmer braucht — nichts, was verwaltet.
    /// Dieselbe Zahl steht in `migrations/0007_rollen.sql`, weil SQL diesen
    /// Typ nicht kennt.
    pub const EVERYONE_DEFAULT: Self = Self(
        Self::VIEW_CHANNEL.0
            | Self::SEND_MESSAGES.0
            | Self::ADD_REACTIONS.0
            | Self::ATTACH_FILES.0
            | Self::EMBED_LINKS.0
            | Self::SPEAK.0
            | Self::VIDEO.0
            | Self::SCREENSHARE.0,
    );

    /// Das Bitfeld selbst.
    #[must_use]
    pub const fn bits(self) -> u64 {
        self.0
    }

    /// Eine Menge aus einem Bitfeld; unbekannte Bits fallen weg.
    ///
    /// Abgeschnitten und nicht behalten: ein Bit, das dieser Prozess nicht
    /// kennt, hat eine neuere Fassung geschrieben. Es stillschweigend
    /// weiterzutragen heisst, ein Recht weiterzugeben, das hier niemand
    /// pruefen kann — und beim naechsten Schreiben stuende es in einer Zeile,
    /// die diese Fassung verantwortet.
    #[must_use]
    pub const fn from_bits_truncate(bits: u64) -> Self {
        Self(bits & Self::ALL.0)
    }

    /// Ob **alle** Bits aus `other` gesetzt sind. Die leere Menge: `true`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Alles aus beiden Mengen.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Alles aus `self`, was nicht in `other` steht.
    #[must_use]
    pub const fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// Was in beiden Mengen steht.
    #[must_use]
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// Ob kein Bit gesetzt ist.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Name und Bit aller bekannten Rechte, in Bitreihenfolge.
    ///
    /// Die eine Liste, aus der [`Permissions::names`] und
    /// [`Permissions::from_names`] lesen — und damit die eine Stelle, an der
    /// ein JSON-Name einem Bit zugeordnet ist. Zwei Listen laufen
    /// auseinander, und ein Rechte-Schalter, der das falsche Bit setzt,
    /// faellt niemandem auf.
    #[must_use]
    pub const fn all_named() -> &'static [(&'static str, Self)] {
        &NAMED
    }

    /// Die Namen der gesetzten Rechte, in Bitreihenfolge.
    #[must_use]
    pub fn names(self) -> Vec<&'static str> {
        NAMED
            .iter()
            .filter(|(_, bit)| self.contains(*bit))
            .map(|(name, _)| *name)
            .collect()
    }

    /// Eine Menge aus Namen.
    ///
    /// # Fehler
    ///
    /// [`Error::InvalidArgument`] mit dem Feld `permissions`, wenn ein Name
    /// zu keinem bekannten Recht gehoert. Unbekannte Namen werden **nicht**
    /// uebergangen: wer `manage_role` schreibt und ein stilles Nichts
    /// bekommt, sucht den Fehler an der falschen Stelle.
    pub fn from_names<I, S>(names: I) -> Result<Self, Error>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut menge = Self::NONE;
        for name in names {
            let name = name.as_ref();
            let Some((_, bit)) = NAMED.iter().find(|(n, _)| *n == name) else {
                return Err(Error::invalid(
                    "permissions",
                    format!("{name} ist kein bekanntes Recht"),
                ));
            };
            menge = menge.union(*bit);
        }
        Ok(menge)
    }
}

/// Name und Bit jedes bekannten Rechts, in Bitreihenfolge.
///
/// Eigene Konstante und nicht in [`Permissions::all_named`] eingebaut, weil
/// [`Permissions::names`] und [`Permissions::from_names`] sie ohne den Umweg
/// ueber einen Aufruf brauchen.
static NAMED: [(&str, Permissions); 18] = [
    ("manage_guild", Permissions::MANAGE_GUILD),
    ("manage_roles", Permissions::MANAGE_ROLES),
    ("manage_channels", Permissions::MANAGE_CHANNELS),
    ("kick_members", Permissions::KICK_MEMBERS),
    ("ban_members", Permissions::BAN_MEMBERS),
    ("view_channel", Permissions::VIEW_CHANNEL),
    ("send_messages", Permissions::SEND_MESSAGES),
    ("manage_messages", Permissions::MANAGE_MESSAGES),
    ("attach_files", Permissions::ATTACH_FILES),
    ("embed_links", Permissions::EMBED_LINKS),
    ("add_reactions", Permissions::ADD_REACTIONS),
    ("speak", Permissions::SPEAK),
    ("video", Permissions::VIDEO),
    ("screenshare", Permissions::SCREENSHARE),
    ("move_members", Permissions::MOVE_MEMBERS),
    ("mute_members", Permissions::MUTE_MEMBERS),
    ("priority_speaker", Permissions::PRIORITY_SPEAKER),
    ("administrator", Permissions::ADMINISTRATOR),
];

impl BitOr for Permissions {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        self.union(rhs)
    }
}

impl BitOrAssign for Permissions {
    fn bitor_assign(&mut self, rhs: Self) {
        *self = self.union(rhs);
    }
}

impl BitAnd for Permissions {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self {
        self.intersection(rhs)
    }
}

impl BitAndAssign for Permissions {
    fn bitand_assign(&mut self, rhs: Self) {
        *self = self.intersection(rhs);
    }
}

impl Not for Permissions {
    type Output = Self;

    // Das Gegenstueck **innerhalb der bekannten Bits**. Nicht `!self.0`: das
    // setzte die 46 freien Bits und machte aus einer Negation eine Menge, die
    // diese Fassung nicht erklaeren kann.
    fn not(self) -> Self {
        Self::ALL.difference(self)
    }
}

impl fmt::Display for Permissions {
    // Als Dezimalzahl, wie auf dem Draht und in JSON.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl fmt::Debug for Permissions {
    // Zahl **und** Namen. Von Hand und nicht abgeleitet, weil
    // `Permissions(16224)` in einer fehlgeschlagenen Behauptung niemandem
    // sagt, welches Recht fehlte.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Permissions({}", self.0)?;
        let namen = self.names();
        if !namen.is_empty() {
            write!(f, ": {}", namen.join(" | "))?;
        }
        f.write_str(")")
    }
}

/// Serde: immer ein Dezimalstring.
///
/// Dieselbe Regel wie bei den Snowflakes, aus demselben Grund: ein Bitfeld,
/// das waechst, verliert als JavaScript-`number` ab 2^53 still Bits.
///
/// Beim Lesen wird eine Zahl **nicht** angenommen. Ein Client, der eine
/// schickt, hat die Regel nicht gelesen, und ein `400` ist die ehrlichere
/// Antwort als ein Wert, der ab 2^53 falsch ist. `Snowflake` ist an dieser
/// Stelle nachsichtiger; das ist ein Zugestaendnis an Werkzeuge, die IDs aus
/// Protobuf-JSON als Zahl ausspucken, und kein Vorbild.
mod serde_impl {
    use super::Permissions;
    use serde::de::{self, Visitor};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::fmt;

    impl Serialize for Permissions {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.collect_str(&self.0)
        }
    }

    /// Nimmt die Zeichenkette auseinander.
    struct PermissionsVisitor;

    impl Visitor<'_> for PermissionsVisitor {
        type Value = Permissions;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("ein Rechtefeld als Dezimalstring")
        }

        fn visit_str<E: de::Error>(self, v: &str) -> Result<Permissions, E> {
            // Abgeschnitten und nicht abgelehnt: ein unbekanntes Bit ist kein
            // ungueltiger Wert, sondern ein Recht, das diese Fassung nicht
            // kennt. Es faellt weg, statt den ganzen Aufruf zu verlieren.
            v.parse::<u64>()
                .map(Permissions::from_bits_truncate)
                .map_err(E::custom)
        }
    }

    impl<'de> Deserialize<'de> for Permissions {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Permissions, D::Error> {
            // `deserialize_str` und nicht `deserialize_any`: damit eine
            // JSON-Zahl als Typfehler ankommt und nicht als Wert.
            deserializer.deserialize_str(PermissionsVisitor)
        }
    }
}

// ────────────────────────────────────────────────────────────────────────────
//
// Hier endet das Bitfeld. Was in diese Datei gehoert und noch **fehlt**:
//
//   * `effective(&PermissionContext) -> Permissions` — die einzige Stelle, an
//     der ein Recht entsteht: @everyone, dann die Rollen, dann die
//     Ueberschreibung von @everyone, dann die der Rollen, dann die des
//     Nutzers, zuletzt die VIEW_CHANNEL-Sperre.
//   * `PermissionContext` und `Viewpoint` — alles, was die Auswertung
//     braucht, eingesammelt statt nachgeladen; und die Sicht, aus der
//     gerechnet wird (ein Mitglied oder die Vorschau "Als Rolle anzeigen").
//   * `Rank` — die Hierarchiepruefung: wer wen anfassen darf. Sie ist
//     bewusst **nicht** dasselbe wie die Rechteberechnung, und sie ist die
//     Stelle, an der `Role::position` sicherheitsrelevant wird.
//
// Solange das fehlt, prueft niemand ein Recht: der Dienst kennt nur
// Mitgliedschaft. Ein halbes Rechtesystem ist schlechter als keines — darum
// steht hier eine Luecke und keine Abkuerzung.
