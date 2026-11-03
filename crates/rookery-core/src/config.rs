//! Konfiguration aus Umgebungsvariablen.
//!
//! Alle Schluessel tragen das Praefix `ROOKERY_`. Gelesen wird einmal beim
//! Start; es gibt absichtlich kein Nachladen zur Laufzeit, weil ein Dienst,
//! dessen Knoten-ID sich unter den Fuessen aendert, doppelte Snowflakes
//! erzeugt.

use std::collections::BTreeMap;
use std::fmt::Display;
use std::net::SocketAddr;
use std::str::FromStr;
use std::time::Duration;

/// Praefix aller Umgebungsvariablen dieses Projekts.
pub const ENV_PREFIX: &str = "ROOKERY_";

/// Obergrenze der Knoten-ID. Die Snowflake reserviert 10 Bit dafuer.
pub const MAX_NODE_ID: u16 = 1023;

/// Gelesene und gepruefte Konfiguration eines Dienstes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Knoten-ID fuer den Snowflake-Generator, 0 bis [`MAX_NODE_ID`].
    ///
    /// Zwei gleichzeitig laufende Prozesse mit derselben ID erzeugen in
    /// derselben Millisekunde dieselben IDs. Im Betrieb kommt der Wert aus
    /// der Orchestrierung (Nomad-Allocation-Index, StatefulSet-Ordinal oder
    /// ein Redis-Lease), nicht aus einer Datei.
    pub node_id: u16,
    /// Adresse, auf der die REST-API lauscht.
    pub api_bind: SocketAddr,
    /// Adresse, auf der das Gateway lauscht.
    pub gateway_bind: SocketAddr,
    /// Abstand, in dem der Client schlagen soll. Der Server teilt ihn in
    /// `HELLO` mit.
    pub heartbeat_interval: Duration,
    /// So lange haelt der Resume-Puffer Ereignisse einer getrennten Session
    /// vor. Danach bleibt nur ein neues `IDENTIFY`.
    pub resume_window: Duration,
    /// Lebensdauer einer Anmeldung ohne Benutzung.
    pub session_ttl: Duration,
    /// Filter fuer `tracing-subscriber`, Syntax wie `RUST_LOG`.
    pub log_filter: String,
    /// Eine Zeile JSON je Protokolleintrag statt der lesbaren Fassung.
    pub log_json: bool,
    /// Verbindung zu PostgreSQL, zum Beispiel
    /// `postgres://rookery:rookery@localhost:5432/rookery`.
    ///
    /// Fehlt der Wert, laeuft der Dienst mit dem Speicher im
    /// Arbeitsspeicher: brauchbar zum Ausprobieren, beim Neustart ist alles
    /// weg, und mehr als ein Prozess geht nicht.
    pub database_url: Option<String>,
    /// Verbindung zu Redis, zum Beispiel
    /// `redis://:geheim@cache.example.com:6379`.
    ///
    /// Fehlt der Wert, liegt der Resume-Puffer im Arbeitsspeicher. Dann
    /// gelingt ein Resume nur gegen denselben Prozess — mit zwei Knoten
    /// hinter einem Lastverteiler landet der zweite Versuch mit einiger
    /// Wahrscheinlichkeit beim anderen und bekommt `INVALID_SESSION`.
    pub redis_url: Option<String>,
    /// Verbindung zu NATS, zum Beispiel
    /// `nats://rookery:geheim@bus.example.com:4222`.
    ///
    /// Fehlt der Wert, bleibt die Ereignisverteilung im Prozess. Dann
    /// bekommt ein Gateway-Prozess ohne REST-API daneben kein einziges
    /// `DISPATCH` — er kann sich anmelden und Kanaele lesen, aber nichts
    /// von dem sehen, was gerade geschrieben wird. Mit dem Wert fallen die
    /// beiden Haelften auseinander, und zwar auf beliebig viele Maschinen.
    pub nats_url: Option<String>,
    /// So viele Rahmen haelt der Resume-Puffer je Sitzung vor.
    ///
    /// Die Zahl begrenzt, *wie viel* nachgeholt werden kann,
    /// [`Config::resume_window`] begrenzt, *wie lange*. Beides muss
    /// zusammenpassen: 1000 Rahmen in zwei Minuten sind ueber acht
    /// Ereignisse je Sekunde fuer eine einzelne Verbindung, und wer darueber
    /// liegt, laedt besser per REST nach als dass der Puffer waechst.
    pub resume_buffer: usize,
    /// Geheimnis, mit dem die Adressen privater Dateien signiert werden.
    ///
    /// Eine beliebige Bytefolge; die Mindestlaenge prueft
    /// `rookery_files::UrlSigner::new`, damit die Regel nur an einer Stelle
    /// steht. Erzeugen etwa mit `openssl rand -hex 32`.
    ///
    /// **Auf allen Knoten derselbe Wert.** Signiert ein Knoten eine
    /// Adresse, muss der naechste sie nachrechnen koennen — sonst bekommt
    /// ein Abruf 404 oder 200, je nachdem, wen der Lastverteiler erwischt.
    /// Darum steht hier auch kein Standardwert und wird keiner erzeugt: ein
    /// eingebautes Geheimnis ist keines, und ein je Prozess gewuerfeltes
    /// bricht genau die Regel „kein Zustand im Prozess, der auch zwischen
    /// Knoten gelten muss".
    ///
    /// `Option`, obwohl der Server ohne den Wert nicht startet: diese
    /// Struktur sagt, was in der Umgebung steht, und nicht, was ein
    /// bestimmter Dienst braucht. Ein Werkzeug, das nur Migrationen laufen
    /// laesst, braucht kein Geheimnis fuer Datei-Adressen. Wer es braucht,
    /// bricht selbst ab — `rookery-server` tut das beim Start und sagt
    /// dabei, welche Variable fehlt.
    pub file_url_secret: Option<String>,
    /// Obergrenze des Verbindungspools je Prozess.
    ///
    /// Die Zahl zaehlt pro Instanz, nicht pro Cluster: PostgreSQL vertraegt
    /// einige hundert Verbindungen, und zehn Instanzen mit je 50 sind schon
    /// darueber. Ab da gehoert ein Pooler wie PgBouncer davor.
    pub database_max_connections: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            node_id: 0,
            api_bind: SocketAddr::from(([0, 0, 0, 0], 8080)),
            gateway_bind: SocketAddr::from(([0, 0, 0, 0], 8081)),
            // 41 s folgt dem Discord-Gateway; der Client darf den Wert nicht
            // raten, sondern bekommt ihn in HELLO.
            heartbeat_interval: Duration::from_millis(41_000),
            resume_window: Duration::from_secs(120),
            session_ttl: Duration::from_secs(30 * 24 * 60 * 60),
            log_filter: "info".to_owned(),
            log_json: false,
            database_url: None,
            redis_url: None,
            nats_url: None,
            file_url_secret: None,
            resume_buffer: 1000,
            database_max_connections: 10,
        }
    }
}

