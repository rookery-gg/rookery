//! Ereignisse vom Schreibpfad zu den offenen WebSockets.
//!
//! Hier steht nur, **was** passiert ist und **wen** es betrifft. Wie es zu
//! den Sockets kommt, steht in `rookery-bus`: innerhalb eines Prozesses im
//! Arbeitsspeicher, zwischen beliebig vielen ueber NATS. Dieses Crate kennt
//! den Unterschied nicht und soll ihn nicht kennen — es legt in eine
//! [`EventSink`] und ist fertig.
//!
//! Aus [`Audience`] und [`Event`] leitet `rookery-bus` das Subject ab, unter
//! dem verteilt wird; die Formen stehen in
//! `rookery-docs/docs/03-gateway-protokoll.md`, §3.4. Dass die Zuordnung
//! dort und nicht hier liegt, ist Absicht: ein Ereignis weiss, wen es
//! angeht, aber nicht, wie der Transport heisst.

use std::collections::VecDeque;
use std::sync::Mutex;

use async_trait::async_trait;
use rookery_id::Snowflake;

use crate::model::{Channel, Guild, GuildMember, Message, Overwrite, Role};
use crate::relationship::Relationship;

/// Wen ein Ereignis betrifft.
///
/// Die beiden Faelle sind die beiden Subject-Familien: eine Gilde oder ein
/// einzelner Nutzer auf allen seinen Geraeten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    /// Alle Mitglieder dieser Gilde.
    Guild(Snowflake),
    /// Nur dieser Nutzer, auf allen seinen Geraeten.
    User(Snowflake),
}

