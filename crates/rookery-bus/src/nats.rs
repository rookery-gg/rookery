//! Die Verteilung zwischen Knoten.

use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_nats::{Client, ConnectOptions, ServerAddr, Subscriber};
use async_trait::async_trait;
use futures_util::StreamExt as _;
use prost::bytes::Bytes;
use prost::Message as _;
use rookery_core::Error;
use rookery_proto::v1;
use tokio::sync::broadcast::{self, Receiver, Sender};
use tokio::task::AbortHandle;

use crate::bus::{EventBus, EVENT_BUFFER};
use crate::delivery::{delivery, Delivery};

/// Ein Bus ueber NATS: so viele Prozesse, wie jemand starten mag.
///
/// Kern-NATS, kein JetStream, und das ist eine Entscheidung. Eine Lieferung
/// wird einmal versucht; wer in diesem Augenblick nicht verbunden ist,
/// bekommt sie nicht nachgereicht. Das passt zur Zustellgarantie des
/// Protokolls: Sekunden ueberbrueckt der Resume-Puffer, alles darueber
/// holt der Client per REST. Ein Ereignisstrom mit Persistenz waere eine
/// zweite Wahrheit neben PostgreSQL — und die Quelle subtiler
/// Abweichungen, sobald die beiden auseinanderlaufen.
///
/// Verliert der Client die Verbindung zu NATS, meldet `async-nats` die
/// Abonnements nach dem Wiederverbinden selbst erneut an. Was waehrend der
/// Unterbrechung veroeffentlicht wurde, ist weg — siehe oben.
pub struct NatsBus {
    client: Client,
    tx: Sender<Arc<Delivery>>,
    gefolgt: Mutex<HashMap<String, Eintrag>>,
}

/// So lange wird auf die Quittung des Servers gewartet.
///
/// Reichlich fuer ein lokales Netz und kurz genug, dass eine Anmeldung
/// nicht an einem stummen NATS haengen bleibt: laeuft sie ab, schliesst das
/// Gateway die Verbindung mit einem ehrlichen Grund.
const UMLAUF_FRIST: Duration = Duration::from_secs(5);

/// Ein Abonnement und die Zahl derer, die es brauchen.
struct Eintrag {
    zaehler: usize,
    pumpe: AbortHandle,
}

impl NatsBus {
    /// Verbindet sich mit NATS.
    ///
    /// Die Verbindung steht nach der Rueckkehr. Das ist Absicht und
    /// dieselbe Entscheidung wie beim Resume-Puffer: eine unerreichbare
    /// Verteilung soll den Start verhindern und nicht spaeter als
    /// Stille auffallen.
    ///
    /// Die Anmeldedaten werden aus der Adresse **selbst** herausgezogen und
    /// als Option uebergeben. Das ist kein Umweg, sondern notwendig:
    /// `async_nats::connect` liest sie aus der URL nicht, baut die
    /// Verbindung ohne sie auf, und der Server lehnt mit "authorization
    /// violation" ab — eine Meldung, die nach einem falschen Passwort
    /// aussieht und keines ist.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`], wenn die Adresse unbrauchbar oder der Server
    /// nicht erreichbar ist, oder wenn die Anmeldedaten in der Adresse
    /// prozentkodiert sind — dekodiert wird hier nichts, und stillschweigend
    /// ein falsches Passwort zu senden waere schlechter als abzulehnen.
    pub async fn connect(url: &str) -> Result<Self, Error> {
        let adresse: ServerAddr = url.parse().map_err(Error::internal)?;
        let client = async_nats::connect_with_options(adresse.clone(), anmeldung(&adresse)?)
            .await
            .map_err(Error::internal)?;
        let (tx, _) = broadcast::channel(EVENT_BUFFER);
        Ok(Self {
            client,
            tx,
            gefolgt: Mutex::new(HashMap::new()),
        })
    }

    /// Wie viele Verbindungen gerade lesen. Fuer Metriken und Tests.
    #[must_use]
    pub fn listeners(&self) -> usize {
        self.tx.receiver_count()
    }

    /// Wie viele Abonnements dieser Knoten gerade haelt.
    ///
    /// Die Zahl, um die es bei der ganzen Uebung geht: sie waechst mit den
    /// *Gilden* eines Knotens, nicht mit seinen Clients.
    #[must_use]
    pub fn followed(&self) -> usize {
        self.lock().len()
    }

