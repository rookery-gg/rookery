//! Der Ringpuffer, aus dem ein `RESUME` nachspielt.
//!
//! Drei Dinge gehoeren zu einer fortsetzbaren Sitzung: die Rahmen, die
//! schon gesendet wurden, wem sie gehoert, und wer gerade schreiben darf.
//! Der Entwurf in `rookery-docs` nannte nur das Erste.
//!
//! **Der Besitzer** steht hier, weil eine Sitzungskennung kein Geheimnis
//! ist: sie steht in `READY` und wandert durch Logs. Ohne ihn koennte
//! jeder mit einem gueltigen Token eine fremde Sitzung fortsetzen und
//! deren Ereignisse mitlesen.
//!
//! **Das Schreibrecht** ([`Lease`]) braucht es, weil eine Sitzung den
//! Socket ueberlebt. Waehrend ein Knoten noch nachklingt, kann der Client
//! auf einem anderen fortsetzen — dann schreiben zwei in denselben
//! Puffer, jeder mit seiner eigenen Zaehlung, und die Sequenzen laufen
//! auseinander. Ein `RESUME` uebernimmt darum das Recht, und der alte
//! Schreiber erfaehrt das an seinem naechsten [`ResumeBuffer::append`] —
//! *vor* dem Senden, damit kein falsch numerierter Rahmen hinausgeht.
//!
//! Was der Puffer ausdruecklich *nicht* ist: ein Nachlademechanismus. Er
//! ueberbrueckt Sekunden — Netzwechsel, Mobilfunk-Handover. Alles darueber
//! laeuft ueber die REST-API. Ein Puffer, der mehr verspricht, wird zur
//! Quelle stiller Datenluecken.
//!
//! Und darum gilt durchgehend: wo eine Sitzung fuer tot erklaert wird,
//! muss sie auch weg sein ([`ResumeBuffer::discard`]). Ein Puffer, der
//! einen `INVALID_SESSION` ueberlebt, laesst ein Fortsetzen gelingen, dem
//! Inhalt fehlt — bei lueckenlosen Sequenznummern, also unsichtbar.

use std::collections::{HashMap, VecDeque};
use std::sync::RwLock;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use rookery_core::Error;
use rookery_id::Snowflake;

/// Ein abgelegter Rahmen: seine Sequenznummer und seine Drahtform.
pub type Buffered = (u64, Vec<u8>);

/// Das Schreibrecht an einer Sitzung.
///
/// Zaehlt bei jeder Uebernahme hoch. Wer eine kleinere Marke haelt, ist
/// abgeloest.
pub type Lease = u64;

/// Das Ergebnis eines Fortsetzungsversuchs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Replay {
    /// Nicht fortsetzbar. Entweder ist der Puffer abgelaufen, oder
    /// zwischen dem Stand des Clients und dem aeltesten noch erhaltenen
    /// Rahmen fehlt etwas.
    ///
    /// Beides endet in `INVALID_SESSION`. Ein `READY`, das eine Luecke
    /// verschweigt, waere schlimmer als ein ehrliches Neuanmelden: der
    /// Client glaubt dann, auf dem Stand zu sein.
    Impossible,
    /// Diese Rahmen fehlen dem Client, in aufsteigender Reihenfolge.
    /// Leer heisst: er hat nichts verpasst.
    Frames(Vec<Buffered>),
}

/// Was ein Versuch ergibt, das Schreibrecht zu uebernehmen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Claim {
    /// Diese Sitzung gibt es nicht oder nicht mehr.
    Unknown,
    /// Sie gehoert einem anderen Nutzer.
    ///
    /// Nach aussen nicht von [`Claim::Unknown`] zu unterscheiden — sonst
    /// waere die Antwort ein Orakel darueber, welche Kennungen es gibt.
    /// Der Unterschied ist fuer das Protokoll da, nicht fuer den Client:
    /// ein Fortsetzungsversuch auf eine fremde Sitzung ist ein Vorfall.
    Foreign,
    /// Uebernommen, mit dieser Marke.
    Granted(Lease),
}

