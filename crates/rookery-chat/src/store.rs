//! Die Speicherschnittstellen und je eine Umsetzung im Arbeitsspeicher.
//!
//! Dasselbe Muster wie `rookery_auth::store`: die Interfaces stehen vorn,
//! dahinter liegt im Test der Arbeitsspeicher und im Betrieb PostgreSQL, und
//! [`crate::Chat`] merkt den Unterschied nicht.
//!
//! Ein Unterschied ist Absicht. `UserStore` und `SessionStore` werden als
//! Typparameter durchgereicht; die hier stehen hinter `dyn`. Statisch waeren
//! es inzwischen acht Typparameter an jedem Handler der REST-API, und der
//! virtuelle Aufruf ist neben einer Datenbankrunde nicht messbar.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use rookery_core::Error;
use rookery_files::FileKey;
use rookery_id::Snowflake;

use crate::model::{
    Ban, Channel, ChannelPosition, ChannelSettings, Guild, GuildMember, Invite, Message, Overwrite,
    OverwriteKind, Page, Role,
};
use crate::relationship::{Relationship, RelationshipState};

/// Gilden und ihre Mitglieder.
#[async_trait]
pub trait GuildStore: Send + Sync + 'static {
    /// Legt eine Gilde an.
    ///
    /// # Fehler
    ///
    /// [`Error::Conflict`], wenn die ID schon vergeben ist;
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn insert(&self, guild: Guild) -> Result<(), Error>;

    /// Sucht eine Gilde nach ID.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn by_id(&self, id: Snowflake) -> Result<Option<Guild>, Error>;

    /// Aktualisiert Name und Beschreibung einer Gilde.
    ///
    /// Die Gilde muss existieren.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn update(&self, id: Snowflake, name: &str, description: &str) -> Result<Guild, Error>;

    /// Setzt oder entfernt das Serverlogo und gibt die Gilde zurueck.
    ///
    /// `None` entfernt den Verweis. Die Bytes bleiben liegen; der Grund
    /// steht im Modulkommentar von `rookery_files::store`.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn die Gilde nicht existiert;
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn set_icon(&self, id: Snowflake, key: Option<&FileKey>) -> Result<Guild, Error>;

    /// Setzt oder entfernt das Serverbanner und gibt die Gilde zurueck.
    ///
    /// Eine zweite Methode und nicht ein Parameter an [`GuildStore::update`]:
    /// Logo und Banner werden einzeln gesetzt und einzeln entfernt, und eine
    /// Methode mit zwei `Option<Option<FileKey>>` — aussen "anfassen oder
    /// nicht", innen "setzen oder entfernen" — waere an der Aufrufstelle
    /// nicht zu lesen.
    ///
    /// # Fehler
    ///
    /// Wie [`GuildStore::set_icon`].
    async fn set_banner(&self, id: Snowflake, key: Option<&FileKey>) -> Result<Guild, Error>;

    /// Setzt den Inhaber einer Gilde und gibt sie zurueck.
    ///
    /// Dass der neue Inhaber Mitglied ist, prueft der Dienst — der Speicher
    /// kann es, weil er die Mitgliedschaften kennt, aber dann stuende die
    /// Regel an zwei Stellen, und eine davon haette irgendwann eine andere.
    /// Der Hinweis steht hier, damit niemand den Speicher direkt hinter eine
    /// Route haengt: eine Gilde mit einem Inhaber, der nicht drin ist, ist
    /// eine, die niemand mehr verwalten kann.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn die Gilde nicht existiert;
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn set_owner(&self, id: Snowflake, owner_id: Snowflake) -> Result<Guild, Error>;

    /// Setzt die Serverregeln und gibt die Gilde zurueck.
    ///
    /// Eine eigene Methode und nicht ein dritter Parameter an
    /// [`GuildStore::update`]: dieselbe Begruendung wie bei
    /// [`GuildStore::set_banner`] — Regeln werden einzeln gesetzt und
    /// einzeln geleert, und `update` haette damit einen Parameter, den jeder
    /// Aufrufer mitschleppt, der nur den Namen aendert.
    ///
    /// Der Leerstring ist erlaubt und heisst „keine Regeln"; das ist der
    /// Weg, sie wieder abzuschaffen.
    ///
    /// # Fehler
    ///
    /// Wie [`GuildStore::set_owner`].
    async fn set_rules(&self, id: Snowflake, rules: &str) -> Result<Guild, Error>;

    /// Setzt oder entfernt den Timeout eines Mitglieds und gibt die
    /// Mitgliedschaft zurueck.
    ///
    /// `None` hebt ihn auf. **Kein** Loeschen und Wiederanlegen der Zeile:
    /// Rollen, Beitrittszeitpunkt und die Mitgliedschaft selbst bleiben
    /// stehen — das ist der ganze Unterschied zwischen einem Timeout und
    /// einem Kick.
    ///
    /// Dass der Zeitpunkt in der Zukunft liegt, prueft
    /// [`crate::model::check_timeout`] und nicht dieser Speicher: ein
    /// Timeout in der Vergangenheit ist keine unbrauchbare Zeile, sondern
    /// eine abgelaufene — der Speicher darf sie schreiben, der Dienst nimmt
    /// sie nicht an.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es die Mitgliedschaft nicht gibt;
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn set_timeout(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        until_ms: Option<u64>,
    ) -> Result<GuildMember, Error>;

    /// Loescht eine Gilde.
    ///
    /// Loescht auch alle Mitglieder. Kanaele und Nachrichten werden
    /// loeschen, bevor die Gilde selbst geloescht wird.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn die Gilde nicht existiert;
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn delete(&self, id: Snowflake) -> Result<Guild, Error>;

    /// Nimmt einen Nutzer auf und gibt die Mitgliedschaft zurueck.
    ///
    /// Idempotent: wer schon Mitglied ist, bekommt die vorhandene
    /// Mitgliedschaft samt ihrem urspruenglichen Beitrittszeitpunkt.
    ///
    /// Den Zeitpunkt setzt der Speicher, nicht der Dienst. Bei Sitzungen
    /// haengt das Ablaufen an einer einsteckbaren Uhr, weil es pruefbar sein
    /// muss, ohne im Test zu warten; an einem Beitrittsdatum laeuft nichts
    /// ab, und `DEFAULT now()` in derselben Transaktion wie die Zeile ist
    /// naeher an der Wahrheit als die Uhr eines anderen Prozesses.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn add_member(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<GuildMember, Error>;

    /// Die Mitgliedschaft eines Nutzers, falls es eine gibt.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn member(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Option<GuildMember>, Error>;

    /// Entfernt die Mitgliedschaft eines Nutzers.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn remove_member(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<(), Error>;

    /// Die Gilden eines Nutzers, aufsteigend nach ID.
    ///
    /// Das ist die Liste fuer `READY` und darum der eine Lesepfad, der bei
    /// jedem Verbindungsaufbau laeuft.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn for_user(&self, user_id: Snowflake) -> Result<Vec<Snowflake>, Error>;

    /// Die Mitglieder einer Gilde, aufsteigend nach `user_id`.
    ///
    /// Ohne Seitenweise. Das ist die Mitgliederliste der Oberflaeche, und
    /// eine Gilde mit einer Groesse, bei der das kippt, hat lange vorher
    /// andere Probleme — ein `before`/`limit` hier waere ein Mechanismus
    /// ohne Aufrufer. Mit den Mitgliederlisten in der Seitenleiste kommt er
    /// dazu.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn members(&self, guild_id: Snowflake) -> Result<Vec<GuildMember>, Error>;
}

