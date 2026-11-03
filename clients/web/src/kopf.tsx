// Der Kopf des offenen Kanals: Beschriftung, Pinnwand, Stummschalten.
//
// Ein Kopf fuer beide Arten von Kanal. Der Unterschied ist die
// Beschriftung -- ein Server-Kanal hat einen Namen, ein 1:1-Gespraech
// keinen und wird nach dem anderen Teilnehmer benannt -- und die
// Teilnehmerleiste, die es nur bei einer Gruppe gibt. Zwei Koepfe waeren
// zweimal dieselbe Pinnwand und zweimal dieselbe Glocke.

import {
  direktbeschriftung,
  entstanden,
  istOhneServer,
  offenerKanal,
  type Message,
} from "@rookery/client-core";
import { useEffect, useState } from "react";

import { Teilnehmerleiste } from "./direkt";
import { mitErwaehnungen, nameVon, useTat } from "./gemeinsam";
import { sitzung, useSpeicher } from "./sitzung";

// Ein Selektor muss bei gleichem Zustand dieselbe Referenz liefern --
// ein frisches `[]` sieht fuer React jedes Mal nach einer Aenderung aus.
const LEERE: readonly Message[] = [];

export function Kanalkopf() {
  const kanal = useSpeicher(offenerKanal);
  const leute = useSpeicher((z) => z.leute);
  const ich = useSpeicher((z) => z.nutzer);
  const stumm = useSpeicher((z) => z.stumm);
  const [pinnwand, setPinnwand] = useState(false);
  const [teilnehmer, setTeilnehmer] = useState(false);
  const tat = useTat();

  // Beim Wechsel des Kanals zu: die Pinnwand des vorigen offen zu lassen
  // hiesse, die Pins eines anderen Kanals vor sich zu haben, bis sie
  // nachgeladen sind.
  useEffect(() => {
    setPinnwand(false);
    setTeilnehmer(false);
  }, [kanal?.id]);

  if (kanal === undefined || ich === null) return null;

  const ohneServer = istOhneServer(kanal);
  const beschriftung = ohneServer
    ? direktbeschriftung(kanal, ich.id, (id) => leute[id]?.display_name)
    : kanal.name;
  const istStumm = stumm[kanal.id] === true;
  const gruppe = ohneServer && kanal.kind === "group_dm";

  return (
    <header className="kanalkopf">
      <span className="name">
        {ohneServer ? null : <span className="raute">#</span>}
        {beschriftung}
      </span>
      {gruppe ? (
        <button
          className="flach"
          aria-expanded={teilnehmer}
          onClick={() => setTeilnehmer(!teilnehmer)}
        >
          {kanal.recipient_ids.length} Teilnehmer
        </button>
      ) : null}
      <button
        className="flach"
        aria-expanded={pinnwand}
        onClick={() => {
          const auf = !pinnwand;
          setPinnwand(auf);
          // Erst beim Aufschlagen holen, und bei jedem: die Pinnwand ist
          // ungeblaettert und kurz, und ein Pin, den ein anderer gerade
          // gesetzt hat, waere sonst erst nach einem Neuladen zu sehen.
          if (auf) tat.fuehren(() => sitzung.pinsLaden(kanal.id), "nicht geladen");
        }}
      >
        Pinnwand
      </button>
      {/* Die Glocke sagt, was gilt, und der Klick kehrt es um. Der
          `title` nennt die Wirkung und nicht den Zustand -- ein Knopf
          beschriftet sich mit dem, was er tut. */}
      <button
        className="flach"
        title={istStumm ? "Stummschaltung aufheben" : "Kanal stummschalten"}
        aria-pressed={istStumm}
        disabled={tat.laeuft}
        onClick={() =>
          tat.fuehren(
            () => sitzung.stummSetzen(kanal.id, !istStumm),
            "nicht geaendert",
          )
        }
      >
        {istStumm ? "\u{1F515}" : "\u{1F514}"}
      </button>
      {tat.fehler !== null ? <p className="fehler">{tat.fehler}</p> : null}
      {/* Die aufgeklappten Flaechen stehen **nach** allen Knoepfen: so
          bleibt die Knopfzeile eine Zeile, und was sie oeffnet, haengt
          darunter. */}
      {teilnehmer && gruppe ? <Teilnehmerleiste channelId={kanal.id} /> : null}
      {pinnwand ? <Pinnwand channelId={kanal.id} /> : null}
    </header>
  );
}

/**
 * Die angepinnten Nachrichten, neueste zuerst.
 *
 * Ohne Blaettern, wie der Server sie liefert: es sind hoechstens fuenfzig,
 * und das ist eine Grenze des Modells und nicht dieser Flaeche. Ein Klick
 * auf eine Zeile springt **nicht** an ihre Stelle im Verlauf -- dafuer
 * braeuchte es das Laden um eine Nachricht herum, und das gehoert zu der
 * Nachrichtenliste, die noch gebaut wird.
 */
function Pinnwand({ channelId }: { channelId: string }) {
  const pins = useSpeicher((z) => z.pins[channelId] ?? LEERE);
  const leute = useSpeicher((z) => z.leute);
  const tat = useTat();

  return (
    <div className="pinnwand">
      {pins.length === 0 ? (
        <p className="leise">Nichts angepinnt.</p>
      ) : (
        <ul>
          {pins.map((m) => (
            <li key={m.id}>
              <span className="verfasser">{nameVon(leute, m.author_id)}</span>
              <time dateTime={new Date(entstanden(m.id)).toISOString()}>
                {datum(entstanden(m.id))}
              </time>
              <p>{mitErwaehnungen(m.content, leute)}</p>
              <button
                className="flach"
                disabled={tat.laeuft}
                onClick={() =>
                  tat.fuehren(
                    () => sitzung.pinSetzen(channelId, m.id, false),
                    "nicht geloest",
                  )
                }
              >
                loesen
              </button>
            </li>
          ))}
        </ul>
      )}
      {tat.fehler !== null ? <p className="fehler">{tat.fehler}</p> : null}
    </div>
  );
}

function datum(ms: number): string {
  return new Date(ms).toLocaleString("de-DE", {
    day: "2-digit",
    month: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}
