//! Der Resume-Puffer in Redis.
//!
//! Drei Schluessel je Sitzung, alle mit derselben Lebensdauer:
//!
//! - `sess:{<id>}:buf` — ein sortierter Satz, Rang nach Sequenznummer. Das
//!   Element traegt die Nummer in den ersten acht Bytes und danach den
//!   Rahmen in Drahtform. Der Vorsatz hat zwei Aufgaben: er macht das
//!   Element eindeutig (ein sortierter Satz haelt Dubletten nicht zweimal,
//!   und zwei Rahmen mit gleichem Inhalt sind moeglich) und er traegt die
//!   Nummer exakt, waehrend der Rang eine Gleitkommazahl ist.
//! - `sess:{<id>}:user` — wem die Sitzung gehoert. Dieser Schluessel
//!   entscheidet, ob sie lebt.
//! - `sess:{<id>}:gen` — das Schreibrecht, eine Zahl, die bei jeder
//!   Uebernahme hochzaehlt.
//!
//! Die geschweiften Klammern um die Kennung sind kein Schmuck. Redis
//! bildet nur den Teil zwischen ihnen auf einen Slot ab; ohne sie laegen
//! die drei Schluessel in einem Cluster auf verschiedenen Knoten, und ein
//! Skript darf nur Schluessel eines Slots anfassen. Heute laeuft hier eine
//! einzelne Instanz, auf der das keinen Unterschied macht —
//! nachtraeglich umzubenennen ist aber teuer, und jetzt kostet es nichts.
//!
//! Vergleichen und Schreiben steht in Lua und nicht in einer Pipeline:
//! zwischen "gilt meine Marke noch" und "also lege ich ab" darf nichts
//! passieren. Genau in diese Luecke faellt sonst die Uebernahme durch
//! einen anderen Knoten, und dann schreiben zwei in denselben Puffer.

use std::sync::LazyLock;

use async_trait::async_trait;
use redis::aio::ConnectionManager;
use redis::Script;
use rookery_core::Error;
use rookery_gateway::resume::{gap, Appended, Buffered, Claim, Lease, Replay, ResumeBuffer};
use rookery_id::Snowflake;

/// Legt eine Sitzung an und gibt die erste Marke.
///
/// Ein alter Puffer derselben Kennung faellt weg: eine neue Sitzung erbt
/// nichts. Vorkommen kann das nicht, weil Sitzungskennungen Snowflakes
/// sind — aber darauf soll die Richtigkeit nicht beruhen.
static OEFFNEN: LazyLock<Script> = LazyLock::new(|| {
    Script::new(
        r"
        redis.call('DEL', KEYS[1])
        redis.call('SET', KEYS[2], ARGV[1], 'EX', ARGV[2])
        redis.call('SET', KEYS[3], 1, 'EX', ARGV[2])
        return 1
        ",
    )
});

/// Uebernimmt das Schreibrecht, wenn die Sitzung lebt und dem Aufrufer
/// gehoert. Der Puffer bleibt stehen — daraus wird nachgespielt.
///
/// `-1` heisst unbekannt, `0` fremd, alles darueber ist die neue Marke.
static UEBERNEHMEN: LazyLock<Script> = LazyLock::new(|| {
    Script::new(
        r"
        local besitzer = redis.call('GET', KEYS[2])
        if not besitzer then return -1 end
        if besitzer ~= ARGV[1] then return 0 end
        local marke = redis.call('INCR', KEYS[3])
        redis.call('EXPIRE', KEYS[1], ARGV[2])
        redis.call('EXPIRE', KEYS[2], ARGV[2])
        redis.call('EXPIRE', KEYS[3], ARGV[2])
        return marke
        ",
    )
});

/// Legt einen Rahmen ab, wenn die Marke noch gilt.
///
/// `-1` heisst: Sitzung weg. `0`: abgeloest. `1`: abgelegt.
static ABLEGEN: LazyLock<Script> = LazyLock::new(|| {
    Script::new(
        r"
        local marke = redis.call('GET', KEYS[3])
        if not marke then return -1 end
        if marke ~= ARGV[1] then return 0 end
        local laenge = tonumber(ARGV[4])
        redis.call('ZADD', KEYS[1], ARGV[2], ARGV[3])
        redis.call('ZREMRANGEBYRANK', KEYS[1], 0, -laenge - 1)
        redis.call('EXPIRE', KEYS[1], ARGV[5])
        redis.call('EXPIRE', KEYS[2], ARGV[5])
        redis.call('EXPIRE', KEYS[3], ARGV[5])
        return 1
        ",
    )
});

/// Frischt die Lebensdauer auf, ohne abzulegen. Antworten wie [`ABLEGEN`].
static BERUEHREN: LazyLock<Script> = LazyLock::new(|| {
    Script::new(
        r"
        local marke = redis.call('GET', KEYS[3])
        if not marke then return -1 end
        if marke ~= ARGV[1] then return 0 end
        redis.call('EXPIRE', KEYS[1], ARGV[2])
        redis.call('EXPIRE', KEYS[2], ARGV[2])
        redis.call('EXPIRE', KEYS[3], ARGV[2])
        return 1
        ",
    )
});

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

