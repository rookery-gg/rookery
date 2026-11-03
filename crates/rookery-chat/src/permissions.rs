//! Rechte als Bitfeld und ihre Auswertung.
//!
//! Zwei Dinge, eine Datei: [`Permissions`] — die Bits, ihre Namen und die
//! Mengenoperationen — und [`effective`], die Rechnung, die aus `@everyone`,
//! den Rollen eines Mitglieds und den Ueberschreibungen eines Kanals ein
//! wirksames Recht macht. Sie stehen zusammen, weil eine Rechteberechnung an
//! zwei Stellen eine Rechteberechnung ist, die an einer von beiden falsch
//! ist.
//!
//! Daneben steht [`Rank`], die Hierarchiepruefung: wer wen anfassen darf.
//! Das ist ausdruecklich **nicht** dieselbe Frage — `02-datenmodell.md` §2.4
//! nennt sie „eine separate Pruefung und ein haeufiger Ort fuer
//! Sicherheitsluecken, also eine einzige zentrale Funktion dafuer" — und
//! darum die eine Stelle, an der `Role::position` sicherheitsrelevant ist.
//!
//! Was hier **fehlt** und in [`effective`] ausfuehrlich begruendet ist: es
//! gibt keinen Rechte-Cache, und von Schritt 6 der Rechnung in §2.4 gibt es
//! nur die eine Haelfte — den **Timeout** ([`Permissions::TIMEOUT_ENTZIEHT`]),
//! nicht den Server-Mute. Dem fehlt eine Sprachuebertragung, die man
//! stummschalten koennte.
//!
//! Zwei Aufrufer, eine Rechnung: der Dienst ([`crate::Chat`]) fuer die
//! REST-Pfade und [`crate::Visibility`] fuer die Frage, welche Kanaele
//! jemand sehen darf — und die zweite ist die, mit der das Gateway seine
//! Zustellung filtert. Beide laden ueber dieselbe Naht
//! (`visibility::Zugang`), damit es bei einer Rechnung bleibt.

use std::fmt;
use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, Not};

use rookery_core::Error;
use rookery_id::Snowflake;