/// Was ein Ablegen ergibt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Appended {
    /// Abgelegt.
    Stored,
    /// Ein anderer hat das Schreibrecht uebernommen.
    ///
    /// Heisst fuer eine lebende Verbindung: diese Sitzung gehoert jetzt
    /// einem anderen Socket, also schliessen und den Rahmen nicht senden.
    /// Fuer einen Nachklang: aufhoeren, aber nichts wegwerfen — die
    /// Sitzung lebt woanders weiter.
    Superseded,
    /// Die Sitzung ist abgelaufen oder verworfen.
    ///
    /// Kein Grund, einen lebenden Socket zu schliessen: der Client
    /// bekommt seine Ereignisse weiter, nur fortsetzen kann er nicht mehr.
    Gone,
}

/// Ablage der gesendeten Rahmen einer Gateway-Sitzung.
#[async_trait]
pub trait ResumeBuffer: Send + Sync + 'static {
    /// Legt eine neue Sitzung an und gibt das erste Schreibrecht.
    ///
    /// Wird nach `READY` aufgerufen. Ein etwaiger Puffer unter derselben
    /// Kennung wird dabei verworfen: eine neue Sitzung erbt nichts.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`], wenn die Ablage nicht erreichbar ist.
    async fn open(&self, session: Snowflake, user: Snowflake) -> Result<Lease, Error>;

    /// Uebernimmt das Schreibrecht an einer bestehenden Sitzung.
    ///
    /// Pruefen und Uebernehmen in einem Schritt, damit zwischen beidem
    /// nichts passieren kann. Der Puffer bleibt erhalten — anders als bei
    /// [`ResumeBuffer::open`], denn genau daraus wird nachgespielt.
    ///
    /// # Fehler
    ///
    /// Siehe [`ResumeBuffer::open`].
    async fn claim(&self, session: Snowflake, user: Snowflake) -> Result<Claim, Error>;

    /// Legt einen gesendeten Rahmen ab und frischt die Lebensdauer auf.
    ///
    /// # Fehler
    ///
    /// Siehe [`ResumeBuffer::open`].
    async fn append(
        &self,
        session: Snowflake,
        lease: Lease,
        seq: u64,
        frame: &[u8],
    ) -> Result<Appended, Error>;

    /// Frischt die Lebensdauer auf, ohne etwas abzulegen.
    ///
    /// Gedacht fuer den Herzschlag. Ohne das waere die Lebensdauer an das
    /// letzte *Ereignis* gebunden, nicht an das letzte Lebenszeichen: eine
    /// untaetige Verbindung verlore ihre Fortsetzbarkeit nach einem
    /// Resume-Fenster, obwohl sie offen ist — und untaetig sind die
    /// meisten. Das Fenster soll ab dem Tod des Sockets zaehlen, nicht ab
    /// dem letzten `DISPATCH`.
    ///
    /// # Fehler
    ///
    /// Siehe [`ResumeBuffer::open`].
    async fn touch(&self, session: Snowflake, lease: Lease) -> Result<Appended, Error>;

    /// Was dem Client nach Sequenznummer `after` fehlt.
    ///
    /// # Fehler
    ///
    /// Siehe [`ResumeBuffer::open`].
    async fn replay(&self, session: Snowflake, after: u64) -> Result<Replay, Error>;

    /// Wirft eine Sitzung weg.
    ///
    /// Aufzurufen, wo sie fuer tot erklaert wird — also ueberall, wo ein
    /// `INVALID_SESSION` hinausgeht, und am Ende des Nachklangs. Sonst
    /// ueberlebt der Puffer den Schreiber, und ein spaeteres Fortsetzen
    /// gelingt mit fehlendem Inhalt bei lueckenlosen Nummern.
    ///
    /// # Fehler
    ///
    /// Siehe [`ResumeBuffer::open`].
    async fn discard(&self, session: Snowflake) -> Result<(), Error>;
}

/// Eine Sitzung im Arbeitsspeicher.
struct Eintrag {
    user: Snowflake,
    /// Wer schreiben darf. Jede Uebernahme zaehlt hoch.
    marke: Lease,
    rahmen: VecDeque<Buffered>,
    /// Wann dieser Eintrag ungueltig wird. Jedes Ablegen schiebt ihn vor,
    /// so wie ein `EXPIRE` in Redis.
    ablauf: Instant,
}

