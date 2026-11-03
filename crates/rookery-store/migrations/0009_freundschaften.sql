-- Freundschaften und Blocks.
--
-- Zwei Zeilen je Beziehung, eine pro Richtung. Jede Zeile gehoert dem
-- Nutzer in ihrem user_id und traegt **seine** Sicht: wer gefragt hat, hat
-- state 1 (ausstehend ausgehend), wer gefragt wurde, state 2 (ausstehend
-- eingehend). Eine Freundschaft sind zwei Zeilen mit state 3.
--
-- Die verworfene Alternative war **eine** Zeile (requester, target, state).
-- Sie spart die Haelfte der Zeilen und kostet mehr, als sie spart: jede
-- Liste braucht dann ein OR ueber zwei Spalten -- also zwei Indexe oder
-- einen Scan --, und "ausstehend eingehend" gegen "ausstehend ausgehend"
-- waere bei jedem Lesen aus der Spaltenstellung abzuleiten statt
-- gespeichert. Zwei Zeilen kosten dafuer, dass sie im Takt bleiben muessen;
-- dieser Preis ist in je einer Methode von RelationshipStore eingeschlossen
-- und steht nirgends sonst, und die mehrzeiligen Uebergaenge laufen in
-- einer Transaktion. Eine halbe Freundschaft -- einer sieht einen Freund,
-- der andere eine offene Anfrage -- waere ein Zustand, aus dem keine Seite
-- herauskommt.
--
-- Ein Block steht nur in **einer** Zeile, der des Blockierenden. Es gibt
-- keinen Zustand "blockiert von": dem Blockierten in seiner Liste eine
-- Zeile zu zeigen waere genau die Auskunft, die ein Block verhindert. Dass
-- ein Block in beide Richtungen wirkt, prueft der Dienst.
--
-- Die Werte von state sind die des Rust-Enums RelationshipState und
-- gleichzeitig die Drahtkodierung von rookery.v1.RelationshipState. 0 bleibt
-- frei und wird nie geschrieben: eine fehlende Beziehung ist das Fehlen der
-- Zeile und kein Zustand.
--
-- **CHECK (user_id <> other_id): ja, bewusst.** Die Begruendung ist nicht
-- "doppelt haelt besser" -- der Dienst lehnt eine Beziehung mit sich selbst
-- schon mit InvalidArgument ab, und eine Regel an zwei Stellen ist sonst
-- eine Stelle zu viel. Hier ist es eine andere Regel: eine Zeile mit
-- user_id = other_id ist nicht bloss unerwuenscht, sie ist die **eine**
-- Zeile, die ihr eigenes Gegenstueck waere. Jeder Uebergang dieser Tabelle
-- schreibt ein Paar; auf so einer Zeile schreibt er zweimal dieselbe, und
-- `block` loescht die Gegenzeile, also die, die er gerade gesetzt hat. Es
-- gibt keinen Weg zurueck, weil jeder Weg beide Richtungen anfasst. Genau
-- das ist der Fall, den die Datenbank ausschliessen soll -- und sie kann es
-- lokal, an einer einzelnen Zeile, ohne eine andere zu lesen. Die eigentliche
-- Zusage, "zu jeder Zeile gehoert eine Gegenzeile im passenden Zustand",
-- kann sie nicht halten: das waere ein CHECK ueber zwei Zeilen, und den gibt
-- es nicht. Der CHECK ist also der Teil des Paar-Gedankens, den dieses
-- Schema ueberhaupt ausdruecken kann, und er kostet pro INSERT einen
-- Vergleich.
CREATE TABLE IF NOT EXISTS relationships (
    -- Wem die Zeile gehoert. Die Reihenfolge der Spalten im
    -- Primaerschluessel ist die Leserichtung "meine Beziehungen".
    user_id     bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    other_id    bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    state       smallint NOT NULL,
    -- Eine Beziehung hat keine eigene Snowflake: sie ist das Paar aus zwei
    -- Nutzern. Darum ist der Zeitpunkt hier eine Spalte und nicht, wie
    -- sonst, aus einer ID zu lesen -- dieselbe Lage wie bei
    -- guild_members.joined_at in 0002_guilds.sql.
    --
    -- DEFAULT now() und nicht die Uhr des Dienstes: now() steht je
    -- Transaktion fest, also tragen beide Zeilen eines Paares denselben
    -- Zeitpunkt, und er entsteht dort, wo auch die Zeile entsteht.
    created_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, other_id),
    CONSTRAINT relationships_nicht_mit_sich_selbst CHECK (user_id <> other_id)
);

-- Fuer die Gegenrichtung: "wer hat mich blockiert", "wessen Zeile zeigt auf
-- mich". Der Primaerschluessel beginnt mit user_id und hilft dieser
-- Richtung nicht -- dieselbe Lage wie bei guild_members_user_idx und
-- channel_recipients_user_idx.
--
-- Gebraucht wird er von is_blocked_either_way, und das ist der Lesepfad vor
-- **jeder** Freundschaftsanfrage und spaeter vor jeder Direktnachricht.
CREATE INDEX IF NOT EXISTS relationships_other_idx ON relationships (other_id);
