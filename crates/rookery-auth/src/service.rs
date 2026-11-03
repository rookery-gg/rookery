//! Registrierung, Anmeldung, Pruefung und Abmeldung.

use std::sync::Arc;
use std::time::Duration;

use rookery_core::Error;
use rookery_id::{Generator, Snowflake};

use crate::clock::Clock;
use crate::model::{self, Session, User};
use crate::password::Passwords;
use crate::store::{SessionStore, UserStore};
use crate::token::{self, Token};

/// Angaben einer Registrierung, noch unnormalisiert.
#[derive(Debug, Clone)]
pub struct Register {
    /// Gewuenschter Nutzername.
    pub username: String,
    /// Anzeigename; leer heisst: der Nutzername wird angezeigt.
    pub display_name: String,
    /// E-Mail-Adresse.
    pub email: String,
    /// Passwort im Klartext. Wird nicht gespeichert und nicht protokolliert.
    pub password: String,
}

/// Dieselbe Meldung fuer unbekannten Nutzer und falsches Passwort.
const WRONG: &str = "Nutzername, E-Mail-Adresse oder Passwort falsch";

/// Der Anmeldedienst.
pub struct Auth<U, S, C> {
    users: U,
    sessions: S,
    clock: C,
    passwords: Passwords,
    ids: Arc<Generator>,
    session_ttl: Duration,
    /// Hash eines Passworts, das niemand kennt. Siehe [`Auth::login`].
    decoy_hash: String,
    /// Erst nach dieser Spanne ohne Benutzung wird eine Sitzung
    /// fortgeschrieben.
    touch_after: Duration,
}

