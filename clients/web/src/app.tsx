// Die Huelle: Gildenleiste, Kanalliste, Kanal.
//
// Drei Spalten, wie man es erwartet. Was hier auffaellt und kein
// Versehen ist: neben dem eigenen Namen steht bei fremden Nachrichten
// nur eine gekuerzte ID. Es gibt noch keinen Endpunkt, der zu einer
// Nutzer-ID einen Namen liefert, und erfundene Namen waeren schlimmer
// als sichtbare Luecken.

import {
  BILD_ARTEN,
  ersterKanal,
  hat,
  istApiFehler,
  istBetretbar,
  istClientFehler,
  KEINE_RECHTE,
  type Guild,
  type GuildTemplate,
} from "@rookery/client-core";
import { Permission } from "@rookery/proto";
import { useEffect, useRef, useState, type FormEvent } from "react";

import { Anmeldung } from "./anmeldung";
import { Nachrichten } from "./nachrichten";
import { Rollen } from "./rollen";
import { sitzung, useSpeicher } from "./sitzung";
import { Verfassen } from "./verfassen";

// Die Bits kommen aus dem erzeugten Schema. Eine zweite Liste neben
// `rechte.ts` liefe auseinander, und ein Knopf, der am falschen Bit
// haengt, erscheint dann fuer die falschen Leute.
const ROLLEN_VERWALTEN = BigInt(Permission.MANAGE_ROLES);
const KANAELE_VERWALTEN = BigInt(Permission.MANAGE_CHANNELS);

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
    // Die Flaeche zum Anlegen steht *neben* der Leiste und nicht in ihr.
    // Der Grund ist eine CSS-Falle: die Leiste scrollt (`overflow-y`), und
    // wer eine Achse auf `auto` setzt, bekommt die andere dazu -- ein
    // absolut gesetztes Kind waere an 4rem abgeschnitten, samt
    // Querbalken. Die Alternative waere, die Leiste nicht scrollen zu
    // lassen; die faellt mit dem zwanzigsten Server um.
    <>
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
                // Der erste **betretbare** Kanal und nicht der erste der
                // Liste: an Position 0 kann eine Kategorie stehen.
                const erster = ersterKanal(kanaele[id] ?? []);
                sitzung.speicher.getState().oeffnen(id, erster?.id ?? null);
                if (erster !== undefined) void sitzung.kanalOeffnen(id, erster.id);
              }}
            >
              {/* Ohne Logo bleibt das Kuerzel. Das ist keine Luecke: zwei
                  Anfangsbuchstaben sind das, was der Nutzer selbst
                  hingeschrieben hat, und ein Platzhalterbild waere
                  weniger. Das `alt` traegt den Namen, weil es hier den
                  Knopf benennt -- ein leeres `alt` liesse den Knopf fuer
                  eine Vorlesesoftware namenlos. */}
              {gilde.icon === undefined ? (
                kuerzel(gilde.name)
              ) : (
                <img src={sitzung.rest.dateiUrl(gilde.icon)} alt={gilde.name} />
              )}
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
      </nav>
      {neu ? <ServerAnlegen onSchliessen={() => setNeu(false)} /> : null}
    </>
  );
}

/**
 * Name und Vorlage fuer einen neuen Server.
 *
 * Mehr als ein `NameFeld`, darum eine eigene Flaeche -- und ausdruecklich
 * nicht mehr als das: Logo und Banner stellt man danach in den
 * Servereinstellungen ein. Sie hier schon zu fragen hiesse, den Upload vor
 * dem Anlegen zu halten, also vor der ID, zu der er gehoert.
 */
