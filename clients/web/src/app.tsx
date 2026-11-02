// Die Huelle: Gildenleiste, Kanalliste, Kanal.
//
// Drei Spalten, wie man es erwartet. Was hier auffaellt und kein
// Versehen ist: neben dem eigenen Namen steht bei fremden Nachrichten
// nur eine gekuerzte ID. Es gibt noch keinen Endpunkt, der zu einer
// Nutzer-ID einen Namen liefert, und erfundene Namen waeren schlimmer
// als sichtbare Luecken.

import { istApiFehler } from "@rookery/client-core";
import { useEffect, useState, type FormEvent } from "react";

import { Anmeldung } from "./anmeldung";
import { Nachrichten } from "./nachrichten";
import { sitzung, useSpeicher } from "./sitzung";
import { Verfassen } from "./verfassen";

export function App() {
  const nutzer = useSpeicher((z) => z.nutzer);
  const [geprueft, setGeprueft] = useState(false);

  useEffect(() => {
    // Einmal beim Laden: gilt das gespeicherte Token noch?
    void sitzung.start().finally(() => setGeprueft(true));
  }, []);

  if (!geprueft) return <main className="tor"><p className="leise">…</p></main>;
  if (nutzer === null) return <Anmeldung />;

  return (
    <div className="huelle">
      <Gildenleiste />
      <Kanalspalte />
      <section className="kanal">
        <Nachrichten />
        <Verfassen />
      </section>
      <Zustandszeile />
    </div>
  );
}

function Gildenleiste() {
  const folge = useSpeicher((z) => z.gildenFolge);
  const gilden = useSpeicher((z) => z.gilden);
  const offen = useSpeicher((z) => z.offen.gilde);
  const kanaele = useSpeicher((z) => z.kanaele);

  const [neu, setNeu] = useState(false);

  return (
    <nav className="gilden">
      {folge.map((id) => {
        const gilde = gilden[id];
        if (gilde === undefined) return null;
        return (
          <button
            key={id}
            className={id === offen ? "gilde offen" : "gilde"}
            title={gilde.name}
            onClick={() => {
              const erster = kanaele[id]?.[0];
              sitzung.speicher.getState().oeffnen(id, erster?.id ?? null);
              if (erster !== undefined) void sitzung.kanalOeffnen(id, erster.id);
            }}
          >
            {kuerzel(gilde.name)}
          </button>
        );
      })}
      <button
        className="gilde neu"
        onClick={() => setNeu(!neu)}
        title="Server anlegen"
        aria-expanded={neu}
      >
        +
      </button>
      {neu ? (
        <NameFeld
          platzhalter="Name des Servers"
          onFertig={async (name) => {
            await sitzung.gildeAnlegen(name);
            setNeu(false);
          }}
          onAbbruch={() => setNeu(false)}
        />
      ) : null}
    </nav>
  );
}

/**
 * Ein Feld, ein Name, fertig.
 *
 * Ausdruecklich kein `prompt()`: das haelt den ganzen Tab an, laesst
 * sich nicht gestalten und ist mit der Tastatur schlechter bedienbar
 * als ein Eingabefeld, das schon den Fokus hat.
 */
function NameFeld({
  platzhalter,
  onFertig,
  onAbbruch,
}: {
  platzhalter: string;
  onFertig: (name: string) => Promise<void>;
  onAbbruch: () => void;
}) {
  const [wert, setWert] = useState("");
  const [laeuft, setLaeuft] = useState(false);
  const [fehler, setFehler] = useState<string | null>(null);

  async function abschicken(e: FormEvent) {
    e.preventDefault();
    const name = wert.trim();
    if (name.length === 0) return;
    setLaeuft(true);
    setFehler(null);
    try {
      await onFertig(name);
      setWert("");
    } catch (e) {
      setFehler(istApiFehler(e) ? e.message : "nicht angelegt");
    } finally {
      setLaeuft(false);
    }
  }

  return (
    <form className="namensfeld" onSubmit={abschicken}>
      <input
        autoFocus
        value={wert}
        disabled={laeuft}
        placeholder={platzhalter}
        onChange={(e) => setWert(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Escape") onAbbruch();
        }}
      />
      {fehler !== null ? <p className="fehler">{fehler}</p> : null}
    </form>
  );
}

function Kanalspalte() {
  const offen = useSpeicher((z) => z.offen);
  const gilden = useSpeicher((z) => z.gilden);
  const kanaele = useSpeicher((z) => z.kanaele);
  const nutzer = useSpeicher((z) => z.nutzer);

  const gilde = offen.gilde === null ? undefined : gilden[offen.gilde];
  const liste = offen.gilde === null ? [] : (kanaele[offen.gilde] ?? []);

  const [neu, setNeu] = useState(false);

  return (
    <aside className="spalte">
      <header>{gilde?.name ?? "Kein Server"}</header>
      <ul>
        {liste.map((k) => (
          <li key={k.id}>
            <button
              className={k.id === offen.kanal ? "offen" : ""}
              onClick={() => void sitzung.kanalOeffnen(k.guild_id, k.id)}
            >
              <span className="raute">#</span>
              {k.name}
            </button>
          </li>
        ))}
      </ul>
      {gilde !== undefined ? (
        neu ? (
          <NameFeld
            platzhalter="Name des Kanals"
            onFertig={async (name) => {
              if (offen.gilde === null) return;
              await sitzung.kanalAnlegen(offen.gilde, name);
              setNeu(false);
            }}
            onAbbruch={() => setNeu(false)}
          />
        ) : (
          <button className="flach" onClick={() => setNeu(true)}>
            + Kanal
          </button>
        )
      ) : null}
      <footer>
        <span title={nutzer?.id}>{nutzer?.display_name}</span>
        <button className="flach" onClick={() => void sitzung.abmelden()}>
          abmelden
        </button>
      </footer>
    </aside>
  );
}

function Zustandszeile() {
  const status = useSpeicher((z) => z.status);
  const text =
    status.art === "bereit"
      ? `verbunden mit ${status.node}${status.frisch ? "" : " (fortgesetzt)"}`
      : status.art === "wartet"
        ? `neuer Versuch in ${status.sekunden} s`
        : status.art === "aufgegeben"
          ? `getrennt: ${status.grund} (${status.code})`
          : status.art;

  return (
    <div className={`zustand ${status.art}`}>
      <span className="punkt" />
      {text}
    </div>
  );
}

/** Zwei Zeichen fuer die Gildenleiste: Anfangsbuchstaben der Woerter. */
function kuerzel(name: string): string {
  const teile = name.trim().split(/\s+/).slice(0, 2);
  return teile.map((t) => [...t][0] ?? "").join("").toUpperCase() || "?";
}
