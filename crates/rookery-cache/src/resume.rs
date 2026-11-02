//! Der Resume-Puffer in Redis.
//!
//! Zwei Schluessel je Sitzung, beide mit derselben Lebensdauer:
//!
//! - `sess:<id>:buf` — ein sortierter Satz, Rang nach Sequenznummer. Das
//!   Element traegt die Nummer in den ersten acht Bytes und danach den
//!   Rahmen in Drahtform. Der Vorsatz hat zwei Aufgaben: er macht das
//!   Element eindeutig (ein sortierter Satz haelt Dubletten nicht zweimal,
//!   und zwei Rahmen mit gleichem Inhalt sind moeglich) und er traegt die
//!   Nummer exakt, waehrend der Rang eine Gleitkommazahl ist.
//! - `sess:<id>:user` — wem die Sitzung gehoert.
//!
//! Der zweite Schluessel entscheidet, ob eine Sitzung lebt. Ein Puffer
//! ohne ihn ist unbrauchbar und laeuft von selbst ab.

use async_trait::async_trait;
use redis::aio::ConnectionManager;
use rookery_core::Error;
use rookery_gateway::resume::{gap, Buffered, Replay, ResumeBuffer};
use rookery_id::Snowflake;

/// Resume-Puffer auf einem Redis.
pub struct RedisResumeBuffer {
    /// Haelt die Verbindung und baut sie bei Abbruch neu auf. Jeder Befehl
    /// braucht `&mut`, deshalb wird hier geklont — so ist die Kiste
    /// gedacht, der Klon teilt die Verbindung.
    verbindung: ConnectionManager,
    /// Lebensdauer einer Sitzung in Sekunden.
    ttl: i64,
    /// Zahl der Rahmen, die je Sitzung erhalten bleiben.
    laenge: i64,
}

impl RedisResumeBuffer {
    /// Verbindet sich und prueft die Verbindung mit einem `PING`.
    ///
    /// Die Pruefung ist Absicht: ein Gateway, das erst beim ersten
    /// `READY` merkt, dass sein Redis nicht erreichbar ist, hat den
    /// Fehler zur Laufzeit statt beim Start.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`], wenn die Adresse unbrauchbar oder der Server
    /// nicht erreichbar ist.
    pub async fn connect(
        url: &str,
        ttl: std::time::Duration,
        laenge: usize,
    ) -> Result<Self, Error> {
        let client = redis::Client::open(url).map_err(Error::internal)?;
        let mut verbindung = ConnectionManager::new(client)
            .await
            .map_err(Error::internal)?;
        redis::cmd("PING")
            .exec_async(&mut verbindung)
            .await
            .map_err(Error::internal)?;
        Ok(Self {
            verbindung,
            ttl: i64::try_from(ttl.as_secs()).unwrap_or(i64::MAX),
            laenge: i64::try_from(laenge.max(1)).unwrap_or(i64::MAX),
        })
    }

    fn puffer(session: Snowflake) -> String {
        format!("sess:{}:buf", session.raw())
    }

    fn besitz(session: Snowflake) -> String {
        format!("sess:{}:user", session.raw())
    }
}

/// Liest die Sequenznummer aus dem Vorsatz eines Elements.
fn nummer(element: &[u8]) -> Result<u64, Error> {
    element
        .get(..8)
        .and_then(|v| <[u8; 8]>::try_from(v).ok())
        .map(u64::from_be_bytes)
        .ok_or_else(|| Error::Internal("Pufferelement ohne Sequenzvorsatz".into()))
}

/// Trennt Vorsatz und Rahmen.
fn zerlegen(element: Vec<u8>) -> Result<Buffered, Error> {
    let seq = nummer(&element)?;
    Ok((seq, element[8..].to_vec()))
}

