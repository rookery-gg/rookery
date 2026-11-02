// Das Eingabefeld.
//
// Noch ohne Markdown, Emoji und Mentions: der Renderer dafuer braucht
// eine strikte Allowlist, und eine halbe Allowlist ist eine Luecke.
// Was es hier gibt, ist das Verhalten, das man erwartet -- Enter
// schickt, Shift+Enter bricht die Zeile um -- und eine ehrliche
// Fehlermeldung, wenn der Server ablehnt.

import {
  direktbeschriftung,
  istApiFehler,
  istOhneServer,
  offenerKanal,
} from "@rookery/client-core";
import { useState, type KeyboardEvent } from "react";

import { sitzung, useSpeicher } from "./sitzung";

export function Verfassen() {
  const kanal = useSpeicher((z) => z.offen.kanal);
  const offener = useSpeicher(offenerKanal);
  const leute = useSpeicher((z) => z.leute);
  const ich = useSpeicher((z) => z.nutzer);
  const [text, setText] = useState("");
  const [fehler, setFehler] = useState<string | null>(null);

  // Die Anrede nennt, wohin es geht. Ein Kanal ohne Server hat keinen
  // Namen, der danebenstehen koennte -- darum derselbe Weg zur
  // Beschriftung wie in der Spalte und im Kopf.
  //
  // Eine Erwaehnung schreibt man heute als `<@ID>`. Es gibt **keine**
  // Auswahlliste dafuer, und das hat einen Grund: die braeuchte die
  // Mitglieder eines Servers, und die Liste dazu gehoert dem Schritt mit
  // den Rollen (`GET /api/v1/guilds/{id}/members`) -- in diesem Zweig gibt
  // es sie nicht. Eine Auswahl, die nur in Direktnachrichten erschiene,
  // waere ein Unterschied, der wie ein Fehler aussieht; also gibt es sie
  // nirgends, bis es sie ueberall geben kann.
  const name =
    offener === undefined || ich === null
      ? null
      : istOhneServer(offener)
        ? direktbeschriftung(offener, ich.id, (id) => leute[id]?.display_name)
        : `#${offener.name}`;

  async function schicken() {
    const inhalt = text.trim();
    if (inhalt.length === 0 || kanal === null) return;
    // Das Feld sofort leeren: wer getippt hat, will weitertippen. Geht
    // es schief, kommt der Text zurueck -- verloren ist er nie.
    setText("");
    setFehler(null);
    try {
      await sitzung.senden(inhalt);
    } catch (e) {
      setText(inhalt);
      setFehler(istApiFehler(e) ? e.message : "nicht gesendet");
    }
  }

  function taste(e: KeyboardEvent<HTMLTextAreaElement>) {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void schicken();
    }
  }

  return (
    <div className="verfassen">
      {fehler !== null ? <p className="fehler">{fehler}</p> : null}
      <textarea
        rows={1}
        value={text}
        disabled={kanal === null}
        placeholder={name === null ? "Kein Kanal offen" : `Nachricht an ${name}`}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={taste}
      />
    </div>
  );
}
