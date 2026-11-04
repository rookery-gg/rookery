//! Die Verteilung innerhalb eines Prozesses.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use rookery_core::Error;
use rookery_proto::v1;
use tokio::sync::broadcast::{self, Receiver, Sender};

use crate::bus::{EventBus, EVENT_BUFFER};
use crate::delivery::{delivery, Delivery};

/// Ein Bus, der nicht aus dem Prozess herausreicht.
///
/// Zum Ausprobieren und fuer Tests: wer `ROOKERY_NATS_URL` nicht setzt,
/// bekommt diesen. Der Zustand darf dann in PostgreSQL liegen, zwei
/// Prozesse sehen voneinander trotzdem keine Ereignisse — ein
/// Gateway-Prozess ohne die API daneben koennte sich anmelden und Kanaele
/// lesen, bekaeme aber kein `DISPATCH`.
///
/// Abonniert wird hier richtig, obwohl es niemand muesste: nichts verliesse
/// den Prozess, wenn [`follow`](EventBus::follow) folgenlos waere und jede
/// Lieferung einfach alle erreichte. Die Abonnements werden trotzdem
/// gefuehrt und die Subjects wirklich verglichen, denn sonst wuerde jeder
/// Test gegen diesen Bus auch dann gruen, wenn das Gateway seine Gilden
/// nirgends anmeldet — und rot erst gegen NATS, wo niemand hinsieht. Es ist
/// dieselbe Lehre wie beim Resume-Puffer: nicht zwei gleich *gemeinte*
/// Entscheidungen, sondern dieselbe.
pub struct LocalBus {
    tx: Sender<Arc<Delivery>>,
    gefolgt: Mutex<HashMap<String, usize>>,
}

impl Default for LocalBus {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalBus {
    /// Ein leerer Bus mit [`EVENT_BUFFER`] Plaetzen.
    #[must_use]
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(EVENT_BUFFER);
        Self {
            tx,
            gefolgt: Mutex::new(HashMap::new()),
        }
    }

    /// Wie viele Verbindungen gerade lesen. Fuer Metriken und Tests.
    #[must_use]
    pub fn listeners(&self) -> usize {
        self.tx.receiver_count()
    }

