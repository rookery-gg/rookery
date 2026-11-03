-- Rollen, Rollenzuweisungen und Kanal-Ueberschreibungen.
--
-- Wie 0002 ein Ausschnitt aus rookery-docs/schema/postgres.sql, begrenzt auf
-- die Spalten, die der Code heute benutzt. Was dort noch steht und hier
-- fehlt: hoist, mentionable und managed an den Rollen. Keines davon wuerde
-- heute von irgendetwas gelesen, und ein Feld im Schema, das leer bliebe,
-- ist eine Zusage, die niemand einloest.
--
-- Die Migrationen werden nicht aufgezaehlt: `sqlx::migrate!("./migrations")`
-- in src/pg.rs liest das Verzeichnis beim Uebersetzen ein. Eine neue Datei
-- braucht darum keinen Eintrag irgendwo — sie braucht nur die naechste
-- Nummer.
--
-- Diese hiess beim Schreiben 0003 und heisst jetzt 0007: waehrenddessen sind
-- 0004 bis 0006 nach main gekommen. Eine Nummer *vor* einer schon
-- angewendeten Migration einzuschieben laesst `sqlx migrate` auf jeder
-- Datenbank stehenbleiben, die den spaeteren Stand schon hat -- die
-- Reihenfolge ist keine Sortierung der Dateinamen, sondern die Ordnung, in
-- der die Welt entstanden ist. 0003 bleibt frei; eine Luecke kostet nichts.

CREATE TABLE roles (
    id          bigint PRIMARY KEY,
    guild_id    bigint NOT NULL REFERENCES guilds(id) ON DELETE CASCADE,
    name        text NOT NULL,
    color       int NOT NULL DEFAULT 0,      -- 0xRRGGBB, 0 = keine Farbe
    position    int NOT NULL DEFAULT 0,
    -- Bitfeld, 18 von 64 Bits belegt. bigint ist vorzeichenbehaftet, wie bei
    -- den Snowflakes; das Vorzeichenbit ist Bit 63 und damit noch 45 neue
    -- Rechte entfernt. Waechst das Feld darueber hinaus, kommt eine zweite
    -- Spalte dazu — das ist billiger als numeric bei jeder Abfrage.
    permissions bigint NOT NULL DEFAULT 0,
    created_at  timestamptz NOT NULL DEFAULT now()
);

-- Die Rollenliste einer Gilde, in ihrer Anzeigeordnung. Die ID entscheidet
-- bei gleicher Position, damit die Liste stabil bleibt.
CREATE INDEX roles_guild_idx ON roles (guild_id, position, id);

-- Die Zuweisung einer Rolle an ein Mitglied.
--
-- @everyone steht hier **nie** drin: jedes Mitglied hat sie, und eine Zeile
-- je Mitglied waere eine Tatsache, die sich aus der Mitgliedschaft schon
-- ergibt. Darum ist diese Tabelle die Liste der *zusaetzlichen* Rollen.
CREATE TABLE member_roles (
    guild_id bigint NOT NULL,
    user_id  bigint NOT NULL,
    role_id  bigint NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
    PRIMARY KEY (guild_id, user_id, role_id),
    -- Zusammengesetzt auf guild_members und nicht einzeln auf users: eine
    -- Rolle kann nur jemand tragen, der in dieser Gilde ist. Wer sie
    -- verlaesst, verliert seine Rollen mit demselben CASCADE.
    FOREIGN KEY (guild_id, user_id)
        REFERENCES guild_members(guild_id, user_id) ON DELETE CASCADE
);

-- Fuer die Gegenrichtung: wer traegt diese Rolle. Der Primaerschluessel
-- beginnt mit guild_id und hilft dabei nicht.
CREATE INDEX member_roles_role_idx ON member_roles (role_id);

-- Kanal-Ueberschreibungen: erlaubt und verbietet je Kanal und Ziel.
--
-- Kein Fremdschluessel auf target_id. Das Ziel ist je nach kind eine Rolle
-- oder ein Nutzer, und ein Fremdschluessel kann nicht zwei Tabellen treffen.
-- Dafuer raeumt das Loeschen einer Rolle oder eines Nutzers die
-- Ueberschreibungen hier **nicht** mit weg — das macht der Dienst ueber
-- OverwriteStore::delete_for_target, und wer eine der beiden Zeilen loescht,
-- ohne das zu tun, hinterlaesst eine Ueberschreibung auf ein Ziel, das es
-- nicht mehr gibt. Die Auswertung uebergeht sie, weil sie zu keiner Rolle
-- des Mitglieds passt; aufgeraeumt gehoert sie trotzdem.
CREATE TABLE channel_overwrites (
    channel_id bigint NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    kind       smallint NOT NULL,   -- 1 Rolle, 2 Nutzer
    target_id  bigint NOT NULL,
    allow      bigint NOT NULL DEFAULT 0,
    deny       bigint NOT NULL DEFAULT 0,
    PRIMARY KEY (channel_id, kind, target_id)
);

-- Die Standardrolle fuer die Gilden, die es schon gibt.
--
-- Ohne diesen Nachtrag haetten sie keine Standardrolle, und damit duerfte
-- dort niemand ausser dem Inhaber etwas — die Auswertung beginnt bei
-- @everyone.
--
-- @everyone hat id = guild_id. Das ist kein Zufallsgriff, sondern spart die
-- Sonderbehandlung: die Standardrolle ist eine Zeile wie jede andere, kann
-- Ziel einer Kanal-Ueberschreibung sein, braucht keine Zeile in
-- member_roles und ist nicht loeschbar, weil `Role::is_everyone` genau
-- `id == guild_id` prueft. Discord macht es ebenso.
--
-- 16224 steht als Zahl da und nicht als Namen der Rechte: SQL kennt
-- `Permissions` nicht, und eine Migration, die spaeter anders rechnet als
-- beim ersten Lauf, ist keine Migration. Die Zahl ist
-- VIEW_CHANNEL | SEND_MESSAGES | ADD_REACTIONS | ATTACH_FILES |
-- EMBED_LINKS | SPEAK | VIDEO | SCREENSHARE und steht in
-- rookery-chat/src/permissions.rs als Permissions::EVERYONE_DEFAULT.
INSERT INTO roles (id, guild_id, name, position, permissions)
SELECT id, id, '@everyone', 0, 16224 FROM guilds;
