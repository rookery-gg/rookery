//! Der Ringpuffer, aus dem ein `RESUME` nachspielt.
//!
//! Zu einer fortsetzbaren Sitzung gehoeren zwei Dinge: die Rahmen, die
//! schon gesendet wurden, und die Angabe, wem die Sitzung gehoert. Der
//! Entwurf in `rookery-docs` nennt nur den Puffer. Ohne das Zweite
//! koennte aber jeder mit einem gueltigen Token eine fremde `session_id`
//! fortsetzen und deren Ereignisse mitlesen — eine Sitzungskennung ist
//! kein Geheimnis, sie steht in `READY` und wandert durch Logs. Deshalb
//! haelt [`ResumeBuffer::owner`] fest, wem sie gehoert, und das Gateway
//! vergleicht.
//!
//! Was der Puffer ausdruecklich *nicht* ist: ein Nachlademechanismus. Er
//! ueberbrueckt Sekunden — Netzwechsel, Mobilfunk-Handover. Alles darueber
//! laeuft ueber die REST-API. Ein Puffer, der mehr verspricht, wird zur
//! Quelle stiller Datenluecken.

use std::collections::{HashMap, VecDeque};
use std::sync::RwLock;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use rookery_core::Error;
use rookery_id::Snowflake;

/// Ein abgelegter Rahmen: seine Sequenznummer und seine Drahtform.
pub type Buffered = (u64, Vec<u8>);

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

/// Ablage der gesendeten Rahmen einer Gateway-Sitzung.
#[async_trait]
pub trait ResumeBuffer: Send + Sync + 'static {
    /// Haelt fest, dass `session` dem Nutzer `user` gehoert.
    ///
    /// Wird nach `READY` aufgerufen, bevor der erste Rahmen abgelegt wird.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`], wenn die Ablage nicht erreichbar ist.
    async fn open(&self, session: Snowflake, user: Snowflake) -> Result<(), Error>;

    /// Legt einen gesendeten Rahmen ab und frischt die Lebensdauer auf.
    ///
    /// # Fehler
    ///
    /// Siehe [`ResumeBuffer::open`].
    async fn append(&self, session: Snowflake, seq: u64, frame: &[u8]) -> Result<(), Error>;

    /// Wem die Sitzung gehoert. `None` heisst: unbekannt oder abgelaufen.
    ///
    /// # Fehler
    ///
    /// Siehe [`ResumeBuffer::open`].
    async fn owner(&self, session: Snowflake) -> Result<Option<Snowflake>, Error>;

    /// Was dem Client nach Sequenznummer `after` fehlt.
    ///
    /// # Fehler
    ///
    /// Siehe [`ResumeBuffer::open`].
    async fn replay(&self, session: Snowflake, after: u64) -> Result<Replay, Error>;
}

/// Eine Sitzung im Arbeitsspeicher.
struct Eintrag {
    user: Snowflake,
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

    fn lebend(&self, session: Snowflake) -> Option<Snowflake> {
        let s = self.sitzungen.read().unwrap_or_else(|e| e.into_inner());
        s.get(&session)
            .filter(|e| e.ablauf > Instant::now())
            .map(|e| e.user)
    }
}

#[async_trait]
impl ResumeBuffer for MemoryResumeBuffer {
    async fn open(&self, session: Snowflake, user: Snowflake) -> Result<(), Error> {
        let mut s = self.sitzungen.write().unwrap_or_else(|e| e.into_inner());
        s.insert(
            session,
            Eintrag {
                user,
                rahmen: VecDeque::new(),
                ablauf: Instant::now() + self.ttl,
            },
        );
        Ok(())
    }

    async fn append(&self, session: Snowflake, seq: u64, frame: &[u8]) -> Result<(), Error> {
        let mut s = self.sitzungen.write().unwrap_or_else(|e| e.into_inner());
        if let Some(e) = s.get_mut(&session) {
            e.rahmen.push_back((seq, frame.to_vec()));
            while e.rahmen.len() > self.laenge {
                e.rahmen.pop_front();
            }
            e.ablauf = Instant::now() + self.ttl;
        }
        // Eine unbekannte Sitzung ist kein Fehler: sie kann abgelaufen
        // sein, waehrend der Socket noch sendet. Der Rahmen geht
        // trotzdem hinaus, nur nachspielen laesst er sich nicht mehr.
        Ok(())
    }

    async fn owner(&self, session: Snowflake) -> Result<Option<Snowflake>, Error> {
        Ok(self.lebend(session))
    }

    async fn replay(&self, session: Snowflake, after: u64) -> Result<Replay, Error> {
        let s = self.sitzungen.read().unwrap_or_else(|e| e.into_inner());
        let Some(e) = s.get(&session).filter(|e| e.ablauf > Instant::now()) else {
            return Ok(Replay::Impossible);
        };
        Ok(auswahl(&e.rahmen, after))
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
        assert_eq!(p.owner(id(1)).await.unwrap(), None);
        assert_eq!(p.replay(id(1), 0).await.unwrap(), Replay::Impossible);
    }

    #[tokio::test]
    async fn der_besitzer_wird_festgehalten() {
        let p = puffer();
        p.open(id(1), id(42)).await.unwrap();
        assert_eq!(p.owner(id(1)).await.unwrap(), Some(id(42)));
        // Und nicht fuer eine andere Sitzung.
        assert_eq!(p.owner(id(2)).await.unwrap(), None);
    }

    #[tokio::test]
    async fn wer_nichts_verpasst_hat_bekommt_nichts() {
        let p = puffer();
        p.open(id(1), id(42)).await.unwrap();
        p.append(id(1), 1, b"eins").await.unwrap();
        assert_eq!(p.replay(id(1), 1).await.unwrap(), Replay::Frames(vec![]));
    }

    #[tokio::test]
    async fn nachgespielt_wird_nur_was_fehlt() {
        let p = puffer();
        p.open(id(1), id(42)).await.unwrap();
        for (seq, roh) in [(1u64, b"a".as_slice()), (2, b"b"), (3, b"c")] {
            p.append(id(1), seq, roh).await.unwrap();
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
        p.open(id(1), id(42)).await.unwrap();
        for seq in 1..=6u64 {
            p.append(id(1), seq, b"x").await.unwrap();
        }
        assert_eq!(p.replay(id(1), 1).await.unwrap(), Replay::Impossible);
        // Ab 3 ginge es gerade noch: 4 ist erhalten.
        assert!(matches!(
            p.replay(id(1), 3).await.unwrap(),
            Replay::Frames(f) if f.len() == 3
        ));
    }

    #[tokio::test]
    async fn abgelaufen_heisst_nicht_fortsetzbar() {
        let p = puffer();
        p.open(id(1), id(42)).await.unwrap();
        p.append(id(1), 1, b"a").await.unwrap();
        p.verfallen_lassen(id(1));
        assert_eq!(p.owner(id(1)).await.unwrap(), None);
        assert_eq!(p.replay(id(1), 0).await.unwrap(), Replay::Impossible);
    }

    #[tokio::test]
    async fn ablegen_in_eine_abgelaufene_sitzung_ist_kein_fehler() {
        // Der Socket kann noch senden, waehrend der Puffer schon weg ist.
        let p = puffer();
        p.open(id(1), id(42)).await.unwrap();
        p.verfallen_lassen(id(1));
        p.append(id(1), 1, b"a").await.unwrap();
        assert!(p.is_empty());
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