    /// Wie viele Muster dieser Knoten gerade hoert. Fuer Tests.
    #[must_use]
    pub fn followed(&self) -> usize {
        self.lock().len()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, usize>> {
        self.gefolgt.lock().expect("Abonnements vergiftet")
    }
}

/// Ob ein Subject auf ein Muster passt, nach den Regeln von NATS.
///
/// `*` ist genau ein Token, `>` sind ein Token oder mehr. Nachgebaut und
/// nicht weggelassen: ein Muster, das hier anders greift als in NATS, waere
/// ein Unterschied zwischen einem Prozess und zwei, und genau den soll
/// niemand bemerken.
fn passt(muster: &str, subject: &str) -> bool {
    let mut m = muster.split('.');
    let mut s = subject.split('.');
    loop {
        match (m.next(), s.next()) {
            // `>` schluckt den Rest, muss aber etwas vorfinden.
            (Some(">"), Some(_)) => return true,
            (Some("*"), Some(_)) => {}
            (Some(a), Some(b)) if a == b => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

#[async_trait]
impl EventBus for LocalBus {
    async fn publish(&self, subject: &str, dispatch: &v1::Dispatch) -> Result<(), Error> {
        if !self.lock().keys().any(|m| passt(m, subject)) {
            return Ok(());
        }
        let Some(geliefert) = delivery(subject, dispatch.clone()) else {
            return Err(Error::Internal(format!(
                "Subject {subject} gehoert zu keinem Empfaengerkreis"
            )));
        };
        // Der Rueckgabewert ist die Zahl der Empfaenger; 0 ist in Ordnung,
        // ein Knoten ohne offene Sockets ist der Normalfall.
        let _ = self.tx.send(Arc::new(geliefert));
        Ok(())
    }

    fn deliveries(&self) -> Receiver<Arc<Delivery>> {
        self.tx.subscribe()
    }

    async fn follow(&self, pattern: &str) -> Result<(), Error> {
        *self.lock().entry(pattern.to_owned()).or_default() += 1;
        Ok(())
    }

    fn unfollow(&self, pattern: &str) {
        let mut gefolgt = self.lock();
        if let Some(zaehler) = gefolgt.get_mut(pattern) {
            *zaehler -= 1;
            if *zaehler == 0 {
                gefolgt.remove(pattern);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use rookery_chat::model::Guild;
    use rookery_chat::{Audience, Envelope, Event, EventSink};
    use rookery_id::Snowflake;

    use super::*;
    use crate::bus::{Interest, Publisher};
    use crate::subject;

    fn id(n: u16) -> Snowflake {
        Snowflake::from_parts(1_767_225_600_000, 1, n).unwrap()
    }

    fn gilde() -> Guild {
        Guild {
            id: id(3),
            name: "Die Kraehen".to_owned(),
            owner_id: id(1),
            description: String::new(),
            icon: None,
            banner: None,
            rules: String::new(),
        }
    }

    #[test]
    fn muster_greifen_wie_in_nats() {
        let g = subject::guild_pattern(id(3));
        assert!(passt(&g, &subject::meta(id(3))));
        assert!(passt(&g, &subject::channel(id(3), id(2))));
        assert!(!passt(&g, &subject::meta(id(4))));
        // `>` braucht mindestens ein Token: die Gilde selbst ist kein
        // Subject, auf dem etwas liegt.
        assert!(!passt(&g, &format!("guild.{}", id(3))));
        assert!(passt("guild.*.meta", &subject::meta(id(3))));
        assert!(!passt("guild.*.meta", &subject::channel(id(3), id(2))));
    }

    #[tokio::test]
    async fn was_niemand_hoert_wird_nicht_verteilt() {
        let bus = Arc::new(LocalBus::new());
        let mut rx = bus.deliveries();
        let schreiber = Publisher::new(Arc::clone(&bus) as Arc<dyn EventBus>);

        schreiber
            .publish(Envelope::to_guild(id(3), Event::GuildCreate(gilde())))
            .await;
        assert!(rx.try_recv().is_err(), "ohne Abonnement kommt nichts an");

        let mut interesse = Interest::new(Arc::clone(&bus) as Arc<dyn EventBus>);
        interesse.follow_guild(id(3)).await.unwrap();
        schreiber
            .publish(Envelope::to_guild(id(3), Event::GuildCreate(gilde())))
            .await;

        let geliefert = rx.try_recv().unwrap();
        assert_eq!(geliefert.audience, Audience::Guild(id(3)));
    }

    #[tokio::test]
    async fn ohne_zuhoerer_laeuft_der_schreibpfad_weiter() {
        // Ein Knoten ohne offene Sockets ist der Normalfall, kein Fehler.
        let bus = Arc::new(LocalBus::new());
        let mut interesse = Interest::new(Arc::clone(&bus) as Arc<dyn EventBus>);
        interesse.follow_guild(id(3)).await.unwrap();
        assert_eq!(bus.listeners(), 0);

        Publisher::new(Arc::clone(&bus) as Arc<dyn EventBus>)
            .publish(Envelope::to_guild(id(3), Event::GuildCreate(gilde())))
            .await;
    }

    #[tokio::test]
    async fn das_letzte_interesse_raeumt_auf() {
        let bus = Arc::new(LocalBus::new());
        {
            let mut interesse = Interest::new(Arc::clone(&bus) as Arc<dyn EventBus>);
            interesse.follow_user(id(7)).await.unwrap();
            interesse.follow_guild(id(3)).await.unwrap();
            assert_eq!(bus.followed(), 2);
        }
        assert_eq!(bus.followed(), 0, "kein Abonnement bleibt stehen");
    }
}