/// Was beim Lesen der Konfiguration schiefgehen kann.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConfigError {
    /// Ein Wert liess sich nicht in den erwarteten Typ umwandeln.
    #[error("{ENV_PREFIX}{key}: {value:?} ist kein gueltiger Wert ({reason})")]
    Invalid {
        /// Schluessel ohne Praefix.
        key: String,
        /// Der gelesene Rohwert.
        value: String,
        /// Warum er nicht passt.
        reason: String,
    },
    /// Ein Wert hat den richtigen Typ, liegt aber ausserhalb des erlaubten
    /// Bereichs.
    #[error("{ENV_PREFIX}{key}: {value} liegt ausserhalb von {allowed}")]
    OutOfRange {
        /// Schluessel ohne Praefix.
        key: String,
        /// Der gelesene Wert.
        value: String,
        /// Beschreibung des erlaubten Bereichs.
        allowed: String,
    },
}

impl Config {
    /// Liest die Konfiguration aus der Prozessumgebung.
    ///
    /// # Fehler
    ///
    /// Gibt [`ConfigError`] zurueck, wenn ein gesetzter Wert nicht zum Typ
    /// passt oder ausserhalb des erlaubten Bereichs liegt. Nicht gesetzte
    /// Werte sind kein Fehler, sondern nehmen den Standard aus
    /// [`Config::default`].
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_vars(std::env::vars())
    }

    /// Wie [`Config::from_env`], aber aus einer beliebigen Quelle.
    ///
    /// Dass die Variablen uebergeben werden statt gelesen, ist der Grund,
    /// warum die Tests dieses Moduls parallel laufen koennen: ein Test, der
    /// `std::env::set_var` benutzt, beeinflusst alle anderen im selben
    /// Prozess.
    ///
    /// Schluessel ohne das Praefix `ROOKERY_` werden ignoriert.
    ///
    /// # Fehler
    ///
    /// Siehe [`Config::from_env`].
    pub fn from_vars<I, K, V>(vars: I) -> Result<Self, ConfigError>
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let env: BTreeMap<String, String> = vars
            .into_iter()
            .filter_map(|(k, v)| {
                k.as_ref()
                    .strip_prefix(ENV_PREFIX)
                    .map(|k| (k.to_owned(), v.as_ref().trim().to_owned()))
            })
            .filter(|(_, v)| !v.is_empty())
            .collect();

        let fallback = Self::default();
        let cfg = Self {
            node_id: parse(&env, "NODE_ID", fallback.node_id)?,
            api_bind: parse(&env, "API_BIND", fallback.api_bind)?,
            gateway_bind: parse(&env, "GATEWAY_BIND", fallback.gateway_bind)?,
            heartbeat_interval: Duration::from_millis(parse(
                &env,
                "HEARTBEAT_INTERVAL_MS",
                u64::try_from(fallback.heartbeat_interval.as_millis()).unwrap_or(u64::MAX),
            )?),
            resume_window: Duration::from_secs(parse(
                &env,
                "RESUME_WINDOW_S",
                fallback.resume_window.as_secs(),
            )?),
            session_ttl: Duration::from_secs(
                parse(
                    &env,
                    "SESSION_TTL_DAYS",
                    fallback.session_ttl.as_secs() / 86_400,
                )? * 86_400,
            ),
            log_filter: env.get("LOG").cloned().unwrap_or(fallback.log_filter),
            log_json: parse_bool(&env, "LOG_JSON", fallback.log_json)?,
            database_url: env.get("DATABASE_URL").cloned(),
            redis_url: env.get("REDIS_URL").cloned(),
            nats_url: env.get("NATS_URL").cloned(),
            file_url_secret: env.get("FILE_URL_SECRET").cloned(),
            resume_buffer: parse(&env, "RESUME_BUFFER", fallback.resume_buffer)?,
            database_max_connections: parse(
                &env,
                "DATABASE_MAX_CONNECTIONS",
                fallback.database_max_connections,
            )?,
        };
        cfg.validate()?;
        Ok(cfg)
    }

    /// Prueft die Wertebereiche, die der Typ allein nicht erzwingt.
    fn validate(&self) -> Result<(), ConfigError> {
        if self.node_id > MAX_NODE_ID {
            return Err(ConfigError::OutOfRange {
                key: "NODE_ID".to_owned(),
                value: self.node_id.to_string(),
                allowed: format!("0..={MAX_NODE_ID}"),
            });
        }
        let beat = self.heartbeat_interval;
        if beat < Duration::from_secs(1) || beat > Duration::from_secs(300) {
            return Err(ConfigError::OutOfRange {
                key: "HEARTBEAT_INTERVAL_MS".to_owned(),
                value: beat.as_millis().to_string(),
                allowed: "1000..=300000 ms".to_owned(),
            });
        }
        // Ein Resume-Fenster unter zwei Schlaegen ist sinnlos: der Client
        // merkt den Abbruch erst, wenn der Puffer schon abgelaufen ist.
        if self.resume_window < beat * 2 {
            return Err(ConfigError::OutOfRange {
                key: "RESUME_WINDOW_S".to_owned(),
                value: self.resume_window.as_secs().to_string(),
                allowed: format!(
                    "mindestens das Doppelte des Heartbeat-Intervalls ({} s)",
                    (beat * 2).as_secs()
                ),
            });
        }
        // Die Untergrenze ist nicht Zierde: ein Puffer der Laenge 0 wuerde
        // jedes Resume scheitern lassen, aber erst zur Laufzeit und ohne
        // dass jemand den Zusammenhang sieht. Die Obergrenze haelt den
        // Speicherverbrauch je Sitzung in Sicht — 10 000 Rahmen mal
        // tausende Sitzungen sind Gigabytes in Redis.
        if self.resume_buffer == 0 || self.resume_buffer > 10_000 {
            return Err(ConfigError::OutOfRange {
                key: "RESUME_BUFFER".to_owned(),
                value: self.resume_buffer.to_string(),
                allowed: "1..=10000".to_owned(),
            });
        }
        if self.database_max_connections == 0 || self.database_max_connections > 1000 {
            return Err(ConfigError::OutOfRange {
                key: "DATABASE_MAX_CONNECTIONS".to_owned(),
                value: self.database_max_connections.to_string(),
                allowed: "1..=1000".to_owned(),
            });
        }
        if self.session_ttl < Duration::from_secs(86_400) {
            return Err(ConfigError::OutOfRange {
                key: "SESSION_TTL_DAYS".to_owned(),
                value: (self.session_ttl.as_secs() / 86_400).to_string(),
                allowed: "mindestens 1 Tag".to_owned(),
            });
        }
        Ok(())
    }

    /// Ob der Dienst dauerhaft speichert.
    #[must_use]
    pub const fn is_persistent(&self) -> bool {
        self.database_url.is_some()
    }

    /// Ob die Knoten-ID noch der Standardwert ist.
    ///
    /// Die Dienste protokollieren darauf eine Warnung: im Betrieb mit mehr
    /// als einem Prozess ist der Standard genau die Fehlkonfiguration, die
    /// doppelte IDs erzeugt.
    #[must_use]
    pub fn node_id_is_default(&self) -> bool {
        self.node_id == Self::default().node_id
    }
}

/// Nimmt neben `true`/`false` die Schreibweisen, die in Compose-Dateien und
/// Shell-Skripten ueblich sind. Wer `ROOKERY_LOG_JSON=1` setzt, meint es.
fn parse_bool(
    env: &BTreeMap<String, String>,
    key: &str,
    fallback: bool,
) -> Result<bool, ConfigError> {
    let Some(raw) = env.get(key) else {
        return Ok(fallback);
    };
    match raw.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => Err(ConfigError::Invalid {
            key: key.to_owned(),
            value: raw.clone(),
            reason: "erwartet true/false, 1/0, yes/no oder on/off".to_owned(),
        }),
    }
}

fn parse<T>(env: &BTreeMap<String, String>, key: &str, fallback: T) -> Result<T, ConfigError>
where
    T: FromStr,
    T::Err: Display,
{
    match env.get(key) {
        None => Ok(fallback),
        Some(raw) => raw.parse().map_err(|e: T::Err| ConfigError::Invalid {
            key: key.to_owned(),
            value: raw.clone(),
            reason: e.to_string(),
        }),
    }
}
