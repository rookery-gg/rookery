-- Pins, Erwaehnungen und das Stummschalten.
--
-- Drei Dinge in einer Datei, weil es ein Gedanke ist: was eine Nachricht
-- ueber sich selbst hinaus traegt, und was ein Nutzer fuer sich einstellt.
-- Alles hier gilt fuer Server-Kanaele **und** fuer Kanaele ohne Server --
-- die Tabellen kennen den Unterschied nicht, und der Dienst prueft den
-- Zugang an einer Stelle (Chat::channel_access).

-- ── Pins ────────────────────────────────────────────────────────────────
--
-- Eine Spalte an der Nachricht und **keine** eigene Tabelle `pins` mit
-- einem `pinned_at`. Die waere eine zweite Quelle fuer dieselbe Tatsache:
-- auf dem Draht traegt den Pin ohnehin rookery.v1.Message.flags mit
-- MESSAGE_FLAG_PINNED (Feld 7), und dieses Feld muesste dann bei jedem
-- Lesen einer Nachricht aus ihr abgeleitet werden -- also ein JOIN auf dem
-- einen Lesepfad, der bei jedem Oeffnen eines Kanals laeuft.
--
-- Was die verworfene Tabelle gekonnt haette: sagen, **wann** gepinnt wurde,
-- und von wem. Beides fragt heute niemand, und die Pin-Liste kommt wie jede
-- Seite neueste zuerst -- also nach der ID der Nachricht, die ihren
-- Zeitpunkt schon traegt.
--
-- Idempotent im DO-$$-Stil von 0004_guild_description.sql: ADD COLUMN auf
-- eine vorhandene Spalte ist in PostgreSQL ein Fehler, und ein zweiter Lauf
-- der Migration soll nichts tun und nicht scheitern.
DO $$ BEGIN
    ALTER TABLE messages ADD COLUMN pinned boolean NOT NULL DEFAULT false;
EXCEPTION
    WHEN duplicate_column THEN NULL;
END $$;

-- Die Pin-Liste eines Kanals, neueste zuerst.
--
-- Teilindex, und der ist hier mehr als eine Sparmassnahme: angepinnt sind
-- eine Handvoll Nachrichten je Kanal und so gut wie keine im Ganzen. Ein
-- Vollindex ueber (channel_id, id DESC) steht als
-- messages_channel_idx schon da -- ein zweiter, der dieselben Zeilen
-- nochmal fuehrt, kostete bei jedem Schreiben und half nur beim Filtern.
-- So traegt der Index nur die gepinnten Zeilen, und das ist genau die
-- Menge, die die Abfrage will.
CREATE INDEX IF NOT EXISTS messages_pinned_idx
    ON messages (channel_id, id DESC)
    WHERE pinned;

-- ── Erwaehnungen ────────────────────────────────────────────────────────
--
-- **Eine Spalte bigint[] und keine eigene Tabelle.** Die Entscheidung haengt
-- an den Leserichtungen, die es gibt, und das ist genau eine: "die
-- Erwaehnungen dieser Nachricht", und die wird mit der Nachricht selbst
-- gelesen. Als Spalte ist sie eine Zeile; als Tabelle waere sie ein JOIN
-- oder eine zweite Abfrage je Seite -- auf dem Lesepfad, der bei jedem
-- Oeffnen eines Kanals laeuft, und fuer eine Liste, die fast immer leer ist.
-- Ein bigint[] ist in PostgreSQL dafuer ein ehrlicher Typ und kein Trick: er
-- traegt die Reihenfolge, die der Dienst zusagt, und laesst sich mit unnest
-- aufloesen.
--
-- Die verworfene Seite, und sie ist keine schwache: eine Tabelle
-- message_mentions (user_id, message_id) waere der Weg, auf dem spaeter
-- "alle Nachrichten, in denen ich erwaehnt wurde" ohne Scan geht -- mit
-- einem Index auf user_id statt eines GIN-Index ueber das Array, der dafuer
-- jede Schreiboperation verteuert. Gebaut ist sie nicht, weil es diese
-- Leserichtung nicht gibt: es gibt keine Erwaehnungsliste, keinen
-- Erwaehnungszaehler (der haengt am Ungelesen-Zaehler, und den gibt es
-- nicht) und keine Suche. Eine Tabelle mit Index fuer eine Abfrage, die
-- niemand stellt, waere eine Zusage, die niemand einloest.
--
-- Der Weg dorthin bleibt offen und kostet einen Satz: die Tabelle laesst
-- sich spaeter aus dieser Spalte fuellen, mit einem
-- INSERT ... SELECT unnest(mentions) FROM messages. Die Spalte bleibt dann
-- die Wahrheit oder faellt weg -- beides eine Migration, keine Umschreibung
-- des Dienstes.
--
-- NOT NULL DEFAULT '{}' und nicht NULL-faehig: "niemand erwaehnt" ist die
-- leere Liste. Ein NULL waere ein dritter Zustand neben leer und gefuellt,
-- und jede Lesestelle muesste ihn auf die leere Liste abbilden -- also
-- dieselbe Entscheidung an jeder Stelle statt einmal hier.
DO $$ BEGIN
    ALTER TABLE messages ADD COLUMN mentions bigint[] NOT NULL DEFAULT '{}';