/// Was passiert ist.
// Wie [`crate::ChannelKind`] ohne `#[non_exhaustive]`: ein neues Ereignis
// soll den Bus dazu zwingen, eine Drahtform und ein Subject dafuer zu
// nennen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Eine Gilde ist fuer den Empfaenger neu: angelegt oder beigetreten.
    ///
    /// Das ist nicht nur Anzeige. Eine Gateway-Verbindung entscheidet anhand
    /// ihrer Gildenliste, welche Ereignisse sie betreffen, und ein Knoten
    /// abonniert danach seine Subjects; ohne dieses Ereignis bliebe beides
    /// auf dem Stand des `IDENTIFY`, und wer waehrend einer offenen
    /// Verbindung beitritt, saehe in dieser Gilde nichts bis zum naechsten
    /// Verbinden.
    GuildCreate(Guild),
    /// Die Gilde wurde aktualisiert: Name oder Beschreibung.
    GuildUpdate(Guild),
    /// Die Gilde wurde geloescht.
    GuildDelete(Guild),
    /// Ein Kanal ist entstanden.
    ChannelCreate(Channel),
    /// Der Kanal wurde aktualisiert: Name, Thema, Position oder Kategorie.
    ChannelUpdate(Channel),
    /// Der Kanal wurde geloescht.
    ChannelDelete(Channel),
    /// Ein Mitglied ist dazugekommen.
    ///
    /// Traegt die **ganze** Mitgliedschaft und nicht nur die ID, damit die
    /// Mitgliederliste eines Clients ohne REST-Nachfrage vollstaendig wird.
    /// Den Namen holt er sich davon nicht — dieser Dienst kennt keine
    /// Nutzer, nur IDen —, aber den Beitrittszeitpunkt und einen etwaigen
    /// Timeout schon.
    ///
    /// Geht an die **Gilde** und nicht an den Beitretenden: der bekommt
    /// [`Event::GuildCreate`], weil er das Gilden-Subject noch nicht hoert.
    /// Zwei Ereignisse fuer einen Beitritt, und das ist kein Doppel — sie
    /// sagen Verschiedenes: „hier ist ein neuer Server" gegen „hier ist ein
    /// neues Mitglied".
    MemberAdd(GuildMember),
    /// An einer Mitgliedschaft hat sich etwas geaendert — heute ist das
    /// genau der Timeout.
    ///
    /// Traegt die ganze Mitgliedschaft, aus demselben Grund wie
    /// [`Event::RoleUpdate`]: welches Feld sich geaendert hat, interessiert
    /// keinen Empfaenger, und ein Teilstueck muesste er gegen einen Stand
    /// verrechnen, den er nach einem verpassten Ereignis nicht mehr hat.
    ///
    /// **Nicht** die Rollen. Die haben ihr eigenes
    /// [`Event::MemberRolesUpdate`], weil sie eine vollstaendige Liste
    /// tragen und nicht eine Mitgliedschaft — und weil ein Client sie
    /// anders einsortiert.
    MemberUpdate(GuildMember),
    /// Ein Mitglied ist weg: verlassen, gekickt oder gebannt.
    ///
    /// **Ein** Ereignis fuer alle drei, weil der Empfaenger in allen drei
    /// Faellen dasselbe tut: die Zeile aus der Mitgliederliste nehmen. Drei
    /// Ereignisse mit gleicher Wirkung waeren drei Namen fuer einen Vorgang
    /// — und beim Ban waere der Name selbst eine Auskunft an alle
    /// Mitglieder darueber, dass jemand gebannt wurde. Der Grund steht in
    /// der Ban-Liste, und die liest nur, wer den Server verwaltet.
    ///
    /// Geht an **zwei** Empfaengerkreise, und das ist kein Sonderfall,
    /// sondern dieselbe Tatsache aus zwei Richtungen: an die Gilde
    /// ([`Envelope::to_guild`]), damit die Mitgliederliste stimmt, und an
    /// den Betroffenen ([`Envelope::to_user`]), damit er den Server aus
    /// seiner Liste nimmt. Das zweite ist noetig, weil er das
    /// Gilden-Subject nach dem Entfernen nicht mehr lange hoert — ein
    /// Client, der es nur von dort erfuehre, zeigte einen Server, in dem er
    /// nichts mehr tun darf.
    ///
    /// Darum leitet `subject()` das Subject hier aus dem
    /// **Empfaengerkreis** ab und nicht aus dem Ereignis, anders als bei
    /// [`Event::RelationshipDelete`] und [`Event::ChannelSettingsUpdate`]:
    /// dort ist genau ein Empfaenger richtig und jeder andere ein Fehler,
    /// hier sind **beide** Umschlaege gewollt.
    MemberRemove {
        /// Aus welcher Gilde.
        guild_id: Snowflake,
        /// Welches Mitglied.
        user_id: Snowflake,
    },
    /// Eine Rolle ist entstanden.
    RoleCreate(Role),
    /// Eine Rolle hat sich geaendert: Name, Farbe, Position oder Rechte.
    ///
    /// Traegt die ganze Rolle und nicht die geaenderten Felder. Welches Feld
    /// sich geaendert hat, interessiert keinen Empfaenger — er zeigt die
    /// Rolle an —, und ein Teilstueck muesste der Client gegen seinen
    /// eigenen Stand verrechnen, den er nach einem verpassten Ereignis nicht
    /// mehr hat.
    RoleUpdate(Role),
    /// Eine Rolle ist verschwunden.
    ///
    /// Nur die beiden IDs: nach dem Loeschen kann ein Client mit ihr nichts
    /// mehr tun, als sie zu vergessen, und die Rolle noch einmal
    /// mitzuschicken hiesse, einen Zustand zu uebertragen, den es nicht mehr
    /// gibt.
    RoleDelete {
        /// Zu welcher Gilde sie gehoerte.
        guild_id: Snowflake,
        /// Welche Rolle.
        role_id: Snowflake,
    },
    /// Die Rollen eines Mitglieds sind jetzt diese.
    ///
    /// Die **ganze** Liste und nicht „dazu" oder „weg": ein Client, der ein
    /// Ereignis verpasst, haette sonst einen Zustand, den kein weiteres
    /// Ereignis heilt — jedes folgende Delta setzt auf dem falschen Stand
    /// auf, und nichts faellt auf. Mit der ganzen Liste macht jedes Ereignis
    /// den Stand wieder richtig, auch wenn das davor verloren ging.
    ///
    /// `@everyone` steht nicht darin: jedes Mitglied hat sie, und eine
    /// Liste, die sie manchmal traegt, waere genau die Mehrdeutigkeit, die
    /// die vollstaendige Form vermeiden soll.
    MemberRolesUpdate {
        /// In welcher Gilde.
        guild_id: Snowflake,
        /// Welches Mitglied.
        user_id: Snowflake,
        /// Seine Rollen, ohne `@everyone`.
        role_ids: Vec<Snowflake>,
    },
    /// Die Ueberschreibungen eines Kanals sind jetzt diese.
    ///
    /// Vollstaendig, aus demselben Grund wie bei [`Event::MemberRolesUpdate`]:
    /// ein verpasstes Delta liesse sich nicht heilen. Hier waere es
    /// schlimmer als bei den Rollen — eine Ueberschreibung entscheidet, ob
    /// ein Kanal ueberhaupt sichtbar ist.
    ChannelOverwritesUpdate {
        /// In welcher Gilde — der Empfaengerkreis, ohne den Kanal
        /// nachschlagen zu muessen.
        guild_id: Snowflake,
        /// Welcher Kanal.
        channel_id: Snowflake,
        /// Alle Ueberschreibungen dieses Kanals.
        overwrites: Vec<Overwrite>,
    },
    /// Eine Nachricht ist geschrieben worden.
    MessageCreate(Message),
    /// Ein Kanal ohne Server ist fuer den Empfaenger neu: gerade angelegt,
    /// oder jemand hat ihn hinzugefuegt.
    ///
    /// Geht an **jeden** Teilnehmer, je als eigenes [`Envelope::to_user`] —
    /// ein Kanal, von dem ein Teilnehmer nichts erfaehrt, ist fuer ihn nicht
    /// da, und er erfuehre erst beim naechsten `GET
    /// /api/v1/users/@me/channels` davon.
    ///
    /// Eigenes Ereignis und nicht [`Event::ChannelCreate`], aus demselben
    /// Grund, aus dem es auf dem Draht eine eigene Feldnummer hat: ein
    /// Client, der nicht verzweigt, wuerde einen Kanal ohne Server in die
    /// Kanalliste eines Servers mit der ID 0 einsortieren. Zwei Namen machen
    /// die Unterscheidung unuebersehbar.
    ///
    /// Der **neu hinzugefuegte** Teilnehmer bekommt dieses Ereignis und
    /// nicht [`Event::DmChannelUpdate`]: fuer ihn ist der Kanal neu, und ein
    /// Update auf etwas, das er nicht hat, haette er nirgends einzutragen.
    DmChannelCreate(Channel),
    /// Ein Kanal ohne Server hat sich geaendert: sein Gruppenname, oder
    /// seine Teilnehmerliste.
    ///
    /// Geht an alle Teilnehmer, die ihn schon haben. Traegt den **ganzen**
    /// Kanal samt Teilnehmern, weil beides sich aendern kann und eine
    /// Teilliste den Empfaenger raten liesse, was gleich geblieben ist.
    ///
    /// Wer **verlassen** hat, bekommt hierueber nichts. Ein `Update`, in
    /// dessen Teilnehmerliste der Empfaenger selbst fehlt, waere
    /// widerspruechlich — es sagte ihm „dein Kanal hat sich geaendert" und
    /// gleichzeitig „du bist nicht dabei". Ein eigenes Loeschereignis waere
    /// die ehrliche Form, kostet aber eine Feldnummer, die der Entwurf fuer
    /// diesen Schritt nicht vergibt (50 und 51, und beide sind belegt). Die
    /// Luecke bleibt also sichtbar stehen: die anderen Geraete des
    /// Verlassenden erfahren es beim naechsten `GET
    /// /api/v1/users/@me/channels`.
    DmChannelUpdate(Channel),
    /// Eine Beziehung ist entstanden oder hat ihren Zustand gewechselt.
    ///
    /// Geht an **beide** Seiten, und jede bekommt **ihre** Zeile: wird eine
    /// Anfrage gestellt, geht an den Fragenden ein `PendingOutgoing` und an
    /// den Gefragten ein `PendingIncoming`, je als eigenes
    /// [`Envelope::to_user`]. Das ist der Grund, warum eine Zeile dem Nutzer
    /// gehoert, dem sie zugestellt wird: ein Ereignis mit „der eine hat den
    /// anderen gefragt" muesste jeder Empfaenger erst auf sich selbst
    /// drehen, und wer es falsch dreht, zeigt dem Fragenden eine eingehende
    /// Anfrage an sich selbst.
    ///
    /// Ein **Block** schickt dem Blockierten hierueber **nichts**. Er
    /// bekommt ein [`Event::RelationshipDelete`], wenn eine Beziehung
    /// bestand — nicht mehr. Ein Ereignis „du wurdest blockiert" waere genau
    /// die Auskunft, die ein Block verhindert.
    RelationshipUpdate(Relationship),
    /// Die Beziehung ist weg: abgelehnt, zurueckgenommen, beendet oder durch
    /// einen Block aufgeloest.
    ///
    /// Ein Ereignis fuer alle vier, weil der Empfaenger in allen vier
    /// Faellen dasselbe tut: die Zeile aus seiner Liste nehmen. Vier
    /// Ereignisse mit gleicher Wirkung waeren vier Namen fuer einen Vorgang,
    /// und beim Block waere der Name selbst die Auskunft, die er verhindert.
    RelationshipDelete {
        /// Wessen Liste gemeint ist — also der Empfaenger.
        user_id: Snowflake,
        /// Welche Zeile daraus verschwindet.
        other_id: Snowflake,
    },
    /// Eine Nachricht ist angepinnt oder geloest worden.
    ///
    /// Das **einzige** Ereignis dieses Schritts mit zwei Empfaengerkreisen,
    /// und der Unterschied ist kein Sonderfall, sondern dieselbe Regel wie
    /// bei [`Event::MessageCreate`]: ein Pin passiert **in** einem Kanal.
    /// Hat der Kanal einen Server, geht er an die Gilde und dort auf das
    /// Subject des Kanals; hat er keinen, geht je ein
    /// [`Envelope::to_user`] an jeden Teilnehmer. Dass es dieselbe Regel
    /// ist, heisst auch: es ist derselbe Code, weil `Chat::channel_access`
    /// beides schon traegt.
    ///
    /// Traegt **nicht** die ganze Nachricht. Geaendert hat sich ein Bit, und
    /// eine volle Nachricht waere die Zusage, dass jedes Feld darin aktuell
    /// ist — derselbe Grund, aus dem [`Event::GuildUpdate`] auf dem Draht
    /// nicht `Guild` ist. Der Client setzt das Flag an der Nachricht, die er
    /// schon hat.
    ///
    /// Die **Gilde** steht nicht dabei: bei einem Server-Kanal steht sie
    /// schon im Empfaengerkreis, und bei einem Kanal ohne Server gibt es sie
    /// nicht. Ein Feld dafuer waere dort eine 0 — also genau die
    /// Null-Server-ID, gegen die dieser Schritt gebaut ist.
    MessagePinUpdate {
        /// Welche Nachricht.
        message_id: Snowflake,
        /// In welchem Kanal sie liegt. Daraus baut `subject()` bei einem
        /// Server-Kanal das Kanal-Subject.
        channel_id: Snowflake,
        /// true = angepinnt, false = geloest. Zwei Ereignisse daraus zu
        /// machen waere derselbe Vorgang unter zwei Namen.
        pinned: bool,
    },
    /// Die persoenlichen Einstellungen eines Nutzers zu einem Kanal haben
    /// sich geaendert.
    ///
    /// Geht **immer** nur an den Nutzer selbst, als ein
    /// [`Envelope::to_user`], und das gilt auch bei einem Server-Kanal: eine
    /// Stummschaltung ist persoenlich, und sie allen Mitgliedern eines
    /// Servers zuzustellen waere eine Preisgabe ohne Zweck — sie verriete,
    /// wer welchen Kanal nicht liest.
    ///
    /// Darum traegt das Ereignis `user_id`, obwohl die Drahtform
    /// `rookery.v1.ChannelSettingsUpdate` es nicht tut: `subject()` leitet
    /// sein Subject **aus dem Ereignis** ab und nicht aus dem
    /// Empfaengerkreis, genau wie bei [`Event::RelationshipUpdate`] und aus
    /// demselben Grund. Ein falsch gebautes `Audience::Guild` kann diese
    /// Einstellung dann nicht in ein Gilden-Subject tragen — die
    /// Verwechslung ist nicht moeglich, statt nur unwahrscheinlich. Auf dem
    /// Draht steht das Feld nicht, weil der Empfaenger es ist: ihm seine
    /// eigene ID zurueckzuschicken sagt ihm nichts.
    ChannelSettingsUpdate {
        /// Wem die Einstellung gehoert — also der Empfaenger.
        user_id: Snowflake,
        /// Fuer welchen Kanal sie gilt.
        channel_id: Snowflake,
        /// Ob der Kanal fuer diesen Nutzer stummgeschaltet ist.
        muted: bool,
    },
}