/// Kanaele.
#[async_trait]
pub trait ChannelStore: Send + Sync + 'static {
    /// Legt einen Kanal an.
    ///
    /// # Fehler
    ///
    /// [`Error::Conflict`], wenn die ID schon vergeben ist;
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn insert(&self, channel: Channel) -> Result<(), Error>;

    /// Sucht einen Kanal nach ID.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn by_id(&self, id: Snowflake) -> Result<Option<Channel>, Error>;

    /// Aktualisiert einen Kanal.
    ///
    /// Die Gilde muss existieren. Der Kanal muss Mitglied der Gilde sein.
    /// Eine Kategorie darf nicht in einer anderen Kategorie stehen.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn Kanal oder Gilde fehlen;
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn update(
        &self,
        id: Snowflake,
        name: &str,
        topic: &str,
        position: i32,
        parent_id: Option<Snowflake>,
    ) -> Result<Channel, Error>;

    /// Setzt Stelle und Kategorie mehrerer Kanaele in einem Zug.
    ///
    /// In einem Zug, damit kein Zwischenzustand sichtbar wird: eine Folge
    /// einzelner Verschiebungen laeuft durch Zustaende, in denen zwei
    /// Kanaele dieselbe Stelle beanspruchen — und wer dazwischen liest,
    /// sieht eine Liste, die niemand so gemeint hat. Dieselbe Begruendung
    /// wie bei [`RoleStore::set_positions`], und darum derselbe Zuschnitt.
    ///
    /// Die Kategorie geht mit, weil ein Kanal in eine Kategorie zu ziehen
    /// dieselbe Handlung ist wie ihn zu verschieben: sie aendert die
    /// Stellen seiner neuen Nachbarn mit. Getrennt geschrieben waere genau
    /// der Zwischenzustand da, den dieser eine Schreibvorgang vermeidet.
    ///
    /// Kanaele, die es nicht gibt oder die zu einem anderen Server
    /// gehoeren, werden uebergangen. Dass es sie gibt, hat der Dienst schon
    /// geprueft — er muss dafuer ohnehin jeden Kanal laden, um die Rechte
    /// darin zu rechnen.
    ///
    /// Geprueft wird hier **nicht**, ob `parent_id` auf eine Kategorie
    /// zeigt: das tut `Chat::pruefe_eltern` fuer jeden Eintrag, und eine
    /// zweite Pruefung waere eine, die irgendwann anders entscheidet.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn set_positions(
        &self,
        guild_id: Snowflake,
        positions: &[ChannelPosition],
    ) -> Result<(), Error>;

    /// Loescht einen Kanal.
    ///
    /// Loescht auch die Nachrichten in diesem Kanal.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn der Kanal nicht existiert;
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn delete(&self, id: Snowflake) -> Result<Channel, Error>;

    /// Die Kanaele einer Gilde, nach `position` und dann nach ID.
    ///
    /// Nur Kanaele **mit** diesem Server. Ein Kanal ohne Server taucht hier
    /// nie auf — er gehoert in keine Kanalliste einer Gilde.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Channel>, Error>;

    /// Die Teilnehmer eines Kanals, aufsteigend nach ID.
    ///
    /// Bei einem Server-Kanal leer: er hat keine eigenen Teilnehmer, er hat
    /// die Mitglieder seines Servers.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn recipients(&self, channel_id: Snowflake) -> Result<Vec<Snowflake>, Error>;

    /// Ob ein Nutzer an diesem Kanal teilnimmt.
    ///
    /// Eigene Methode und nicht `recipients(..).contains(..)`: das ist die
    /// Pruefung auf dem Zugangspfad eines Kanals ohne Server, und sie soll
    /// eine Zeile lesen und nicht die ganze Teilnehmerliste.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn is_recipient(&self, channel_id: Snowflake, user_id: Snowflake) -> Result<bool, Error>;

    /// Nimmt einen Teilnehmer auf.
    ///
    /// Idempotent: wer schon teilnimmt, bleibt es, und es ist kein Fehler.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn add_recipient(&self, channel_id: Snowflake, user_id: Snowflake) -> Result<(), Error>;

    /// Entfernt einen Teilnehmer.
    ///
    /// Wer nicht teilnimmt, ist danach genauso nicht dabei — kein Fehler.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn remove_recipient(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<(), Error>;

    /// Alle Kanaele ohne Server, an denen ein Nutzer teilnimmt.
    ///
    /// Aufsteigend nach ID, also aelteste zuerst; eine Sortierung nach der
    /// letzten Nachricht braucht einen Lesezustand, den es noch nicht gibt.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn dm_for_user(&self, user_id: Snowflake) -> Result<Vec<Channel>, Error>;

    /// Der 1:1-Kanal zwischen genau diesen zwei, falls es ihn gibt.
    ///
    /// „Genau diese zwei" heisst: Art [`crate::ChannelKind::Dm`] und die
    /// Teilnehmermenge ist exakt `{a, b}`. Ein Gruppen-Kanal, in dem beide
    /// vorkommen, ist ausdruecklich **nicht** gemeint — sonst wuerde ein
    /// zweites Anlegen eine bestehende Gruppe zurueckgeben.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn find_dm(&self, a: Snowflake, b: Snowflake) -> Result<Option<Channel>, Error>;

    // ── Persoenliche Einstellungen je Nutzer und Kanal ──────────────────
    //
    // Hier und nicht in einem eigenen Trait, und das ist eine Entscheidung
    // gegen das naheliegende: `channel_settings` ist eine Tabelle fuer sich,
    // also waere `ChannelSettingsStore` die saubere Linie. Zwei Gruende
    // dagegen, und der zweite ist der schwerere.
    //
    // Erstens ist `channel_settings (user_id, channel_id, …)` dieselbe Art
    // Tabelle wie `channel_recipients (channel_id, user_id)` — ein Paar aus
    // Kanal und Nutzer, bloss in der anderen Leserichtung —, und die steht
    // hier. Ein eigener Trait fuer die eine und nicht fuer die andere waere
    // eine Grenze ohne Regel dahinter.
    //
    // Zweitens kostet ein fuenfter Speicher mehr als diese drei Methoden
    // wert sind: er muesste durch `Chat::new`, durch `PgStore`, durch den
    // Zustand der REST-Schicht und durch jeden Testaufbau gefaedelt werden.
    // Und beide Wege, die ihn brauchen, gehen vorher durch
    // `Chat::channel_access` — also ohnehin durch diesen Speicher.
    //
    // Verworfen bleibt der eigene Trait als der Weg, der richtig wird, sobald
    // mehr als eine Einstellung hier liegt: „aus meiner Liste nehmen",
    // Benachrichtigungsstufen, ein eigener Lesezustand. Dann ist es nicht
    // mehr ein Anhang am Kanal, sondern ein Gegenstand.

    /// Setzt die Stummschaltung eines Nutzers fuer einen Kanal.
    ///
    /// Idempotent: zweimal dasselbe zu setzen ergibt dieselbe eine Zeile.
    /// Zurueck kommt, was danach gilt.
    ///
    /// Der Speicher prueft **nicht**, ob der Nutzer den Kanal sehen darf —
    /// das tut [`crate::Chat::set_channel_muted`] mit
    /// `Chat::channel_access`. Hier steht der Hinweis, damit niemand den
    /// Speicher direkt fuer einen Zugangspfad benutzt.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn set_muted(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
        muted: bool,
    ) -> Result<ChannelSettings, Error>;

    /// Die Kanaele, die ein Nutzer stummgeschaltet hat, aufsteigend nach ID.
    ///
    /// Nur die stummen und nicht alle Zeilen: eine Zeile mit `muted = false`
    /// sagt dasselbe wie keine Zeile, und sie mitzugeben hiesse, dem Client
    /// die Unterscheidung „nicht stumm" gegen „nichts eingestellt"
    /// aufzumachen, die es nicht gibt.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn muted_channels(&self, user_id: Snowflake) -> Result<Vec<Snowflake>, Error>;

    /// Was fuer einen Nutzer in einem Kanal gilt.
    ///
    /// Gibt [`ChannelSettings`] und nicht `Option<ChannelSettings>`: keine
    /// Zeile heisst „nicht stummgeschaltet" und nicht „unbekannt", also ist
    /// die Vorgabe die Antwort. Die Begruendung steht an
    /// [`ChannelSettings::vorgabe`].
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn settings(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<ChannelSettings, Error>;
}

/// Nachrichten.
#[async_trait]
pub trait MessageStore: Send + Sync + 'static {
    /// Schreibt eine Nachricht und gibt zurueck, was nun gespeichert ist.
    ///
    /// Idempotent ueber `nonce`: dieselbe Kennung desselben Autors im selben
    /// Kanal ergibt keine zweite Nachricht, sondern die vorhandene — mit
    /// deren ID, nicht der neu erzeugten. Das ist der Grund, warum die
    /// Methode nicht `()` zurueckgibt.
    ///
    /// Ein Client, dessen Antwort im Netz verloren geht, wiederholt den
    /// Aufruf. Ohne diese Zusage steht die Nachricht dann zweimal im Kanal,
    /// und das ist der klassische Fehler jedes Chats.
    ///
    /// Die **Anhaenge** gehen mit, und zwar in einem Vorgang: eine
    /// Nachricht, deren Anhaenge auf dem Weg verloren gegangen sind, zeigt
    /// einen Text, den niemand geschrieben hat — oder, bei leerem Text, gar
    /// nichts. In PostgreSQL ist das eine Transaktion. Die Reihenfolge der
    /// Liste ist die gespeicherte Reihenfolge; jeder Lesepfad gibt sie so
    /// zurueck, wie sie hereinkam.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn insert(&self, message: Message) -> Result<Message, Error>;

    /// Sucht eine Nachricht nach ID.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn by_id(&self, id: Snowflake) -> Result<Option<Message>, Error>;

    /// Eine Seite aus einem Kanal, **immer neueste zuerst**.
    ///
    /// Die Richtung der Antwort haengt nicht davon ab, ob `before` oder
    /// `after` gesetzt war: `after` waehlt die aeltesten Nachrichten hinter
    /// einer ID — das ist der Nachholpfad nach einem Verbindungsabbruch —,
    /// liefert sie aber in derselben Ordnung wie jede andere Seite.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn page(&self, channel_id: Snowflake, page: Page) -> Result<Vec<Message>, Error>;

    /// Loescht alle Nachrichten eines Kanals.
    async fn delete_for_channel(&self, channel_id: Snowflake) -> Result<u64, Error>;

    /// Pinnt eine Nachricht an oder loest sie, und gibt zurueck, was nun
    /// gespeichert ist.
    ///
    /// Idempotent: zweimal dasselbe zu setzen ergibt dieselbe Nachricht.
    ///
    /// Dass die Nachricht wirklich in dem Kanal liegt, in dem der Aufrufer
    /// Zugang hat, prueft **nicht** diese Methode, sondern
    /// [`crate::Chat::pin_message`] — hier kommt nur eine Nachrichten-ID
    /// herein, und der Kanal daran ist der, in dem sie steht, nicht der, den
    /// der Aufrufer meinte. Der Hinweis steht hier, damit niemand den
    /// Speicher direkt hinter eine Route haengt.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es die Nachricht nicht gibt;
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn set_pinned(&self, message_id: Snowflake, pinned: bool) -> Result<Message, Error>;

    /// Die angepinnten Nachrichten eines Kanals, **neueste zuerst**.
    ///
    /// Dieselbe Ordnung wie jede Seite, und nach der ID der Nachricht und
    /// nicht nach dem Zeitpunkt des Pinnens: den gibt es nicht, weil es
    /// keine `pins`-Tabelle gibt, die ihn tragen koennte. Die Begruendung
    /// steht an [`crate::Message::pinned`].
    ///
    /// Ohne Seitenangabe, anders als [`MessageStore::page`]: die Pins eines
    /// Kanals sind eine Handvoll und werden als Ganzes angezeigt. Kaeme eine
    /// Grenze dafuer, waere sie dieselbe wie bei Discord, und die steht dann
    /// im Modell und nicht hier.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn pins(&self, channel_id: Snowflake) -> Result<Vec<Message>, Error>;

    /// Ob diese Datei als Anhang **in diesem Kanal** haengt.
    ///
    /// Die Frage, die vor dem Ausstellen einer signierten Adresse steht —
    /// und sie ist mit Absicht nach dem **Kanal** und nicht nach einer
    /// Anhang-ID gestellt. Der Grund ist der inhaltsadressierte Speicher:
    /// derselbe Schluessel kann an vielen Nachrichten in vielen Kanaelen
    /// haengen, und wer eine Adresse bekommen will, hat ein Recht in genau
    /// einem Kanal. Gefragt ist also „darf dieser Nutzer diese Bytes
    /// **hier** lesen", und nicht „gibt es diesen Anhang".
    ///
    /// Ein `bool` und nicht der Anhang selbst: der Aufrufer hat ihn schon
    /// (er kam mit der Nachricht), und was er braucht, ist die Erlaubnis.
    /// Eine Methode, die die Zeile zurueckgibt, waere die Einladung, den
    /// Dateinamen aus ihr und nicht aus der Nachricht zu nehmen — und damit
    /// eine zweite Quelle dafuer.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn attachment_in_channel(
        &self,
        channel_id: Snowflake,
        file_key: &FileKey,
    ) -> Result<bool, Error>;
}

