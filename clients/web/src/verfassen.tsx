// Das Eingabefeld.
//
// Noch ohne Markdown und Mentions: der Renderer dafuer braucht eine
// strikte Allowlist, und eine halbe Allowlist ist eine Luecke.
// Was es hier gibt, ist das Verhalten, das man erwartet -- Enter
// schickt, Shift+Enter bricht die Zeile um -- und eine ehrliche
// Fehlermeldung, wenn der Server ablehnt.
//
// Emoji gibt es, und sie kosten den Server nichts: `normalize_content`
// zaehlt Zeichen statt Bytes, und die Pruefung auf unsichtbare Zeichen
// laeuft ueber Namen und ausdruecklich nicht ueber Nachrichtentext --
// sonst zerfiele jede Emoji-Familie an ihrem Nullbreitenverbinder. Was
// gefehlt hat, war nur das Auswahlfeld; es steht in `emojiwahl.tsx`.

import {
  direktbeschriftung,
  hat,
  istApiFehler,
  istOhneServer,
  KEINE_RECHTE,
  offenerKanal,
} from "@rookery/client-core";
import { Permission } from "@rookery/proto";
import { useEffect, useRef, useState, type KeyboardEvent } from "react";

import { Emojiknopf } from "./emojiwahl";
import { sitzung, useSpeicher } from "./sitzung";

const SENDEN = BigInt(Permission.SEND_MESSAGES);

export function Verfassen() {
  const kanal = useSpeicher((z) => z.offen.kanal);
  const offener = useSpeicher(offenerKanal);
  const leute = useSpeicher((z) => z.leute);
  const ich = useSpeicher((z) => z.nutzer);
  // Die Rechte **im Kanal**, mit den Ueberschreibungen gerechnet, so wie
  // der Server sie geschickt hat (`channels/{id}/permissions/@me`).
  // Fehlt der Eintrag, ist er noch nicht gefragt -- dann gilt die
  // Serverebene, und das Feld bleibt eher offen als zu Unrecht gesperrt.
  //
  // In einem Kanal **ohne Server** gibt es keine Serverebene, auf die man
  // zurueckfallen koennte: dort steht im Eintrag die feste Menge, die ein
  // Teilnehmer hat, und `SEND_MESSAGES` ist darin.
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
  const feld = useRef<HTMLTextAreaElement>(null);
  // Wohin die Einfuegemarke nach dem naechsten Zeichnen gehoert. React
  // setzt den Wert des Feldes erst dann; wer die Marke vorher setzt,
  // setzt sie im alten Text, und der Browser schiebt sie beim neuen ans
  // Ende. `null` heisst: nichts anzufassen.
  const marke = useRef<number | null>(null);
  // Ob die Einfuegemarke ueberhaupt etwas bedeutet. Ein Textfeld, in dem
  // noch niemand stand, meldet 0 -- und ein Emoji landete damit vor dem
  // Text statt dahinter. Also: solange das Feld keinen Fokus hatte,
  // haengt das Zeichen hinten an.
  const beruehrt = useRef(false);

  useEffect(() => {
    const ziel = marke.current;
    if (ziel === null) return;
    marke.current = null;
    feld.current?.setSelectionRange(ziel, ziel);
  }, [text]);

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

  /**
   * Setzt ein Emoji an die Einfuegemarke.
   *
   * An die Marke und nicht hinten dran: wer mitten im Satz ein Emoji
   * einsetzt, will es dort. Steht etwas in der Auswahl, wird es ersetzt
   * -- dasselbe, was Tippen tun wuerde.
   *
   * Der Fokus bleibt, wo er ist. Ihn hierher zu holen hiesse, die
   * Auswahlflaeche nach dem ersten Klick unbedienbar zu machen; die
   * Marke laesst sich an einem Feld ohne Fokus genauso setzen, und beim
   * naechsten Klick steht sie schon hinter dem vorigen Emoji.
   */
  function emojiEinfuegen(zeichen: string) {
    const stelle = beruehrt.current ? feld.current : null;
    const von = stelle?.selectionStart ?? text.length;
    const bis = stelle?.selectionEnd ?? text.length;
    setText(text.slice(0, von) + zeichen + text.slice(bis));
    marke.current = von + zeichen.length;
    // Ab jetzt steht die Marke dort, wo dieser Einschub endet, und das
    // naechste Emoji darf sich darauf verlassen.
    beruehrt.current = true;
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
      {/* Feld und Emoji-Knopf in einer Zeile. Die Auswahlflaeche schwebt
          **ueber** dem Verfasser und klappt nach oben auf: der Verfasser
          sitzt am unteren Rand, und eine Flaeche im Fluss wuerde beim
          Aufklappen die ganze Nachrichtenliste verschieben. */}
      <div className="verfasszeile">
        <textarea
          rows={1}
          ref={feld}
          value={text}
          disabled={gesperrt}
          placeholder={
            kanal === null || name === null
              ? "Kein Kanal offen"
              : darfSenden
                ? `Nachricht an ${name}`
                : "Nachrichten senden fehlt"
          }
          onFocus={() => {
            beruehrt.current = true;
          }}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={taste}
        />
        <Emojiknopf onWahl={emojiEinfuegen} gesperrt={gesperrt} />
      </div>
    </div>
  );
}