/// Ringpuffer im Arbeitsspeicher.
///
/// Reicht genau so weit wie ein Prozess und ueberlebt keinen Neustart.
/// Fuer die Entwicklung und fuer Tests ist das richtig; sobald ein
/// zweiter Gateway-Knoten dazukommt, muss der Puffer geteilt sein, sonst
/// kann ein Resume nur noch auf demselben Knoten gelingen.
pub struct MemoryResumeBuffer {
    sitzungen: RwLock<HashMap<Snowflake, Eintrag>>,
    ttl: Duration,
    laenge: usize,
}

impl MemoryResumeBuffer {
    /// Baut den Puffer.
    ///
    /// `ttl` ist die Lebensdauer einer Sitzung ohne neue Rahmen, `laenge`
    /// die Zahl der Rahmen, die je Sitzung erhalten bleiben.
    #[must_use]
    pub fn new(ttl: Duration, laenge: usize) -> Self {
        Self {
            sitzungen: RwLock::new(HashMap::new()),
            ttl,
            laenge: laenge.max(1),
        }
    }

    /// Wie viele Sitzungen gerade gehalten werden.
    ///
    /// Fuer Tests und Metriken; abgelaufene werden dabei verworfen.
    #[must_use]
    pub fn len(&self) -> usize {
        let jetzt = Instant::now();
        let mut s = self.sitzungen.write().unwrap_or_else(|e| e.into_inner());
        s.retain(|_, e| e.ablauf > jetzt);
        s.len()
    }

    /// Ob gerade keine Sitzung gehalten wird.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Laesst eine Sitzung sofort ablaufen.
    ///
    /// Nur fuer Tests: ohne das muesste ein Test die TTL abwarten.
    pub fn verfallen_lassen(&self, session: Snowflake) {
        let mut s = self.sitzungen.write().unwrap_or_else(|e| e.into_inner());
        s.remove(&session);
    }
}

#[async_trait]
impl ResumeBuffer for MemoryResumeBuffer {
    async fn open(&self, session: Snowflake, user: Snowflake) -> Result<Lease, Error> {
        let mut s = self.sitzungen.write().unwrap_or_else(|e| e.into_inner());
        s.insert(
            session,
            Eintrag {
                user,
                marke: 1,
                rahmen: VecDeque::new(),
                ablauf: Instant::now() + self.ttl,
            },
        );
        Ok(1)
    }

    async fn claim(&self, session: Snowflake, user: Snowflake) -> Result<Claim, Error> {
        let mut s = self.sitzungen.write().unwrap_or_else(|e| e.into_inner());
        let Some(e) = s.get_mut(&session).filter(|e| e.ablauf > Instant::now()) else {
            return Ok(Claim::Unknown);
        };
        if e.user != user {
            return Ok(Claim::Foreign);
        }
        e.marke += 1;
        e.ablauf = Instant::now() + self.ttl;
        Ok(Claim::Granted(e.marke))
    }

    async fn append(
        &self,
        session: Snowflake,
        lease: Lease,
        seq: u64,
        frame: &[u8],
    ) -> Result<Appended, Error> {
        let mut s = self.sitzungen.write().unwrap_or_else(|e| e.into_inner());
        let Some(e) = s.get_mut(&session).filter(|e| e.ablauf > Instant::now()) else {
            return Ok(Appended::Gone);
        };
        if e.marke != lease {
            return Ok(Appended::Superseded);
        }
        e.rahmen.push_back((seq, frame.to_vec()));
        while e.rahmen.len() > self.laenge {
            e.rahmen.pop_front();
        }
        e.ablauf = Instant::now() + self.ttl;
        Ok(Appended::Stored)
    }

    async fn touch(&self, session: Snowflake, lease: Lease) -> Result<Appended, Error> {
        let mut s = self.sitzungen.write().unwrap_or_else(|e| e.into_inner());
        let Some(e) = s.get_mut(&session).filter(|e| e.ablauf > Instant::now()) else {
            return Ok(Appended::Gone);
        };
        if e.marke != lease {
            return Ok(Appended::Superseded);
        }
        e.ablauf = Instant::now() + self.ttl;
        Ok(Appended::Stored)
    }

    async fn replay(&self, session: Snowflake, after: u64) -> Result<Replay, Error> {
        let s = self.sitzungen.read().unwrap_or_else(|e| e.into_inner());
        let Some(e) = s.get(&session).filter(|e| e.ablauf > Instant::now()) else {
            return Ok(Replay::Impossible);
        };
        Ok(auswahl(&e.rahmen, after))
    }

