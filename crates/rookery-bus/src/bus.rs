//! Die Schnittstelle, hinter der ein Prozess oder ein ganzes Rechenzentrum
//! stecken darf.

use std::sync::Arc;

use async_trait::async_trait;
use rookery_chat::{Envelope, EventSink};
use rookery_core::Error;
use rookery_id::Snowflake;
use rookery_proto::v1;
use tokio::sync::broadcast::Receiver;

use crate::delivery::{self, Delivery};
use crate::subject;

/// So viele Lieferungen haelt ein Knoten vor, bevor langsame Verbindungen
/// den Anschluss verlieren.
///
/// Der Puffer ist knotenweit und nicht je Verbindung: eine Verbindung, die
/// zu langsam liest, verliert ihn allein, aber eine sehr laute Gilde kann
/// ihn fuer alle fuellen. Verliert eine Sitzung den Anschluss, wird sie
/// weggeworfen und der Client identifiziert neu — was hier verloren geht,
/// bekommt nie eine Sequenznummer, und darum findet es keine Pruefung
/// spaeter.
pub const EVENT_BUFFER: usize = 1024;

/// Der Weg, auf dem Ereignisse zwischen Knoten laufen.
///
/// Zwei Fassungen, und der Unterschied darf sich nirgends sonst bemerkbar
/// machen: [`crate::LocalBus`] fuer einen Prozess, [`crate::NatsBus`] fuer
/// beliebig viele.
#[async_trait]
pub trait EventBus: Send + Sync + 'static {
    /// Veroeffentlicht ein Ereignis unter seinem Subject.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`], wenn der Bus nicht erreichbar ist. Der Aufrufer
    /// kann daran nichts aendern — siehe [`EventSink`] —, aber er soll es
    /// melden koennen.
    async fn publish(&self, subject: &str, dispatch: &v1::Dispatch) -> Result<(), Error>;

    /// Alles, was diesen Knoten erreicht: ein Kanal fuer den ganzen Prozess.
    ///
    /// Jede Verbindung liest daraus und wirft weg, was sie nicht angeht. Die
    /// grobe Entscheidung traegt das Abonnement ([`follow`](Self::follow)),
    /// die feine der Filter in der Verbindung — ein Knoten bekommt eine
    /// Gilde einmal, auch wenn 50.000 seiner Clients darin sind.
    fn deliveries(&self) -> Receiver<Arc<Delivery>>;

    /// Sorgt dafuer, dass dieses Muster den Knoten erreicht.
    ///
    /// Zaehlend und idempotent: zwei Verbindungen in derselben Gilde ergeben
    /// ein Abonnement, und erst das letzte [`unfollow`](Self::unfollow)
    /// beendet es. Nach der Rueckkehr steht das Abonnement — wer danach
    /// veroeffentlicht, wird gehoert.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`], wenn der Bus nicht erreichbar ist. Das ist kein
    /// Schoenheitsfehler: eine Verbindung, die ihre Gilde nicht hoert, zeigt
    /// nichts und weiss es nicht. Der Aufrufer schliesst sie besser.
    async fn follow(&self, pattern: &str) -> Result<(), Error>;

    /// Gibt ein Muster zurueck; beim letzten Interessenten endet das
    /// Abonnement.
    ///
    /// Nicht `async`, denn das kommt aus [`Interest::drop`], und `Drop`
    /// kann nicht warten.
    fn unfollow(&self, pattern: &str);
}

/// Der Schreibpfad auf den Bus.
///
/// Das Gegenstueck zu [`EventBus::deliveries`] und das Einzige, was ein
/// Prozess braucht, der nur schreibt — eine REST-API ohne Gateway daneben.
pub struct Publisher {
    bus: Arc<dyn EventBus>,
}

impl Publisher {
    /// Legt den Schreibpfad auf diesen Bus.
    #[must_use]
    pub const fn new(bus: Arc<dyn EventBus>) -> Self {
        Self { bus }
    }
}

#[async_trait]
impl EventSink for Publisher {
    async fn publish(&self, envelope: Envelope) {
        let subject = subject::subject(&envelope);
        let dispatch = delivery::dispatch(&envelope.event);
        if let Err(e) = self.bus.publish(&subject, &dispatch).await {
            // Hier endet es, und das ist die Entscheidung aus `EventSink`:
            // der Schreibvorgang steht schon, ein Fehler nach draussen
            // wuerde den Client zum Wiederholen bringen und die Nachricht
            // doppelt anlegen. Der Client holt per REST nach.
            tracing::warn!(fehler = %e, %subject, "Ereignis nicht verteilt");
        }
    }
}