use crate::model::{Overwrite, OverwriteKind, Role};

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

    /// Die Rechte in einem Kanal **ohne Server**.
    ///
    /// Eine feste Menge und keine Rechnung: ein Kanal ohne Server hat keine
    /// Rollen und keine Ueberschreibungen, an denen eine Rechnung ansetzen
    /// koennte. Wer teilnimmt, hat genau das hier; wer nicht teilnimmt, sieht
    /// den Kanal gar nicht.
    ///
    /// Dieselben Bits wie [`Permissions::EVERYONE_DEFAULT`], aber
    /// ausgeschrieben und nicht abgeleitet: die Vorgabe der Standardrolle ist
    /// eine Entscheidung ueber Server, die sich aendern darf, ohne dass sich
    /// damit stillschweigend aendert, was in einer Direktnachricht erlaubt
    /// ist.
    ///
    /// Was **nicht** darin steht, ist der eigentliche Punkt: nichts, was
    /// verwaltet. Kein `MANAGE_CHANNELS`, kein `MANAGE_ROLES`, kein
    /// `MANAGE_MESSAGES`, kein `ADMINISTRATOR`. Jede Pruefung im Dienst, die
    /// eines davon verlangt, weist damit einen Kanal ohne Server ab, ohne
    /// dass sie den Fall selbst kennen muss.
    pub const OHNE_SERVER: Self = Self(
        Self::VIEW_CHANNEL.0
            | Self::SEND_MESSAGES.0
            | Self::ADD_REACTIONS.0
            | Self::ATTACH_FILES.0
            | Self::EMBED_LINKS.0
            | Self::SPEAK.0
            | Self::VIDEO.0
            | Self::SCREENSHARE.0,
    );

    /// Was ein Timeout entzieht.
    ///
    /// Schreiben, reagieren, anhaengen, einbetten und die drei
    /// Sprachrechte — also genau das, was ein Teilnehmer **tut**. Lesen
    /// bleibt: ein Timeout ist keine Verbannung, und wer nichts mehr sehen
    /// darf, kann auch nicht lesen, worum es ging. Dass `VIEW_CHANNEL` nicht
    /// darin steht, ist darum nicht nur fachlich richtig — es ist auch der
    /// Grund, warum ein Timeout die Kanalsichtbarkeit nicht entwertet und
    /// das Gateway ihn als `Sicht::Egal` behandeln darf.
    ///
    /// Dieselben Bits wie [`Permissions::EVERYONE_DEFAULT`] ohne
    /// `VIEW_CHANNEL`, aber **ausgeschrieben und nicht abgeleitet**: was die
    /// Standardrolle vorgibt, ist eine Entscheidung ueber Server und darf
    /// sich aendern, ohne dass sich damit stillschweigend aendert, was ein
    /// Timeout entzieht. Dieselbe Begruendung wie bei
    /// [`Permissions::OHNE_SERVER`], das daneben steht und zufaellig
    /// dieselben Bits traegt.
    ///
    /// Was ausdruecklich **nicht** darin steht: nichts, was verwaltet. Ein
    /// Timeout gegen jemanden mit `MANAGE_GUILD` nimmt ihm das Verwalten
    /// nicht — und muss es nicht, weil ihn der Timeout ueberhaupt nicht
    /// erreicht, sobald er `ADMINISTRATOR` traegt oder der Inhaber ist. Wer
    /// hier `MANAGE_*` ergaenzt, baut ein zweites, halbes Rechtesystem
    /// neben dem vorhandenen.
    pub const TIMEOUT_ENTZIEHT: Self = Self(
        Self::SEND_MESSAGES.0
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

/// Aus wessen Sicht ausgewertet wird.
///
/// Zwei Faelle und nicht einer, weil „Als Rolle anzeigen" **keine**
/// Mitgliedersicht ist: eine Vorschau darf weder die Inhaber-Umgehung noch
/// eine Nutzer-Ueberschreibung erben, sonst zeigte sie die Rechte dessen, der
/// hinschaut, und nicht die der Rolle. Ein `Option<Snowflake>` fuer „kein
/// Nutzer" wuerde dieselben zwei Faelle in ein Feld falten, das an drei
/// Stellen erneut geprueft werden muesste.
#[derive(Debug, Clone, Copy)]
pub enum Viewpoint<'a> {
    /// Ein Mitglied: Inhaber-Umgehung, seine Rollen, seine
    /// Nutzer-Ueberschreibung.
    Member {
        /// Wessen Rechte gerechnet werden.
        user_id: Snowflake,
        /// Seine Rollen **ohne** `@everyone` — die steht in
        /// [`PermissionContext::everyone`] und hat jedes Mitglied.
        /// Aufsteigend nach `position`, aber die Reihenfolge entscheidet
        /// nichts; siehe [`effective`], Schritt 2.
        roles: &'a [Role],
    },
    /// Vorschau „Als Rolle anzeigen": genau diese Rolle neben `@everyone`,
    /// keine Inhaber-Umgehung, keine Nutzer-Ueberschreibung.
    Role(&'a Role),
}

impl<'a> Viewpoint<'a> {
    /// Die Rollen dieses Sichtpunkts, `@everyone` ausgenommen.
    ///
    /// Eine Rollensicht ist genau eine Rolle, und `slice::from_ref` macht
    /// daraus dieselbe Form wie bei einem Mitglied — damit die Auswertung die
    /// beiden Faelle nur dort unterscheidet, wo sie sich wirklich
    /// unterscheiden (Schritte 1 und 6).
    fn rollen(&self) -> &'a [Role] {
        match self {
            Self::Member { roles, .. } => roles,
            Self::Role(rolle) => std::slice::from_ref(rolle),
        }
    }
}

