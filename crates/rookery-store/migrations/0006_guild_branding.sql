-- Serverlogo und Serverbanner: der Verweis von der Gilde auf die Datei.
--
-- Die Spaltennamen sind nicht frei gewaehlt. rookery-docs/schema/postgres.sql
-- nennt sie icon_key und banner_key, und der Kommentar in 0002_guilds.sql
-- sagt beide ausdruecklich als naechste Spalten voraus. Anders zu heissen
-- waere eine Umbenennung, die spaeter jemand nachziehen muesste.
--
-- NULL-faehig, und NULL heisst "keins" — nicht Leerstring. Der Schluessel
-- hat eine Form (64 Hexzeichen), und ein Leerstring ist keine davon; mit
-- NULL muss keine Lesestelle zwei Schreibweisen fuer dieselbe Abwesenheit
-- kennen. Im Modell entspricht das `Option<FileKey>`.
--
-- **Kein Fremdschluessel auf files(key)**, und das ist die Entscheidung
-- dieser Datei.
--
-- Fuer einen Fremdschluessel spricht viel: er wuerde ausschliessen, dass in
-- der Spalte ein Schluessel steht, zu dem es keine Bytes gibt — und das ist
-- der Fehler, der sich hier ueberhaupt machen laesst. Er wuerde ausserdem
-- genau das verhindern, was unerwuenscht ist: eine Datei zu loeschen, die
-- noch jemand benutzt.
--
-- Gewaehlt ist trotzdem `text`, aus zwei Gruenden:
--
--   * Es gibt heute kein Aufraeumen. Unreferenzierte Bytes bleiben liegen
--     (der Grund steht im Modulkommentar von rookery-files/src/store.rs),
--     also loescht niemand aus `files`, und damit schuetzt der
--     Fremdschluessel vor einem Vorgang, den es nicht gibt. Was er dagegen
--     kostet, faellt sofort an: jedes Setzen eines Logos nimmt eine Sperre
--     auf die Dateizeile, und jede spaetere Umsetzung von FileStore, die
--     die Bytes **nicht** in dieser Datenbank haelt — S3, Garage, MinIO,
--     der Weg des Betriebskonzepts —, kann die Zusage gar nicht mehr
--     einloesen. Der Fremdschluessel muesste dann fallen, und eine
--     Einschraenkung wieder herauszunehmen ist teurer als sie nie gesetzt
--     zu haben.
--   * ON DELETE haette keine richtige Antwort. CASCADE loescht den Server,
--     weil sein Logo verschwindet — absurd. SET NULL nimmt dem Server das
--     Logo, ohne dass jemand das verlangt hat. RESTRICT ist das, was man
--     will, aber genau dafuer gibt es heute keinen Loeschpfad.
--
-- Sobald die Verweise gezaehlt werden (mit den Nachrichtenanhaengen, siehe
-- 0005_files.sql), ist der Zaehler die verbindliche Stelle und nicht der
-- Fremdschluessel.

-- Serverlogo.
DO $$ BEGIN
    ALTER TABLE guilds ADD COLUMN icon_key text;
EXCEPTION
    WHEN duplicate_column THEN NULL;
END $$;

-- Serverbanner.
DO $$ BEGIN
    ALTER TABLE guilds ADD COLUMN banner_key text;
EXCEPTION
    WHEN duplicate_column THEN NULL;
END $$;