EXCEPTION
    WHEN duplicate_column THEN NULL;
END $$;

-- **Kein Index auf mentions.** Ein GIN-Index ueber das Array waere der, den
-- "wo wurde ich erwaehnt" braucht, und genau diese Abfrage gibt es nicht --
-- siehe oben. Er kostete dafuer bei jedem Schreiben, also auf dem heissesten
-- Pfad des Dienstes. Hier steht, dass sein Fehlen Absicht ist.

-- ── Stummschalten ───────────────────────────────────────────────────────
--
-- Persoenliche Einstellung je Nutzer und Kanal, **kein Feld am Kanal**. Am
-- Kanal muesste jeder Leser wissen, fuer wen das Feld gilt: in der
-- Kanalliste eines Servers fuer den Anfragenden, in einem Ereignis an eine
-- Gilde fuer niemanden.
--
-- Dieselbe Art Tabelle wie channel_recipients -- ein Paar aus Kanal und
-- Nutzer --, nur in der anderen Leserichtung, und darum steht die andere
-- Spalte vorn. Das ist der ganze Unterschied und gleichzeitig die Antwort
-- auf die Frage nach dem Index: **die Leserichtung "meine stummen Kanaele"
-- braucht keinen eigenen Index, sie hat den Primaerschluessel.** Er beginnt
-- mit user_id, und das ist genau die Richtung -- anders als bei
-- guild_members, channel_recipients und relationships, wo der
-- Primaerschluessel die andere Richtung traegt und jede dieser Tabellen
-- darum einen zweiten Index bekommen hat. Ein Index auf (user_id) WHERE
-- muted waere hier ein zweiter Zugriffsweg fuer dieselbe Handvoll Zeilen je
-- Nutzer; er steht nicht da, damit niemand glaubt, er traege etwas.
--
-- Was ein Index braucht, ist die **Gegenrichtung**, und zwar nicht fuer eine
-- Abfrage des Dienstes: PostgreSQL legt fuer einen Fremdschluessel keinen
-- Index an, und ON DELETE CASCADE muss beim Loeschen eines Kanals die
-- verweisenden Zeilen finden. Ohne Index ist das ein Scan ueber die ganze
-- Tabelle -- bei jedem geloeschten Kanal, und ein Gruppen-DM wird geloescht,
-- sobald der letzte Teilnehmer geht.
--
-- Einen Zeitpunkt traegt die Zeile nicht, anders als guild_members.joined_at
-- und relationships.created_at: niemand fragt, seit wann ein Kanal stumm
-- ist, und eine Spalte dafuer waere ein Feld, das heute leer bliebe.
--
-- **Was das Stummschalten heute bewirkt, und was nicht.** Es ist diese Zeile
-- und sonst nichts. Es gibt keine Push-Benachrichtigungen -- push_tokens
-- steht im Zielschema in rookery-docs, nicht in diesem Code -- und keine
-- Ungelesen-Zaehler, also gibt es serverseitig nichts, was eine
-- Stummschaltung unterdruecken koennte. Wirksam wird sie allein dadurch,
-- dass der Client den Kanal leiser darstellt. Das steht hier, damit niemand
-- die Tabelle fuer mehr haelt, als sie ist.
CREATE TABLE IF NOT EXISTS channel_settings (
    -- Wem die Einstellung gehoert. Die Reihenfolge der Spalten im
    -- Primaerschluessel ist die Leserichtung "meine stummen Kanaele", und
    -- sie ist hier die Umkehrung von channel_recipients.
    user_id     bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    channel_id  bigint NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    -- NOT NULL DEFAULT false: "nicht eingestellt" ist das Fehlen der Zeile
    -- und nicht ein NULL in der Spalte. Eine Zeile mit NULL waere ein
    -- dritter Zustand, den der Dienst nirgends unterscheidet.
    muted       boolean NOT NULL DEFAULT false,
    PRIMARY KEY (user_id, channel_id)
);

-- Fuer das CASCADE beim Loeschen eines Kanals. Die Begruendung steht im Kopf
-- der Tabelle; channel_recipients braucht denselben Index aus demselben
-- Grund in der anderen Richtung und hat ihn dort.
CREATE INDEX IF NOT EXISTS channel_settings_channel_idx ON channel_settings (channel_id);
