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

import { Anhaenge } from "./anhaenge";
import { mitErwaehnungen, nameVon, useTat } from "./gemeinsam";
import { sitzung, useSpeicher } from "./sitzung";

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
  const leute = useSpeicher((z) => z.leute);
  const tat = useTat();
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
      {nachrichten.map((m) => {
        // Eine Erwaehnung **meiner** ID hebt die Zeile hervor. Geprueft
        // wird an der Liste, die der Server mitschickt, und nicht am Text:
        // dieselbe Regel ein zweites Mal im Client umzusetzen heisst, zwei
        // Antworten auf eine Frage zu haben.
        const meint = ich !== null && m.mentions.includes(ich.id);
        return (
          <article
            key={m.id}
            className={["nachricht", meint ? "erwaehnt" : "", m.pinned ? "gepinnt" : ""]
              .filter((c) => c.length > 0)
              .join(" ")}
          >
            <span className="verfasser">{nameVon(leute, m.author_id)}</span>
            <time dateTime={new Date(entstanden(m.id)).toISOString()}>
              {uhrzeit(entstanden(m.id))}
            </time>
            {m.pinned ? (
              <span className="nadel" title="angepinnt">
                {"\u{1F4CC}"}
              </span>
            ) : null}
            <button
              className="flach pinnknopf"
              disabled={tat.laeuft || kanal === null}
              onClick={() => {
                if (kanal === null) return;
                tat.fuehren(
                  () => sitzung.pinSetzen(kanal, m.id, !m.pinned),
                  "nicht geaendert",
                );
              }}
            >
              {m.pinned ? "loesen" : "anpinnen"}
            </button>
            {/* Der Text kann leer sein, wenn Anhaenge dabei sind -- ein
                Bild ohne Begleittext ist eine gueltige Nachricht. Dann
                faellt der Absatz weg, statt eine leere Zeile zu
                hinterlassen. */}
            {m.content.length > 0 ? <p>{mitErwaehnungen(m.content, leute)}</p> : null}
            <Anhaenge kanal={kanal} anhaenge={m.attachments} />
          </article>
        );
      })}
      {tat.fehler !== null ? <p className="fehler">{tat.fehler}</p> : null}
    </div>
  );
}

function uhrzeit(ms: number): string {
  return new Date(ms).toLocaleTimeString("de-DE", {
    hour: "2-digit",
    minute: "2-digit",
  });
}
