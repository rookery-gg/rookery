// Die Nachrichtenliste.
//
// Hier steht ausdruecklich die einfache Fassung: eine Liste, die nach
// unten scrollt, wenn man unten war. Nicht virtualisiert, kein
// bidirektionales Nachladen, kein Scroll-Anker bei nachladenden Bildern
// -- das ist laut Doku die fehleranfaelligste Komponente der ganzen
// Anwendung, und sie gehoert in einen eigenen Schritt mit eigenen Tests.
// Bis dahin traegt diese Fassung 50 Nachrichten, und das sagt sie auch.

import { entstanden, type Message } from "@rookery/client-core";
import { useEffect, useRef } from "react";

import { useSpeicher } from "./sitzung";

// Ein Selektor muss bei gleichem Zustand dieselbe Referenz liefern.
// Ein frisches `[]` im Zweig "noch nichts geladen" sieht fuer React
// jedes Mal nach einer Aenderung aus -- und dreht sich dann endlos.
const LEERE: readonly Message[] = [];

export function Nachrichten() {
  const kanal = useSpeicher((z) => z.offen.kanal);
  const nachrichten = useSpeicher((z) =>
    kanal === null ? LEERE : (z.nachrichten[kanal] ?? LEERE),
  );
  const ich = useSpeicher((z) => z.nutzer);
  const kasten = useRef<HTMLDivElement>(null);
  const warUnten = useRef(true);

  // Vor dem Zeichnen merken, ob der Leser unten stand; danach nur dann
  // mitziehen. Sonst reisst eine neue Nachricht jeden aus dem Text, der
  // gerade nach oben gescrollt hat.
  useEffect(() => {
    const k = kasten.current;
    if (k === null) return;
    if (warUnten.current) k.scrollTop = k.scrollHeight;
  }, [nachrichten.length, kanal]);

  if (kanal === null) {
    return (
      <div className="leer">
        <p className="leise">Kein Kanal offen.</p>
      </div>
    );
  }

  return (
    <div
      className="verlauf"
      ref={kasten}
      onScroll={(e) => {
        const el = e.currentTarget;
        warUnten.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
      }}
    >
      {nachrichten.length === 0 ? (
        <p className="leise mitte">Noch nichts geschrieben.</p>
      ) : (
        <p className="leise mitte">
          Die letzten {nachrichten.length} Nachrichten. Weiter zurueck geht
          noch nicht.
        </p>
      )}
      {nachrichten.map((m) => (
        <article key={m.id} className="nachricht">
          <span className="verfasser">
            {m.author_id === ich?.id ? (ich?.display_name ?? "ich") : `#${m.author_id.slice(-4)}`}
          </span>
          <time dateTime={new Date(entstanden(m.id)).toISOString()}>
            {uhrzeit(entstanden(m.id))}
          </time>
          <p>{m.content}</p>
        </article>
      ))}
    </div>
  );
}

function uhrzeit(ms: number): string {
  return new Date(ms).toLocaleTimeString("de-DE", {
    hour: "2-digit",
    minute: "2-digit",
  });
}