/// Alles, was die Auswertung braucht — eingesammelt, nicht nachgeladen.
///
/// Die Rechnung ist rein: kein Speicherzugriff, kein `async`, kein Fehler.
/// Wer sie aufruft, hat vorher geladen, was sie braucht, und genau darum ist
/// sie ohne Datenbank testbar — die Testmatrix in `tests/permissions.rs` ist
/// der eigentliche Grund fuer diesen Zuschnitt.
#[derive(Debug, Clone, Copy)]
pub struct PermissionContext<'a> {
    /// Der Inhaber des Servers. Im Schema heisst er `guilds.owner_id`.
    pub owner_id: Snowflake,
    /// Die Standardrolle. Sie ist die Untergrenze aller Rechte und hat
    /// `id == guild_id`.
    pub everyone: &'a Role,
    /// Aus wessen Sicht gerechnet wird.
    pub viewpoint: Viewpoint<'a>,
    /// Ob dieses Mitglied **jetzt** einen laufenden Timeout hat.
    ///
    /// Ein `bool` und nicht der Zeitstempel, weil diese Rechnung rein ist:
    /// sie liest keine Uhr, keinen Speicher und gibt keinen Fehler. Wer sie
    /// aufruft, hat den Vergleich mit der Uhr schon gemacht —
    /// [`crate::visibility::Zugang::sicht`] tut das an genau einer Stelle,
    /// und das ist der Punkt: ein Pfad, der den Timeout vergisst, ist die
    /// Luecke, gegen die diese Naht gebaut ist.
    ///
    /// Bei [`Viewpoint::Role`] ist das Feld immer `false`: eine
    /// Rollenvorschau hat kein Mitglied, dessen Timeout laufen koennte.
    pub timed_out: bool,
    /// Der Kanal, um den es geht, samt **seinen** Ueberschreibungen. `None`
    /// heisst: Gildenebene, und dort gibt es kein `VIEW_CHANNEL` zu pruefen.
    ///
    /// Ausdruecklich ein `Option` und nicht „Liste leer": ein Kanal **ohne**
    /// Ueberschreibungen hat auch eine leere Liste, und der soll die
    /// `VIEW_CHANNEL`-Sperre aus Schritt 7 treffen. Ueber die Laenge gelesen
    /// bekaeme jeder, dem man alle Ueberschreibungen eines verborgenen Kanals
    /// wegloescht, ihn wieder zu sehen.
    pub channel: Option<&'a [Overwrite]>,
}