    /// Erhoeht den Zaehler, wenn das Muster schon abonniert ist.
    fn erhoehen(&self, muster: &str) -> bool {
        self.lock().get_mut(muster).is_some_and(|eintrag| {
            eintrag.zaehler += 1;
            true
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Eintrag>> {
        self.gefolgt.lock().expect("Abonnements vergiftet")
    }
}

#[async_trait]
impl EventBus for NatsBus {
    async fn publish(&self, subject: &str, dispatch: &v1::Dispatch) -> Result<(), Error> {
        // Ohne `flush`: das Hinausschreiben erledigt der Client in seinem
        // eigenen Task. Ein Flush je Nachricht waere eine Rundreise je
        // Nachricht, und zugesagt ist hier nichts weiter, als dass die
        // Lieferung auf dem Weg ist.
        self.client
            .publish(subject.to_owned(), dispatch.encode_to_vec().into())
            .await
            .map_err(Error::internal)
    }

    fn deliveries(&self) -> Receiver<Arc<Delivery>> {
        self.tx.subscribe()
    }

    async fn follow(&self, pattern: &str) -> Result<(), Error> {
        if self.erhoehen(pattern) {
            return Ok(());
        }

        let sub = self
            .client
            .subscribe(pattern.to_owned())
            .await
            .map_err(Error::internal)?;
        // Und hier wird gewartet, bis der Server das SUB wirklich
        // bearbeitet hat. Darauf baut die Reihenfolge im Gateway auf: erst
        // folgen, dann READY, damit zwischen dem Abbild des Clients und
        // dem Ereignisstrom keine Luecke liegt.
        self.umlauf().await?;

        let pumpe = tokio::spawn(pumpe(sub, self.tx.clone()));
        match self.lock().entry(pattern.to_owned()) {
            // Zwei Aufrufer haben dasselbe Muster gleichzeitig neu
            // abonniert. Einer genuegt; der andere Task endet, und mit
            // seinem `Subscriber` geht das zweite Abonnement zurueck.
            Entry::Occupied(mut vorhanden) => {
                vorhanden.get_mut().zaehler += 1;
                pumpe.abort();
            }
            Entry::Vacant(frei) => {
                frei.insert(Eintrag {
                    zaehler: 1,
                    pumpe: pumpe.abort_handle(),
                });
            }
        }
        Ok(())
    }

    fn unfollow(&self, pattern: &str) {
        let mut gefolgt = self.lock();
        let Entry::Occupied(mut eintrag) = gefolgt.entry(pattern.to_owned()) else {
            return;
        };
        eintrag.get_mut().zaehler -= 1;
        if eintrag.get().zaehler == 0 {
            // Der Task endet, laesst seinen `Subscriber` fallen, und
            // `async-nats` schickt das UNSUB.
            eintrag.remove().pumpe.abort();
        }
    }
}

impl NatsBus {
    /// Wartet, bis der Server alles bearbeitet hat, was auf dieser
    /// Verbindung vorher hinausging.
    ///
    /// `flush` genuegt dafuer **nicht**: es schreibt die Bytes in den
    /// Socket und wartet auf keine Antwort. Auf *derselben* Verbindung
    /// bearbeitet NATS die Kommandos aber in der Reihenfolge ihres
    /// Eintreffens — kommt also eine Nachricht zurueck, die nach dem `SUB`
    /// abgeschickt wurde, war das `SUB` vorher dran.
    ///
    /// Ueber zwei Verbindungen gilt diese Reihenfolge nicht, und genau da
    /// faellt der Unterschied auf: ohne diesen Umlauf kann ein
    /// Veroeffentlichen auf einem anderen Knoten den Server erreichen,
    /// bevor unser Abonnement steht — und ist dann weg. Gefunden hat das
    /// kein Durchlesen, sondern der Test ueber zwei Verbindungen, der zu
    /// zwei von fuenf Laeufen rot war.
    ///
    /// Das kostet einen Umlauf je *neuem* Subject eines Knotens, nicht je
    /// Client.
    async fn umlauf(&self) -> Result<(), Error> {
        let subject = self.client.new_inbox();
        let mut quittung = self
            .client
            .subscribe(subject.clone())
            .await
            .map_err(Error::internal)?;
        self.client
            .publish(subject, Bytes::new())
            .await
            .map_err(Error::internal)?;
        self.client.flush().await.map_err(Error::internal)?;
        tokio::time::timeout(UMLAUF_FRIST, quittung.next())
            .await
            .map_err(|_| Error::Internal("NATS antwortet nicht".to_owned()))?
            .ok_or_else(|| Error::Internal("NATS hat die Quittung nicht geliefert".to_owned()))?;
        Ok(())
    }
}

/// Traegt ein Abonnement in den Kanal des Knotens, bis es endet.
async fn pumpe(mut sub: Subscriber, tx: Sender<Arc<Delivery>>) {
    while let Some(nachricht) = sub.next().await {
        let subject = nachricht.subject;
        let Ok(dispatch) = v1::Dispatch::decode(nachricht.payload) else {
            // Ein unlesbares Ereignis ist nichts, was sich hier beheben
            // laesst: entweder schreibt jemand mit einem anderen Schema
            // auf dieselben Subjects, oder die Drahtform ist
            // auseinandergelaufen. Beides gehoert ins Log und nicht in
            // den Kanal.
            tracing::warn!(%subject, "Lieferung nicht lesbar");
            continue;
        };
        let Some(geliefert) = delivery(&subject, dispatch) else {
            tracing::debug!(%subject, "Subject gehoert zu keinem Empfaengerkreis");
            continue;
        };
        // 0 Empfaenger ist in Ordnung: ein Knoten, dessen letzter Socket
        // gerade ging, hoert seine Subjects noch einen Moment.
        let _ = tx.send(Arc::new(geliefert));
    }
}

/// Zieht die Anmeldedaten aus der Adresse.
///
/// Nutzer und Passwort, oder nur ein Nutzer — dann ist es nach
/// NATS-Gewohnheit ein Token (`nats://token@host:4222`). Ohne beides bleibt
/// es bei der Vorgabe, und das ist der Fall fuer einen Server ohne
/// Anmeldung.
fn anmeldung(adresse: &ServerAddr) -> Result<ConnectOptions, Error> {
    let nutzer = adresse.username();
    let passwort = adresse.password();
    if [nutzer, passwort]
        .into_iter()
        .flatten()
        .any(|teil| teil.contains('%'))
    {
        return Err(Error::Internal(
            "Anmeldedaten in der NATS-Adresse sind prozentkodiert; \
             hier wird nichts dekodiert"
                .to_owned(),
        ));
    }
    Ok(match (nutzer, passwort) {
        (Some(nutzer), Some(passwort)) => {
            ConnectOptions::with_user_and_password(nutzer.to_owned(), passwort.to_owned())
        }
        (Some(token), None) => ConnectOptions::with_token(token.to_owned()),
        _ => ConnectOptions::new(),
    })
}