    async fn discard(&self, session: Snowflake) -> Result<(), Error> {
        let mut s = self.sitzungen.write().unwrap_or_else(|e| e.into_inner());
        s.remove(&session);
        Ok(())
    }
}

/// Ob zwischen dem Stand des Clients und dem aeltesten erhaltenen Rahmen
/// eine Luecke klafft.
///
/// `oldest` ist die Sequenznummer des aeltesten noch gehaltenen Rahmens,
/// `after` der Stand des Clients. `after + 1` ist der erste Rahmen, den er
/// noch braucht; liegt der aelteste darueber, ist die Luecke nicht zu
/// schliessen.
///
/// Diese Entscheidung steht hier und nicht in den Ablagen, weil jede
/// Fassung sie treffen muss und ein Unterschied darin ein Fehler waere,
/// der erst unter Last auffaellt. `None` heisst: nichts gehalten, also
/// auch keine Luecke — eine eben eroeffnete Sitzung hat noch nichts
/// gesendet, und das ist kein Grund, ein Resume abzulehnen.
#[must_use]
pub fn gap(oldest: Option<u64>, after: u64) -> bool {
    matches!(oldest, Some(a) if a > after.saturating_add(1))
}

/// Ob das Nachgespielte luckenlos an den Stand des Clients anschliesst.
///
/// [`gap`] fragt, ob der Puffer weit genug zurueckreicht; das hier fragt,
/// ob darin nichts fehlt. Beides geht schief, aber auf verschiedene
/// Weise: der Puffer ist zu kurz, oder ein Ablegen ist misslungen, weil
/// die Ablage kurz weg war. Das Zweite hinterlaesst ein Loch mitten im
/// Puffer, und es faellt nur hier auf. Deshalb prueft das Gateway, was es
/// nachspielt, statt sich darauf zu verlassen, dass jedes Ablegen
/// geklappt hat — ein Resume, das die 5 ueberspringt und bei 6
/// weitermacht, waere genau die stille Datenluecke, die ein
/// `INVALID_SESSION` verhindern soll.
///
/// Was diese Pruefung *nicht* findet: Ereignisse, die nie eine
/// Sequenznummer bekamen, weil sie schon vor dem Ablegen verloren gingen.
/// Dagegen hilft nur, die Sitzung wegzuwerfen, sobald das passiert ist —
/// siehe [`ResumeBuffer::discard`].
#[must_use]
pub fn gap_within(frames: &[Buffered], after: u64) -> bool {
    let mut erwartet = after;
    for (seq, _) in frames {
        erwartet = erwartet.saturating_add(1);
        if *seq != erwartet {
            return true;
        }
    }
    false
}