/// Ein Ereignis samt Empfaengerkreis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    /// Wen es betrifft.
    pub audience: Audience,
    /// Was passiert ist.
    pub event: Event,
}

impl Envelope {
    /// Ein Ereignis an alle Mitglieder einer Gilde.
    #[must_use]
    pub const fn to_guild(guild_id: Snowflake, event: Event) -> Self {
        Self {
            audience: Audience::Guild(guild_id),
            event,
        }
    }

    /// Ein Ereignis an einen einzelnen Nutzer.
    #[must_use]
    pub const fn to_user(user_id: Snowflake, event: Event) -> Self {
        Self {
            audience: Audience::User(user_id),
            event,
        }
    }
}

/// Wohin der Schreibpfad seine Ereignisse legt.
///
/// Kein Ergebnis und kein Fehler, und das ist eine Entscheidung: misslingt
/// das Verteilen, ist der Schreibvorgang schon festgeschrieben. Die Anfrage
/// daran scheitern zu lassen waere falsch — der Client wuerde sie
/// wiederholen und die Nachricht doppelt anlegen. Dass gerade niemand
/// zuhoert, ist ohnehin der Normalfall: ein Knoten ohne offene Sockets.
///
/// Die Zustellgarantie des Protokolls ist at-least-once, und zwar bewusst:
/// was hier verloren geht, holt der Client per REST nach. Gemeldet wird es
/// dort, wo es auffaellt — im Log der Verteilung, nicht im Schreibpfad.
#[async_trait]
pub trait EventSink: Send + Sync + 'static {
    /// Legt ein Ereignis in die Verteilung.
    async fn publish(&self, envelope: Envelope);
}