/// Die einzige Stelle, an der ein Recht entsteht.
///
/// Die Rechnung aus `02-datenmodell.md` §2.4, in dieser Reihenfolge:
/// Inhaber, dann `@everyone` vereinigt mit den Rollen, dann `ADMINISTRATOR`,
/// dann die Ueberschreibungen von `@everyone`, den Rollen und dem Nutzer,
/// zuletzt die `VIEW_CHANNEL`-Sperre. Jeder Schritt ist unten begruendet.
///
/// **Es gibt keinen Rechte-Cache.** §2.4 sieht Redis mit 300 s TTL und
/// gezielte Invalidierung ueber `perm.invalidate.guild.<id>` vor. Beides ist
/// nicht gebaut: jede Pruefung liest den Speicher. Ein Cache mit falscher
/// Invalidierung ist ein Rechtesystem, das zufaellig funktioniert — jemand
/// behaelt fuer bis zu fuenf Minuten ein Recht, das ihm genommen wurde, und
/// niemand sieht es —, und die Zahl der Abfragen ist bei dieser Groesse kein
/// Problem. Der Cache kommt, wenn er gemessen noetig ist, und dann mit einem
/// Test fuer die Invalidierung.
///
/// **Der Timeout ist da, der Server-Mute nicht.** Schritt 6 der Rechnung in
/// §2.4 entzieht einem stummgeschalteten Mitglied Schreib- und Sprechrechte,
/// und das sind zwei Dinge: ein Timeout (ein Zeitstempel an der
/// Mitgliedschaft) und ein Server-Mute (ein Zustand in einem Sprachkanal).
/// Der Timeout steht unten, zwischen Schritt 6 und der
/// `VIEW_CHANNEL`-Sperre; der Server-Mute fehlt weiter, weil es keine
/// Sprachuebertragung gibt, die man stummschalten koennte. Ein Feld dafuer in
/// [`PermissionContext`] waere eine Zusage ohne Deckung, und ein Aufrufer
/// hielte es fuer eine Pruefung, die stattfindet.
#[must_use]
pub fn effective(ctx: &PermissionContext<'_>) -> Permissions {
    // Schritt 1 — der Inhaber umgeht die Auswertung **vollstaendig**, auch
    // eine Ueberschreibung, die ihm etwas verbietet, und auch ein fehlendes
    // VIEW_CHANNEL. Sonst sperrt er sich mit einem falsch gesetzten `deny`
    // aus seinem eigenen Server aus, und es gibt niemanden, der ihn wieder
    // hereinliesse: die Rechte, die das reparieren wuerden, haengen an
    // genau dem Kanal, den er nicht mehr sieht.
    //
    // Nur bei `Viewpoint::Member`: eine Rollenvorschau rechnet die Rechte
    // der Rolle und nicht die dessen, der hinschaut — sonst zeigte sie dem
    // Inhaber fuer jede Rolle „alles".
    if let Viewpoint::Member { user_id, .. } = ctx.viewpoint {
        if user_id == ctx.owner_id {
            return Permissions::ALL;
        }
    }

    // Schritt 2 — die Vereinigung aus @everyone und den Rollen des
    // Sichtpunkts. `@everyone` ist die Untergrenze: jedes Mitglied hat sie,
    // und darum steht sie nicht in `roles`.
    //
    // Die Rollen kommen aufsteigend nach `position` herein, und `position`
    // entscheidet hier **nicht** — fuer ein `|` ist die Reihenfolge
    // gleichgueltig. Das ist der haeufigste Denkfehler an dieser Stelle:
    // „hoehere Rolle gewinnt" klingt, als muesste eine hoehere Rolle einer
    // niedrigeren ein Recht wieder **nehmen** koennen. Kann sie nicht. Ein
    // Recht auf einer Rolle ist eine Zusage, keine Einstellung; genommen
    // wird nur ueber eine Kanal-Ueberschreibung (Schritte 4 bis 6) oder
    // dadurch, dass die Rolle verschwindet.
    let mut basis = ctx.everyone.permissions;
    for rolle in ctx.viewpoint.rollen() {
        basis |= rolle.permissions;
    }

    // Schritt 3 — ADMINISTRATOR ist jedes Recht und umgeht die
    // Ueberschreibungen. Hier und nicht erst am Ende, weil es sonst von
    // einem `deny` auf einem einzelnen Kanal einschraenkbar waere; genau
    // das soll es nicht sein, sonst waere es ein Recht wie jedes andere.
    if basis.contains(Permissions::ADMINISTRATOR) {
        return Permissions::ALL;
    }

    // Ab hier geht es um einen Kanal. `None` heisst Gildenebene: dort gibt
    // es keine Ueberschreibungen und keinen Kanal, dessen Sichtbarkeit
    // zaehlen koennte. Die Gildenrechte sind das Ergebnis von Schritt 2 —
    // und von Schritt 6, denn ein Timeout gilt auf beiden Ebenen. Was ein
    // Client als „meine Rechte in diesem Server" liest, kommt hier heraus,
    // und ein Timeout, der dort nicht sichtbar waere, ergaebe einen
    // Schreibkasten, den der Server ablehnt.
    let Some(ueberschreibungen) = ctx.channel else {
        return ohne_timeout(ctx, basis);
    };

    // Schritt 4 — die Ueberschreibung von @everyone, also die breiteste.
    // Vor den Rollen, damit eine Rolle sie drehen kann: „in diesem Kanal
    // darf niemand schreiben, ausser den Moderatoren" ist der Normalfall,
    // und der braucht genau diese Reihenfolge.
    //
    // `deny` vor `allow`: steht ein Recht in beiden Mengen derselben
    // Ueberschreibung, gewinnt `allow`. Das ist kein zufaelliges Ergebnis
    // der Klammerung, sondern dieselbe Regel wie in Schritt 5 — und die
    // Datenbank verbietet die Ueberschneidung nicht, also muss sie hier
    // entschieden sein.
    if let Some(regel) = regel_fuer(ueberschreibungen, OverwriteKind::Role, ctx.everyone.id) {
        basis = basis.difference(regel.deny).union(regel.allow);
    }

    // Schritt 5 — die Ueberschreibungen der Rollen des Sichtpunkts:
    // **erst alle `deny` gesammelt abziehen, dann alle `allow` gesammelt
    // dazugeben.**
    //
    // Hier stehen zwei Lesarten gegeneinander, und das ist die wichtigste
    // Entscheidung dieser Datei:
    //
    //   (a) `10-featureliste.md`, Abschnitt 3: „Rollen-Hierarchie, hoehere
    //       Position ueberschreibt". Gelesen als Regel fuer
    //       Ueberschreibungen hiesse das: die Rollen der Reihe nach von
    //       unten nach oben anwenden, jede dreht die vorige, die hoechste
    //       Rolle entscheidet.
    //   (b) `02-datenmodell.md` §2.4: „alle Rollen-Overwrites (deny
    //       gesammelt, dann allow gesammelt)". Also `(basis - Σdeny) |
    //       Σallow`: **jedes** `allow` schlaegt **jedes** `deny`, ganz
    //       unabhaengig von der Position.
    //
    // Die beiden rechnen verschieden, sobald zwei Rollen dasselbe Recht
    // gegensaetzlich setzen. **Gewaehlt ist (b)**, aus drei Gruenden: §2.4
    // schreibt die Rechnung als Formel aus und ist damit die genauere
    // Quelle; Discord rechnet so, und ein Umsteiger bringt seine
    // Erwartungen mit; und (a) ergaebe, dass ein ausdrueckliches „in diesem
    // Kanal erlaubt" auf einer Moderatorenrolle daran scheitert, dass das
    // Mitglied zufaellig noch eine andere, hoeher sitzende Rolle mit einem
    // `deny` traegt — ein Recht, das niemand bewusst weggenommen hat,
    // verschwindet durch eine Zuweisung, die damit nichts zu tun hat. Ein
    // Rechtesystem, dessen Ergebnis von der Sortierung fremder Rollen
    // abhaengt, ist nicht erklaerbar.
    //
    // `position` ist damit nicht bedeutungslos: sie traegt die Hierarchie in
    // [`Rank`] — wer wen anfassen darf —, und **dort** ist sie
    // sicherheitsrelevant. In der Rechteberechnung ist sie es nicht.
    //
    // Ein Test haelt das ausdruecklich fest
    // (`rollen_allow_schlaegt_rollen_deny_unabhaengig_von_der_position`),
    // damit niemand das Ergebnis fuer einen Zufall haelt und „repariert".
    //
    // Gesammelt heisst auch: zwei Durchlaeufe und nicht einer. Wer die
    // Rollen einzeln anwendet (`basis = (basis - deny) | allow` je Rolle),
    // bekommt (a) — und zwar still, weil es bei einer einzigen Rolle mit
    // Ueberschreibung dasselbe Ergebnis liefert.
    let mut deny_gesammelt = Permissions::NONE;
    let mut allow_gesammelt = Permissions::NONE;
    for rolle in ctx.viewpoint.rollen() {
        // @everyone ist in Schritt 4 schon dran gewesen. Sie steht
        // normalerweise nicht in `roles`, aber eine Rollenvorschau auf die
        // Standardrolle traegt genau sie — und zweimal angewandt waere sie
        // nicht falsch, nur irrefuehrend, wenn spaeter jemand die
        // Reihenfolge aendert.
        if rolle.id == ctx.everyone.id {
            continue;
        }
        if let Some(regel) = regel_fuer(ueberschreibungen, OverwriteKind::Role, rolle.id) {
            deny_gesammelt |= regel.deny;
            allow_gesammelt |= regel.allow;
        }
    }
    basis = basis.difference(deny_gesammelt).union(allow_gesammelt);

    // Schritt 6 — die Ueberschreibung auf das Mitglied selbst, und damit die
    // engste: sie schlaegt jede Rollen-Ueberschreibung, in beide Richtungen.
    // Das ist die Stelle, an der man einem einzelnen Mitglied etwas gibt oder
    // nimmt, ohne eine Rolle dafuer anzulegen.
    //
    // Nur bei `Viewpoint::Member`: eine Rollenvorschau hat kein Mitglied,
    // dessen Ausnahme zaehlen koennte, und wuerde mit der des Betrachters
    // luegen.
    if let Viewpoint::Member { user_id, .. } = ctx.viewpoint {
        if let Some(regel) = regel_fuer(ueberschreibungen, OverwriteKind::Member, user_id) {
            basis = basis.difference(regel.deny).union(regel.allow);
        }
    }

    // Schritt 6 der Rechnung in §2.4, die Haelfte davon, die es jetzt gibt.
    // Siehe [`ohne_timeout`] — dort steht, was er entzieht und warum er
    // hier und nicht vor Schritt 4 steht.
    basis = ohne_timeout(ctx, basis);

    // Schritt 7 — ohne VIEW_CHANNEL sind alle anderen Rechte in diesem Kanal
    // wirkungslos. `NONE` und nicht „alles ausser VIEW_CHANNEL": ein
    // `SEND_MESSAGES` in einem Kanal, den man nicht sehen darf, ist kein
    // Recht, sondern eine Einladung, es irgendwo falsch zu pruefen. Der
    // Aufrufer bekommt die leere Menge und hat damit nur eine Antwort zu
    // uebersetzen — fehlendes VIEW_CHANNEL wird im Dienst zu 404 und nicht
    // zu 403, weil ein 403 verraet, dass es den Kanal gibt.
    //
    // Nur im Kanalzweig. Auf Gildenebene ist `VIEW_CHANNEL` ein Bit wie
    // jedes andere: wer es dort nicht hat, hat trotzdem MANAGE_GUILD, und
    // ein Server, in dem kein Kanal sichtbar ist, ist kein Server ohne
    // Rechte.
    if !basis.contains(Permissions::VIEW_CHANNEL) {
        return Permissions::NONE;
    }

    basis
}

