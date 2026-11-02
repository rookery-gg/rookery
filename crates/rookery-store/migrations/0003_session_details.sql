-- Sitzungen ergaenzen: ein Index auf user_id fuer die Geraeteliste.
--
-- list_active durchsucht heute alle Zeilen des Nutzers linear.
-- Das ist bei zwei, drei Sitzungen kaum messbar — aber es ist
-- eine Unsicherheit, die keinen Wert hat. Ein Index koennte
-- bei tausenden Sitzungen (kein Mensch hat die, aber die
-- Absicht ist, die Tabelle sauber zu halten) den Unterschied
-- zwischen Millisekunden und Sekunden ausmachen.
--
-- Besser vorher, wenn der Index noch klein ist.

CREATE INDEX IF NOT EXISTS sessions_user_id_revoked_idx
    ON sessions (user_id) WHERE revoked_at IS NULL;
