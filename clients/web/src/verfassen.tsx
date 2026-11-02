// Das Eingabefeld.
//
// Noch ohne Markdown, Emoji und Mentions: der Renderer dafuer braucht
// eine strikte Allowlist, und eine halbe Allowlist ist eine Luecke.
// Was es hier gibt, ist das Verhalten, das man erwartet -- Enter
// schickt, Shift+Enter bricht die Zeile um -- und eine ehrliche
// Fehlermeldung, wenn der Server ablehnt.

import { hat, istApiFehler, KEINE_RECHTE } from "@rookery/client-core";
import { Permission } from "@rookery/proto";
import { useState, type KeyboardEvent } from "react";

import { sitzung, useSpeicher } from "./sitzung";

const SENDEN = BigInt(Permission.SEND_MESSAGES);

export function Verfassen() {
  const kanal = useSpeicher((z) => z.offen.kanal);
  const kanaele = useSpeicher((z) => z.kanaele);
  const offen = useSpeicher((z) => z.offen.gilde);
  // Die Rechte **im Kanal**, mit den Ueberschreibungen gerechnet, so wie
  // der Server sie geschickt hat (`channels/{id}/permissions/@me`).
  // Fehlt der Eintrag, ist er noch nicht gefragt -- dann gilt die
  // Serverebene, und das Feld bleibt eher offen als zu Unrecht gesperrt.
  const rechte = useSpeicher((z) => {
    const kanal = z.offen.kanal;
    if (kanal !== null) {
      const imKanal = z.kanalRechte[kanal];
      if (imKanal !== undefined) return imKanal;
    }
    return z.offen.gilde === null ? KEINE_RECHTE : (z.rechte[z.offen.gilde] ?? KEINE_RECHTE);
  });
  const [text, setText] = useState("");
  const [fehler, setFehler] = useState<string | null>(null);

  const name =
    offen === null || kanal === null
      ? null
      : (kanaele[offen]?.find((k) => k.id === kanal)?.name ?? null);

  // Gerechnet wird nicht: der Client liest, was der Server ausgewertet
  // hat. Eine zweite Auswertung hier liefe mit der ersten auseinander,
  // und dann sperrt die Oberflaeche etwas, das erlaubt ist, oder zeigt
  // als erlaubt, was der Server ablehnt.
  const darfSenden = hat(rechte, SENDEN);
  const gesperrt = kanal === null || !darfSenden;

  async function schicken() {
    const inhalt = text.trim();
    if (inhalt.length === 0 || kanal === null || !darfSenden) return;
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
      {/* Eine Begruendung statt stillem Nichtstun: ein Feld, das sich
          nicht bedienen laesst und nicht sagt, warum, sieht wie ein
          Fehler aus. */}
      {kanal !== null && !darfSenden ? (
        <p className="leise sperre">
          Hier darfst du nicht schreiben: dir fehlt in diesem Kanal das Recht
          "Nachrichten senden". Lesen darfst du weiter.
        </p>
      ) : null}
      <textarea
        rows={1}
        value={text}
        disabled={gesperrt}
        placeholder={
          kanal === null
            ? "Kein Kanal offen"
            : darfSenden
              ? `Nachricht an #${name ?? "?"}`
              : "Nachrichten senden fehlt"
        }
        onChange={(e) => setText(e.target.value)}
        onKeyDown={taste}
      />
    </div>
  );
}
