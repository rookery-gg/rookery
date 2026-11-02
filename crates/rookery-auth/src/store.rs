//! Die Speicherschnittstelle und eine Umsetzung im Arbeitsspeicher.
//!
//! Die Interfaces stehen von Tag eins, obwohl zunaechst nur der Speicher im
//! Arbeitsspeicher existiert. Das ist der Punkt, an dem Postgres eingehaengt
//! wird, ohne dass [`crate::Auth`] eine Zeile aendert — und gleichzeitig der
//! Grund, warum sich das ganze Verhalten ohne laufende Datenbank testen
//! laesst.

use std::collections::HashMap;
use std::sync::RwLock;

use async_trait::async_trait;
use rookery_core::Error;
use rookery_id::Snowflake;

use crate::model::{Session, User};

/// Lesen und Schreiben von Nutzern.
#[async_trait]
pub trait UserStore: Send + Sync + 'static {
    /// Legt einen Nutzer an.
    ///
    /// # Fehler
    ///
    /// [`Error::Conflict`], wenn Nutzername oder E-Mail-Adresse schon
    /// belegt sind.
    async fn insert(&self, user: User) -> Result<(), Error>;

    /// Sucht nach ID.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn by_id(&self, id: Snowflake) -> Result<Option<User>, Error>;

    /// Sucht nach normalisiertem Nutzernamen.
    ///
    /// # Fehler
    ///
    /// Siehe [`UserStore::by_id`].
    async fn by_username(&self, username: &str) -> Result<Option<User>, Error>;

    /// Sucht nach normalisierter E-Mail-Adresse.
    ///
    /// # Fehler
    ///
    /// Siehe [`UserStore::by_id`].
    async fn by_email(&self, email: &str) -> Result<Option<User>, Error>;

    /// Aendert den Anzeigenamen.
    ///
    /// Die Pruefung (Laenge, unsichtbare Zeichen) erfolgt beim Aufrufer;
    /// hier wird nur geschrieben. `None` setzt den Anzeigenamen auf den
    /// Nutzernamen zurueck (die Datenbank-Spalte wird leer gesetzt,
    /// der Dienst liest daraus den Nutzernamen).
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn update_display_name(&self, id: Snowflake, display_name: &str) -> Result<(), Error>;
}

/// Lesen und Schreiben von Sitzungen.
#[async_trait]
pub trait SessionStore: Send + Sync + 'static {
    /// Legt eine Sitzung an.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn insert(&self, session: Session) -> Result<(), Error>;

    /// Sucht nach ID.
    ///
    /// # Fehler
    ///
    /// Siehe [`SessionStore::insert`].
    async fn by_id(&self, id: Snowflake) -> Result<Option<Session>, Error>;

    /// Schreibt Benutzungszeitpunkt und neues Ablaufdatum fort.
    ///
    /// Eine unbekannte ID ist kein Fehler: die Sitzung kann zwischen Lesen
    /// und Schreiben abgemeldet worden sein.
    ///
    /// # Fehler
    ///
    /// Siehe [`SessionStore::insert`].
    async fn touch(
        &self,
        id: Snowflake,
        last_seen_ms: u64,
        expires_at_ms: u64,
    ) -> Result<(), Error>;

    /// Entfernt eine Sitzung. Eine unbekannte ID ist kein Fehler.
    ///
    /// # Fehler
    ///
    /// Siehe [`SessionStore::insert`].
    async fn delete(&self, id: Snowflake) -> Result<(), Error>;

    /// Entfernt alle Sitzungen eines Nutzers und gibt deren Zahl zurueck.
    ///
    /// # Fehler
    ///
    /// Siehe [`SessionStore::insert`].
    async fn delete_for_user(&self, user_id: Snowflake) -> Result<u64, Error>;

    /// Listet alle aktiven (nicht widerrufenen) Sitzungen eines Nutzers.
    ///
    /// Die Reihenfolge ist nach Erstellungszeit, aelteste zuerst.
    /// Eine unbekannte ID ist kein Fehler, sondern eine leere Liste.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn list_active(&self, user_id: Snowflake) -> Result<Vec<Session>, Error>;
}

// Ein geteilter Speicher ist der Normalfall: alle Handler eines Dienstes
// greifen auf denselben zu. Ohne diese Weiterleitungen muesste jeder
// Aufrufer den Speicher in einen eigenen Typ wickeln.
#[async_trait]
impl<T: UserStore> UserStore for std::sync::Arc<T> {
    async fn insert(&self, user: User) -> Result<(), Error> {
        (**self).insert(user).await
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<User>, Error> {
        (**self).by_id(id).await
    }

    async fn by_username(&self, username: &str) -> Result<Option<User>, Error> {
        (**self).by_username(username).await
    }

    async fn by_email(&self, email: &str) -> Result<Option<User>, Error> {
        (**self).by_email(email).await
    }

    async fn update_display_name(&self, id: Snowflake, display_name: &str) -> Result<(), Error> {
        (**self).update_display_name(id, display_name).await
    }
}

#[async_trait]
impl<T: SessionStore> SessionStore for std::sync::Arc<T> {
    async fn insert(&self, session: Session) -> Result<(), Error> {
        (**self).insert(session).await
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<Session>, Error> {
        (**self).by_id(id).await
    }

    async fn touch(
        &self,
        id: Snowflake,
        last_seen_ms: u64,
        expires_at_ms: u64,
    ) -> Result<(), Error> {
        (**self).touch(id, last_seen_ms, expires_at_ms).await
    }

    async fn delete(&self, id: Snowflake) -> Result<(), Error> {
        (**self).delete(id).await
    }

    async fn delete_for_user(&self, user_id: Snowflake) -> Result<u64, Error> {
        (**self).delete_for_user(user_id).await
    }

    async fn list_active(&self, user_id: Snowflake) -> Result<Vec<Session>, Error> {
        (**self).list_active(user_id).await
    }
}

/// Nutzer im Arbeitsspeicher.
///
/// Fuer Tests und den Einzelprozess-Entwicklungsstart. Beim Neustart ist
/// alles weg.
#[derive(Debug, Default)]
pub struct MemoryUserStore {
    users: RwLock<HashMap<u64, User>>,
}

impl MemoryUserStore {
    /// Ein leerer Speicher.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Wie viele Nutzer abgelegt sind.
    ///
    /// # Panics
    ///
    /// Wenn ein anderer Thread die Sperre vergiftet hat.
    #[must_use]
    pub fn len(&self) -> usize {
        self.users.read().expect("Sperre vergiftet").len()
    }

