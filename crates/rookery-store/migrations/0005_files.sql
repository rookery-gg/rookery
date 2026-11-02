-- Hochgeladene Dateien: die Bytes selbst.
--
-- Warum sie hier liegen und nicht in einem Objektspeicher, steht
-- ausfuehrlich im Modulkommentar von rookery-files/src/store.rs. Kurz:
-- PostgreSQL ist im Projekt schon das Verbindliche, wird schon gesichert und
-- ist schon von allen Knoten aus dasselbe — damit haelt der Upload die Regel
-- "kein Zustand im Prozess, der auch zwischen Knoten gelten muss" ein, ohne
-- einen weiteren Dienst im Entwicklungsstack. Ein Verzeichnis auf der Platte
-- eines Knotens wuerde sie brechen: der zweite Knoten liefert 404 fuer das
-- Bild, das der erste angenommen hat. S3/Garage/MinIO ist der Weg des
-- Betriebskonzepts und kommt mit den Nachrichtenanhaengen — dann als zweite
-- Umsetzung von FileStore, nicht als Aenderung an dieser Tabelle.
--
-- `key` ist der SHA-256 des Inhalts, hexadezimal und klein, 64 Zeichen.
-- Inhaltsadressiert und nicht als Snowflake, weil das drei Dinge auf einmal
-- erledigt: gleicher Inhalt ergibt gleiche Zeile (keine doppelte Ablage),
-- die Adresse aendert sich mit dem Inhalt (ein Zwischenspeicher darf sie
-- unbegrenzt halten), und der Schluessel aus dem URL-Pfad ist durch seine
-- Form auf 64 Hexzeichen festgelegt (`../..` ist keiner).
--
-- Kein `text`-CHECK auf diese Form: die verbindliche Pruefung ist
-- FileKey::parse, und sie steht vor jedem Schreib- und Lesepfad. Ein
-- CONSTRAINT hier waere eine zweite Stelle mit derselben Regel, und zwei
-- Stellen laufen auseinander.
--
-- Was ausdruecklich **nicht** hier ist:
--
--   * Eine Spalte, die sagt, wozu die Datei gehoert (Server, Nutzer,
--     Nachricht). Der Verweis geht in die andere Richtung: die Zeile des
--     Servers traegt den Schluessel. Weil der Schluessel der Inhalt ist,
--     koennen zwei Server dieselbe Zeile teilen, und ein Besitzer je Datei
--     waere dann falsch.
--   * Ein Zaehler der Verweise. Darum wird heute auch nichts aufgeraeumt:
--     unreferenzierte Bytes bleiben liegen. Das ist bei zwei Bildern je
--     Server bezahlbar und bei Anhaengen nicht — mit denen kommt die
--     Zaehlung oder ein Durchlauf ueber die Verweise.

CREATE TABLE files (
    -- SHA-256 des Inhalts, hexadezimal und klein geschrieben.
    key          text PRIMARY KEY,
    -- Der von uns erkannte Medientyp, nie der vom Client behauptete. Als
    -- Text und nicht als smallint: so steht in der Zeile, was ausgeliefert
    -- wird, und wer in die Tabelle schaut, braucht keine Tabelle der
    -- Zahlenwerte.
    content_type text NOT NULL,
    bytes        bytea NOT NULL,
    -- Nicht aus einer Snowflake zu lesen, weil der Schluessel keine ist.
    -- Der Zeitpunkt ist der des ersten Hochladens; ein zweites Hochladen
    -- desselben Inhalts aendert ihn nicht (ON CONFLICT DO NOTHING).
    created_at   timestamptz NOT NULL DEFAULT now()
);