/// Freundschaften und Blocks.
///
/// Die Methoden sind auf die **Uebergaenge** zugeschnitten und nicht auf
/// einzelne Zeilen. Das ist der ganze Punkt: eine Beziehung sind zwei
/// Zeilen, eine pro Richtung, und sie muessen im Takt bleiben. Gaebe es hier
/// ein `insert(Relationship)` und ein `update(..)`, muesste jeder Aufrufer
/// daran denken, beide Richtungen zu schreiben — und genau das vergisst
/// irgendwann einer. So gibt es je Uebergang **eine** Methode, und die
/// Verantwortung liegt an einer Stelle.
///
/// In PostgreSQL laufen die mehrzeiligen Uebergaenge in **einer**
/// Transaktion. Eine halbe Freundschaft — einer sieht einen Freund, der
/// andere eine offene Anfrage — ist ein Zustand, aus dem keine Seite
/// herauskommt: wer annehmen will, hat nichts anzunehmen, und wer entfernen
/// will, entfernt nur seine eigene Zeile.
#[async_trait]
pub trait RelationshipStore: Send + Sync + 'static {
    /// Alle Beziehungen eines Nutzers, aufsteigend nach `other_id`.
    ///
    /// Das ist die Liste fuer die Reiter „Freunde", „Ausstehend" und
    /// „Blockiert": alle vier Zustaende in einer Abfrage, weil der Client sie
    /// ohnehin zusammen anzeigt und drei Abfragen dieselben Zeilen dreimal
    /// lesen wuerden.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn for_user(&self, user_id: Snowflake) -> Result<Vec<Relationship>, Error>;

    /// Die Zeile, die `a` gehoert — also `a`s Sicht auf `b`.
    ///
    /// Nicht „die Beziehung zwischen beiden": die gibt es als einzelnes Ding
    /// nicht, nur zwei Sichten darauf. Welche gemeint ist, steht in der
    /// Reihenfolge der Parameter.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn between(&self, a: Snowflake, b: Snowflake) -> Result<Option<Relationship>, Error>;

    /// Stellt eine Anfrage und schreibt **beide** Zeilen.
    ///
    /// `from` bekommt [`RelationshipState::PendingOutgoing`], `to` bekommt
    /// [`RelationshipState::PendingIncoming`]. Zurueck kommt die Zeile von
    /// `from` — das ist die, die der Aufrufer dem Fragenden antwortet.
    ///
    /// Idempotent ueber den Zustand: stehen die Zeilen schon so da, bleibt
    /// es dabei. Ein vorhandener anderer Zustand wird ueberschrieben; wann
    /// das erlaubt ist, entscheidet der Dienst und nicht der Speicher.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn request(&self, from: Snowflake, to: Snowflake) -> Result<Relationship, Error>;

    /// Nimmt eine Anfrage an und setzt **beide** Zeilen auf
    /// [`RelationshipState::Friend`].
    ///
    /// Zurueck kommt die Zeile von `user_id`. Dass dort vorher eine
    /// eingehende Anfrage stand, prueft der Dienst.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es die Beziehung nicht gibt;
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn accept(&self, user_id: Snowflake, other_id: Snowflake) -> Result<Relationship, Error>;

    /// Loescht **beide** Zeilen.
    ///
    /// Deckt drei Dinge ab, die derselbe Vorgang sind: eine Anfrage
    /// ablehnen, eine eigene Anfrage zuruecknehmen, eine Freundschaft
    /// beenden. Danach gibt es keine Beziehung mehr, und mehr unterscheiden
    /// sich die drei im Speicher nicht. Drei Methoden dafuer waeren drei
    /// Stellen, an denen jemand eine der beiden Richtungen vergessen kann —
    /// und der Zustand, der dabei entsteht, ist der, aus dem keine Seite
    /// herauskommt.
    ///
    /// Wer nicht in Beziehung stand, ist danach genauso ohne — kein Fehler.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn remove(&self, a: Snowflake, b: Snowflake) -> Result<(), Error>;

    /// Blockiert: setzt die Zeile von `user_id` auf
    /// [`RelationshipState::Blocked`] und **loescht** die Gegenzeile.
    ///
    /// Die Gegenzeile wird geloescht und nicht auf „blockiert von" gesetzt,
    /// weil es diesen Zustand nicht gibt und nicht geben soll: dem
    /// Blockierten in seiner Liste eine Zeile zu zeigen waere genau die
    /// Auskunft, die ein Block verhindert. Er sieht, dass die Freundschaft
    /// weg ist — nicht, warum.
    ///
    /// Eine Ausnahme: ist die Gegenzeile **selbst** ein `Blocked`, bleibt
    /// sie stehen. Ein Block gehoert dem, der ihn gesetzt hat; ihn vom Block
    /// des anderen loeschen zu lassen hiesse, dass wer zweiter blockiert,
    /// den ersten stillschweigend entsperrt — und damit koennte ein
    /// Blockierter durch Blocken und Entblocken den Block gegen sich
    /// aufheben. Ein gegenseitiger Block sind zwei einseitige Zeilen.
    ///
    /// Dass ein Block in **beide** Richtungen wirkt, ist eine Fachregel und
    /// steht im Dienst, nicht hier: der Speicher kennt nur Zeilen, und
    /// [`RelationshipStore::is_blocked_either_way`] ist das Werkzeug dafuer.
    ///
    /// Idempotent: zweimal blockieren ergibt dieselbe eine Zeile.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn block(&self, user_id: Snowflake, other_id: Snowflake) -> Result<Relationship, Error>;

    /// Hebt einen Block auf: loescht **nur** die Zeile von `user_id`, und
    /// nur, wenn sie [`RelationshipState::Blocked`] ist.
    ///
    /// Eigene Methode und nicht [`RelationshipStore::remove`], obwohl beide
    /// loeschen: `remove` nimmt **beide** Zeilen, und bei einem
    /// gegenseitigen Block waere die zweite der Block des anderen. Wer
    /// seinen Block zuruecknimmt, nimmt nicht den des anderen mit.
    ///
    /// Dass die Zeile ein Block sein muss, prueft diese Methode selbst und
    /// nicht nur der Dienst: sonst waere sie der zweite Weg, auf dem eine
    /// Freundschaft verschwindet, und der eine Weg dafuer ist `remove`.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es keinen Block dieses Nutzers gegen den
    /// anderen gibt; [`Error::Internal`] bei Speicherfehlern.
    async fn unblock(&self, user_id: Snowflake, other_id: Snowflake) -> Result<(), Error>;

    /// Ob einer der beiden den anderen blockiert hat.
    ///
    /// Die Pruefung, die der Dienst vor jeder Anfrage und spaeter vor jeder
    /// Direktnachricht fuehrt. Eine Methode und nicht zwei
    /// [`RelationshipStore::between`]-Aufrufe: so ist es in PostgreSQL eine
    /// Abfrage, und der Aufrufer kann nicht die eine Richtung pruefen und
    /// die andere vergessen.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn is_blocked_either_way(&self, a: Snowflake, b: Snowflake) -> Result<bool, Error>;
}

/// Rollen und ihre Zuweisungen.
///
/// Rollen und Zuweisungen stehen in **einem** Trait und nicht in zwei: eine
/// Zuweisung ohne Rolle gibt es nicht, und beide liegen in derselben
/// Datenbank hinter demselben Fremdschluessel. Zwei Interfaces waeren zwei
/// Transaktionsraeume fuer eine Tatsache.
#[async_trait]
pub trait RoleStore: Send + Sync + 'static {
    /// Legt eine Rolle an.
    ///
    /// # Fehler
    ///
    /// [`Error::Conflict`], wenn die ID schon vergeben ist;
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn insert(&self, role: Role) -> Result<(), Error>;

    /// Sucht eine Rolle in dieser Gilde.
    ///
    /// Die Gilde steht mit in der Anfrage, obwohl die ID allein eindeutig
    /// waere: eine Rollen-ID aus einem fremden Server darf hier nicht
    /// zufaellig treffen, und der Aufrufer soll das nicht selbst
    /// nachpruefen muessen.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn by_id(&self, guild_id: Snowflake, id: Snowflake) -> Result<Option<Role>, Error>;

    /// Alle Rollen einer Gilde, aufsteigend nach `position`, dann `id`.
    ///
    /// `@everyone` ist dabei und sitzt auf 0.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Role>, Error>;

    /// Ersetzt Name, Farbe, Position und Rechte.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es die Rolle in dieser Gilde nicht gibt;
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn update(&self, role: Role) -> Result<(), Error>;

    /// Loescht eine Rolle und gibt zurueck, ob es sie gab.
    ///
    /// Die Zuweisungen dieser Rolle gehen mit — das traegt in PostgreSQL der
    /// Fremdschluessel von `member_roles`. Ihre Kanal-Ueberschreibungen
    /// gehen **nicht** mit: `channel_overwrites.target_id` kann keinen
    /// Fremdschluessel haben, weil das Ziel je nach Art in zwei
    /// verschiedenen Tabellen steht. Die raeumt
    /// [`OverwriteStore::delete_for_target`] weg, und der Dienst ruft beides.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn delete(&self, guild_id: Snowflake, id: Snowflake) -> Result<bool, Error>;

    /// Setzt Positionen in einem Zug.
    ///
    /// In einem Zug, damit kein Zwischenzustand sichtbar wird: eine Folge
    /// einzelner Verschiebungen laeuft durch Zustaende, in denen zwei Rollen
    /// dieselbe Position haben — und wer dazwischen liest, sieht eine
    /// Hierarchie, die niemand so gemeint hat.
    ///
    /// Rollen, die es nicht gibt oder die zu einer anderen Gilde gehoeren,
    /// werden uebergangen. Dass es sie gibt, hat der Dienst schon geprueft —
    /// er muss dafuer ohnehin jede Position gegen den Rang des Handelnden
    /// halten.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn set_positions(
        &self,
        guild_id: Snowflake,
        positions: &[(Snowflake, i32)],
    ) -> Result<(), Error>;

    /// Gibt einem Mitglied eine Rolle. Idempotent.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern — darunter der Fall, dass es
    /// die Mitgliedschaft oder die Rolle nicht gibt. Beides prueft der
    /// Dienst vorher; schlaegt es hier zu, ist es ein Wettlauf und keine
    /// Eingabe, die sich beheben laesst.
    async fn assign(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        role_id: Snowflake,
    ) -> Result<(), Error>;

    /// Nimmt einem Mitglied eine Rolle und gibt zurueck, ob sie dran war.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn unassign(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        role_id: Snowflake,
    ) -> Result<bool, Error>;

    /// Die Rollen eines Mitglieds **ohne** `@everyone`, aufsteigend nach
    /// `position`, dann `id`.
    ///
    /// Ohne `@everyone`, weil die Standardrolle implizit ist: sie hat keine
    /// Zuweisung, und wer sie hier mitlieferte, haette sie in der einen
    /// Liste doppelt und in der anderen nicht.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn of_member(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<Vec<Role>, Error>;

    /// Die Zuweisungen aller Mitglieder einer Gilde als `(user_id, role_id)`,
    /// aufsteigend.
    ///
    /// Das ist die Mitgliederliste mit ihren Rollen-Chips in **einer**
    /// Abfrage. Je Mitglied einmal [`RoleStore::of_member`] waere eine
    /// Datenbankrunde je Zeile.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn assignments(&self, guild_id: Snowflake) -> Result<Vec<(Snowflake, Snowflake)>, Error>;
}

/// Kanal-Ueberschreibungen.
#[async_trait]
pub trait OverwriteStore: Send + Sync + 'static {
    /// Legt eine Ueberschreibung an oder ersetzt sie.
    ///
    /// Anlegen und Ersetzen in einer Methode, weil der Aufrufer den
    /// Unterschied nicht kennt und nicht kennen soll: eine Ueberschreibung
    /// ist der Zustand „in diesem Kanal gilt fuer dieses Ziel das" und nicht
    /// eine Reihe von Aenderungen daran.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn put(&self, overwrite: Overwrite) -> Result<(), Error>;

    /// Loescht eine Ueberschreibung und gibt zurueck, ob es sie gab.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn delete(
        &self,
        channel_id: Snowflake,
        kind: OverwriteKind,
        target_id: Snowflake,
    ) -> Result<bool, Error>;

    /// Die Ueberschreibungen eines Kanals.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn for_channel(&self, channel_id: Snowflake) -> Result<Vec<Overwrite>, Error>;

    /// Loescht alle Ueberschreibungen einer Gilde, die auf dieses Ziel
    /// zeigen, und gibt zurueck, wie viele es waren.
    ///
    /// Zum Aufraeumen, wenn eine Rolle verschwindet oder ein Mitglied die
    /// Gilde verlaesst. Die Gilde steht mit in der Anfrage, weil
    /// `channel_overwrites` keine Gildenspalte hat — gefunden werden die
    /// Zeilen ueber `channels.guild_id`.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn delete_for_target(
        &self,
        guild_id: Snowflake,
        kind: OverwriteKind,
        target_id: Snowflake,
    ) -> Result<u64, Error>;
}