/// Woran ein Knoten interessiert ist, solange dieser Wert lebt.
///
/// Das Interesse haengt an der **Sitzung**, nicht am Socket: ein Nachklang
/// liest weiter, und erst wenn die Sitzung endet, fallen die Abonnements
/// zurueck. Darum ein Wert mit `Drop` und keine zwei Aufrufe, die man
/// vergessen kann — ein vergessenes `unfollow` ist ein Abonnement, das
/// niemand mehr liest und das keiner mehr findet.
pub struct Interest {
    bus: Arc<dyn EventBus>,
    muster: Vec<String>,
}

impl Interest {
    /// Noch an nichts.
    #[must_use]
    pub const fn new(bus: Arc<dyn EventBus>) -> Self {
        Self {
            bus,
            muster: Vec::new(),
        }
    }

    /// Nimmt das persoenliche Subject eines Nutzers dazu.
    ///
    /// # Fehler
    ///
    /// Wie [`EventBus::follow`].
    pub async fn follow_user(&mut self, id: Snowflake) -> Result<(), Error> {
        self.folgen(subject::user(id)).await
    }

    /// Nimmt eine ganze Gilde dazu.
    ///
    /// # Fehler
    ///
    /// Wie [`EventBus::follow`].
    pub async fn follow_guild(&mut self, id: Snowflake) -> Result<(), Error> {
        self.folgen(subject::guild_pattern(id)).await
    }

    /// Gibt eine Gilde wieder her.
    ///
    /// Das Gegenstueck zu [`follow_guild`](Self::follow_guild), und es gibt
    /// es erst jetzt: bis zur Verwaltung konnte eine Mitgliedschaft
    /// waehrend einer offenen Sitzung nicht verloren gehen, also fiel ein
    /// Abonnement nur mit der ganzen Sitzung zurueck. Mit Kicken und Bannen
    /// kann sie es, und ein Abonnement, das ohne Mitgliedschaft
    /// weiterlaeuft, truege Ereignisse an einen, der sie nicht mehr sehen
    /// darf.
    ///
    /// Nicht gefolgt und doch vergessen ist kein Fehler, sondern nichts:
    /// der Aufrufer bekommt ein `MemberRemove` unter Umstaenden fuer eine
    /// Gilde, die diese Sitzung noch nie gehoert hat (zwei Sitzungen
    /// desselben Nutzers, eine davon jung), und das ist kein Grund, ihm
    /// einen Fehler zu geben.
    ///
    /// Nicht `async`, denn das kommt aus demselben Grund wie
    /// [`EventBus::unfollow`] ohne `await` aus: das Zuruecknehmen darf nicht
    /// daran haengen, dass gerade jemand `await` sagen kann.
    pub fn forget_guild(&mut self, id: Snowflake) {
        let muster = subject::guild_pattern(id);
        // `retain` statt `position` + `remove`: es kann nach `folgen` kein
        // zweites gleiches Muster in der Liste stehen, und wenn doch, dann
        // soll auch das zweite weg sein, statt beim naechsten `Drop` ein
        // `unfollow` zu viel abzugeben.
        let vorher = self.muster.len();
        self.muster.retain(|m| m != &muster);
        if self.muster.len() < vorher {
            self.bus.unfollow(&muster);
        }
    }

    /// Wie viele Muster. Fuer Tests und Metriken.
    #[must_use]
    pub fn len(&self) -> usize {
        self.muster.len()
    }

    /// Ob an gar nichts.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.muster.is_empty()
    }

    /// Doppelt interessiert ist nicht doppelt gezaehlt.
    ///
    /// Das ist keine Sparsamkeit, sondern notwendig: ein `GuildCreate` fuer
    /// eine Gilde, die diese Sitzung schon hoert, wuerde den Zaehler sonst
    /// ein zweites Mal heben, und das zweite `unfollow` dazu kaeme nie.
    async fn folgen(&mut self, muster: String) -> Result<(), Error> {
        if self.muster.contains(&muster) {
            return Ok(());
        }
        self.bus.follow(&muster).await?;
        self.muster.push(muster);
        Ok(())
    }
}