impl<U, S, C> Auth<U, S, C>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    /// Baut den Dienst auf.
    ///
    /// `node_id` muss prozessweit eindeutig sein, sonst entstehen doppelte
    /// Snowflakes. Der Aufruf berechnet einen Argon2-Hash, dauert also mit
    /// den Betriebsparametern einen Moment.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`], wenn `node_id` ausserhalb der 10 Bit der
    /// Snowflake liegt oder Argon2 scheitert.
    pub fn new(
        users: U,
        sessions: S,
        clock: C,
        passwords: Passwords,
        node_id: u16,
        session_ttl: Duration,
    ) -> Result<Self, Error> {
        let ids = Arc::new(Generator::new(node_id).map_err(Error::internal)?);
        // Ein Hash ueber ein Geheimnis, das diesen Aufruf nie verlaesst. Er
        // dient allein dazu, dem Anmeldepfad fuer unbekannte Nutzer dieselbe
        // Rechenzeit zu geben wie fuer bekannte.
        let decoy = token::mint(ids.next_id()).0;
        let decoy_hash = passwords.hash(decoy.expose())?;
        Ok(Self {
            users,
            sessions,
            clock,
            passwords,
            ids,
            session_ttl,
            decoy_hash,
            touch_after: Duration::from_secs(3600),
        })
    }

    /// Legt einen Nutzer an.
    ///
    /// # Fehler
    ///
    /// [`Error::InvalidArgument`], wenn eine Angabe die Regeln verletzt;
    /// [`Error::Conflict`], wenn Nutzername oder E-Mail-Adresse belegt sind.
    pub async fn register(&self, req: Register) -> Result<User, Error> {
        let username = model::normalize_username(&req.username)?;
        let display_name = model::normalize_display_name(&req.display_name, &username)?;
        let email = model::normalize_email(&req.email)?;
        Passwords::check(&req.password)?;

        // Vorpruefung nur fuer eine brauchbare Fehlermeldung. Verbindlich ist
        // die Eindeutigkeitspruefung im Speicher, die auch dann greift, wenn
        // zwei Registrierungen gleichzeitig durchlaufen.
        if self.users.by_username(&username).await?.is_some() {
            return Err(Error::Conflict(format!(
                "Nutzername {username} ist vergeben"
            )));
        }
        if self.users.by_email(&email).await?.is_some() {
            // Dass eine Adresse vergeben ist, verraet, wer hier ein Konto
            // hat. Ein Formular, das das verschweigt, muesste die Auskunft
            // per E-Mail nachschicken, statt sie anzuzeigen — das gehoert in
            // denselben Schritt wie die Bestaetigungsmail.
            return Err(Error::Conflict("E-Mail-Adresse ist vergeben".to_owned()));
        }

        let user = User {
            id: self.ids.next_id(),
            username,
            display_name,
            email,
            password_hash: self.passwords.hash(&req.password)?,
        };
        self.users.insert(user.clone()).await?;
        tracing::info!(user_id = %user.id, "Nutzer registriert");
        Ok(user)
    }

    /// Meldet an und gibt ein frisches Token zurueck.
    ///
    /// `identifier` ist Nutzername oder E-Mail-Adresse; entschieden wird am
    /// `@`. `client` ist die Selbstauskunft des Clients fuer die
    /// Geraeteliste und wird nicht geprueft.
    ///
    /// Alle Fehlschlaege geben dieselbe Meldung und laufen durch dieselbe
    /// Argon2-Berechnung. Sonst liesse sich an der Antwortzeit ablesen, ob
    /// ein Konto existiert: der Pfad "Nutzer nicht gefunden" waere um die
    /// Dauer eines Hashes kuerzer als der Pfad "Passwort falsch".
    ///
    /// # Fehler
    ///
    /// [`Error::Unauthenticated`] bei jedem Fehlschlag.
    pub async fn login(
        &self,
        identifier: &str,
        password: &str,
        client: &str,
    ) -> Result<(User, Token), Error> {
        let found = self.lookup(identifier).await?;

        let Some(user) = found else {
            // Kein Konto: trotzdem rechnen, dann dieselbe Antwort.
            let _ = self.passwords.verify(password, &self.decoy_hash);
            return Err(Error::Unauthenticated(WRONG.to_owned()));
        };

        if !self.passwords.verify(password, &user.password_hash) {
            tracing::info!(user_id = %user.id, "Anmeldung mit falschem Passwort");
            return Err(Error::Unauthenticated(WRONG.to_owned()));
        }

        let now = self.clock.now_ms();
        let id = self.ids.next_id();
        let (raw, secret_hash) = token::mint(id);
        let session = Session {
            id,
            user_id: user.id,
            secret_hash,
            last_seen_ms: now,
            expires_at_ms: now.saturating_add(ms(self.session_ttl)),
            client: client.chars().take(256).collect(),
        };
        self.sessions.insert(session).await?;
        tracing::info!(user_id = %user.id, session_id = %id, "angemeldet");
        Ok((user, raw))
    }

    /// Prueft ein Token und gibt Nutzer und Sitzung zurueck.
    ///
    /// Bei Erfolg wird das Ablaufdatum verlaengert — aber nicht bei jeder
    /// Anfrage. Ein Schreibvorgang pro Anfrage waere bei 50 Anfragen je
    /// Sekunde je Nutzer die haeufigste Schreiblast des ganzen Systems,
    /// ohne dass jemand den Unterschied bemerkt.
    ///
    /// # Fehler
    ///
    /// [`Error::Unauthenticated`], wenn das Token unbrauchbar, die Sitzung
    /// unbekannt, abgelaufen oder das Geheimnis falsch ist.
    pub async fn authenticate(&self, raw_token: &str) -> Result<(User, Session), Error> {
        let (session_id, secret) = token::parse(raw_token)?;
        let unauthenticated = || Error::Unauthenticated("Sitzung ungueltig".to_owned());

        let Some(session) = self.sessions.by_id(session_id).await? else {
            return Err(unauthenticated());
        };

        let now = self.clock.now_ms();
        if session.is_expired(now) {
            self.sessions.delete(session_id).await?;
            return Err(unauthenticated());
        }
        if !token::verify(&secret, &session.secret_hash) {
            // Richtige Sitzungs-ID, falsches Geheimnis. Entweder ein alter
            // Token nach einer Neuanmeldung oder ein Rateversuch.
            tracing::warn!(session_id = %session_id, "Token-Geheimnis passt nicht");
            return Err(unauthenticated());
        }

        let Some(user) = self.users.by_id(session.user_id).await? else {
            // Sitzung ohne Nutzer: der Speicher ist inkonsistent.
            tracing::error!(
                session_id = %session_id,
                user_id = %session.user_id,
                "Sitzung verweist auf einen Nutzer, den es nicht gibt",
            );
            self.sessions.delete(session_id).await?;
            return Err(unauthenticated());
        };

        if now.saturating_sub(session.last_seen_ms) >= ms(self.touch_after) {
            self.sessions
                .touch(session_id, now, now.saturating_add(ms(self.session_ttl)))
                .await?;
        }
        Ok((user, session))
    }

    /// Meldet eine einzelne Sitzung ab.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn logout(&self, session_id: Snowflake) -> Result<(), Error> {
        self.sessions.delete(session_id).await
    }

    /// Aendert das Passwort.
    ///
    /// Praeft das alte Passwort, schreibt den Hash des neuen und beendet
    /// alle **anderen** Sitzungen dieses Nutzers. Die angegebene
    /// `aktuelle_session` bleibt aktiv — der Wechsel ist ja gerade das
    /// Mittel gegen einen fremden Zugriff.
    ///
    /// # Fehler
    ///
    /// [`Error::Unauthenticated`] bei falschem alten Passwort,
    /// [`Error::InvalidArgument`] bei unbrauchbarem neuen Passwort.
    pub async fn change_password(
        &self,
        user_id: Snowflake,
        session_id: Snowflake,
        old_password: &str,
        new_password: &str,
    ) -> Result<u64, Error> {
        // Altes Passwort pruefen.
        let user = self
            .users
            .by_id(user_id)
            .await?
            .ok_or_else(|| Error::Unauthenticated("Sitzung ungueltig".to_owned()))?;

        if !self.passwords.verify(old_password, &user.password_hash) {
            tracing::info!(user_id = %user_id, "Passwortwechsel mit falschem Altpasswort");
            return Err(Error::Unauthenticated(
                "Nutzername, E-Mail-Adresse oder Passwort falsch".to_owned(),
            ));
        }

        // Neues Passwort validieren und hashen.
        Passwords::check(new_password)?;
        let new_hash = self.passwords.hash(new_password)?;

        // Hash im Speicher schreiben.
        let mut user = user;
        user.password_hash = new_hash;
        self.users.insert(user).await?;

        // Alle anderen Sitzungen beenden, die aktuelle laesst.
        let andere = self.andere_beenden(user_id, session_id).await?;

        // Die aktuelle Sitzung beruehren (letzter Blickpunkt neu setzen).
        let now = self.clock.now_ms();
        self.sessions
            .touch(session_id, now, now.saturating_add(ms(self.session_ttl)))
            .await?;

        tracing::info!(user_id = %user_id, sitzungen = andere, "Passwort geaendert, andere Sitzungen beendet");
        Ok(andere)
    }

    /// Meldet alle Sitzungen eines Nutzers ab und gibt deren Zahl zurueck.
    ///
    /// Das ist der Pfad hinter "von allen Geraeten abmelden" und gehoert an
    /// jede Passwortaenderung.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn logout_all(&self, user_id: Snowflake) -> Result<u64, Error> {
        let n = self.sessions.delete_for_user(user_id).await?;
        tracing::info!(user_id = %user_id, sitzungen = n, "alle Sitzungen beendet");
        Ok(n)
    }

    /// Die Auskunft zu einem Nutzer.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es ihn nicht gibt; [`Error::Internal`] bei
    /// Speicherfehlern.
    pub async fn user(&self, user_id: Snowflake) -> Result<User, Error> {
        self.users
            .by_id(user_id)
            .await?
            .ok_or_else(|| Error::not_found(format!("Nutzer {user_id}")))
    }

    /// Sucht einen Nutzer zu einem **exakten** Benutzernamen.
    ///
    /// Exakt heisst: keine Suche, keine Vorschlaege, kein Praefix, keine
    /// Aehnlichkeit. Gross- und Kleinschreibung spielt keine Rolle, weil
    /// `username` sie ohnehin nicht unterscheidet
    /// ([`model::normalize_username`] schreibt klein, und die Spalte ist
    /// `citext UNIQUE`) — das ist keine Unschaerfe, sondern dieselbe
    /// Eindeutigkeit wie beim Anmelden.
    ///
    /// Gebraucht wird das von `POST /api/v1/users/@me/relationships`: eine
    /// Freundschaftsanfrage geht an einen Namen, den der Fragende kennt. Dass
    /// es daneben **keine** Namenssuche gibt, ist Absicht und keine fehlende
    /// Funktion — eine Suche macht jeden Nutzer auffindbar, und wer den Namen
    /// nicht genau kennt, soll niemanden finden.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Namen nicht gibt — und **auch** dann,
    /// wenn er schon die Formregeln verletzt, nicht
    /// [`Error::InvalidArgument`]. Genau wie [`Auth::lookup`] fuer die
    /// Anmeldung: ein `InvalidArgument` wuerde dem Aufrufer sagen, dass es
    /// diesen Namen so gar nicht geben **kann**, und damit die Regeln
    /// ausplaudern, nach denen Namen gebildet sind. Fuer den Fragenden ist
    /// beides dasselbe: diesen Nutzer gibt es nicht.
    ///
    /// Der Text ist derselbe wie der, mit dem der Chat-Dienst einen
    /// blockierten Nutzer verschweigt. Das ist nicht Zufall: wer blockiert
    /// wurde, soll es nicht an einer anderen Antwort merken.
    pub async fn user_by_username(&self, raw: &str) -> Result<User, Error> {
        let nicht_gefunden = || Error::not_found("Nutzer");
        let name = model::normalize_username(raw.trim()).map_err(|_| nicht_gefunden())?;
        self.users
            .by_username(&name)
            .await?
            .ok_or_else(nicht_gefunden)
    }

    /// Setzt den Anzeigenamen und gibt den Nutzer danach zurueck.
    ///
    /// Der Nutzer wird vorher gelesen, weil ein leerer Anzeigename auf den
    /// Nutzernamen zurueckfaellt — die Regel steht in
    /// [`model::normalize_display_name`] und soll nicht ein zweites Mal im
    /// Aufrufer stehen.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Nutzer nicht gibt;
    /// [`Error::InvalidArgument`] bei einem unbrauchbaren Namen;
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn set_display_name(&self, user_id: Snowflake, raw: &str) -> Result<User, Error> {
        let mut user = self.user(user_id).await?;
        let name = model::normalize_display_name(raw, &user.username)?;
        self.users.update_display_name(user_id, &name).await?;
        // Statt zurueckzulesen das Feld hier setzen: ein zweiter SELECT
        // koennte eine Aenderung von jemand anderem mitbringen, und dann
        // antwortete diese Anfrage mit einem Namen, den sie nicht gesetzt
        // hat.
        user.display_name = name;
        tracing::info!(user_id = %user_id, "Anzeigename geaendert");
        Ok(user)
    }

    /// Die offenen Sitzungen eines Nutzers, aelteste zuerst.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn sessions_of(&self, user_id: Snowflake) -> Result<Vec<Session>, Error> {
        self.sessions.list_active(user_id).await
    }

    /// Beendet eine einzelne Sitzung des Nutzers.
    ///
    /// Eine fremde Sitzung ergibt [`Error::NotFound`] und nicht
    /// `Forbidden`: ein 403 auf eine Sitzung, die es gibt, verraet, dass
    /// es sie gibt. Dieselbe Begruendung wie bei Gilden, nur haerter --
    /// eine Sitzungs-ID ist ein Anmeldezustand.
    ///
    /// Die eigene Sitzung darf beendet werden; das Token ist danach
    /// ungueltig, und genau das ist der Sinn von "dieses Geraet abmelden".
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn die Sitzung fehlt oder einem anderen
    /// gehoert; [`Error::Internal`] bei Speicherfehlern.
    pub async fn end_session(
        &self,
        user_id: Snowflake,
        session_id: Snowflake,
    ) -> Result<(), Error> {
        let sitzung = self
            .sessions
            .by_id(session_id)
            .await?
            .filter(|s| s.user_id == user_id)
            .ok_or_else(|| Error::not_found(format!("Sitzung {session_id}")))?;
        self.sessions.delete(sitzung.id).await?;
        tracing::info!(user_id = %user_id, session_id = %session_id, "Sitzung beendet");
        Ok(())
    }

    /// Beendet alle Sitzungen des Nutzers ausser der genannten.
    ///
    /// Das ist "alle anderen Geraete abmelden". `logout_all` beendet auch
    /// die eigene.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn end_other_sessions(
        &self,
        user_id: Snowflake,
        keep: Snowflake,
    ) -> Result<u64, Error> {
        let n = self.andere_beenden(user_id, keep).await?;
        tracing::info!(user_id = %user_id, sitzungen = n, "andere Sitzungen beendet");
        Ok(n)
    }

    /// Beendet alle Sitzungen des Nutzers ausser `keep` und zaehlt sie.
    ///
    /// Hinter dem Passwortwechsel und hinter "andere Geraete abmelden"
    /// steht dieselbe Schleife; zweimal geschrieben waere sie zweimal zu
    /// pflegen.
    async fn andere_beenden(&self, user_id: Snowflake, keep: Snowflake) -> Result<u64, Error> {
        let sitzungen = self.sessions.list_active(user_id).await?;
        let mut andere = 0u64;
        for s in sitzungen {
            if s.id != keep {
                self.sessions.delete(s.id).await?;
                andere += 1;
            }
        }
        Ok(andere)
    }

    /// Der Snowflake-Generator dieses Dienstes.
    #[must_use]
    pub fn ids(&self) -> &Generator {
        &self.ids
    }

    /// Derselbe Generator, zum Teilen mit anderen Diensten im Prozess.
    ///
    /// Es darf im Prozess nur **einen** Generator je Knoten-ID geben. Jeder
    /// haelt seinen eigenen Sequenzzaehler, und zwei Zaehler, die bei 0
    /// beginnen, erzeugen in derselben Millisekunde dieselben IDs — genau
    /// der Fehler, vor dem die Warnung zu `ROOKERY_NODE_ID` steht, nur
    /// innerhalb eines Prozesses und ohne zweite Maschine.
    #[must_use]
    pub fn ids_shared(&self) -> Arc<Generator> {
        Arc::clone(&self.ids)
    }

    /// Sucht den Nutzer zu einer Anmeldeangabe.
    ///
    /// Eine Angabe, die schon die Formregeln verletzt, ergibt `None` statt
    /// eines Fehlers: `Error::InvalidArgument` wuerde dem Aufrufer sagen,
    /// dass es diesen Nutzernamen so gar nicht geben kann.
    async fn lookup(&self, identifier: &str) -> Result<Option<User>, Error> {
        let identifier = identifier.trim();
        if identifier.contains('@') {
            match model::normalize_email(identifier) {
                Ok(email) => self.users.by_email(&email).await,
                Err(_) => Ok(None),
            }
        } else {
            match model::normalize_username(identifier) {
                Ok(name) => self.users.by_username(&name).await,
                Err(_) => Ok(None),
            }
        }
    }
}

/// [`Duration`] in Millisekunden, gesaettigt.
fn ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}