/// Schritt 6 der Rechnung in §2.4: ein laufender Timeout entzieht
/// [`Permissions::TIMEOUT_ENTZIEHT`] — schreiben, reagieren, anhaengen,
/// einbetten, sprechen. Lesen bleibt.
///
/// **In [`effective`] und nicht im Dienst.** Ein Timeout, der nur dort
/// geprueft wuerde, wo gerade jemand daran gedacht hat, ist kein Timeout:
/// jeder Schreibpfad geht ueber diese Rechnung, und also geht er hier durch
/// oder nirgends.
///
/// **Hinter Schritt 6 und nicht vor Schritt 4.** Eine Kanal-Ueberschreibung
/// mit `allow: SEND_MESSAGES` darf einen Timeout nicht aufheben — sonst
/// waere ein Kanal, in dem `@everyone` ausdruecklich schreiben darf, der Weg
/// daran vorbei.
///
/// Den **Inhaber** und einen **`ADMINISTRATOR`** erreicht er nicht: beide
/// sind in Schritt 1 bzw. 3 schon mit [`Permissions::ALL`] heraus und kommen
/// hier nie an. Das ist Absicht und dieselbe Lesart wie bei Discord — ein
/// Timeout ist eine Moderationsmassnahme, und wer den Server verwaltet,
/// moderiert sich nicht selbst. Dass er gegen sie nicht wirkt, heisst nicht,
/// dass er gegen sie *gesetzt* werden kann: wer wen anfassen darf,
/// entscheidet [`Rank`], und gegen den Inhaber reicht niemand.
///
/// Die andere Haelfte von Schritt 6, der **Server-Mute**, fehlt weiter: es
/// gibt keine Sprachuebertragung, die man stummschalten koennte.
///
/// Eine eigene Funktion und zwei Aufrufstellen, und das ist hier kein
/// Verstoss gegen „eine Entscheidung, eine Stelle": [`effective`] hat zwei
/// Ausgaenge — die Gildenebene und den Kanal —, und der Timeout gilt auf
/// beiden. Die Entscheidung steht trotzdem einmal da, hier. Zweimal
/// ausgeschrieben waere sie zweimal zu aendern.
const fn ohne_timeout(ctx: &PermissionContext<'_>, basis: Permissions) -> Permissions {
    if ctx.timed_out {
        return basis.difference(Permissions::TIMEOUT_ENTZIEHT);
    }
    basis
}