/// Sperren je Server.
///
/// Ein eigener Trait und kein Anhang am [`GuildStore`], anders als bei den
/// Kanaleinstellungen am [`ChannelStore`] — und der Unterschied ist die
/// Leserichtung. Eine Kanaleinstellung wird **immer** mit dem Kanal
/// gebraucht, also auf demselben Pfad; eine Sperre wird auf zwei ganz
/// verschiedenen gebraucht: einmal bei jedem Beitritt (eine Zeile, nach ihr
/// wird gefragt) und einmal in der Verwaltungsoberflaeche (die ganze Liste,
/// die sonst niemand oeffnet). Der [`GuildStore`] hat schon elf Methoden; vier
/// weitere fuer eine Tabelle, die mit Gilden und Mitgliedern nichts teilt
/// ausser dem Fremdschluessel, waeren der Punkt, an dem er alles ist.
#[async_trait]
pub trait BanStore: Send + Sync + 'static {
    /// Legt eine Sperre an oder ersetzt sie.
    ///
    /// Ersetzt heisst: derselbe Nutzer, neuer Grund, neuer Urheber, neuer
    /// Zeitpunkt. Anlegen und Ersetzen in einer Methode, weil der Aufrufer
    /// den Unterschied nicht kennt und nicht kennen soll — dieselbe
    /// Entscheidung wie bei [`OverwriteStore::put`]: eine Sperre ist der
    /// Zustand „dieser Nutzer kommt hier nicht herein" und nicht eine Reihe
    /// von Aenderungen daran.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern — darunter der Fall, dass es
    /// den Server oder den Nutzer nicht gibt.
    async fn insert(&self, ban: Ban) -> Result<(), Error>;

    /// Die Sperre eines Nutzers in diesem Server, falls es eine gibt.
    ///
    /// Das ist die Pruefung in [`crate::Chat::join_guild`] und damit der
    /// eine Lesepfad, der bei jedem Beitritt laeuft.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn by_id(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<Option<Ban>, Error>;

    /// Die Sperren eines Servers, **neueste zuerst**.
    ///
    /// Ohne Seitenweise, wie [`GuildStore::members`] und mit demselben
    /// Vorbehalt: das ist die Liste einer Verwaltungsoberflaeche, und ein
    /// `before`/`limit` hier waere heute ein Mechanismus ohne Aufrufer.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Ban>, Error>;

    /// Hebt eine Sperre auf und gibt zurueck, ob es sie gab.
    ///
    /// `false` ist kein Fehler: Entbannen ist idempotent, und wer nicht
    /// gesperrt war, ist danach genauso frei. Der Aufrufer darf daraus einen
    /// `404` machen, wenn er will — aber er muss nicht, und der Speicher
    /// entscheidet es nicht fuer ihn.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn delete(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<bool, Error>;
}

/// Einladungslinks.
#[async_trait]
pub trait InviteStore: Send + Sync + 'static {
    /// Legt eine Einladung an.
    ///
    /// # Fehler
    ///
    /// [`Error::Conflict`], wenn der Code schon vergeben ist — bei 40 Bit
    /// aus dem CSPRNG ist das kein Fall, mit dem jemand rechnet, und darum
    /// genau der, den niemand still verschlucken soll;
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn insert(&self, invite: Invite) -> Result<(), Error>;

    /// Sucht eine Einladung nach ihrem Code.
    ///
    /// Gibt sie zurueck, **auch wenn sie abgelaufen oder aufgebraucht ist**:
    /// das ist die Form fuer die Verwaltungsliste und fuer die Vorschau, und
    /// ob sie noch gilt, entscheidet [`Invite::valid_at`]. Fuer den
    /// **Beitritt** ist das die falsche Methode — dafuer gibt es
    /// [`InviteStore::consume`], und warum, steht dort.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn by_code(&self, code: &str) -> Result<Option<Invite>, Error>;

    /// Die Einladungen eines Servers, **neueste zuerst**.
    ///
    /// Auch die aufgebrauchten und abgelaufenen. Eine aufgebrauchte
    /// Einladung wird nicht geloescht — so sieht ein Verwalter in der
    /// Liste, dass sein Link benutzt wurde, statt dass er verschwindet.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Invite>, Error>;

    /// Widerruft eine Einladung und gibt zurueck, ob es sie gab.
    ///
    /// Hier **wird** geloescht, anders als beim Aufbrauchen: ein Widerruf
    /// ist die Aussage „diesen Link soll es nicht mehr geben", und eine
    /// widerrufene Einladung in der Liste stehen zu lassen waere ein
    /// Eintrag, an dem niemand sieht, ob er noch wirkt.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn delete(&self, code: &str) -> Result<bool, Error>;

    /// Verbraucht eine Verwendung — **pruefend und erhoehend in einem
    /// Schritt**.
    ///
    /// `None` heisst: es gibt sie nicht, sie ist abgelaufen oder sie ist
    /// aufgebraucht. Die drei Faelle fallen zusammen, weil der Aufrufer auf
    /// alle drei dieselbe Antwort gibt (`404`) und eine Unterscheidung ein
    /// Orakel darueber waere, welche Codes es einmal gab.
    ///
    /// Zurueck kommt der Zustand **nach** dem Erhoehen — ein Verwalter soll
    /// sehen, dass der Link gerade benutzt wurde, und der Aufrufer braucht
    /// den Server, in den die Einladung fuehrt.
    ///
    /// Warum nicht [`InviteStore::by_code`] lesen, [`Invite::valid_at`]
    /// fragen und dann erhoehen: zwei Beitritte im selben Augenblick lesen
    /// beide `uses = 4` bei `max_uses = 5`, beide bestehen die Pruefung, und
    /// beide erhoehen — der Link traegt danach sechs Mitglieder. In **einem**
    /// `UPDATE … WHERE uses < max_uses` kann das nicht passieren, und darum
    /// ist das hier eine Methode und nicht eine Regel, an die sich jeder
    /// Aufrufer halten muss.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn consume(&self, code: &str, jetzt_ms: u64) -> Result<Option<Invite>, Error>;
}

