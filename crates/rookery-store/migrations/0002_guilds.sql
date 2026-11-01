-- Struktur und Nachrichten: Gilden, Mitgliedschaften, Kanaele, Nachrichten.
--
-- Wie 0001 ein Ausschnitt aus rookery-docs/schema/postgres.sql, begrenzt auf
-- die Spalten, die der Code heute benutzt. Namen und Typen sind dieselben,
-- damit der Rest spaeter dazukommen kann, ohne etwas umzubenennen:
-- icon_key, banner_key, description und max_video_bitrate bei den Gilden,
-- parent_id, topic, nsfw, rate_limit_per_user, bitrate und user_limit bei den
-- Kanaelen.
--
-- Was ausdruecklich **nicht** hier ist:
--
--   * roles, member_roles, channel_overwrites. Rechte sind ein eigener
--     Schritt mit eigener Testmatrix. Bis dahin ist Mitgliedschaft die
--     einzige Pruefung: wer in einer Gilde ist, darf dort alles.
--   * invites, bans. Beitreten geht heute mit der Gilden-ID.
--
-- Ein Hinweis zum Namen: rookery-docs nennt die Mitgliedertabelle `members`.
-- Hier heisst sie `guild_members`, weil `members` neben den Mitgliedern eines
-- Kanals und einer Gruppen-Direktnachricht nicht mehr eindeutig ist. Dort
-- steht auch eine Hash-Partitionierung nach guild_id ueber 16 Partitionen;
-- die lohnt sich ab einer Groesse, die diese Tabelle noch sehr lange nicht
-- hat, und sie liesse sich nicht nachtraeglich einziehen, ohne die Daten zu
-- kopieren — also wird sie eingezogen, wenn Daten da sind, die das Kopieren
-- rechtfertigen.

CREATE TABLE guilds (
    id              bigint PRIMARY KEY,
    name            text NOT NULL,
    -- Kein ON DELETE: ein geloeschter Nutzer wird anonymisiert, nicht
    -- entfernt (siehe users.deleted_at), und eine Gilde ohne Besitzer gibt
    -- es nicht. Wer wirklich loeschen will, muss die Gilde vorher uebergeben.
    owner_id        bigint NOT NULL REFERENCES users(id),
    created_at      timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE guild_members (
    guild_id    bigint NOT NULL REFERENCES guilds(id) ON DELETE CASCADE,
    user_id     bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    -- Eine Mitgliedschaft hat keine eigene Snowflake: sie ist das Paar aus
    -- Gilde und Nutzer. Darum ist der Beitritt hier eine Spalte und nicht,
    -- wie sonst, aus einer ID zu lesen.
    joined_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (guild_id, user_id)
);

-- Fuer die Gildenliste in READY. Der Primaerschluessel beginnt mit guild_id
-- und hilft dieser Richtung nicht.
CREATE INDEX guild_members_user_idx ON guild_members (user_id);

CREATE TABLE channels (
    id              bigint PRIMARY KEY,
    -- In rookery-docs ist die Spalte optional: NULL heisst
    -- Direktnachricht. Die gibt es noch nicht, und solange jeder Kanal zu
    -- einer Gilde gehoert, soll die Datenbank das auch verlangen. Mit den
    -- Direktnachrichten kommt ein DROP NOT NULL, und das kostet nichts.
    guild_id        bigint NOT NULL REFERENCES guilds(id) ON DELETE CASCADE,
    kind            smallint NOT NULL,     -- 0 text, 2 voice, 4 category
    name            text NOT NULL,
    position        int NOT NULL DEFAULT 0,
    created_at      timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX channels_guild_position_idx ON channels (guild_id, position);

-- Nachrichten.
--
-- Im Datenmodell von rookery-docs liegen sie in ScyllaDB, partitioniert nach
-- (channel_id, bucket). Hier liegen sie in PostgreSQL, und das ist
-- Abkuerzung 3 der Roadmap, nicht ein Versehen: unter rund 50 Millionen
-- Nachrichten gewinnt Scylla nichts und kostet drei Maschinen plus
-- Betriebswissen. Der Umstieg laeuft dann ueber MessageStore und einen
-- Backfill — das Interface steht dafuer von Tag eins.
--
-- Darum fehlen hier auch first_bucket und bucket_days an den Kanaelen: beide
-- sind Scylla-Begriffe. Die Bucket-Rechnung selbst steckt schon in
-- Snowflake::bucket und wartet.
CREATE TABLE messages (
    -- Snowflake. Gleichzeitig Sortierschluessel des Kanals und Zeitstempel:
    -- eine created_at-Spalte waere eine zweite Quelle fuer dieselbe
    -- Tatsache.
    id          bigint PRIMARY KEY,
    channel_id  bigint NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    -- Denormalisiert aus channels. Das Verteilen entscheidet nach Gilde, und
    -- eine Nachricht soll ihr Ziel kennen, ohne den Kanal nachzuladen.
    guild_id    bigint NOT NULL REFERENCES guilds(id) ON DELETE CASCADE,
    author_id   bigint NOT NULL REFERENCES users(id),
    content     text NOT NULL,
    -- Kennung des Clients. Macht den Schreibpfad wiederholbar: geht die
    -- Antwort im Netz verloren und schickt der Client dieselbe Nachricht
    -- erneut, soll sie nicht zweimal im Kanal stehen.
    nonce       text
);

-- Die Nachrichtenliste eines Kanals, neueste zuerst. Das ist der eine
-- Lesepfad, der bei jedem Oeffnen eines Kanals laeuft.
CREATE INDEX messages_channel_idx ON messages (channel_id, id DESC);

-- Die Zusage, auf der die Wiederholbarkeit beruht. Teilindex, weil eine
-- Nachricht ohne nonce — vom Server erzeugt, aus der Bridge, per Webhook —
-- keine Deduplizierung braucht und NULL in einem Unique-Index ohnehin
-- beliebig oft vorkommen darf. Ausgeschrieben ist der Teilindex die
-- ehrlichere Form: er sagt, dass die Bedingung nur fuer einen Teil der
-- Zeilen gilt.
CREATE UNIQUE INDEX messages_nonce_idx
    ON messages (channel_id, author_id, nonce)
    WHERE nonce IS NOT NULL;