/// Die Ueberschreibung fuer genau dieses Ziel, falls es eine gibt.
///
/// Lineare Suche und keine Map: ein Kanal hat eine Handvoll
/// Ueberschreibungen, der Primaerschluessel `(channel_id, kind, target_id)`
/// macht sie eindeutig, und eine Map zu bauen kostet mehr als die Suche.
fn regel_fuer(liste: &[Overwrite], kind: OverwriteKind, ziel: Snowflake) -> Option<&Overwrite> {
    liste
        .iter()
        .find(|regel| regel.kind == kind && regel.target_id == ziel)
}

/// Rang fuer die Hierarchiepruefung: wer wen anfassen darf.
///
/// Ausdruecklich **nicht** die Rechteberechnung. `MANAGE_ROLES` sagt, dass
/// jemand Rollen verwalten darf; der Rang sagt, **welche** — und §2.4 nennt
/// das „eine separate Pruefung und ein haeufiger Ort fuer
/// Sicherheitsluecken, also eine einzige zentrale Funktion dafuer". Darum
/// steht sie hier neben [`effective`] und nicht verteilt im Dienst: wer eine
/// zweite baut, baut eine, die anders rechnet.
///
/// Das ist die Stelle, an der `Role::position` sicherheitsrelevant ist — in
/// [`effective`] ist sie es nicht, siehe dort Schritt 5.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rank {
    /// Ob das der Inhaber des Servers ist.
    pub owner: bool,
    /// Die hoechste Position seiner Rollen. Ohne eigene Rolle ist das die
    /// Position von `@everyone`, also 0 — die Untergrenze und nicht
    /// `i32::MIN`, damit ein Mitglied ohne Rolle und die Standardrolle
    /// denselben Rang haben und keiner von beiden den anderen ueberragt.
    pub top_position: i32,
}