// Ein geteilter Speicher ist der Normalfall. Ohne diese Weiterleitungen
// muesste jeder Aufrufer ihn in einen eigenen Typ wickeln.
#[async_trait]
impl<T: GuildStore> GuildStore for std::sync::Arc<T> {
    async fn insert(&self, guild: Guild) -> Result<(), Error> {
        (**self).insert(guild).await
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<Guild>, Error> {
        (**self).by_id(id).await
    }

    async fn update(&self, id: Snowflake, name: &str, description: &str) -> Result<Guild, Error> {
        (**self).update(id, name, description).await
    }

    async fn set_icon(&self, id: Snowflake, key: Option<&FileKey>) -> Result<Guild, Error> {
        (**self).set_icon(id, key).await
    }

    async fn set_banner(&self, id: Snowflake, key: Option<&FileKey>) -> Result<Guild, Error> {
        (**self).set_banner(id, key).await
    }

    async fn set_owner(&self, id: Snowflake, owner_id: Snowflake) -> Result<Guild, Error> {
        (**self).set_owner(id, owner_id).await
    }

    async fn set_rules(&self, id: Snowflake, rules: &str) -> Result<Guild, Error> {
        (**self).set_rules(id, rules).await
    }

    async fn set_timeout(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        until_ms: Option<u64>,
    ) -> Result<GuildMember, Error> {
        (**self).set_timeout(guild_id, user_id, until_ms).await
    }

    async fn delete(&self, id: Snowflake) -> Result<Guild, Error> {
        (**self).delete(id).await
    }

    async fn add_member(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<GuildMember, Error> {
        (**self).add_member(guild_id, user_id).await
    }

    async fn member(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Option<GuildMember>, Error> {
        (**self).member(guild_id, user_id).await
    }

    async fn remove_member(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<(), Error> {
        (**self).remove_member(guild_id, user_id).await
    }

    async fn for_user(&self, user_id: Snowflake) -> Result<Vec<Snowflake>, Error> {
        (**self).for_user(user_id).await
    }

    async fn members(&self, guild_id: Snowflake) -> Result<Vec<GuildMember>, Error> {
        (**self).members(guild_id).await
    }
}

#[async_trait]
impl<T: ChannelStore> ChannelStore for std::sync::Arc<T> {
    async fn insert(&self, channel: Channel) -> Result<(), Error> {
        (**self).insert(channel).await
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<Channel>, Error> {
        (**self).by_id(id).await
    }

    async fn update(
        &self,
        id: Snowflake,
        name: &str,
        topic: &str,
        position: i32,
        parent_id: Option<Snowflake>,
    ) -> Result<Channel, Error> {
        (**self).update(id, name, topic, position, parent_id).await
    }

    async fn set_positions(
        &self,
        guild_id: Snowflake,
        positions: &[ChannelPosition],
    ) -> Result<(), Error> {
        (**self).set_positions(guild_id, positions).await
    }

    async fn delete(&self, id: Snowflake) -> Result<Channel, Error> {
        (**self).delete(id).await
    }

    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Channel>, Error> {
        (**self).for_guild(guild_id).await
    }

    async fn recipients(&self, channel_id: Snowflake) -> Result<Vec<Snowflake>, Error> {
        (**self).recipients(channel_id).await
    }

    async fn is_recipient(&self, channel_id: Snowflake, user_id: Snowflake) -> Result<bool, Error> {
        (**self).is_recipient(channel_id, user_id).await
    }

    async fn add_recipient(&self, channel_id: Snowflake, user_id: Snowflake) -> Result<(), Error> {
        (**self).add_recipient(channel_id, user_id).await
    }

    async fn remove_recipient(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<(), Error> {
        (**self).remove_recipient(channel_id, user_id).await
    }

    async fn dm_for_user(&self, user_id: Snowflake) -> Result<Vec<Channel>, Error> {
        (**self).dm_for_user(user_id).await
    }

    async fn find_dm(&self, a: Snowflake, b: Snowflake) -> Result<Option<Channel>, Error> {
        (**self).find_dm(a, b).await
    }

    async fn set_muted(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
        muted: bool,
    ) -> Result<ChannelSettings, Error> {
        (**self).set_muted(channel_id, user_id, muted).await
    }

    async fn muted_channels(&self, user_id: Snowflake) -> Result<Vec<Snowflake>, Error> {
        (**self).muted_channels(user_id).await
    }

    async fn settings(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<ChannelSettings, Error> {
        (**self).settings(channel_id, user_id).await
    }
}

#[async_trait]
impl<T: MessageStore> MessageStore for std::sync::Arc<T> {
    async fn insert(&self, message: Message) -> Result<Message, Error> {
        (**self).insert(message).await
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<Message>, Error> {
        (**self).by_id(id).await
    }

    async fn page(&self, channel_id: Snowflake, page: Page) -> Result<Vec<Message>, Error> {
        (**self).page(channel_id, page).await
    }

    async fn delete_for_channel(&self, channel_id: Snowflake) -> Result<u64, Error> {
        (**self).delete_for_channel(channel_id).await
    }

    async fn set_pinned(&self, message_id: Snowflake, pinned: bool) -> Result<Message, Error> {
        (**self).set_pinned(message_id, pinned).await
    }

    async fn pins(&self, channel_id: Snowflake) -> Result<Vec<Message>, Error> {
        (**self).pins(channel_id).await
    }

    async fn attachment_in_channel(
        &self,
        channel_id: Snowflake,
        file_key: &FileKey,
    ) -> Result<bool, Error> {
        (**self).attachment_in_channel(channel_id, file_key).await
    }
}

#[async_trait]
impl<T: RelationshipStore> RelationshipStore for std::sync::Arc<T> {
    async fn for_user(&self, user_id: Snowflake) -> Result<Vec<Relationship>, Error> {
        (**self).for_user(user_id).await
    }

    async fn between(&self, a: Snowflake, b: Snowflake) -> Result<Option<Relationship>, Error> {
        (**self).between(a, b).await
    }

    async fn request(&self, from: Snowflake, to: Snowflake) -> Result<Relationship, Error> {
        (**self).request(from, to).await
    }

    async fn accept(&self, user_id: Snowflake, other_id: Snowflake) -> Result<Relationship, Error> {
        (**self).accept(user_id, other_id).await
    }

    async fn remove(&self, a: Snowflake, b: Snowflake) -> Result<(), Error> {
        (**self).remove(a, b).await
    }

    async fn block(&self, user_id: Snowflake, other_id: Snowflake) -> Result<Relationship, Error> {
        (**self).block(user_id, other_id).await
    }

    async fn unblock(&self, user_id: Snowflake, other_id: Snowflake) -> Result<(), Error> {
        (**self).unblock(user_id, other_id).await
    }

    async fn is_blocked_either_way(&self, a: Snowflake, b: Snowflake) -> Result<bool, Error> {
        (**self).is_blocked_either_way(a, b).await
    }
}

#[async_trait]
impl<T: RoleStore> RoleStore for std::sync::Arc<T> {
    async fn insert(&self, role: Role) -> Result<(), Error> {
        (**self).insert(role).await
    }

    async fn by_id(&self, guild_id: Snowflake, id: Snowflake) -> Result<Option<Role>, Error> {
        (**self).by_id(guild_id, id).await
    }

    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Role>, Error> {
        (**self).for_guild(guild_id).await
    }

    async fn update(&self, role: Role) -> Result<(), Error> {
        (**self).update(role).await
    }

    async fn delete(&self, guild_id: Snowflake, id: Snowflake) -> Result<bool, Error> {
        (**self).delete(guild_id, id).await
    }

    async fn set_positions(
        &self,
        guild_id: Snowflake,
        positions: &[(Snowflake, i32)],
    ) -> Result<(), Error> {
        (**self).set_positions(guild_id, positions).await
    }

    async fn assign(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        role_id: Snowflake,
    ) -> Result<(), Error> {
        (**self).assign(guild_id, user_id, role_id).await
    }

    async fn unassign(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        role_id: Snowflake,
    ) -> Result<bool, Error> {
        (**self).unassign(guild_id, user_id, role_id).await
    }

    async fn of_member(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<Vec<Role>, Error> {
        (**self).of_member(guild_id, user_id).await
    }

    async fn assignments(&self, guild_id: Snowflake) -> Result<Vec<(Snowflake, Snowflake)>, Error> {
        (**self).assignments(guild_id).await
    }
}

#[async_trait]
impl<T: OverwriteStore> OverwriteStore for std::sync::Arc<T> {
    async fn put(&self, overwrite: Overwrite) -> Result<(), Error> {
        (**self).put(overwrite).await
    }

    async fn delete(
        &self,
        channel_id: Snowflake,
        kind: OverwriteKind,
        target_id: Snowflake,
    ) -> Result<bool, Error> {
        (**self).delete(channel_id, kind, target_id).await
    }

    async fn for_channel(&self, channel_id: Snowflake) -> Result<Vec<Overwrite>, Error> {
        (**self).for_channel(channel_id).await
    }

    async fn delete_for_target(
        &self,
        guild_id: Snowflake,
        kind: OverwriteKind,
        target_id: Snowflake,
    ) -> Result<u64, Error> {
        (**self).delete_for_target(guild_id, kind, target_id).await
    }
}

#[async_trait]
impl<T: BanStore> BanStore for std::sync::Arc<T> {
    async fn insert(&self, ban: Ban) -> Result<(), Error> {
        (**self).insert(ban).await
    }

    async fn by_id(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<Option<Ban>, Error> {
        (**self).by_id(guild_id, user_id).await
    }

    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Ban>, Error> {
        (**self).for_guild(guild_id).await
    }

    async fn delete(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<bool, Error> {
        (**self).delete(guild_id, user_id).await
    }
}

#[async_trait]
impl<T: InviteStore> InviteStore for std::sync::Arc<T> {
    async fn insert(&self, invite: Invite) -> Result<(), Error> {
        (**self).insert(invite).await
    }

    async fn by_code(&self, code: &str) -> Result<Option<Invite>, Error> {
        (**self).by_code(code).await
    }

    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Invite>, Error> {
        (**self).for_guild(guild_id).await
    }

    async fn delete(&self, code: &str) -> Result<bool, Error> {
        (**self).delete(code).await
    }

    async fn consume(&self, code: &str, jetzt_ms: u64) -> Result<Option<Invite>, Error> {
        (**self).consume(code, jetzt_ms).await
    }
}

/// Jetzt, in Millisekunden seit der Unix-Epoche.
///
/// `pub(crate)`, weil [`crate::visibility::Zugang::sicht`] dieselbe Uhr
/// braucht: der Timeout wird dort gegen sie verglichen, damit
/// [`crate::permissions::effective`] rein bleibt. Eine zweite Uhr daneben
/// waere eine zweite Antwort auf „wie spaet ist es" — und im Test die
/// Gelegenheit, dass ein Speicher einen Timeout setzt, den die Rechnung
/// schon fuer abgelaufen haelt.
pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn poisoned<T>(_: T) -> Error {
    Error::internal("Sperre des Arbeitsspeicher-Speichers vergiftet")
}

/// Gilden und Mitgliedschaften im Arbeitsspeicher.
#[derive(Debug, Default)]
pub struct MemoryGuildStore {
    guilds: RwLock<HashMap<u64, Guild>>,
    members: RwLock<HashMap<(u64, u64), GuildMember>>,
}

impl MemoryGuildStore {
    /// Ein leerer Speicher.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl GuildStore for MemoryGuildStore {
    async fn insert(&self, guild: Guild) -> Result<(), Error> {
        let mut guilds = self.guilds.write().map_err(poisoned)?;
        if guilds.contains_key(&guild.id.raw()) {
            return Err(Error::Conflict("Server existiert schon".to_owned()));
        }
        guilds.insert(guild.id.raw(), guild);
        Ok(())
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<Guild>, Error> {
        Ok(self
            .guilds
            .read()
            .map_err(poisoned)?
            .get(&id.raw())
            .cloned())
    }

    async fn update(&self, id: Snowflake, name: &str, description: &str) -> Result<Guild, Error> {
        let mut guilds = self.guilds.write().map_err(poisoned)?;
        let guild = guilds
            .get_mut(&id.raw())
            .ok_or_else(|| Error::not_found("Server"))?;
        guild.name = name.to_owned();
        guild.description = description.to_owned();
        Ok(guild.clone())
    }

    async fn set_icon(&self, id: Snowflake, key: Option<&FileKey>) -> Result<Guild, Error> {
        let mut guilds = self.guilds.write().map_err(poisoned)?;
        let guild = guilds
            .get_mut(&id.raw())
            .ok_or_else(|| Error::not_found("Server"))?;
        guild.icon = key.cloned();
        Ok(guild.clone())
    }

    async fn set_banner(&self, id: Snowflake, key: Option<&FileKey>) -> Result<Guild, Error> {
        let mut guilds = self.guilds.write().map_err(poisoned)?;
        let guild = guilds
            .get_mut(&id.raw())
            .ok_or_else(|| Error::not_found("Server"))?;
        guild.banner = key.cloned();
        Ok(guild.clone())
    }

    async fn set_owner(&self, id: Snowflake, owner_id: Snowflake) -> Result<Guild, Error> {
        let mut guilds = self.guilds.write().map_err(poisoned)?;
        let guild = guilds
            .get_mut(&id.raw())
            .ok_or_else(|| Error::not_found("Server"))?;
        guild.owner_id = owner_id;
        Ok(guild.clone())
    }

    async fn set_rules(&self, id: Snowflake, rules: &str) -> Result<Guild, Error> {
        let mut guilds = self.guilds.write().map_err(poisoned)?;
        let guild = guilds
            .get_mut(&id.raw())
            .ok_or_else(|| Error::not_found("Server"))?;
        guild.rules = rules.to_owned();
        Ok(guild.clone())
    }

    async fn set_timeout(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        until_ms: Option<u64>,
    ) -> Result<GuildMember, Error> {
        let mut members = self.members.write().map_err(poisoned)?;
        // `get_mut` und nicht `entry(..).or_insert_with(..)`: anders als
        // `add_member` legt diese Methode keine Mitgliedschaft an. Ein
        // Timeout gegen jemanden, der nicht Mitglied ist, waere eine Zeile
        // mit einem Beitrittszeitpunkt, den es nie gab.
        let member = members
            .get_mut(&(guild_id.raw(), user_id.raw()))
            .ok_or_else(|| Error::not_found("Mitglied"))?;
        member.timeout_until_ms = until_ms;
        Ok(member.clone())
    }

    async fn delete(&self, id: Snowflake) -> Result<Guild, Error> {
        let mut guilds = self.guilds.write().map_err(poisoned)?;
        let guild = guilds
            .remove(&id.raw())
            .ok_or_else(|| Error::not_found("Server"))?;
        // Mitglieder loeschen
        let mut members = self.members.write().map_err(poisoned)?;
        members.retain(|(gid, _), _| gid != &id.raw());
        Ok(guild)
    }

    async fn add_member(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<GuildMember, Error> {
        let mut members = self.members.write().map_err(poisoned)?;
        let member = members
            .entry((guild_id.raw(), user_id.raw()))
            .or_insert_with(|| GuildMember {
                guild_id,
                user_id,
                joined_at_ms: now_ms(),
                // Wer beitritt, hat keinen Timeout. Ein alter wird damit
                // **nicht** zurueckgesetzt, und das ist der Punkt an
                // `or_insert_with`: wer schon Mitglied ist, bekommt seine
                // Zeile unveraendert zurueck. Sonst waere ein zweiter
                // Beitritt der Weg, einen Timeout loszuwerden.
                timeout_until_ms: None,
            });
        Ok(member.clone())
    }

    async fn member(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Option<GuildMember>, Error> {
        Ok(self
            .members
            .read()
            .map_err(poisoned)?
            .get(&(guild_id.raw(), user_id.raw()))
            .cloned())
    }

    async fn remove_member(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<(), Error> {
        let mut members = self.members.write().map_err(poisoned)?;
        members.remove(&(guild_id.raw(), user_id.raw()));
        Ok(())
    }

    async fn for_user(&self, user_id: Snowflake) -> Result<Vec<Snowflake>, Error> {
        let members = self.members.read().map_err(poisoned)?;
        let mut ids: Vec<Snowflake> = members
            .values()
            .filter(|m| m.user_id == user_id)
            .map(|m| m.guild_id)
            .collect();
        ids.sort_unstable();
        Ok(ids)
    }

    async fn members(&self, guild_id: Snowflake) -> Result<Vec<GuildMember>, Error> {
        let members = self.members.read().map_err(poisoned)?;
        let mut gefunden: Vec<GuildMember> = members
            .values()
            .filter(|m| m.guild_id == guild_id)
            .cloned()
            .collect();
        gefunden.sort_by_key(|m| m.user_id);
        Ok(gefunden)
    }
}

/// Kanaele im Arbeitsspeicher.
///
/// Die Teilnehmer liegen neben den Kanaelen und nicht im `Channel` selbst:
/// genau wie in PostgreSQL, wo `channel_recipients` eine eigene Tabelle ist.
/// Haetten die Zeilen zwei Orte, wuerden `add_recipient` und ein spaeter
/// gelesener Kanal irgendwann auseinanderlaufen.
#[derive(Debug, Default)]
pub struct MemoryChannelStore {
    channels: RwLock<HashMap<u64, Channel>>,
    recipients: RwLock<HashMap<u64, BTreeSet<u64>>>,
    /// Die persoenlichen Einstellungen, abgebildet vom Paar auf die Zeile —
    /// genau wie `channel_settings` in PostgreSQL ihren Primaerschluessel
    /// `(user_id, channel_id)` hat.
    ///
    /// Der Schluessel ist `(user_id, channel_id)` und nicht umgekehrt, obwohl
    /// `recipients` nach dem Kanal abbildet: hier ist die Leserichtung
    /// „meine stummen Kanaele", und dieselbe Reihenfolge steht in der
    /// Migration. Eine `HashMap` hat davon nichts, aber zwei Ordnungen fuer
    /// dasselbe Paar sind der Weg, auf dem die beiden Umsetzungen
    /// auseinanderlaufen.
    settings: RwLock<HashMap<(u64, u64), ChannelSettings>>,
}

impl MemoryChannelStore {
    /// Ein leerer Speicher.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Haengt die Teilnehmer an einen gelesenen Kanal.
    ///
    /// Nur fuer Kanaele **ohne** Server: ein Server-Kanal hat keine eigenen
    /// Teilnehmer, und die Kanalliste einer Gilde braucht sie nie.
    fn mit_teilnehmern(&self, mut channel: Channel) -> Result<Channel, Error> {
        if channel.guild_id.is_some() {
            return Ok(channel);
        }
        let alle = self.recipients.read().map_err(poisoned)?;
        channel.recipients = alle
            .get(&channel.id.raw())
            .map(|s| s.iter().copied().map(Snowflake::from_raw).collect())
            .unwrap_or_default();
        Ok(channel)
    }
}

#[async_trait]
impl ChannelStore for MemoryChannelStore {
    async fn insert(&self, channel: Channel) -> Result<(), Error> {
        let mut channels = self.channels.write().map_err(poisoned)?;
        if channels.contains_key(&channel.id.raw()) {
            return Err(Error::Conflict("Kanal existiert schon".to_owned()));
        }
        // Die Teilnehmer, die am Kanal stehen, gehen mit in die eigene
        // Ablage. Sie stillschweigend zu verwerfen waere die schlimmere
        // Variante: ein Kanal ohne Server und ohne Teilnehmer ist fuer
        // niemanden zugaenglich, und niemand wuerde es am Aufruf merken.
        if !channel.recipients.is_empty() {
            let mut alle = self.recipients.write().map_err(poisoned)?;
            let menge = alle.entry(channel.id.raw()).or_default();
            for r in &channel.recipients {
                menge.insert(r.raw());
            }
        }
        channels.insert(
            channel.id.raw(),
            Channel {
                recipients: Vec::new(),
                ..channel
            },
        );
        Ok(())
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<Channel>, Error> {
        let gefunden = self
            .channels
            .read()
            .map_err(poisoned)?
            .get(&id.raw())
            .cloned();
        gefunden.map(|c| self.mit_teilnehmern(c)).transpose()
    }

    async fn update(
        &self,
        id: Snowflake,
        name: &str,
        topic: &str,
        position: i32,
        parent_id: Option<Snowflake>,
    ) -> Result<Channel, Error> {
        let mut channels = self.channels.write().map_err(poisoned)?;
        let channel = channels
            .get_mut(&id.raw())
            .ok_or_else(|| Error::not_found("Kanal"))?;
        channel.name = name.to_owned();
        channel.topic = topic.to_owned();
        channel.position = position;
        channel.parent_id = parent_id;
        let kopie = channel.clone();
        drop(channels);
        self.mit_teilnehmern(kopie)
    }

    async fn set_positions(
        &self,
        guild_id: Snowflake,
        positions: &[ChannelPosition],
    ) -> Result<(), Error> {
        // **Eine** Schreibsperre fuer alle Eintraege, nicht eine je
        // Eintrag: das ist hier dasselbe, was in PostgreSQL die einzige
        // UPDATE-Anweisung leistet — niemand liest einen Zwischenstand, in
        // dem die halbe Liste verschoben ist.
        let mut channels = self.channels.write().map_err(poisoned)?;
        for eintrag in positions {
            let Some(channel) = channels.get_mut(&eintrag.id.raw()) else {
                continue;
            };
            // Wie in PostgreSQL das `guild_id` in der Bedingung: eine
            // fremde Kanal-ID in der Liste traefe sonst einen Kanal in
            // einem anderen Server.
            if channel.guild_id != Some(guild_id) {
                continue;
            }
            channel.position = eintrag.position;
            channel.parent_id = eintrag.parent_id;
        }
        Ok(())
    }

    async fn delete(&self, id: Snowflake) -> Result<Channel, Error> {
        let mut channels = self.channels.write().map_err(poisoned)?;
        let channel = channels
            .remove(&id.raw())
            .ok_or_else(|| Error::not_found("Kanal"))?;
        // Die Teilnehmerzeilen gehen mit — in PostgreSQL erledigt das
        // ON DELETE CASCADE, hier muss es dastehen.
        let mut alle = self.recipients.write().map_err(poisoned)?;
        let teilnehmer = alle.remove(&id.raw()).unwrap_or_default();
        // Die persoenlichen Einstellungen genauso, und aus demselben Grund:
        // in PostgreSQL haengt `channel_settings.channel_id` mit
        // ON DELETE CASCADE am Kanal. Stehengelassen waeren sie Zeilen zu
        // einem Kanal, den es nicht mehr gibt — und „meine stummen Kanaele"
        // zeigte ihn weiter an.
        self.settings
            .write()
            .map_err(poisoned)?
            .retain(|(_, cid), _| cid != &id.raw());
        Ok(Channel {
            recipients: if channel.guild_id.is_some() {
                Vec::new()
            } else {
                teilnehmer.into_iter().map(Snowflake::from_raw).collect()
            },
            ..channel
        })
    }

    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Channel>, Error> {
        let channels = self.channels.read().map_err(poisoned)?;
        // `== Some(guild_id)` und nicht `== guild_id`: ein Kanal ohne Server
        // gehoert in keine Kanalliste einer Gilde.
        let mut gefunden: Vec<Channel> = channels
            .values()
            .filter(|c| c.guild_id == Some(guild_id))
            .cloned()
            .collect();
        gefunden.sort_by_key(|c| (c.position, c.id));
        Ok(gefunden)
    }

    async fn recipients(&self, channel_id: Snowflake) -> Result<Vec<Snowflake>, Error> {
        let alle = self.recipients.read().map_err(poisoned)?;
        Ok(alle
            .get(&channel_id.raw())
            .map(|s| s.iter().copied().map(Snowflake::from_raw).collect())
            .unwrap_or_default())
    }

    async fn is_recipient(&self, channel_id: Snowflake, user_id: Snowflake) -> Result<bool, Error> {
        let alle = self.recipients.read().map_err(poisoned)?;
        Ok(alle
            .get(&channel_id.raw())
            .is_some_and(|s| s.contains(&user_id.raw())))
    }

    async fn add_recipient(&self, channel_id: Snowflake, user_id: Snowflake) -> Result<(), Error> {
        let mut alle = self.recipients.write().map_err(poisoned)?;
        alle.entry(channel_id.raw())
            .or_default()
            .insert(user_id.raw());
        Ok(())
    }

    async fn remove_recipient(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<(), Error> {
        let mut alle = self.recipients.write().map_err(poisoned)?;
        if let Some(menge) = alle.get_mut(&channel_id.raw()) {
            menge.remove(&user_id.raw());
            // Eine leere Menge stehen zu lassen waere ein Kanal, der in
            // `is_recipient` noch einen Eintrag hat, nur einen leeren.
            if menge.is_empty() {
                alle.remove(&channel_id.raw());
            }
        }
        Ok(())
    }

    async fn dm_for_user(&self, user_id: Snowflake) -> Result<Vec<Channel>, Error> {
        let dabei: Vec<u64> = {
            let alle = self.recipients.read().map_err(poisoned)?;
            alle.iter()
                .filter(|(_, menge)| menge.contains(&user_id.raw()))
                .map(|(id, _)| *id)
                .collect()
        };
        let channels = self.channels.read().map_err(poisoned)?;
        let mut gefunden: Vec<Channel> = dabei
            .iter()
            .filter_map(|id| channels.get(id))
            .filter(|c| c.guild_id.is_none())
            .cloned()
            .collect();
        gefunden.sort_by_key(|c| c.id);
        drop(channels);
        gefunden
            .into_iter()
            .map(|c| self.mit_teilnehmern(c))
            .collect()
    }

    async fn find_dm(&self, a: Snowflake, b: Snowflake) -> Result<Option<Channel>, Error> {
        let erwartet: BTreeSet<u64> = [a.raw(), b.raw()].into_iter().collect();
        let passend: Option<u64> = {
            let alle = self.recipients.read().map_err(poisoned)?;
            alle.iter()
                .find(|(_, menge)| **menge == erwartet)
                .map(|(id, _)| *id)
        };
        let Some(id) = passend else {
            return Ok(None);
        };
        let channel = self.channels.read().map_err(poisoned)?.get(&id).cloned();
        // Die Teilnehmermenge allein genuegt nicht: ein Gruppen-Kanal mit
        // genau zwei Leuten ist kein 1:1-Kanal, und ein zweites Anlegen
        // soll ihn nicht zurueckgeben.
        match channel {
            Some(c) if c.kind == crate::model::ChannelKind::Dm && c.guild_id.is_none() => {
                self.mit_teilnehmern(c).map(Some)
            }
            _ => Ok(None),
        }
    }

    async fn set_muted(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
        muted: bool,
    ) -> Result<ChannelSettings, Error> {
        let mut alle = self.settings.write().map_err(poisoned)?;
        let zeile = alle
            .entry((user_id.raw(), channel_id.raw()))
            .or_insert_with(|| ChannelSettings::vorgabe(user_id, channel_id));
        zeile.muted = muted;
        Ok(*zeile)
    }

    async fn muted_channels(&self, user_id: Snowflake) -> Result<Vec<Snowflake>, Error> {
        let alle = self.settings.read().map_err(poisoned)?;
        let mut gefunden: Vec<Snowflake> = alle
            .values()
            .filter(|s| s.user_id == user_id && s.muted)
            .map(|s| s.channel_id)
            .collect();
        gefunden.sort_unstable();
        Ok(gefunden)
    }

    async fn settings(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<ChannelSettings, Error> {
        Ok(self
            .settings
            .read()
            .map_err(poisoned)?
            .get(&(user_id.raw(), channel_id.raw()))
            .copied()
            .unwrap_or_else(|| ChannelSettings::vorgabe(user_id, channel_id)))
    }
}

/// Nachrichten im Arbeitsspeicher.
///
/// Im Betrieb liegen sie in PostgreSQL und spaeter in ScyllaDB. Hier liegen
/// sie in einer Abbildung und werden bei jeder Seite sortiert — das ist fuer
/// Tests richtig und fuer alles andere falsch.
#[derive(Debug, Default)]
pub struct MemoryMessageStore {
    messages: RwLock<HashMap<u64, Message>>,
}

impl MemoryMessageStore {
    /// Ein leerer Speicher.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl MessageStore for MemoryMessageStore {
    async fn insert(&self, message: Message) -> Result<Message, Error> {
        let mut messages = self.messages.write().map_err(poisoned)?;
        if !message.nonce.is_empty() {
            if let Some(vorhanden) = messages.values().find(|m| {
                m.channel_id == message.channel_id
                    && m.author_id == message.author_id
                    && m.nonce == message.nonce
            }) {
                return Ok(vorhanden.clone());
            }
        }
        if messages.contains_key(&message.id.raw()) {
            return Err(Error::Conflict("Nachricht existiert schon".to_owned()));
        }
        messages.insert(message.id.raw(), message.clone());
        Ok(message)
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<Message>, Error> {
        Ok(self
            .messages
            .read()
            .map_err(poisoned)?
            .get(&id.raw())
            .cloned())
    }

    async fn page(&self, channel_id: Snowflake, page: Page) -> Result<Vec<Message>, Error> {
        let messages = self.messages.read().map_err(poisoned)?;
        let mut gefunden: Vec<Message> = messages
            .values()
            .filter(|m| m.channel_id == channel_id)
            // Ausgeschrieben statt mit `map_or(true, ..)`: das eine ist
            // seit Rust 1.82 `is_none_or` und hebt die im Workspace
            // angegebene Mindestversion, das andere ruegt clippy.
            .filter(|m| match page.before {
                Some(b) => m.id < b,
                None => true,
            })
            .filter(|m| match page.after {
                Some(a) => m.id > a,
                None => true,
            })
            .cloned()
            .collect();

        let limit = page.limit as usize;
        if page.after.is_some() {
            // Die aeltesten hinter der Grenze, dann in die uebliche Ordnung
            // gedreht.
            gefunden.sort_by_key(|m| m.id);
            gefunden.truncate(limit);
            gefunden.reverse();
        } else {
            gefunden.sort_by_key(|m| std::cmp::Reverse(m.id));
            gefunden.truncate(limit);
        }
        Ok(gefunden)
    }

    async fn delete_for_channel(&self, channel_id: Snowflake) -> Result<u64, Error> {
        let mut messages = self.messages.write().map_err(poisoned)?;
        let count = messages
            .values()
            .filter(|m| m.channel_id == channel_id)
            .count() as u64;
        messages.retain(|_, m| m.channel_id != channel_id);
        Ok(count)
    }

    async fn set_pinned(&self, message_id: Snowflake, pinned: bool) -> Result<Message, Error> {
        let mut messages = self.messages.write().map_err(poisoned)?;
        let message = messages
            .get_mut(&message_id.raw())
            .ok_or_else(|| Error::not_found("Nachricht"))?;
        message.pinned = pinned;
        Ok(message.clone())
    }

    async fn pins(&self, channel_id: Snowflake) -> Result<Vec<Message>, Error> {
        let messages = self.messages.read().map_err(poisoned)?;
        let mut gefunden: Vec<Message> = messages
            .values()
            .filter(|m| m.channel_id == channel_id && m.pinned)
            .cloned()
            .collect();
        // Neueste zuerst, wie jede Seite dieses Speichers.
        gefunden.sort_by_key(|m| std::cmp::Reverse(m.id));
        Ok(gefunden)
    }

    async fn attachment_in_channel(
        &self,
        channel_id: Snowflake,
        file_key: &FileKey,
    ) -> Result<bool, Error> {
        let messages = self.messages.read().map_err(poisoned)?;
        Ok(messages.values().any(|m| {
            m.channel_id == channel_id && m.attachments.iter().any(|a| &a.file_key == file_key)
        }))
    }
}

/// Freundschaften im Arbeitsspeicher.
///
/// Eine Abbildung vom Paar auf die Zeile, genau wie `relationships` in
/// PostgreSQL ihren Primaerschluessel `(user_id, other_id)` hat. Die zweite
/// Richtung ist ein zweiter Eintrag und kein Spiegel, den dieser Typ
/// berechnet: haette er ihn berechnet, waere das eine zweite Wahrheit neben
/// der Datenbank, und die Tests gegen den Arbeitsspeicher wuerden einen
/// Takt pruefen, den PostgreSQL so nicht halten muss.
#[derive(Debug, Default)]
pub struct MemoryRelationshipStore {
    zeilen: RwLock<HashMap<(u64, u64), Relationship>>,
}

impl MemoryRelationshipStore {
    /// Ein leerer Speicher.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Setzt eine Zeile auf einen Zustand, ohne ihren Zeitpunkt zu
    /// verruecken.
    ///
    /// Der Zeitpunkt ist der der **Beziehung** und nicht der des letzten
    /// Uebergangs: eine angenommene Freundschaft soll weiter zeigen, wann
    /// sie angefragt wurde. In PostgreSQL macht das dasselbe wie
    /// `ON CONFLICT … DO UPDATE SET state = …`, das `created_at` stehen
    /// laesst.
    fn setzen(
        zeilen: &mut HashMap<(u64, u64), Relationship>,
        user_id: Snowflake,
        other_id: Snowflake,
        state: RelationshipState,
    ) -> Relationship {
        let zeile = zeilen
            .entry((user_id.raw(), other_id.raw()))
            .or_insert_with(|| Relationship {
                user_id,
                other_id,
                state,
                created_at_ms: now_ms(),
            });
        zeile.state = state;
        *zeile
    }
}

#[async_trait]
impl RelationshipStore for MemoryRelationshipStore {
    async fn for_user(&self, user_id: Snowflake) -> Result<Vec<Relationship>, Error> {
        let zeilen = self.zeilen.read().map_err(poisoned)?;
        let mut gefunden: Vec<Relationship> = zeilen
            .values()
            .filter(|r| r.user_id == user_id)
            .copied()
            .collect();
        gefunden.sort_unstable_by_key(|r| r.other_id);
        Ok(gefunden)
    }

    async fn between(&self, a: Snowflake, b: Snowflake) -> Result<Option<Relationship>, Error> {
        Ok(self
            .zeilen
            .read()
            .map_err(poisoned)?
            .get(&(a.raw(), b.raw()))
            .copied())
    }

    async fn request(&self, from: Snowflake, to: Snowflake) -> Result<Relationship, Error> {
        // Beide Zeilen unter **einer** Sperre, aus demselben Grund, aus dem
        // sie in PostgreSQL in einer Transaktion stehen: dazwischen darf
        // niemand einen halben Zustand lesen.
        let mut zeilen = self.zeilen.write().map_err(poisoned)?;
        let meine = Self::setzen(&mut zeilen, from, to, RelationshipState::PendingOutgoing);
        Self::setzen(&mut zeilen, to, from, RelationshipState::PendingIncoming);
        Ok(meine)
    }

    async fn accept(&self, user_id: Snowflake, other_id: Snowflake) -> Result<Relationship, Error> {
        let mut zeilen = self.zeilen.write().map_err(poisoned)?;
        if !zeilen.contains_key(&(user_id.raw(), other_id.raw())) {
            return Err(Error::not_found("Freundschaftsanfrage"));
        }
        let meine = Self::setzen(&mut zeilen, user_id, other_id, RelationshipState::Friend);
        Self::setzen(&mut zeilen, other_id, user_id, RelationshipState::Friend);
        Ok(meine)
    }

    async fn remove(&self, a: Snowflake, b: Snowflake) -> Result<(), Error> {
        let mut zeilen = self.zeilen.write().map_err(poisoned)?;
        zeilen.remove(&(a.raw(), b.raw()));
        zeilen.remove(&(b.raw(), a.raw()));
        Ok(())
    }

    async fn block(&self, user_id: Snowflake, other_id: Snowflake) -> Result<Relationship, Error> {
        let mut zeilen = self.zeilen.write().map_err(poisoned)?;
        let meine = Self::setzen(&mut zeilen, user_id, other_id, RelationshipState::Blocked);
        // Die Gegenzeile geht weg und wird nicht auf einen Zustand gesetzt:
        // „blockiert von" gibt es nicht, und es soll es nicht geben. Ein
        // Block des anderen bleibt aber stehen — er gehoert ihm.
        let gegen = (other_id.raw(), user_id.raw());
        if zeilen
            .get(&gegen)
            .is_some_and(|r| r.state != RelationshipState::Blocked)
        {
            zeilen.remove(&gegen);
        }
        Ok(meine)
    }

    async fn unblock(&self, user_id: Snowflake, other_id: Snowflake) -> Result<(), Error> {
        let mut zeilen = self.zeilen.write().map_err(poisoned)?;
        let schluessel = (user_id.raw(), other_id.raw());
        if !zeilen
            .get(&schluessel)
            .is_some_and(|r| r.state == RelationshipState::Blocked)
        {
            return Err(Error::not_found("Block"));
        }
        zeilen.remove(&schluessel);
        Ok(())
    }

    async fn is_blocked_either_way(&self, a: Snowflake, b: Snowflake) -> Result<bool, Error> {
        let zeilen = self.zeilen.read().map_err(poisoned)?;
        let blockiert = |x: Snowflake, y: Snowflake| {
            zeilen
                .get(&(x.raw(), y.raw()))
                .is_some_and(|r| r.state == RelationshipState::Blocked)
        };
        Ok(blockiert(a, b) || blockiert(b, a))
    }
}

/// Rollen und ihre Zuweisungen im Arbeitsspeicher.
#[derive(Debug, Default)]
pub struct MemoryRoleStore {
    roles: RwLock<HashMap<u64, Role>>,
    /// `(guild_id, user_id, role_id)`. Eine Menge und keine Abbildung: eine
    /// Zuweisung hat nichts ausser sich selbst.
    assignments: RwLock<HashSet<(u64, u64, u64)>>,
}

impl MemoryRoleStore {
    /// Ein leerer Speicher.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl RoleStore for MemoryRoleStore {
    async fn insert(&self, role: Role) -> Result<(), Error> {
        let mut roles = self.roles.write().map_err(poisoned)?;
        if roles.contains_key(&role.id.raw()) {
            return Err(Error::Conflict("Rolle existiert schon".to_owned()));
        }
        roles.insert(role.id.raw(), role);
        Ok(())
    }

    async fn by_id(&self, guild_id: Snowflake, id: Snowflake) -> Result<Option<Role>, Error> {
        Ok(self
            .roles
            .read()
            .map_err(poisoned)?
            .get(&id.raw())
            .filter(|r| r.guild_id == guild_id)
            .cloned())
    }

    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Role>, Error> {
        let roles = self.roles.read().map_err(poisoned)?;
        let mut gefunden: Vec<Role> = roles
            .values()
            .filter(|r| r.guild_id == guild_id)
            .cloned()
            .collect();
        gefunden.sort_by_key(|r| (r.position, r.id));
        Ok(gefunden)
    }

    async fn update(&self, role: Role) -> Result<(), Error> {
        let mut roles = self.roles.write().map_err(poisoned)?;
        let Some(vorhanden) = roles
            .get_mut(&role.id.raw())
            .filter(|r| r.guild_id == role.guild_id)
        else {
            return Err(Error::not_found("Rolle"));
        };
        *vorhanden = role;
        Ok(())
    }

    async fn delete(&self, guild_id: Snowflake, id: Snowflake) -> Result<bool, Error> {
        let mut roles = self.roles.write().map_err(poisoned)?;
        if !roles.get(&id.raw()).is_some_and(|r| r.guild_id == guild_id) {
            return Ok(false);
        }
        roles.remove(&id.raw());
        // Die Zuweisungen gehen mit. In PostgreSQL traegt das der
        // Fremdschluessel von member_roles; hier muss es von Hand stehen,
        // sonst verhaelt sich der Speicher im Test anders als im Betrieb.
        self.assignments
            .write()
            .map_err(poisoned)?
            .retain(|(_, _, r)| *r != id.raw());
        Ok(true)
    }

    async fn set_positions(
        &self,
        guild_id: Snowflake,
        positions: &[(Snowflake, i32)],
    ) -> Result<(), Error> {
        let mut roles = self.roles.write().map_err(poisoned)?;
        for (id, position) in positions {
            if let Some(rolle) = roles.get_mut(&id.raw()).filter(|r| r.guild_id == guild_id) {
                rolle.position = *position;
            }
        }
        Ok(())
    }

    async fn assign(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        role_id: Snowflake,
    ) -> Result<(), Error> {
        self.assignments.write().map_err(poisoned)?.insert((
            guild_id.raw(),
            user_id.raw(),
            role_id.raw(),
        ));
        Ok(())
    }

    async fn unassign(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        role_id: Snowflake,
    ) -> Result<bool, Error> {
        Ok(self.assignments.write().map_err(poisoned)?.remove(&(
            guild_id.raw(),
            user_id.raw(),
            role_id.raw(),
        )))
    }

    async fn of_member(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<Vec<Role>, Error> {
        let assignments = self.assignments.read().map_err(poisoned)?;
        let roles = self.roles.read().map_err(poisoned)?;
        let mut gefunden: Vec<Role> = assignments
            .iter()
            .filter(|(g, u, _)| *g == guild_id.raw() && *u == user_id.raw())
            .filter_map(|(_, _, r)| roles.get(r))
            // @everyone hat keine Zuweisung; steht hier doch eine, ist sie
            // ein Rest und keine zusaetzliche Rolle.
            .filter(|r| !r.is_everyone())
            .cloned()
            .collect();
        gefunden.sort_by_key(|r| (r.position, r.id));
        Ok(gefunden)
    }

    async fn assignments(&self, guild_id: Snowflake) -> Result<Vec<(Snowflake, Snowflake)>, Error> {
        let assignments = self.assignments.read().map_err(poisoned)?;
        let mut gefunden: Vec<(Snowflake, Snowflake)> = assignments
            .iter()
            .filter(|(g, _, _)| *g == guild_id.raw())
            .map(|(_, u, r)| (Snowflake::from_raw(*u), Snowflake::from_raw(*r)))
            .collect();
        gefunden.sort_unstable();
        Ok(gefunden)
    }
}

/// Kanal-Ueberschreibungen im Arbeitsspeicher.
#[derive(Debug, Default)]
pub struct MemoryOverwriteStore {
    /// `(channel_id, kind, target_id)` — derselbe Schluessel wie der
    /// Primaerschluessel der Tabelle.
    overwrites: RwLock<HashMap<(u64, i16, u64), Overwrite>>,
}

impl MemoryOverwriteStore {
    /// Ein leerer Speicher.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl OverwriteStore for MemoryOverwriteStore {
    async fn put(&self, overwrite: Overwrite) -> Result<(), Error> {
        let schluessel = (
            overwrite.channel_id.raw(),
            overwrite.kind.as_db(),
            overwrite.target_id.raw(),
        );
        self.overwrites
            .write()
            .map_err(poisoned)?
            .insert(schluessel, overwrite);
        Ok(())
    }

    async fn delete(
        &self,
        channel_id: Snowflake,
        kind: OverwriteKind,
        target_id: Snowflake,
    ) -> Result<bool, Error> {
        Ok(self
            .overwrites
            .write()
            .map_err(poisoned)?
            .remove(&(channel_id.raw(), kind.as_db(), target_id.raw()))
            .is_some())
    }

    async fn for_channel(&self, channel_id: Snowflake) -> Result<Vec<Overwrite>, Error> {
        let overwrites = self.overwrites.read().map_err(poisoned)?;
        let mut gefunden: Vec<Overwrite> = overwrites
            .values()
            .filter(|o| o.channel_id == channel_id)
            .cloned()
            .collect();
        gefunden.sort_by_key(|o| (o.kind.as_db(), o.target_id));
        Ok(gefunden)
    }

    async fn delete_for_target(
        &self,
        _guild_id: Snowflake,
        kind: OverwriteKind,
        target_id: Snowflake,
    ) -> Result<u64, Error> {
        // `guild_id` bleibt hier ungenutzt: dieser Speicher kennt keine
        // Kanaele und koennte darum nicht einschraenken. Das ist kein
        // Unterschied im Ergebnis — ein Ziel ist eine Snowflake und damit
        // ueber alle Gilden hinweg eindeutig. In PostgreSQL steht die Gilde
        // trotzdem in der Anfrage, weil dort ohne sie ein Index fehlt und
        // weil eine Loeschung, die ueber eine Gilde hinausreicht, dort
        // teurer zu uebersehen waere.
        let mut overwrites = self.overwrites.write().map_err(poisoned)?;
        let vorher = overwrites.len();
        overwrites.retain(|(_, k, t), _| !(*k == kind.as_db() && *t == target_id.raw()));
        Ok(u64::try_from(vorher - overwrites.len()).unwrap_or(u64::MAX))
    }
}

/// Sperren im Arbeitsspeicher.
///
/// Eine Abbildung vom Paar auf die Zeile, genau wie `guild_bans` in
/// PostgreSQL ihren Primaerschluessel `(guild_id, user_id)` hat.
#[derive(Debug, Default)]
pub struct MemoryBanStore {
    sperren: RwLock<HashMap<(u64, u64), Ban>>,
}

impl MemoryBanStore {
    /// Ein leerer Speicher.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl BanStore for MemoryBanStore {
    async fn insert(&self, ban: Ban) -> Result<(), Error> {
        self.sperren
            .write()
            .map_err(poisoned)?
            .insert((ban.guild_id.raw(), ban.user_id.raw()), ban);
        Ok(())
    }

    async fn by_id(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<Option<Ban>, Error> {
        Ok(self
            .sperren
            .read()
            .map_err(poisoned)?
            .get(&(guild_id.raw(), user_id.raw()))
            .cloned())
    }

    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Ban>, Error> {
        let sperren = self.sperren.read().map_err(poisoned)?;
        let mut gefunden: Vec<Ban> = sperren
            .values()
            .filter(|b| b.guild_id == guild_id)
            .cloned()
            .collect();
        // Neueste zuerst, wie in PostgreSQL. Bei gleichem Zeitpunkt
        // entscheidet die Nutzer-ID — ohne sie haenge die Reihenfolge an der
        // Laune der HashMap, und ein Test gegen diesen Speicher pruefte dann
        // etwas anderes als einer gegen die Datenbank.
        gefunden.sort_by_key(|b| (std::cmp::Reverse(b.created_at_ms), b.user_id));
        Ok(gefunden)
    }

    async fn delete(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<bool, Error> {
        Ok(self
            .sperren
            .write()
            .map_err(poisoned)?
            .remove(&(guild_id.raw(), user_id.raw()))
            .is_some())
    }
}

/// Einladungen im Arbeitsspeicher.
///
/// Abgebildet vom Code auf die Zeile, genau wie `invites` in PostgreSQL ihn
/// zum Primaerschluessel hat — und nicht von einer Snowflake: eine Einladung
/// hat keine, und warum, steht an [`crate::model::invite_code`].
#[derive(Debug, Default)]
pub struct MemoryInviteStore {
    einladungen: RwLock<HashMap<String, Invite>>,
}

impl MemoryInviteStore {
    /// Ein leerer Speicher.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl InviteStore for MemoryInviteStore {
    async fn insert(&self, invite: Invite) -> Result<(), Error> {
        let mut alle = self.einladungen.write().map_err(poisoned)?;
        if alle.contains_key(&invite.code) {
            return Err(Error::Conflict("Einladung existiert schon".to_owned()));
        }
        alle.insert(invite.code.clone(), invite);
        Ok(())
    }

    async fn by_code(&self, code: &str) -> Result<Option<Invite>, Error> {
        Ok(self
            .einladungen
            .read()
            .map_err(poisoned)?
            .get(code)
            .cloned())
    }

    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Invite>, Error> {
        let alle = self.einladungen.read().map_err(poisoned)?;
        let mut gefunden: Vec<Invite> = alle
            .values()
            .filter(|i| i.guild_id == guild_id)
            .cloned()
            .collect();
        // Neueste zuerst; bei gleichem Zeitpunkt der Code, aus demselben
        // Grund wie bei den Sperren.
        gefunden.sort_by(|a, b| {
            b.created_at_ms
                .cmp(&a.created_at_ms)
                .then_with(|| a.code.cmp(&b.code))
        });
        Ok(gefunden)
    }

    async fn delete(&self, code: &str) -> Result<bool, Error> {
        Ok(self
            .einladungen
            .write()
            .map_err(poisoned)?
            .remove(code)
            .is_some())
    }

    async fn consume(&self, code: &str, jetzt_ms: u64) -> Result<Option<Invite>, Error> {
        // **Eine** Sperre fuer Pruefen und Erhoehen, aus demselben Grund, aus
        // dem es in PostgreSQL ein einzelnes `UPDATE … WHERE` ist: zwischen
        // der Pruefung und dem Erhoehen darf niemand dieselbe Einladung
        // verbrauchen. Mit `by_code` und einem zweiten Aufruf truege ein Link
        // mit fuenf erlaubten Verwendungen sechs Mitglieder.
        let mut alle = self.einladungen.write().map_err(poisoned)?;
        let Some(einladung) = alle.get_mut(code) else {
            return Ok(None);
        };
        if !einladung.valid_at(jetzt_ms) {
            return Ok(None);
        }
        // `saturating_add` und kein `+`: ein Zaehler, der ueberlaeuft, waere
        // eine Einladung, die sich selbst zurueckstellt. Erreichbar ist das
        // nur ohne Obergrenze (`max_uses == 0`), und dort steht ihm sonst
        // nichts im Weg.
        einladung.uses = einladung.uses.saturating_add(1);
        Ok(Some(einladung.clone()))
    }
}
