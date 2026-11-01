-- Identitaet: Nutzer und Sitzungen.
--
-- Ausschnitt aus rookery-docs/schema/postgres.sql, begrenzt auf die Spalten,
-- die der Code heute benutzt. Die Namen und Typen sind dieselben, damit die
-- fehlenden Spalten spaeter dazukommen koennen, ohne etwas umzubenennen.
--
-- Alle IDs sind Snowflakes und werden von der Anwendung erzeugt, nicht von
-- der Datenbank: ein Dienst muss die ID einer Nachricht kennen, bevor er sie
-- schreibt, weil sie in dasselbe NATS-Ereignis gehoert.

-- Ausdruecklich in public, nicht in das erste Schema des Suchpfads.
-- Erweiterungen sind datenbankweit, ihr Typ aber schemagebunden: ohne
-- WITH SCHEMA landet citext dort, wo der erste Lauf zufaellig arbeitete,
-- und jeder spaetere Lauf in einem anderen Schema sieht nur noch
-- "existiert schon" und findet den Typ nicht.
CREATE EXTENSION IF NOT EXISTS citext WITH SCHEMA public;

CREATE TABLE users (
    id              bigint PRIMARY KEY,
    -- citext, obwohl die Anwendung schon klein schreibt: die Eindeutigkeit
    -- soll nicht davon abhaengen, dass jeder Schreibpfad daran denkt.
    username        citext NOT NULL UNIQUE,
    display_name    text,
    email           citext UNIQUE,
    email_verified  boolean NOT NULL DEFAULT false,
    -- NULL ist vorgesehen: ein Konto, das nur per Passkey oder SSO geht.
    password_hash   text,
    created_at      timestamptz NOT NULL DEFAULT now(),
    -- Anonymisieren statt loeschen, damit Nachrichten keine Waisen werden.
    deleted_at      timestamptz
);

CREATE TABLE sessions (
    id              bigint PRIMARY KEY,
    user_id         bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    -- SHA-256 des Token-Geheimnisses. Der Plan nennt die Spalte
    -- refresh_hash und meint damit ein Gespann aus kurzlebigem
    -- Zugriffstoken und langlebigem Refresh-Token. Rookery nimmt
    -- stattdessen ein einziges, undurchsichtiges Sitzungstoken: so ist eine
    -- Sitzung sofort widerrufbar, waehrend ein JWT bis zum Ablauf gilt, auch
    -- wenn der Nutzer "von allen Geraeten abmelden" drueckt.
    secret_hash     bytea NOT NULL,
    user_agent      text,
    created_at      timestamptz NOT NULL DEFAULT now(),
    last_used_at    timestamptz NOT NULL DEFAULT now(),
    expires_at      timestamptz NOT NULL,
    -- Widerrufen statt geloescht: die Geraeteliste in den Einstellungen soll
    -- zeigen koennen, wann sich ein Geraet abgemeldet hat.
    revoked_at      timestamptz
);

-- Fuer "von allen Geraeten abmelden" und die Geraeteliste. Teilindex, weil
-- widerrufene Sitzungen nie gesucht werden.
CREATE INDEX sessions_user_active_idx ON sessions (user_id) WHERE revoked_at IS NULL;
