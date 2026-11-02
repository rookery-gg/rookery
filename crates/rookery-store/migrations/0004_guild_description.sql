-- Spalten fuer Beschreibung, Thema und Kategorien hinzufuegen.
--
-- description bei guilds: freier Text, leer bedeutet "keine Beschreibung".
-- topic und parent_id bei channels: topic ist leer, wenn kein Thema gesetzt;
-- parent_id ist NULL, wenn der Kanal keiner Kategorie zugeordnet ist.
-- parent_id wird erst ueber eine Fremdschluesselbeziehung gehen, sobald
-- die API das Anlegen beliebiger Kategorien erlaubt — bis dahin reicht
-- die Datenintegritaetspruefung im Rust-Code, und ein CONSTRAINT waere
-- eine Zusage, die der Server noch nicht einloest.

-- Gildenbeschreibung.
DO $$ BEGIN
    ALTER TABLE guilds ADD COLUMN description text NOT NULL DEFAULT '';
EXCEPTION
    WHEN duplicate_column THEN NULL;
END $$;

-- Kanal-Thema.
DO $$ BEGIN
    ALTER TABLE channels ADD COLUMN topic text NOT NULL DEFAULT '';
EXCEPTION
    WHEN duplicate_column THEN NULL;
END $$;

-- Uebergordnete Kategorie.
DO $$ BEGIN
    ALTER TABLE channels ADD COLUMN parent_id bigint;
EXCEPTION
    WHEN duplicate_column THEN NULL;
END $$;