impl Drop for Interest {
    fn drop(&mut self) {
        for muster in &self.muster {
            self.bus.unfollow(muster);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use tokio::sync::broadcast;

    use super::*;

    /// Ein Bus, der nur mitzaehlt.
    #[derive(Default)]
    struct ZaehlBus {
        stand: Mutex<HashMap<String, i32>>,
    }

    impl ZaehlBus {
        fn stand(&self, muster: &str) -> i32 {
            *self.stand.lock().unwrap().get(muster).unwrap_or(&0)
        }
    }

    #[async_trait]
    impl EventBus for ZaehlBus {
        async fn publish(&self, _subject: &str, _dispatch: &v1::Dispatch) -> Result<(), Error> {
            Ok(())
        }

        fn deliveries(&self) -> Receiver<Arc<Delivery>> {
            broadcast::channel(1).1
        }

        async fn follow(&self, pattern: &str) -> Result<(), Error> {
            *self
                .stand
                .lock()
                .unwrap()
                .entry(pattern.to_owned())
                .or_default() += 1;
            Ok(())
        }

        fn unfollow(&self, pattern: &str) {
            *self
                .stand
                .lock()
                .unwrap()
                .entry(pattern.to_owned())
                .or_default() -= 1;
        }
    }

    fn id(n: u16) -> Snowflake {
        Snowflake::from_parts(1_767_225_600_000, 1, n).unwrap()
    }

    #[tokio::test]
    async fn interesse_endet_mit_der_sitzung() {
        let bus = Arc::new(ZaehlBus::default());
        let muster = subject::guild_pattern(id(3));
        {
            let mut interesse = Interest::new(Arc::clone(&bus) as Arc<dyn EventBus>);
            interesse.follow_user(id(7)).await.unwrap();
            interesse.follow_guild(id(3)).await.unwrap();
            assert_eq!(interesse.len(), 2);
            assert_eq!(bus.stand(&muster), 1);
        }
        assert_eq!(
            bus.stand(&muster),
            0,
            "fallengelassen heisst zurueckgegeben"
        );
        assert_eq!(bus.stand(&subject::user(id(7))), 0);
    }

    #[tokio::test]
    async fn zweimal_dieselbe_gilde_zaehlt_einmal() {
        // Sonst bliebe nach dem Fallenlassen ein Abonnement stehen, das
        // niemand mehr liest.
        let bus = Arc::new(ZaehlBus::default());
        let muster = subject::guild_pattern(id(3));
        {
            let mut interesse = Interest::new(Arc::clone(&bus) as Arc<dyn EventBus>);
            interesse.follow_guild(id(3)).await.unwrap();
            interesse.follow_guild(id(3)).await.unwrap();
            assert_eq!(interesse.len(), 1);
            assert_eq!(bus.stand(&muster), 1);
        }
        assert_eq!(bus.stand(&muster), 0);
    }

    #[tokio::test]
    async fn zwei_sitzungen_in_derselben_gilde_halten_sie_zusammen() {
        // Der Punkt der Zaehlung: endet eine Sitzung, hoert der Knoten die
        // Gilde fuer die andere weiter.
        let bus = Arc::new(ZaehlBus::default());
        let muster = subject::guild_pattern(id(3));

        let mut eine = Interest::new(Arc::clone(&bus) as Arc<dyn EventBus>);
        eine.follow_guild(id(3)).await.unwrap();
        {
            let mut andere = Interest::new(Arc::clone(&bus) as Arc<dyn EventBus>);
            andere.follow_guild(id(3)).await.unwrap();
            assert_eq!(bus.stand(&muster), 2);
        }
        assert_eq!(bus.stand(&muster), 1, "die erste Sitzung haelt es");

        drop(eine);
        assert_eq!(bus.stand(&muster), 0);
    }

    #[tokio::test]
    async fn eine_vergessene_gilde_wird_zurueckgegeben_und_nur_einmal() {
        let bus = Arc::new(ZaehlBus::default());
        let muster = subject::guild_pattern(id(3));
        let anderes = subject::guild_pattern(id(4));
        {
            let mut interesse = Interest::new(Arc::clone(&bus) as Arc<dyn EventBus>);
            interesse.follow_guild(id(3)).await.unwrap();
            interesse.follow_guild(id(4)).await.unwrap();

            interesse.forget_guild(id(3));
            assert_eq!(interesse.len(), 1);
            assert_eq!(bus.stand(&muster), 0);
            assert_eq!(bus.stand(&anderes), 1, "die andere Gilde bleibt");

            // Zweimal vergessen darf den Zaehler nicht unter null druecken:
            // sonst hoerte der Knoten die Gilde fuer eine **andere** Sitzung
            // nicht mehr, und das waere im Betrieb nicht zu finden.
            interesse.forget_guild(id(3));
            assert_eq!(bus.stand(&muster), 0);

            // Und was nie gefolgt wurde, ist kein Fehler, sondern nichts.
            interesse.forget_guild(id(9));
            assert_eq!(bus.stand(&subject::guild_pattern(id(9))), 0);
        }
        // Und das `Drop` gibt nicht noch ein zweites Mal zurueck.
        assert_eq!(bus.stand(&muster), 0);
        assert_eq!(bus.stand(&anderes), 0);
    }
}
