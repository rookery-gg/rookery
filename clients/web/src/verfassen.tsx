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
  const rechte = useSpeicher((z) =>
    z.offen.gilde === null ? KEINE_RECHTE : (z.rechte[z.offen.gilde] ?? KEINE_RECHTE),
  );
  const [text, setText] = useState("");
  const [fehler, setFehler] = useState<string | null>(null);

  const name =
    offen === null || kanal === null
      ? null
      : (kanaele[offen]?.find((k) => k.id === kanal)?.name ?? null);

  // Gefragt werden die Rechte auf Serverebene, weil das die sind, die der
  // Server gerechnet und geschickt hat (`permissions/@me`). Fuer die
  // Rechte im **Kanal** gibt es keinen solchen Endpunkt, und selbst
  // rechnen will dieser Client nicht: eine zweite Auswertung liefe
  // auseinander. Nimmt eine Kanal-Ueberschreibung das Senden weg, bleibt
  // das Feld darum offen und der Server lehnt mit einer sichtbaren
  // Meldung ab -- eine Sperre, die manchmal falsch liegt, waere
  // schlimmer als eine Meldung, die immer stimmt.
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
          Hier darfst du nicht schreiben: dir fehlt das Recht "Nachrichten
          senden" auf diesem Server. Lesen darfst du weiter.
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
