//! Ereignisverteilung zwischen Rookery-Knoten.
//!
//! Der Schreibpfad legt ein Ereignis auf den Bus, die offenen WebSockets
//! lesen es ab. Bis hierher war das ein `broadcast` im Arbeitsspeicher und
//! reichte genau so weit wie ein Prozess: der Zustand lag in PostgreSQL,
//! zwei Prozesse sahen dieselben Nutzer und Nachrichten, aber voneinander
//! kein einziges Ereignis. Darum mussten REST-API und Gateway zusammen
//! starten. Mit [`NatsBus`] nicht mehr.
//!
//! # Worum es wirklich geht
//!
//! Nicht um die Zustellung selbst, sondern um **ein Abonnement je Subject
//! je Knoten**. Ein Gateway-Knoten folgt `guild.<id>.>` einmal, egal wie
//! viele seiner Clients in dieser Gilde sind, und verteilt lokal weiter.
//! Bei 50.000 Clients auf einem Knoten und einer grossen Gilde ist das der
//! Unterschied zwischen einer und 50.000 Zustellungen. Die Zahl der
//! Abonnements waechst mit den *Gilden* eines Knotens, nicht mit seinen
//! Clients — [`NatsBus::followed`] ist genau diese Zahl.
//!
//! Zwei Entscheidungen tragen das:
//!
//! - **Das Subject traegt den Empfaengerkreis.** Wer ein Ereignis angeht,
//!   steht im Subject und nicht in der Nutzlast — siehe [`subject`]. Das
//!   Abonnement entscheidet damit grob, wer es ueberhaupt bekommt; der
//!   Filter in der Verbindung entscheidet fein, welcher Socket.
//! - **Auf dem Bus liegt Drahtform.** Eine [`Delivery`] traegt
//!   `rookery.v1.Dispatch`, nicht das Ereignis des Chat-Dienstes: in
//!   Drahtform gebracht wird einmal, beim Veroeffentlichen, und jede
//!   Sitzung setzt nur ihre Sequenznummer davor. Die Nummer ist je Sitzung
//!   eine andere und gehoert darum nicht auf den Bus.
//!
//! # Zwei Fassungen, eine Entscheidung
//!
//! [`LocalBus`] bleibt fuer einen Prozess und fuer Tests. Er fuehrt seine
//! Abonnements wirklich und vergleicht die Subjects wirklich, obwohl in
//! einem Prozess niemand etwas eingrenzen muesste — sonst wuerde jeder Test
//! gegen ihn auch dann gruen, wenn ein Knoten seine Gilden nirgends
//! anmeldet, und rot erst gegen NATS, wo keiner hinsieht.
//!
//! # Was noch fehlt und wovon es abhaengt
//!
//! - **Uebergabe zwischen Knoten.** Ein Neustart beendet weiterhin jede
//!   Sitzung. Die Ereignisse kommen jetzt herum, aber ein herunterfahrender
//!   Knoten muesste seine Clients mit `RECONNECT` (Opcode 7) woanders
//!   anklopfen lassen, statt sie neu identifizieren zu lassen.
//! - **`SUBSCRIBE` und Presence.** Die Subjects sind dafuer schon fein
//!   genug geschnitten (`guild.<id>.channel.<id>`); es fehlt die
//!   Eingrenzung auf Kanaele mit offener Mitgliederliste und das Sammeln
//!   der Presence-Deltas ueber 500 ms. Presence ist der teuerste
//!   Ereignistyp, und beides sind seine Gegenmittel.
//! - **Voice-States.** `voice.<channel_id>` steht in der
//!   Protokollbeschreibung; die Ereignisse dazu gibt es noch nicht.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod bus;
mod delivery;
mod local;
mod nats;
pub mod subject;

pub use bus::{EventBus, Interest, Publisher, EVENT_BUFFER};
pub use delivery::{dispatch, Delivery};
pub use local::LocalBus;
pub use nats::NatsBus;