function ServerAnlegen({ onSchliessen }: { onSchliessen: () => void }) {
  const [name, setName] = useState("");
  const [gewaehlt, setGewaehlt] = useState("");
  const [vorlagen, setVorlagen] = useState<GuildTemplate[] | null>(null);
  const [vorlagenLuecke, setVorlagenLuecke] = useState(false);
  const [laeuft, setLaeuft] = useState(false);
  const [fehler, setFehler] = useState<string | null>(null);

  useEffect(() => {
    // Die Titel kommen vom Server und stehen nicht hier: eine zweite
    // Liste im Client laeuft irgendwann neben der ersten her, und dann
    // waehlt der Nutzer eine Vorlage, die es nicht mehr gibt.
    //
    // Geholt wird beim Oeffnen und nicht beim Start der Anwendung: die
    // Liste wird genau hier gebraucht, und sie ist kurz.
    let verworfen = false;
    void sitzung.rest.guildTemplates().then(
      (v) => {
        if (!verworfen) setVorlagen(v);
      },
      () => {
        // Ohne Liste bleibt das Anlegen moeglich -- ohne `template` legt
        // der Server einen Kanal `allgemein` an. Die Luecke wird gezeigt
        // und nicht verschwiegen.
        if (!verworfen) {
          setVorlagen([]);
          setVorlagenLuecke(true);
        }
      },
    );
    return () => {
      verworfen = true;
    };
  }, []);

  const vorlage = vorlagen?.find((v) => v.name === gewaehlt) ?? null;

  async function abschicken(e: FormEvent) {
    e.preventDefault();
    const sauber = name.trim();
    if (sauber.length === 0) return;
    setLaeuft(true);
    setFehler(null);
    try {
      // Ohne Auswahl geht `template` nicht mit, und das ist das heutige
      // Verhalten: der Server legt dann einen Kanal `allgemein` an.
      await sitzung.gildeAnlegen(
        sauber,
        gewaehlt === "" ? {} : { template: gewaehlt },
      );
      onSchliessen();
    } catch (e) {
      setFehler(meldung(e, "nicht angelegt"));
      setLaeuft(false);
    }
  }

  return (
    <form className="anlegen" onSubmit={abschicken}>
      <input
        autoFocus
        value={name}
        disabled={laeuft}
        placeholder="Name des Servers"
        onChange={(e) => setName(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Escape") onSchliessen();
        }}
      />
      <label>
        Vorlage
        <select
          value={gewaehlt}
          disabled={laeuft || vorlagen === null}
          onChange={(e) => setGewaehlt(e.target.value)}
        >
          <option value="">Ohne Vorlage</option>
          {(vorlagen ?? []).map((v) => (
            <option key={v.name} value={v.name}>
              {v.title}
            </option>
          ))}
        </select>
      </label>
      {vorlagen === null ? (
        <p className="leise vorschau">Vorlagen werden geladen …</p>
      ) : vorlagenLuecke ? (
        <p className="leise vorschau">
          Vorlagen nicht geladen. Es entsteht ein Kanal allgemein.
        </p>
      ) : (
        <Vorschau vorlage={vorlage} />
      )}
      <button type="submit" disabled={laeuft || name.trim().length === 0}>
        {laeuft ? "…" : "anlegen"}
      </button>
      {fehler !== null ? <p className="fehler">{fehler}</p> : null}
    </form>
  );
}

/**
 * Was die gewaehlte Vorlage anlegen wird.
 *
 * Steht hier, damit der Nutzer es vor dem Klick sieht und nicht danach.
 * Die Namen kommen aus derselben Antwort wie die Titel -- der Client
 * erfindet keinen Kanal dazu.
 */
