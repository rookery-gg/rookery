//! Zustand, den alle Verbindungen teilen.

use std::sync::Arc;
use std::time::Duration;

use rookery_auth::clock::Clock;
use rookery_auth::store::{SessionStore, UserStore};
use rookery_auth::Auth;
use rookery_bus::EventBus;
use rookery_chat::Visibility;

use crate::resume::ResumeBuffer;

/// Was jede Verbindung zur Hand hat.
pub struct GatewayState<U, S, C> {
    /// Der Anmeldedienst; prueft das Token aus `IDENTIFY`.
    pub auth: Arc<Auth<U, S, C>>,
    /// Was eine Verbindung sehen darf: ihre Server fuer `READY` und den
    /// groben Filter, und die Kanaele je Server fuer den feinen.
    ///
    /// **Beide Filter, weil beide gebraucht werden.** Ein Abonnement lautet
    /// `guild.<id>.>` und traegt damit **jeden** Kanal eines Servers
    /// (`03-gateway-protokoll.md` §3.4 — ein Abonnement je Server, nicht je
    /// Client; das ist bei 50.000 Clients der Unterschied zwischen 1 und
    /// 50.000 NATS-Zustellungen und genau der Zweck des groben Schnitts).
    /// Grob abonniert heisst fein gefiltert, und fein heisst hier: je Kanal.
    /// Ohne das stellte dieser Knoten Nachrichten aus Kanaelen zu, die die
    /// REST-API demselben Nutzer verbirgt — die Kanal-Ueberschreibung waere
    /// ein Versprechen ohne Deckung, und zwar ein unsichtbares.
    ///
    /// **Nur lesend, und ausdruecklich nicht der ganze Chat-Dienst.** Das
    /// Gateway ist reiner Downstream: geschrieben wird ueber REST, damit der
    /// Schreibpfad an einer Stelle bleibt. Ein `Arc<Chat>` hier haette einen
    /// Generator und eine Ereignissenke dabei, also alles, was man braucht,
    /// um von hier aus zu schreiben.
    ///
    /// Hier stand vorher ein `Arc<dyn GuildStore>` mit genau diesem
    /// Kommentar — und der war nicht gedeckt:
    /// [`rookery_chat::store::GuildStore`] hat `insert` und `add_member`. Ein
    /// Gateway mit diesem Griff in der Hand konnte Server anlegen und
    /// Mitglieder eintragen; dass es das nicht tat, war Gewohnheit und keine
    /// Zusage. [`Visibility`] kann nichts als lesen, und darum beantwortet es
    /// jetzt auch die Serverfrage.
    pub visibility: Arc<Visibility>,
    /// Woraus die `DISPATCH`-Rahmen kommen.
    ///
    /// Zwei Dinge haengen daran, und beide gehen ueber "zustellen" hinaus:
    /// woran dieser Knoten ueberhaupt interessiert ist (ein Abonnement je
    /// Gilde, nicht je Client), und ob die Verteilung aus dem Prozess
    /// herausreicht. `rookery_bus::NatsBus` tut es, `LocalBus` nicht.
    pub bus: Arc<dyn EventBus>,
    /// Die Ablage, aus der ein `RESUME` nachspielt.
    ///
    /// Ohne geteilte Ablage gelingt ein Resume nur auf demselben Knoten —
    /// `MemoryResumeBuffer` reicht fuer einen Prozess, die Redis-Fassung
    /// fuer alle. Dass der Zustand nicht entscheidet, welche es ist,
    /// gehoert zum Zweck: der Unterschied darf sich nirgends sonst
    /// bemerkbar machen.
    pub resume: Arc<dyn ResumeBuffer>,
    /// Abstand, den der Server dem Client in `HELLO` nennt.
    pub heartbeat_interval: Duration,
    /// Wie lange ein Resume moeglich waere. Steht in `READY`.
    pub resume_window: Duration,
    /// Name dieses Knotens, fuer Support und Metriken.
    pub node: String,
}

impl<U, S, C> GatewayState<U, S, C>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    /// Baut den Zustand.
    #[must_use]
    pub const fn new(
        auth: Arc<Auth<U, S, C>>,
        visibility: Arc<Visibility>,
        bus: Arc<dyn EventBus>,
        resume: Arc<dyn ResumeBuffer>,
        heartbeat_interval: Duration,
        resume_window: Duration,
        node: String,
    ) -> Self {
        Self {
            auth,
            visibility,
            bus,
            resume,
            heartbeat_interval,
            resume_window,
            node,
        }
    }
}

impl<U, S, C> Clone for GatewayState<U, S, C> {
    fn clone(&self) -> Self {
        Self {
            auth: Arc::clone(&self.auth),
            visibility: Arc::clone(&self.visibility),
            bus: Arc::clone(&self.bus),
            resume: Arc::clone(&self.resume),
            heartbeat_interval: self.heartbeat_interval,
            resume_window: self.resume_window,
            node: self.node.clone(),
        }
    }
}