/// Eine Senke, die mitschreibt und nichts weiterreicht.
///
/// Fuer Tests und fuer Werkzeuge, die den Chat-Dienst ohne Verteilung
/// brauchen. Im Server gibt es das nicht: ein Prozess, der schreibt, muss
/// auch verteilen, sonst sieht kein Client, was er geschrieben hat.
#[derive(Debug, Default)]
pub struct RecordedEvents {
    ereignisse: Mutex<VecDeque<Envelope>>,
}

impl RecordedEvents {
    /// Eine leere Mitschrift.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Nimmt das naechste mitgeschriebene Ereignis heraus.
    ///
    /// In der Reihenfolge, in der es gelegt wurde — darum eine Schlange und
    /// kein Stapel: die Reihenfolge ist in den Tests oft der Punkt.
    #[must_use]
    pub fn next(&self) -> Option<Envelope> {
        self.lock().pop_front()
    }

    /// Wie viele noch da sind.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// Ob nichts mehr da ist.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Ein vergifteter Mutex waere ein Fehler in einem Test, kein Zustand,
    /// den dieser Typ behandeln muss.
    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<Envelope>> {
        self.ereignisse.lock().expect("Mitschrift vergiftet")
    }
}

#[async_trait]
impl EventSink for RecordedEvents {
    async fn publish(&self, envelope: Envelope) {
        self.lock().push_back(envelope);
    }
}