    /// Ob kein Nutzer abgelegt ist.
    ///
    /// # Panics
    ///
    /// Siehe [`MemoryUserStore::len`].
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[async_trait]
impl UserStore for MemoryUserStore {
    async fn insert(&self, user: User) -> Result<(), Error> {
        let mut users = self.users.write().map_err(poisoned)?;
        if users.values().any(|u| u.username == user.username) {
            return Err(Error::Conflict("Nutzername vergeben".to_owned()));
        }
        if users.values().any(|u| u.email == user.email) {
            return Err(Error::Conflict("E-Mail-Adresse vergeben".to_owned()));
        }
        users.insert(user.id.raw(), user);
        Ok(())
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<User>, Error> {
        Ok(self.users.read().map_err(poisoned)?.get(&id.raw()).cloned())
    }

    async fn by_username(&self, username: &str) -> Result<Option<User>, Error> {
        Ok(self
            .users
            .read()
            .map_err(poisoned)?
            .values()
            .find(|u| u.username == username)
            .cloned())
    }

    async fn by_email(&self, email: &str) -> Result<Option<User>, Error> {
        Ok(self
            .users
            .read()
            .map_err(poisoned)?
            .values()
            .find(|u| u.email == email)
            .cloned())
    }

    async fn update_display_name(&self, id: Snowflake, display_name: &str) -> Result<(), Error> {
        let mut users = self.users.write().map_err(poisoned)?;
        let user = users
            .get_mut(&id.raw())
            .ok_or_else(|| Error::not_found(format!("Nutzer {id}")))?;
        user.display_name = display_name.to_owned();
        Ok(())
    }
}

/// Sitzungen im Arbeitsspeicher.
///
/// Im Betrieb liegt das in Redis: ein Gateway-Knoten muss eine Sitzung
/// pruefen koennen, die auf einem anderen Knoten entstanden ist.
#[derive(Debug, Default)]
pub struct MemorySessionStore {
    sessions: RwLock<HashMap<u64, Session>>,
}

impl MemorySessionStore {
    /// Ein leerer Speicher.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Wie viele Sitzungen abgelegt sind.
    ///
    /// # Panics
    ///
    /// Wenn ein anderer Thread die Sperre vergiftet hat.
    #[must_use]
    pub fn len(&self) -> usize {
        self.sessions.read().expect("Sperre vergiftet").len()
    }

    /// Ob keine Sitzung abgelegt ist.
    ///
    /// # Panics
    ///
    /// Siehe [`MemorySessionStore::len`].
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[async_trait]
impl SessionStore for MemorySessionStore {
    async fn insert(&self, session: Session) -> Result<(), Error> {
        self.sessions
            .write()
            .map_err(poisoned)?
            .insert(session.id.raw(), session);
        Ok(())
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<Session>, Error> {
        Ok(self
            .sessions
            .read()
            .map_err(poisoned)?
            .get(&id.raw())
            .cloned())
    }

    async fn touch(
        &self,
        id: Snowflake,
        last_seen_ms: u64,
        expires_at_ms: u64,
    ) -> Result<(), Error> {
        if let Some(s) = self.sessions.write().map_err(poisoned)?.get_mut(&id.raw()) {
            s.last_seen_ms = last_seen_ms;
            s.expires_at_ms = expires_at_ms;
        }
        Ok(())
    }

    async fn delete(&self, id: Snowflake) -> Result<(), Error> {
        self.sessions.write().map_err(poisoned)?.remove(&id.raw());
        Ok(())
    }

    async fn delete_for_user(&self, user_id: Snowflake) -> Result<u64, Error> {
        let mut sessions = self.sessions.write().map_err(poisoned)?;
        let before = sessions.len();
        sessions.retain(|_, s| s.user_id != user_id);
        Ok((before - sessions.len()) as u64)
    }

    async fn list_active(&self, user_id: Snowflake) -> Result<Vec<Session>, Error> {
        let sessions = self.sessions.read().map_err(poisoned)?;
        Ok(sessions
            .values()
            .filter(|s| s.user_id == user_id)
            .cloned()
            .collect())
    }
}

fn poisoned<T>(_: T) -> Error {
    Error::internal("Sperre des Arbeitsspeicher-Speichers vergiftet")
}
