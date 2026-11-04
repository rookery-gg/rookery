-- Serververwaltung: Regeln, Timeout, Sperren und Einladungen.
--
-- Vier Dinge in einer Datei, weil es ein Gedanke ist: wer herein darf, wer
-- bleibt und was er dabei zugesagt hat. Alle vier haengen an der Gilde und
-- an niemandem sonst -- ein Kanal ohne Server hat keine Regeln, keine
-- Sperren und keine Einladungen, und seine Teilnehmerliste ist die ganze
-- Zugangspruefung.
--
-- Was ausdruecklich **nicht** hier ist, und jedes Fehlen ist eine
-- Entscheidung und kein Rest:
--
--   * **Keine IP-Spalte am Ban.** Es wird im ganzen Projekt nirgends eine
--     IP gespeichert -- es gibt kein ConnectInfo, kein remote_addr und keine
--     Auswertung von x-forwarded-for. Eine Spalte `ip` waere damit eine
--     Zusage, die niemand einloest. Und sie waere auch mit Daten die
--     falsche: ein IP-Ban trifft bei Mobilfunk und geteilten Anschluessen
--     Fremde, die nie in diesem Server waren, und ist bei wechselnden
--     Adressen gegen den Gemeinten wirkungslos. Der Ban haengt an der
--     Nutzer-ID.
--   * **Kein `temporary` an der Einladung** (Discords "kickt beim
--     Trennen"). Das braucht Anwesenheit, und es gibt kein Praesenzregister.
--   * **Kein `channel_id` an der Einladung.** Wohin jemand nach dem
--     Beitritt landet, entscheidet der Client aus der Kanalliste; eine
--     Spalte dafuer waere eine Zusage ueber eine Oberflaeche, die es so
--     nicht gibt.
--   * **Keine Fassung am Regelwerk.** Erneute Annahme geaenderter Regeln
--     braeuchte eine Fassung je Regelwerk *und* eine Mitgliedschaft im
--     Zustand "wartet". Beides ist ein eigener Schritt; angenommen werden
--     die Regeln heute genau einmal, beim Beitritt.
--   * **Kein Audit-Log.** Wer wen gekickt oder gebannt hat, steht beim Ban
--     in `banned_by` und beim Kick nur im tracing-Log. Eine Tabelle fuer
--     Verwaltungsvorgaenge ist ein eigener Schritt; dass es sie nicht gibt,
--     steht hier, damit niemand sie fuer vorhanden haelt.
--
-- Idempotent im DO-$$-Stil von 0004_guild_description.sql und
-- 0010_pins_und_stumm.sql: ADD COLUMN auf eine vorhandene Spalte ist in
-- PostgreSQL ein Fehler, und ein zweiter Lauf soll nichts tun und nicht
-- scheitern.

-- ── Serverregeln ────────────────────────────────────────────────────────
--
-- Eine Spalte an der Gilde und **keine** eigene Tabelle: die Regeln sind
-- eine Eigenschaft des Servers wie Name und Beschreibung, es gibt genau
-- einen Text je Server, und gelesen wird er immer mit der Gilde. Eine
-- Tabelle waere ein JOIN auf dem Lesepfad, der bei jedem Oeffnen laeuft, fuer
-- eine Zeile.
--
-- NOT NULL DEFAULT '': der Leerstring heisst "keine Regeln". Ein NULL waere
-- ein dritter Zustand neben leer und gefuellt, und jede Lesestelle muesste
-- ihn auf den Leerstring abbilden -- also dieselbe Entscheidung an jeder
-- Stelle statt einmal hier. Dieselbe Wahl wie bei guilds.description.
DO $$ BEGIN
    ALTER TABLE guilds ADD COLUMN rules text NOT NULL DEFAULT '';
EXCEPTION
    WHEN duplicate_column THEN NULL;
END $$;

-- ── Timeout ─────────────────────────────────────────────────────────────
--
-- Ein Zeitstempel an der Mitgliedschaft und **kein** Loeschen und
-- Wiederanlegen: die Rollen, der Beitrittszeitpunkt und die Mitgliedschaft
-- selbst bleiben stehen. Durchgesetzt wird er in der Rechteberechnung
-- (permissions::effective, Schritt 6) und damit auf dem Schreibpfad -- eine
-- Pruefung nur in der Oberflaeche ist keine.
--
-- **Nullable**, und das ist die Entscheidung: NULL heisst "kein Timeout".
-- Ein `NOT NULL DEFAULT` mit einem Zeitpunkt in der Vergangenheit waere
-- dieselbe Aussage mit einer Luege im Wert -- jede Zeile truege dann einen
-- Timeout, der zufaellig abgelaufen ist, und niemand koennte "nie
-- stummgestellt" von "vor langer Zeit stummgestellt" unterscheiden.
--
-- Kein Index. Gelesen wird die Spalte immer mit der Mitgliedschaft, also
-- ueber deren Primaerschluessel; eine Abfrage "alle, deren Timeout jetzt
-- ablaeuft" gibt es nicht und soll es nicht geben -- ein Timeout laeuft von
-- selbst ab, weil die Rechnung die Uhr liest, und ein Dienst, der ihn aktiv
-- aufraeumt, waere ein zweiter Ort fuer dieselbe Entscheidung.
DO $$ BEGIN
    ALTER TABLE guild_members ADD COLUMN timeout_until timestamptz;
EXCEPTION
    WHEN duplicate_column THEN NULL;
END $$;

-- ── Sperren ─────────────────────────────────────────────────────────────
--
-- Eine Sperre ist das Paar aus Server und Nutzer, genau wie die
-- Mitgliedschaft -- und sie steht unabhaengig davon: wer gebannt wird,
-- verliert seine Mitgliedschaft, der Ban bleibt. Darum eine eigene Tabelle
-- und keine Spalte an guild_members.
--
-- Der Ban haengt an der **Nutzer-ID**. Siehe den Kopf dieser Datei, warum
-- es keine IP-Spalte gibt und auch nicht geben soll.
CREATE TABLE IF NOT EXISTS guild_bans (
    guild_id   bigint NOT NULL REFERENCES guilds(id) ON DELETE CASCADE,
    user_id    bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    -- Wer gebannt hat. Kein ON DELETE, wie bei guilds.owner_id und aus
    -- demselben Grund: ein geloeschter Nutzer wird anonymisiert, nicht
    -- entfernt (siehe users.deleted_at). Ein Ban ohne Urheber waere eine
    -- Sperre, die niemand verantwortet.
    banned_by  bigint NOT NULL REFERENCES users(id),
    -- Frei formatiert, Leerstring heisst "kein Grund angegeben". NOT NULL
    -- DEFAULT '' aus demselben Grund wie bei guilds.rules.
    reason     text NOT NULL DEFAULT '',
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (guild_id, user_id)
);

-- Kein zweiter Index. Beide Leserichtungen, die es gibt, traegt der
-- Primaerschluessel: "ist dieser Nutzer in diesem Server gebannt" (die
-- Pruefung in join_guild) liest beide Spalten, "die Sperren dieses Servers"
-- liest sein Praefix. Die Richtung "in welchen Servern ist dieser Nutzer
-- gebannt" fragt niemand -- und sie waere auch nichts, was jemand erfahren
-- soll.
--
-- Was ein Index braeuchte, ist die Gegenrichtung fuer das CASCADE von
-- users(id) -- aber die trifft `user_id`, und dafuer stuende der Index auf
-- (user_id). Er fehlt, weil ein geloeschter Nutzer der seltenste Vorgang
-- des Systems ist und der Scan dort einmal bezahlt wird, waehrend ein
-- zweiter Index bei jedem Ban kostet. Dass das eine Abwaegung ist und kein
-- Vergessen, steht hier.

-- ── Einladungen ─────────────────────────────────────────────────────────
--
-- Der Code ist der **Primaerschluessel** und ausdruecklich **keine
-- Snowflake**: eine Snowflake traegt ihren Entstehungszeitpunkt und ist
-- damit erratbar -- wer einen Code kennt, kann die Codes der
-- Nachbarmillisekunden aufzaehlen. Der Code kommt darum aus dem CSPRNG des
-- Betriebssystems; die Begruendung in ganzer Laenge steht an
-- `rookery_chat::model::invite_code`, aus dem er entsteht.
CREATE TABLE IF NOT EXISTS invites (
    code       text PRIMARY KEY,
    guild_id   bigint NOT NULL REFERENCES guilds(id) ON DELETE CASCADE,
    -- Wer eingeladen hat. Kein ON DELETE, wie bei guild_bans.banned_by.
    inviter_id bigint NOT NULL REFERENCES users(id),
    -- 0 heisst **unbegrenzt**. Zwei Konventionen fuer "keine Grenze" in
    -- einer Tabelle (hier eine 0, bei expires_at ein NULL), und das ist
    -- kein Schlendrian, sondern was die Typen verlangen: eine Einladung mit
    -- 0 erlaubten Verwendungen gibt es nicht, also ist die 0 frei; ein
    -- Zeitpunkt "nie" ist dagegen kein Zahlenwert, und ein Datum weit in
    -- der Zukunft waere eine Luege im Wert.
    max_uses   int NOT NULL DEFAULT 0,
    uses       int NOT NULL DEFAULT 0,
    -- NULL heisst: laeuft nie ab.
    expires_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now()
);

-- Die Einladungsliste eines Servers, neueste zuerst. Der Primaerschluessel
-- ist der Code und hilft dieser Richtung nicht; gebraucht wird sie von der
-- Verwaltungsoberflaeche **und** vom CASCADE, das beim Loeschen eines
-- Servers die verweisenden Zeilen finden muss.
--
-- Eine aufgebrauchte Einladung wird **nicht** geloescht: sie bleibt mit
-- uses = max_uses stehen und ist damit ungueltig. So sieht ein Verwalter in
-- der Liste, dass sein Link benutzt wurde, statt dass er verschwindet --
-- und darum traegt dieser Index auch die verbrauchten Zeilen und ist kein
-- Teilindex.
CREATE INDEX IF NOT EXISTS invites_guild_idx ON invites (guild_id, created_at DESC);
