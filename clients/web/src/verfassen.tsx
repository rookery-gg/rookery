// Das Eingabefeld.
//
// Noch ohne Markdown, Emoji und Mentions: der Renderer dafuer braucht
// eine strikte Allowlist, und eine halbe Allowlist ist eine Luecke.
// Was es hier gibt, ist das Verhalten, das man erwartet -- Enter
// schickt, Shift+Enter bricht die Zeile um -- und eine ehrliche
// Fehlermeldung, wenn der Server ablehnt.

import { istApiFehler } from "@rookery/client-core";
import { useState, type KeyboardEvent } from "react";

import { sitzung, useSpeicher } from "./sitzung";

export function Verfassen() {
  const kanal = useSpeicher((z) => z.offen.kanal);
  const kanaele = useSpeicher((z) => z.kanaele);
  const offen = useSpeicher((z) => z.offen.gilde);
  const [text, setText] = useState("");
  const [fehler, setFehler] = useState<string | null>(null);

  const name =
    offen === null || kanal === null
      ? null
      : (kanaele[offen]?.find((k) => k.id === kanal)?.name ?? null);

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
        placeholder={name === null ? "Kein Kanal offen" : `Nachricht an #${name}`}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={taste}
      />
    </div>
  );
}