/// Waehlt aus einem vollstaendigen Puffer das Fehlende aus.
///
/// Nur fuer Ablagen, die ohnehin alles im Zugriff haben; die
/// Redis-Fassung holt das Aelteste und das Fehlende getrennt, statt
/// tausend Rahmen zu uebertragen, um neun zu brauchen.
pub(crate) fn auswahl<'a, I>(rahmen: I, after: u64) -> Replay
where
    I: IntoIterator<Item = &'a Buffered>,
{
    let mut aeltestes = None;
    let mut aus = Vec::new();
    for (seq, roh) in rahmen {
        if aeltestes.is_none() {
            aeltestes = Some(*seq);
        }
        if *seq > after {
            aus.push((*seq, roh.clone()));
        }
    }
    if gap(aeltestes, after) {
        Replay::Impossible
    } else {
        Replay::Frames(aus)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn puffer() -> MemoryResumeBuffer {
        MemoryResumeBuffer::new(Duration::from_secs(120), 3)
    }

    fn id(n: u64) -> Snowflake {
        Snowflake::from_raw(n)
    }

    #[tokio::test]
    async fn unbekannte_sitzung_laesst_sich_nicht_fortsetzen() {
        let p = puffer();
        assert_eq!(p.claim(id(1), id(42)).await.unwrap(), Claim::Unknown);
        assert_eq!(p.replay(id(1), 0).await.unwrap(), Replay::Impossible);
    }

    #[tokio::test]
    async fn eine_fremde_sitzung_laesst_sich_nicht_uebernehmen() {
        let p = puffer();
        p.open(id(1), id(42)).await.unwrap();
        assert_eq!(p.claim(id(1), id(43)).await.unwrap(), Claim::Foreign);
        // Und die Marke des Besitzers ist unangetastet: der Versuch darf
        // die lebende Verbindung nicht abloesen.
        assert_eq!(p.append(id(1), 1, 1, b"a").await.unwrap(), Appended::Stored);
    }

    #[tokio::test]
    async fn uebernehmen_loest_den_alten_schreiber_ab() {
        let p = puffer();
        let alt = p.open(id(1), id(42)).await.unwrap();
        let Claim::Granted(neu) = p.claim(id(1), id(42)).await.unwrap() else {
            panic!("erwartete Uebernahme");
        };
        assert!(neu > alt);
        assert_eq!(
            p.append(id(1), alt, 2, b"a").await.unwrap(),
            Appended::Superseded,
            "der alte Schreiber muss es merken",
        );
        assert_eq!(
            p.append(id(1), neu, 2, b"a").await.unwrap(),
            Appended::Stored
        );
    }

    #[tokio::test]
    async fn wer_nichts_verpasst_hat_bekommt_nichts() {
        let p = puffer();
        let m = p.open(id(1), id(42)).await.unwrap();
        p.append(id(1), m, 1, b"eins").await.unwrap();
        assert_eq!(p.replay(id(1), 1).await.unwrap(), Replay::Frames(vec![]));
    }

    #[tokio::test]
    async fn nachgespielt_wird_nur_was_fehlt() {
        let p = puffer();
        let m = p.open(id(1), id(42)).await.unwrap();
        for (seq, roh) in [(1u64, b"a".as_slice()), (2, b"b"), (3, b"c")] {
            p.append(id(1), m, seq, roh).await.unwrap();
        }
        let Replay::Frames(f) = p.replay(id(1), 1).await.unwrap() else {
            panic!("erwartete Rahmen");
        };
        assert_eq!(f, vec![(2, b"b".to_vec()), (3, b"c".to_vec())]);
    }

    #[tokio::test]
    async fn eine_luecke_ist_nicht_zu_schliessen() {
        // Der Puffer haelt drei Rahmen. Nach sechs ist 1 bis 3 verdraengt,
        // ein Client beim Stand 1 kann also nicht mehr aufholen.
        let p = puffer();
        let m = p.open(id(1), id(42)).await.unwrap();
        for seq in 1..=6u64 {
            p.append(id(1), m, seq, b"x").await.unwrap();
        }
        assert_eq!(p.replay(id(1), 1).await.unwrap(), Replay::Impossible);
        // Ab 3 ginge es gerade noch: 4 ist erhalten.
        assert!(matches!(
            p.replay(id(1), 3).await.unwrap(),
            Replay::Frames(f) if f.len() == 3
        ));
    }

    #[tokio::test]
    async fn eine_uebernahme_behaelt_den_puffer() {
        // Der Unterschied zu `open`: daraus wird nachgespielt.
        let p = puffer();
        let m = p.open(id(1), id(42)).await.unwrap();
        p.append(id(1), m, 1, b"a").await.unwrap();
        p.claim(id(1), id(42)).await.unwrap();
        assert_eq!(
            p.replay(id(1), 0).await.unwrap(),
            Replay::Frames(vec![(1, b"a".to_vec())])
        );
    }

    #[tokio::test]
    async fn eine_neue_sitzung_erbt_nichts() {
        let p = puffer();
        let m = p.open(id(1), id(42)).await.unwrap();
        p.append(id(1), m, 1, b"alt").await.unwrap();
        p.open(id(1), id(42)).await.unwrap();
        assert_eq!(p.replay(id(1), 0).await.unwrap(), Replay::Frames(vec![]));
    }

    #[tokio::test]
    async fn abgelaufen_heisst_nicht_fortsetzbar() {
        let p = puffer();
        let m = p.open(id(1), id(42)).await.unwrap();
        p.append(id(1), m, 1, b"a").await.unwrap();
        p.verfallen_lassen(id(1));
        assert_eq!(p.claim(id(1), id(42)).await.unwrap(), Claim::Unknown);
        assert_eq!(p.replay(id(1), 0).await.unwrap(), Replay::Impossible);
    }

    #[tokio::test]
    async fn ablegen_in_eine_abgelaufene_sitzung_ist_kein_fehler() {
        // Der Socket kann noch senden, waehrend der Puffer schon weg ist.
        // Das ist kein Grund, ihn zu schliessen — nur fortsetzen geht nicht.
        let p = puffer();
        let m = p.open(id(1), id(42)).await.unwrap();
        p.verfallen_lassen(id(1));
        assert_eq!(p.append(id(1), m, 1, b"a").await.unwrap(), Appended::Gone);
        assert!(p.is_empty());
    }

    #[tokio::test]
    async fn verworfen_heisst_weg() {
        let p = puffer();
        let m = p.open(id(1), id(42)).await.unwrap();
        p.append(id(1), m, 1, b"a").await.unwrap();
        p.discard(id(1)).await.unwrap();
        assert_eq!(p.replay(id(1), 0).await.unwrap(), Replay::Impossible);
        assert_eq!(p.claim(id(1), id(42)).await.unwrap(), Claim::Unknown);
        assert!(p.is_empty());
        // Und wegwerfen, was es nicht gibt, ist kein Fehler.
        p.discard(id(9)).await.unwrap();
    }

    #[tokio::test]
    async fn ein_lebenszeichen_frischt_auf_ohne_abzulegen() {
        let p = MemoryResumeBuffer::new(Duration::from_millis(80), 3);
        let m = p.open(id(1), id(42)).await.unwrap();
        for _ in 0..4 {
            tokio::time::sleep(Duration::from_millis(30)).await;
            assert_eq!(p.touch(id(1), m).await.unwrap(), Appended::Stored);
        }
        // Nach 120 ms bei 80 ms Lebensdauer: nur die Herzschlaege haben sie
        // gehalten. Und abgelegt wurde dabei nichts.
        assert_eq!(p.replay(id(1), 0).await.unwrap(), Replay::Frames(vec![]));

        // Ohne Lebenszeichen laeuft sie ab.
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(p.touch(id(1), m).await.unwrap(), Appended::Gone);
    }

    #[tokio::test]
    async fn ein_abgeloester_schreiber_merkt_es_am_lebenszeichen() {
        // Wichtig fuer eine untaetige Verbindung: ohne Ereignisse gibt es
        // kein append, an dem die Uebernahme auffallen koennte.
        let p = puffer();
        let alt = p.open(id(1), id(42)).await.unwrap();
        p.claim(id(1), id(42)).await.unwrap();
        assert_eq!(p.touch(id(1), alt).await.unwrap(), Appended::Superseded);
    }

    #[test]
    fn auswahl_ohne_rahmen_ist_leer_und_nicht_unmoeglich() {
        // Eine eben eroeffnete Sitzung hat noch nichts gesendet. Das ist
        // kein Grund, ein Resume abzulehnen.
        let leer: Vec<Buffered> = Vec::new();
        assert_eq!(auswahl(&leer, 0), Replay::Frames(vec![]));
    }

    #[test]
    fn ein_loch_im_nachgespielten_wird_erkannt() {
        let roh = |n: u64| (n, b"x".to_vec());
        // Nahtlos ab dem Stand des Clients.
        assert!(!gap_within(&[roh(4), roh(5), roh(6)], 3));
        // Nichts nachzuspielen ist kein Loch.
        assert!(!gap_within(&[], 3));
        // Faengt nicht beim naechsten gebrauchten Rahmen an.
        assert!(gap_within(&[roh(5), roh(6)], 3));
        // Loch in der Mitte: 5 fehlt, weil ein Ablegen misslang.
        assert!(gap_within(&[roh(4), roh(6)], 3));
    }

    #[test]
    fn die_luecke_haengt_am_naechsten_gebrauchten_rahmen() {
        // Stand 3, aeltester erhaltener 4: nahtlos.
        assert!(!gap(Some(4), 3));
        // Stand 3, aeltester erhaltener 5: 4 fehlt.
        assert!(gap(Some(5), 3));
        // Nichts gehalten ist keine Luecke.
        assert!(!gap(None, 7));
        // Und am Ueberlauf wird nicht gerechnet, sondern geklemmt.
        assert!(!gap(Some(u64::MAX), u64::MAX));
    }
}
