//! Freundschaften und Blocks.
//!
//! Eigene Datei und nicht in [`crate::model`]: dort stehen Gilde, Kanal und
//! Nachricht, und eine Freundschaft gehoert zu keinem davon. Sie haengt an
//! keinem Server und an keinem Kanal — sie ist das Paar aus zwei Nutzern,
//! und das ist ein anderer Gegenstand als alles in `model.rs`.
//!
//! **Zwei Zeilen je Beziehung, eine pro Richtung.** Jede Zeile gehoert dem
//! Nutzer in ihrem `user_id` und traegt **seine** Sicht: wer gefragt hat,
//! hat [`RelationshipState::PendingOutgoing`], wer gefragt wurde,
//! [`RelationshipState::PendingIncoming`].
//!
//! Die verworfene Alternative ist **eine** Zeile `(requester, target,
//! state)`. Sie kostet mehr, als sie spart: jede Liste braucht dann ein `OR`
//! ueber zwei Spalten, und „ausstehend eingehend" gegen „ausstehend
//! ausgehend" wird bei jedem Lesen aus der Spaltenstellung abgeleitet statt
//! gespeichert — also an jeder Lesestelle neu, und jede davon kann es
//! verdrehen. Zwei Zeilen kosten dafuer, dass sie im Takt bleiben muessen,
//! und dieser Preis ist auf **eine** Speichermethode je Uebergang begrenzt
//! (siehe [`crate::store::RelationshipStore`]) und steht nirgends sonst.

use rookery_core::Error;
use rookery_id::Snowflake;

/// Der Zustand einer Beziehung, aus Sicht **eines** der beiden.
///
/// Die Zahlen hinter [`RelationshipState::as_db`] sind die der
/// `smallint`-Spalte `relationships.state` und gleichzeitig die
/// Drahtkodierung von `rookery.v1.RelationshipState`. Sie aendern sich nie;
/// 0 bleibt frei und heisst „unbekannt bzw. keine Beziehung" — ein Zustand,
/// den es als Zeile nicht gibt, weil eine fehlende Beziehung das Fehlen der
/// Zeile ist.
// Ausdruecklich nicht `#[non_exhaustive]`, wie [`crate::ChannelKind`]: ein
// neuer Zustand soll jede Stelle, die Zustaende abbildet — Datenbank,
// Drahtform, JSON —, als Uebersetzungsfehler treffen und nicht als stillen
// Standardfall.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RelationshipState {
    /// Ich habe gefragt.
    PendingOutgoing,
    /// Der andere hat gefragt.
    PendingIncoming,
    /// Beide haben zugestimmt.
    Friend,
    /// Ich habe den anderen blockiert.
    ///
    /// Einseitig in der Zeile, wirksam in **beide** Richtungen: wer
    /// blockiert ist, kann nicht anfragen, und wer blockiert, hat keine
    /// Freundschaft mehr. Dass es in beide Richtungen wirkt, prueft der
    /// Dienst; die Gegenzeile gibt es nicht — siehe
    /// [`crate::store::RelationshipStore::block`].
    Blocked,
}

impl RelationshipState {
    /// Der Wert fuer die `smallint`-Spalte und fuer die Leitung.
    #[must_use]
    pub const fn as_db(self) -> i16 {
        match self {
            Self::PendingOutgoing => 1,
            Self::PendingIncoming => 2,
            Self::Friend => 3,
            Self::Blocked => 4,
        }
    }

    /// Der Zustand aus dem Spaltenwert.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`], wenn die Zahl zu keinem bekannten Zustand
    /// gehoert — das heisst, eine neuere Fassung des Dienstes hat in diese
    /// Datenbank geschrieben. Die 0 gehoert ausdruecklich dazu: sie ist auf
    /// dem Draht der unbesetzte Wert und in der Spalte nie geschrieben.
    pub fn from_db(raw: i16) -> Result<Self, Error> {
        match raw {
            1 => Ok(Self::PendingOutgoing),
            2 => Ok(Self::PendingIncoming),
            3 => Ok(Self::Friend),
            4 => Ok(Self::Blocked),
            other => Err(Error::internal(format!(
                "unbekannter Beziehungszustand {other}"
            ))),
        }
    }

    /// Der Name in JSON, klein geschrieben.
    #[must_use]
    pub const fn as_name(self) -> &'static str {
        match self {
            Self::PendingOutgoing => "pending_outgoing",
            Self::PendingIncoming => "pending_incoming",
            Self::Friend => "friend",
            Self::Blocked => "blocked",
        }
    }

    /// Der Zustand aus seinem JSON-Namen.
    ///
    /// # Fehler
    ///
    /// [`Error::InvalidArgument`] mit dem Feld `state`.
    pub fn from_name(raw: &str) -> Result<Self, Error> {
        match raw {
            "pending_outgoing" => Ok(Self::PendingOutgoing),
            "pending_incoming" => Ok(Self::PendingIncoming),
            "friend" => Ok(Self::Friend),
            "blocked" => Ok(Self::Blocked),
            other => Err(Error::invalid(
                "state",
                format!(
                    "{other} ist kein Beziehungszustand; pending_outgoing, \
                     pending_incoming, friend oder blocked"
                ),
            )),
        }
    }
}

/// Eine Beziehung zwischen zwei Nutzern, aus Sicht eines von beiden.
///
/// Eine Beziehung hat keine eigene Snowflake: sie **ist** das Paar aus den
/// zwei Nutzern. Darum ist der Zeitpunkt hier ein eigenes Feld und nicht,
/// wie bei Gilde, Kanal und Nachricht, aus einer ID gelesen — genau derselbe
/// Fall wie bei [`crate::GuildMember`].
///
/// Gesetzt wird der Zeitpunkt im **Speicher**, nicht im Dienst: `DEFAULT
/// now()` in derselben Transaktion wie die Zeile ist naeher an der Wahrheit
/// als die Uhr eines anderen Prozesses, und an einer Freundschaft laeuft
/// nichts ab, wofuer eine einsteckbare Uhr noetig waere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Relationship {
    /// Wem die Zeile gehoert. Immer der, der sie auch als Ereignis bekommt.
    pub user_id: Snowflake,
    /// Der andere.
    pub other_id: Snowflake,
    /// Der Zustand, aus Sicht von `user_id`.
    pub state: RelationshipState,
    /// Entstehung in Millisekunden seit der Unix-Epoche.
    pub created_at_ms: u64,
}
