-- Ein Kanal braucht nicht mehr zwingend einen Server.
--
-- 0002_guilds.sql hat genau das angekuendigt: "In rookery-docs ist die
-- Spalte optional: NULL heisst Direktnachricht. Die gibt es noch nicht, und
-- solange jeder Kanal zu einer Gilde gehoert, soll die Datenbank das auch
-- verlangen. Mit den Direktnachrichten kommt ein DROP NOT NULL, und das
-- kostet nichts." Hier wird die Ankuendigung eingeloest — das NOT NULL war
-- nie eine Festlegung, sondern die ehrliche Form davon, dass es den Fall
-- noch nicht gab.
--
-- NULL heisst ab jetzt: kein Server. Kein eigener Typ und keine zweite
-- Tabelle; die Begruendung steht am Modell in
-- crates/rookery-chat/src/model.rs und am `Channel` in
-- proto/rookery/v1/guild.proto.
--
-- Die Fremdschluessel bleiben, wie sie sind: channels.guild_id und
-- messages.guild_id verweisen weiter auf guilds(id) mit ON DELETE CASCADE,
-- und ein Fremdschluessel ist mit NULL vertraeglich — eine Zeile ohne
-- Verweis verletzt ihn nicht.
--
-- Beides ist wiederholbar: DROP NOT NULL auf einer Spalte, die es schon
-- nicht mehr verlangt, ist in PostgreSQL kein Fehler.

ALTER TABLE channels ALTER COLUMN guild_id DROP NOT NULL;

-- Denormalisiert aus channels, also mit derselben Lockerung: eine Nachricht
-- in einem Kanal ohne Server hat keinen Server.
ALTER TABLE messages ALTER COLUMN guild_id DROP NOT NULL;

-- Die Teilnehmer eines Kanals ohne Server.
--
-- Eigene Tabelle und keine Spalte am Kanal: die Zahl der Teilnehmer steht
-- nicht fest, und "wer ist dabei" wie "an welchen Kanaelen bin ich dabei"
-- sind beides Fragen, die ein Index beantworten soll.
--
-- Der Name ist channel_recipients und nicht members: `members` ist neben den
-- Mitgliedern einer Gilde nicht mehr eindeutig, siehe den Hinweis zum Namen
-- in 0002_guilds.sql.
--
-- Fuer Server-Kanaele stehen hier **keine** Zeilen. Ein Server-Kanal hat
-- keine eigenen Teilnehmer, er hat die Mitglieder seines Servers; die Liste
-- doppelt zu fuehren waere eine zweite Quelle fuer dieselbe Tatsache.
CREATE TABLE IF NOT EXISTS channel_recipients (
    channel_id  bigint NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    user_id     bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    PRIMARY KEY (channel_id, user_id)
);

-- Fuer "meine Kanaele ohne Server". Der Primaerschluessel beginnt mit
-- channel_id und hilft dieser Richtung nicht — dieselbe Lage wie bei
-- guild_members_user_idx.
CREATE INDEX IF NOT EXISTS channel_recipients_user_idx ON channel_recipients (user_id);
