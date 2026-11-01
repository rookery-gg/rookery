//! Einrichtung von `tracing`.

use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;
use tracing_subscriber::EnvFilter;

/// Richtet die Protokollausgabe fuer den Prozess ein.
///
/// `filter` hat die Syntax von `RUST_LOG`; ein unverstaendlicher Filter wird
/// nicht zum Startfehler, sondern fuehrt auf `info` zurueck — ein Tippfehler
/// in einer Umgebungsvariablen soll keinen Dienst am Hochfahren hindern.
///
/// `json` schaltet auf eine Zeile JSON je Ereignis um, wie Log-Sammler sie
/// erwarten. Ein zweiter Aufruf in demselben Prozess tut nichts, weil der
/// globale Subscriber schon steht; das ist in Tests der Normalfall.
pub fn init(filter: &str, json: bool) {
    let env_filter = EnvFilter::try_new(filter).unwrap_or_else(|_| EnvFilter::new("info"));
    let registry = tracing_subscriber::registry().with(env_filter);
    if json {
        let _ = registry
            .with(tracing_subscriber::fmt::layer().json().flatten_event(true))
            .try_init();
    } else {
        let _ = registry
            .with(tracing_subscriber::fmt::layer().with_target(true))
            .try_init();
    }
}