function Vorschau({ vorlage }: { vorlage: GuildTemplate | null }) {
  if (vorlage === null) {
    return <p className="leise vorschau">Ein Kanal: #allgemein</p>;
  }
  if (vorlage.channels.length === 0 && vorlage.categories.length === 0) {
    return (
      <p className="leise vorschau">Kein Kanal. Du legst sie selbst an.</p>
    );
  }
  return (
    <ul className="leise vorschau">
      {vorlage.channels.map((k) => (
        <li key={k}>#{k}</li>
      ))}
      {vorlage.categories.map((kat) => (
        <li key={kat.name}>
          {kat.name}: {kat.channels.map((k) => `#${k}`).join(" ")}
        </li>
      ))}
    </ul>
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
      setFehler(meldung(e, "nicht angelegt"));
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

  const rechte = useSpeicher((z) =>
    z.offen.gilde === null ? KEINE_RECHTE : (z.rechte[z.offen.gilde] ?? KEINE_RECHTE),
  );

  const gilde = offen.gilde === null ? undefined : gilden[offen.gilde];
  const liste = offen.gilde === null ? [] : (kanaele[offen.gilde] ?? []);

  const [neu, setNeu] = useState(false);
  const [einstellungen, setEinstellungen] = useState(false);
  const [rollenOffen, setRollenOffen] = useState(false);

  // Gezeigt wird nur, was der Server auch erlaubt. Ein Knopf, der danach
  // mit 403 abgewiesen wird, ist ein Versprechen ohne Deckung -- und
  // gerechnet hat diese Rechte der Server, der Client liest sie nur.
  const darfRollen = hat(rechte, ROLLEN_VERWALTEN);
  const darfKanaele = hat(rechte, KANAELE_VERWALTEN);

  // Die Einstellungen haengen weiter am Besitzer und nicht an
  // "Server verwalten": der Server laesst Logo und Banner heute nur ihn
  // aendern, und ein Knopf, der mehr verspricht als die Route haelt, waere
  // genau die Zusage ohne Deckung. Faellt weg, sobald `MANAGE_GUILD` dort
  // greift -- dann steht hier `hat(rechte, SERVER_VERWALTEN)`.
  const darfEinstellen =
    gilde !== undefined && nutzer !== null && gilde.owner_id === nutzer.id;

  // Beim Wechsel des Servers schliesst die Flaeche: offen zu bleiben
  // hiesse, nach einem Klick in der Serverleiste die Einstellungen eines
  // anderen Servers vor sich zu haben. Fuer die Rollen gilt dasselbe.
  useEffect(() => {
    setEinstellungen(false);
    setRollenOffen(false);
  }, [offen.gilde]);

  return (
    <aside className="spalte">
      <header className={gilde?.banner === undefined ? undefined : "mit-banner"}>
        {gilde?.banner === undefined ? null : (
          // Leeres `alt`: das Banner traegt keine Nachricht, die der Name
          // daneben nicht schon traegt. "Banner von X" waere derselbe
          // Name zweimal vorgelesen.
          <img className="banner" src={sitzung.rest.dateiUrl(gilde.banner)} alt="" />
        )}
        {/* Der Name ist selbst der Knopf in die Einstellungen; dass man
            darauf klicken kann, sagt die Flaeche, die beim Darueberfahren
            aufgeht. Der Rollenknopf steht daneben und schneidet den Namen
            nicht ab: `.name` nimmt den uebrigen Platz und kuerzt mit
            Auslassungspunkten, statt den Knopf aus der Spalte zu
            schieben. */}
        {darfEinstellen && gilde !== undefined ? (
          <button
            className="kopfname"
            title="Servereinstellungen"
            aria-expanded={einstellungen}
            onClick={() => setEinstellungen(!einstellungen)}
          >
            <span className="name">{gilde.name}</span>
          </button>
        ) : (
          <span className="name">{gilde?.name ?? "Kein Server"}</span>
        )}
        {gilde !== undefined && darfRollen ? (
          <button className="flach" onClick={() => setRollenOffen(true)}>
            Rollen
          </button>
        ) : null}
      </header>
      {einstellungen && darfEinstellen && gilde !== undefined ? (
        <Servereinstellungen gilde={gilde} />
      ) : null}
      {rollenOffen && offen.gilde !== null ? (
        <Rollen gilde={offen.gilde} onZu={() => setRollenOffen(false)} />
      ) : null}
      <ul>
        {liste.map((k) =>
          // Eine Kategorie ist eine Ueberschrift und kein Knopf. Sie stand
          // hier bis zu den Vorlagen nicht zur Debatte, weil niemand eine
          // anlegen konnte; seit `gaming` und die drei anderen welche
          // mitbringen, ist sie der Normalfall. Als Knopf waere sie ein
          // Eintrag, der sich anklicken laesst und dann eine leere
          // Nachrichtenliste zeigt -- genau die Zusage ohne Deckung, die
          // der Server beim Schreiben ablehnt.
          //
          // Die Liste bleibt flach und wird nicht nach `parent_id`
          // verschachtelt: der Server sortiert sie nach `position`, und
          // die Vorlagen zaehlen so, dass jede Kategorie vor ihren
          // Kanaelen steht. Eine echte Verschachtelung samt Ein- und
          // Ausklappen gehoert zum Umsortieren der Kanalliste und ist ein
          // eigener Schritt.
          istBetretbar(k) ? (
            <li key={k.id}>
              <button
                className={k.id === offen.kanal ? "offen" : ""}
                onClick={() => void sitzung.kanalOeffnen(k.guild_id, k.id)}
              >
                <span className="raute">#</span>
                {k.name}
              </button>
            </li>
          ) : (
            <li key={k.id} className="kategorie">
              {k.name}
            </li>
          ),
        )}
      </ul>
      {gilde !== undefined && darfKanaele ? (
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

/**
 * Die Servereinstellungen: Logo und Banner.
 *
 * Bewusst klein. **Name und Beschreibung aendern gehoeren auch hierher**
 * -- der Server kann es laengst (`PATCH /api/v1/guilds/{id}`), die
 * Oberflaeche noch nicht. Der Rahmen ist dafuer gebaut: ein weiteres Feld
 * kommt als Geschwister der beiden Bildfelder dazu, und die Flaeche weiss
 * schon, dass sie nur dem Besitzer gezeigt wird. Was es nicht gibt, steht
 * hier auch nicht als graues Feld herum: ein Eingabefeld, das nichts
 * schickt, ist schlimmer als eine Zeile, die fehlt.
 */
function Servereinstellungen({ gilde }: { gilde: Guild }) {
  return (
    <div className="einstellungen">
      <Bildfeld
        titel="Logo"
        vorhanden={gilde.icon !== undefined}
        onDatei={(datei) => sitzung.logoSetzen(gilde.id, datei)}
        onEntfernen={() => sitzung.logoEntfernen(gilde.id)}
      />
      <Bildfeld
        titel="Banner"
        vorhanden={gilde.banner !== undefined}
        onDatei={(datei) => sitzung.bannerSetzen(gilde.id, datei)}
        onEntfernen={() => sitzung.bannerEntfernen(gilde.id)}
      />
    </div>
  );
}

/**
 * Ein Bild hochladen oder wegnehmen.
 *
 * "entfernen" erscheint nur, wenn es etwas zu entfernen gibt -- ein Knopf,
 * der nichts tut, laesst den Nutzer nach dem Grund suchen.
 */
function Bildfeld({
  titel,
  vorhanden,
  onDatei,
  onEntfernen,
}: {
  titel: string;
  vorhanden: boolean;
  onDatei: (datei: File) => Promise<void>;
  onEntfernen: () => Promise<void>;
}) {
  const [laeuft, setLaeuft] = useState(false);
  const [fehler, setFehler] = useState<string | null>(null);
  const feld = useRef<HTMLInputElement>(null);

  async function fuehren(tat: () => Promise<void>) {
    setLaeuft(true);
    setFehler(null);
    try {
      await tat();
    } catch (e) {
      setFehler(meldung(e, "nicht gespeichert"));
    } finally {
      setLaeuft(false);
      // Die Dateiauswahl leeren, und zwar auch nach einem Fehlschlag:
      // waehlt man danach dieselbe Datei erneut, meldet der Browser kein
      // `change` mehr, weil sich der Wert nicht geaendert hat -- der
      // zweite Versuch waere unmoeglich, ohne dass etwas auffaellt.
      const f = feld.current;
      if (f !== null) f.value = "";
    }
  }

  return (
    <div className="bildfeld">
      <label>
        {titel}
        <input
          ref={feld}
          type="file"
          accept={BILD_ARTEN}
          disabled={laeuft}
          onChange={(e) => {
            const datei = e.target.files?.[0];
            if (datei === undefined) return;
            void fuehren(() => onDatei(datei));
          }}
        />
      </label>
      {vorhanden ? (
        <button
          className="flach"
          disabled={laeuft}
          onClick={() => void fuehren(onEntfernen)}
        >
          entfernen
        </button>
      ) : null}
      {fehler !== null ? <p className="fehler">{fehler}</p> : null}
    </div>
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

/**
 * Der Satz, der dem Nutzer gezeigt wird.
 *
 * Gezeigt wird nur, was fuer Menschen gemeint ist: die Problemmeldung des
 * Servers und die Pruefung im Client. Der Text eines beliebigen Wurfs --
 * ein `TypeError` aus `fetch`, wenn das Netz weg ist -- ist englisch und
 * technisch; dafuer steht der Ersatz.
 */
function meldung(e: unknown, ersatz: string): string {
  return istApiFehler(e) || istClientFehler(e) ? e.message : ersatz;
}

/** Zwei Zeichen fuer die Gildenleiste: Anfangsbuchstaben der Woerter. */
function kuerzel(name: string): string {
  const teile = name.trim().split(/\s+/).slice(0, 2);
  return teile.map((t) => [...t][0] ?? "").join("").toUpperCase() || "?";
}
