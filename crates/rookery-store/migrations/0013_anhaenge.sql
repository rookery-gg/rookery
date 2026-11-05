-- Anhaenge an Nachrichten: der Verweis von einer Nachricht auf eine Datei.
--
-- Eine **eigene Tabelle** und kein Array an `messages`, und das ist die
-- Entscheidung dieser Datei. Drei Gruende, jeder fuer sich ausreichend:
--
--   * Ein Anhang ist nicht ein Schluessel, sondern fuenf Angaben — ID, Datei,
--     Name, Medientyp, Groesse. Ein Array aus zusammengesetzten Typen ist in
--     PostgreSQL moeglich und in jedem Werkzeug danach eine Qual; ein Array
--     aus JSON waere ein Schema ohne Schema.
--   * Der Verweis geht von der Nachricht zur Datei, also braucht er einen
--     Fremdschluessel auf `files(key)`. Ein Array traegt keinen.
--   * Ein Zaehler ueber die Verweise — die Voraussetzung dafuer, dass
--     irgendwann unreferenzierte Bytes aufgeraeumt werden (0005_files.sql
--     nennt es und verschiebt es ausdruecklich auf die Anhaenge) — braucht
--     Zeilen, die man zaehlen kann. Aus einem Array laesst sich das
--     rechnen, aber nur mit einem Aufklappen ueber die ganze Tabelle.
--
-- `filename` und `content_type` stehen **hier** und nicht in `files`, obwohl
-- `files.content_type` existiert. Der Name ist der des Hochladenden und
-- gehoert dem Anhang, nicht dem Inhalt: zwei Nachrichten mit derselben Datei
-- unter verschiedenen Namen sind **eine** Zeile in `files` und **zwei** hier.
-- Genau deshalb kann in `files` kein Name stehen — dort waere er der Name
-- desjenigen, der die Bytes zufaellig zuerst hochgeladen hat. Der Medientyp
-- steht aus demselben Grund dabei: so kommt eine Anhangliste ohne Verbund
-- ueber den Bytespeicher aus, und ein Lesepfad fuer Anhaenge liest nie die
-- Bytes.
--
-- Was ausdruecklich **nicht** hier ist, und jedes Fehlen ist eine
-- Entscheidung:
--
--   * **Keine Spalten `width`, `height`, `duration_ms`, `blurhash`,
--     `waveform`.** `rookery.v1.Attachment` hat die Feldnummern schon, und
--     jede davon braeuchte einen Dekoder im Annahmepfad — den verweigert
--     rookery-docs/docs/11-datei-uploads.md §11.4 mit Begruendung. Eine
--     Spalte, die heute NULL bliebe, ist eine Zusage, die niemand einloest.
--   * **Keine Spalte `url`.** Die Adresse einer privaten Datei ist kurzlebig
--     signiert; eine gespeicherte waere abgelaufen, bevor sie jemand liest.
--     Der Client baut sie aus `file_key`.
--   * **Kein Zaehler in `files`.** Diese Tabelle ist die Voraussetzung
--     dafuer, nicht die Umsetzung: aufgeraeumt wird weiterhin nichts, und
--     `ON DELETE CASCADE` unten raeumt nur diese Zeilen, nie die Bytes.
--
-- Nicht idempotent im DO-$$-Stil von 0012_verwaltung.sql: CREATE TABLE ist
-- hier der ganze Inhalt, und `sqlx::migrate!` fuehrt jede Datei genau einmal
-- aus. Die Idempotenz dort war fuer ADD COLUMN noetig, nicht fuer eine neue
-- Tabelle.

CREATE TABLE message_attachments (
    -- Eine eigene Snowflake und nicht der Dateischluessel als Primaer-
    -- schluessel: auf dem Draht ist `rookery.v1.Attachment.id` eine
    -- fixed64, und derselbe Inhalt darf zweimal an derselben Nachricht
    -- haengen (zwei Namen, eine Zeile in `files`). Der Schluessel waere
    -- dann keiner.
    id           bigint PRIMARY KEY,
    -- CASCADE, weil ein Anhang ohne seine Nachricht nichts ist. Dass dabei
    -- die Zeile in `files` **bleibt**, ist kein Versehen: die Bytes koennen
    -- in einer anderen Nachricht derselben Rookery haengen, weil der
    -- Schluessel der Inhalt ist. Sie hier mitzuloeschen waere die
    -- Gelegenheit, einem Fremden sein Bild wegzunehmen.
    message_id   bigint NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    -- Kein ON DELETE am Fremdschluessel auf `files`, und das ist Absicht:
    -- es gibt keinen Pfad, der eine Zeile aus `files` loescht
    -- (`FileStore::delete` steht im Trait und wartet unbenutzt). Ein
    -- `ON DELETE CASCADE` hier waere die Zusage, dass das Loeschen einer
    -- Datei die Nachrichten mitnimmt, die sie zeigen — und das ist die
    -- falsche Richtung. Der RESTRICT der Vorgabe ist die richtige: wer
    -- irgendwann aufraeumt, muss vorher hierher sehen.
    file_key     text NOT NULL REFERENCES files(key),
    -- Der Name des Hochladenden. Geprueft wird er in
    -- `rookery_chat::model::normalize_filename` und nicht hier: ein CHECK
    -- waere eine zweite Stelle mit derselben Regel, und zwei Stellen laufen
    -- auseinander (dieselbe Begruendung wie beim fehlenden CHECK auf
    -- `files.key` in 0005_files.sql).
    filename     text NOT NULL,
    -- Der **erkannte** Medientyp, nie der behauptete.
    content_type text NOT NULL,
    -- Die Groesse in Bytes. Gespeichert und nicht aus `files.bytes`
    -- gerechnet: eine Anhangliste soll "1,2 MiB" sagen koennen, ohne die
    -- Datei zu laden. bigint und nicht integer — eine Groesse ist kein
    -- Zaehler, und 2 GiB sind keine Grenze, die hier stehen soll.
    size         bigint NOT NULL,
    -- Die Reihenfolge, in der die Anhaenge hochgeladen wurden.
    --
    -- Eine Spalte und keine Hoffnung auf die Rueckgabeordnung einer Abfrage
    -- ohne ORDER BY: die ist in PostgreSQL ausdruecklich keine Zusage. Bei
    -- hoechstens zehn Anhaengen je Nachricht ist smallint reichlich, und
    -- die enge Breite sagt genau das.
    position     smallint NOT NULL
);

-- Der eine Index, den der Lesepfad braucht: "alle Anhaenge dieser
-- Nachrichten, in ihrer Reihenfolge". Beide Spalten, weil die Sortierung
-- damit aus dem Index kommt und nicht aus einem Sort darueber.
--
-- Kein UNIQUE auf (message_id, position), obwohl es verlockend waere: die
-- Reihenfolge schreibt der Dienst in einem Rutsch aus einer Liste, und zwei
-- Zeilen mit derselben Position koennte nur ein Fehler **in** diesem
-- Schreibvorgang erzeugen — nicht ein zweiter Aufrufer. Ein UNIQUE waere
-- eine Zusage gegen einen Angreifer, den es nicht gibt, und er stuende einem
-- spaeteren Umsortieren im Weg (jedes Verschieben braeuchte dann eine
-- Zwischenstellung).
CREATE INDEX message_attachments_message_idx
    ON message_attachments (message_id, position);