impl Rank {
    /// Der Rang des Sichtpunkts.
    ///
    /// Eine Rollensicht hat den Rang **dieser Rolle** und nie die
    /// Inhaber-Umgehung: die Vorschau ist lesend, und ein Rang, der aus ihr
    /// ein Schreibrecht machte, waere eine Erlaubnis.
    #[must_use]
    pub fn of(ctx: &PermissionContext<'_>) -> Self {
        let owner = matches!(
            ctx.viewpoint,
            Viewpoint::Member { user_id, .. } if user_id == ctx.owner_id
        );
        let mut top_position = ctx.everyone.position;
        for rolle in ctx.viewpoint.rollen() {
            if rolle.position > top_position {
                top_position = rolle.position;
            }
        }
        Self {
            owner,
            top_position,
        }
    }

    /// Ob dieser Rang eine Rolle auf `position` anfassen darf.
    ///
    /// **Strikt** hoeher. Gleichstand verliert: zwei Mitglieder mit derselben
    /// hoechsten Rolle sollen sich nicht gegenseitig die Rollen wegnehmen
    /// koennen, und wer eine Rolle traegt, soll sie nicht selbst
    /// umkonfigurieren duerfen. Mit `>=` waere jedes Mitglied mit
    /// `MANAGE_ROLES` seiner eigenen Rolle gegenueber allmaechtig, und damit
    /// allen auf derselben Hoehe.
    ///
    /// Der Inhaber darf immer — er ist die Wurzel der Hierarchie, und es gibt
    /// keine Position ueber ihm.
    #[must_use]
    pub const fn outranks_position(self, position: i32) -> bool {
        self.owner || self.top_position > position
    }

    /// Ob dieser Rang ein anderes Mitglied anfassen darf.
    ///
    /// Gegen den Inhaber niemand — auch kein Administrator, auch kein
    /// Mitglied mit einer hoeher sitzenden Rolle. Das wird **zuerst**
    /// geprueft, weil der Inhaber sonst ueber `top_position` erreichbar
    /// waere: seine Rollen sagen nichts ueber ihn, er darf auch ohne jede
    /// Rolle alles.
    #[must_use]
    pub const fn outranks(self, other: Self) -> bool {
        if other.owner {
            return false;
        }
        self.outranks_position(other.top_position)
    }
}