/// Die drei Schluessel einer Sitzung, in der Reihenfolge der Skripte.
fn schluessel(session: Snowflake) -> [String; 3] {
    let id = session.raw();
    [
        format!("sess:{{{id}}}:buf"),
        format!("sess:{{{id}}}:user"),
        format!("sess:{{{id}}}:gen"),
    ]
}

/// Uebersetzt die Antwort von [`ABLEGEN`] und [`BERUEHREN`].
const fn ausgang(antwort: i64) -> Appended {
    match antwort {
        1 => Appended::Stored,
        0 => Appended::Superseded,
        _ => Appended::Gone,
    }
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

    /// Ruft ein Skript mit den drei Schluesseln einer Sitzung auf.
    async fn skript(
        &self,
        script: &Script,
        session: Snowflake,
        args: &[&str],
    ) -> Result<i64, Error> {
        let keys = schluessel(session);
        let mut aufruf = script.prepare_invoke();
        for k in &keys {
            aufruf.key(k);
        }
        for a in args {
            aufruf.arg(*a);
        }
        let mut con = self.verbindung.clone();
        aufruf.invoke_async(&mut con).await.map_err(Error::internal)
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
    async fn open(&self, session: Snowflake, user: Snowflake) -> Result<Lease, Error> {
        let marke = self
            .skript(
                &OEFFNEN,
                session,
                &[&user.raw().to_string(), &self.ttl.to_string()],
            )
            .await?;
        Ok(u64::try_from(marke).unwrap_or(1))
    }

    async fn claim(&self, session: Snowflake, user: Snowflake) -> Result<Claim, Error> {
        let antwort = self
            .skript(
                &UEBERNEHMEN,
                session,
                &[&user.raw().to_string(), &self.ttl.to_string()],
            )
            .await?;
        Ok(match antwort {
            0 => Claim::Foreign,
            m if m > 0 => Claim::Granted(u64::try_from(m).unwrap_or(u64::MAX)),
            _ => Claim::Unknown,
        })
    }

    async fn append(
        &self,
        session: Snowflake,
        lease: Lease,
        seq: u64,
        frame: &[u8],
    ) -> Result<Appended, Error> {
        let mut element = Vec::with_capacity(8 + frame.len());
        element.extend_from_slice(&seq.to_be_bytes());
        element.extend_from_slice(frame);

        // Das Element ist binaer und geht darum nicht durch `skript`, das
        // mit Zeichenketten arbeitet.
        let keys = schluessel(session);
        let mut con = self.verbindung.clone();
        let antwort: i64 = ABLEGEN
            .prepare_invoke()
            .key(&keys[0])
            .key(&keys[1])
            .key(&keys[2])
            .arg(lease.to_string())
            // Als Zeichenkette, nicht als Gleitkommazahl: Redis liest den
            // Rang selbst ein, und damit faellt die Umrechnung hier weg.
            .arg(seq.to_string())
            .arg(element)
            .arg(self.laenge)
            .arg(self.ttl)
            .invoke_async(&mut con)
            .await
            .map_err(Error::internal)?;
        Ok(ausgang(antwort))
    }

    async fn touch(&self, session: Snowflake, lease: Lease) -> Result<Appended, Error> {
        let antwort = self
            .skript(
                &BERUEHREN,
                session,
                &[&lease.to_string(), &self.ttl.to_string()],
            )
            .await?;
        Ok(ausgang(antwort))
    }

    async fn replay(&self, session: Snowflake, after: u64) -> Result<Replay, Error> {
        let keys = schluessel(session);
        let mut con = self.verbindung.clone();

        // Drei Fragen in einem Umlauf: lebt die Sitzung, was ist das
        // Aelteste, und was fehlt. Nur das Fehlende wird uebertragen —
        // alles zu holen, um neun Rahmen zu brauchen, waere Verschwendung
        // bei tausend gehaltenen.
        //
        // `atomic`, damit zwischen den drei Fragen kein Wegwerfen liegt:
        // sonst koennte die Sitzung noch leben und der Puffer schon weg
        // sein, und das sahe aus wie "nichts verpasst".
        let (besitzer, aeltestes, fehlend): (Option<String>, Vec<Vec<u8>>, Vec<Vec<u8>>) =
            redis::pipe()
                .atomic()
                .cmd("GET")
                .arg(&keys[1])
                .cmd("ZRANGE")
                .arg(&keys[0])
                .arg(0)
                .arg(0)
                .cmd("ZRANGEBYSCORE")
                .arg(&keys[0])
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

    async fn discard(&self, session: Snowflake) -> Result<(), Error> {
        let keys = schluessel(session);
        let mut con = self.verbindung.clone();
        redis::cmd("DEL")
            .arg(&keys[0])
            .arg(&keys[1])
            .arg(&keys[2])
            .exec_async(&mut con)
            .await
            .map_err(Error::internal)
    }
}
