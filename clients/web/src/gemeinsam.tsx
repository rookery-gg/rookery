// Was mehrere Flaechen der Oberflaeche brauchen.
//
// Hier steht ausdruecklich nur das, was **mehr als eine** Datei benutzt:
// der Fuss der zweiten Spalte (es gibt seit den Direktnachrichten zwei
// solche Spalten), der Satz, der aus einem Wurf wird, der Name zu einer
// Nutzer-ID und das Fuehren einer Tat, die scheitern kann. Alles andere
// gehoert zu seiner Flaeche.
//
// Eine eigene Datei und nicht `app.tsx`, aus der die anderen es holen:
// `app.tsx` holt seinerseits aus `direkt.tsx`, und das waere ein Ring
// zwischen zwei Modulen -- er laeuft, bis ihn jemand umstellt, und dann
// ist eine Haelfte beim Laden noch `undefined`.

import {
  istApiFehler,
  istClientFehler,
  kurzeId,
  type Snowflake,
  type User,
} from "@rookery/client-core";
import { useState, type ReactNode } from "react";

import { sitzung, useSpeicher } from "./sitzung";

export function Spaltenfuss() {
  const nutzer = useSpeicher((z) => z.nutzer);

  return (
    <footer>
      {/* Die eigene ID im `title`: sie ist das, was man einem anderen
          nennt, damit er einem schreiben kann. Den Benutzernamen sieht
          man selbst, die ID steht nirgends sonst in der Oberflaeche. */}
      <span title={nutzer?.id}>{nutzer?.display_name}</span>
      <button className="flach" onClick={() => void sitzung.abmelden()}>
        abmelden
      </button>
    </footer>
  );
}

/**
 * Der Satz, der dem Nutzer gezeigt wird.
 *
 * Gezeigt wird nur, was fuer Menschen gemeint ist: die Problemmeldung des
 * Servers und die Pruefung im Client. Der Text eines beliebigen Wurfs --
 * ein `TypeError` aus `fetch`, wenn das Netz weg ist -- ist englisch und
 * technisch; dafuer steht der Ersatz.
 */
export function meldung(e: unknown, ersatz: string): string {
  return istApiFehler(e) || istClientFehler(e) ? e.message : ersatz;
}

/**
 * Der Name eines Nutzers, oder seine gekuerzte ID.
 *
 * Nie ein erfundener Name: wer noch nicht geladen ist, steht als `#1234`
 * da. Eine Zeile in der Freundesliste, die den falschen Menschen nennt,
 * ist schlimmer als eine, die sichtbar noch nicht fertig ist.
 */
export function nameVon(leute: Record<Snowflake, User>, id: Snowflake): string {
  return leute[id]?.display_name ?? kurzeId(id);
}

/**
 * Der Benutzername eines Nutzers, oder nichts.
 *
 * Getrennt von {@link nameVon}, weil beide verschiedene Fragen
 * beantworten: der Anzeigename ist, was man liest, der Benutzername ist,
 * was man eintippt, um jemanden anzufragen. Zwei Menschen duerfen
 * denselben Anzeigenamen haben, den Benutzernamen nicht.
 */
export function benutzernameVon(
  leute: Record<Snowflake, User>,
  id: Snowflake,
): string | undefined {
  return leute[id]?.username;
}

/**
 * Ein Zeitpunkt, wie er in einer Zeile stehen kann.
 *
 * Mit Datum **und** Uhrzeit, auch wenn es heute ist: die beiden Stellen,
 * die ihn brauchen, nennen Fristen -- „stumm bis" und „laeuft ab" --, und
 * eine Uhrzeit allein waere bei einer Frist von einer Woche eine falsche
 * Auskunft. Dieselbe Form wie das `datum` in `kopf.tsx`; dass es dort
 * noch ein zweites Mal steht, ist eine Luecke, die mitgezogen wird, wenn
 * jemand diese Datei sowieso anfasst.
 */
export function zeitpunkt(ms: number): string {
  return new Date(ms).toLocaleString("de-DE", {
    day: "2-digit",
    month: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}

/**
 * Eine Tat, die laufen, scheitern und dabei einen Knopf sperren kann.
 *
 * Dasselbe Muster wie im `Bildfeld` der Servereinstellungen, nur als
 * Haken: jede Flaeche hier hat mehrere Knoepfe, die alle dasselbe
 * brauchen -- gesperrt, solange es laeuft, und eine Meldung, wenn es
 * schiefgeht. Ohne das waere jeder Knopf drei Zustandsvariablen.
 */
export function useTat(): {
  laeuft: boolean;
  fehler: string | null;
  fuehren: (tat: () => Promise<void>, ersatz: string) => void;
} {
  const [laeuft, setLaeuft] = useState(false);
  const [fehler, setFehler] = useState<string | null>(null);

  function fuehren(tat: () => Promise<void>, ersatz: string): void {
    setLaeuft(true);
    setFehler(null);
    void tat()
      .catch((e: unknown) => setFehler(meldung(e, ersatz)))
      .finally(() => setLaeuft(false));
  }

  return { laeuft, fehler, fuehren };
}

/**
 * Macht aus `<@123>` im Text ein `@Name`.
 *
 * Dieselbe Form, die der Server im Text sucht -- die Liste `mentions`
 * sagt **wer** gemeint ist, nicht **wo** im Text. Beides zusammen braucht
 * es: ohne die Stellen stuende die rohe Form da, und ohne die Liste
 * waere die Hervorhebung geraten.
 *
 * Wer noch nicht geladen ist, wird mit gekuerzter ID gezeigt und nicht
 * mit einem erfundenen Namen. Was **nicht** passiert: Markdown, Emoji,
 * Verweise. Der Renderer dafuer braucht eine strikte Allowlist, und eine
 * halbe Allowlist ist eine Luecke -- hier wird nur ein Muster ersetzt,
 * und das Ergebnis ist Text in einem React-Knoten und niemals HTML.
 */
export function mitErwaehnungen(
  text: string,
  leute: Record<Snowflake, { display_name: string }>,
): ReactNode[] {
  const teile: ReactNode[] = [];
  const muster = /<@(\d+)>/g;
  let zuletzt = 0;
  let treffer: RegExpExecArray | null;
  while ((treffer = muster.exec(text)) !== null) {
    if (treffer.index > zuletzt) teile.push(text.slice(zuletzt, treffer.index));
    const id = treffer[1] as Snowflake;
    teile.push(
      <span key={`${treffer.index}-${id}`} className="erwaehnung">
        @{leute[id]?.display_name ?? kurzeId(id)}
      </span>,
    );
    zuletzt = treffer.index + treffer[0].length;
  }
  if (zuletzt < text.length) teile.push(text.slice(zuletzt));
  return teile;
}