#[async_trait]
impl ResumeBuffer for RedisResumeBuffer {
    async fn open(&self, session: Snowflake, user: Snowflake) -> Result<(), Error> {
        let mut con = self.verbindung.clone();
        redis::pipe()
            .atomic()
            // Sitzungskennungen sind Snowflakes und werden nicht wieder
            // vergeben. Das DEL ist trotzdem da: eine neue Sitzung soll
            // unter keinen Umstaenden fremde Rahmen erben.
            .cmd("DEL")
            .arg(Self::puffer(session))
            .cmd("SET")
            .arg(Self::besitz(session))
            .arg(user.raw())
            .arg("EX")
            .arg(self.ttl)
            .exec_async(&mut con)
            .await
            .map_err(Error::internal)
    }

    async fn append(&self, session: Snowflake, seq: u64, frame: &[u8]) -> Result<(), Error> {
        let mut element = Vec::with_capacity(8 + frame.len());
        element.extend_from_slice(&seq.to_be_bytes());
        element.extend_from_slice(frame);

        let puffer = Self::puffer(session);
        let mut con = self.verbindung.clone();
        redis::pipe()
            .atomic()
            .cmd("ZADD")
            .arg(&puffer)
            // Der Rang ist eine Gleitkommazahl; exakt bleibt das bis 2^53.
            // Die Sequenznummer einer Sitzung zaehlt gesendete Rahmen und
            // kommt dort nie hin. Verlassen tun wir uns darauf ohnehin
            // nicht: die Nummer steht exakt im Vorsatz, der Rang ordnet
            // nur.
            .arg(seq as f64)
            .arg(element)
            // Vom Rang 0 bis einschliesslich -laenge-1 ist alles ausser
            // den jungsten `laenge` Elementen. Negative Raenge zaehlen
            // vom Ende, -1 ist das jungste.
            .cmd("ZREMRANGEBYRANK")
            .arg(&puffer)
            .arg(0)
            .arg(-self.laenge - 1)
            .cmd("EXPIRE")
            .arg(&puffer)
            .arg(self.ttl)
            // Der Besitzschluessel wird mitgefrischt, solange er da ist.
            // Ist er abgelaufen, laeuft auch der Puffer von selbst ab —
            // ohne Besitzer ist er nicht fortsetzbar.
            .cmd("EXPIRE")
            .arg(Self::besitz(session))
            .arg(self.ttl)
            .exec_async(&mut con)
            .await
            .map_err(Error::internal)
    }

    async fn owner(&self, session: Snowflake) -> Result<Option<Snowflake>, Error> {
        let mut con = self.verbindung.clone();
        let roh: Option<String> = redis::cmd("GET")
            .arg(Self::besitz(session))
            .query_async(&mut con)
            .await
            .map_err(Error::internal)?;
        roh.map(|v| {
            v.parse::<u64>()
                .map(Snowflake::from_raw)
                .map_err(Error::internal)
        })
        .transpose()
    }

    async fn replay(&self, session: Snowflake, after: u64) -> Result<Replay, Error> {
        let puffer = Self::puffer(session);
        let mut con = self.verbindung.clone();

        // Drei Fragen in einem Umlauf: lebt die Sitzung, was ist das
        // Aelteste, und was fehlt. Nur das Fehlende wird uebertragen —
        // alles zu holen, um neun Rahmen zu brauchen, waere Verschwendung
        // bei tausend gehaltenen.
        let (besitzer, aeltestes, fehlend): (Option<String>, Vec<Vec<u8>>, Vec<Vec<u8>>) =
            redis::pipe()
                .cmd("GET")
                .arg(Self::besitz(session))
                .cmd("ZRANGE")
                .arg(&puffer)
                .arg(0)
                .arg(0)
                .cmd("ZRANGEBYSCORE")
                .arg(&puffer)
                // Die runde Klammer heisst: diese Nummer nicht
                // mitnehmen. Der Client hat sie ja schon.
                .arg(format!("({after}"))
                .arg("+inf")
                .query_async(&mut con)
                .await
                .map_err(Error::internal)?;

        if besitzer.is_none() {
            return Ok(Replay::Impossible);
        }
        let erstes = aeltestes
            .first()
            .map(|e| nummer(e.as_slice()))
            .transpose()?;
        if gap(erstes, after) {
            return Ok(Replay::Impossible);
        }
        let rahmen = fehlend
            .into_iter()
            .map(zerlegen)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Replay::Frames(rahmen))
    }
}
