// Die Huelle: Gildenleiste, zweite Spalte, Kanal, Mitgliederleiste.
//
// Drei Spalten, wie man es erwartet, und seit der Serververwaltung eine
// vierte. Die **zweite** gibt es seit den Direktnachrichten in zwei
// Ausfuehrungen: die Kanalliste eines Servers und die Liste der
// Gespraeche. Welche steht, entscheidet `offen.gilde` -- `null` heisst
// "kein Server offen", und dann sind die Direktnachrichten zu sehen. Ein
// eigenes Feld fuer die Ansicht waere ein zweiter Zustand, der mit diesem
// auseinanderlaufen kann.
//
// Dasselbe Feld entscheidet ueber die **vierte**: eine Mitgliederliste
// gibt es nur in einem Server. Ein Kanal ohne Server hat keine
// Mitgliedschaften, seine Teilnehmer stehen im Kopf.

import {
  BILD_ARTEN,
  ersterKanal,
  hat,
  istApiFehler,
  istBetretbar,
  istClientFehler,
  KEINE_RECHTE,
  type Channel,
  type Guild,
  type GuildTemplate,
  type Snowflake,
} from "@rookery/client-core";
import { Permission } from "@rookery/proto";
import { useEffect, useRef, useState, type FormEvent } from "react";

import { Anmeldung } from "./anmeldung";
import { Direktspalte, Freunde } from "./direkt";
import { meldung, Spaltenfuss } from "./gemeinsam";
import { Kanalkopf } from "./kopf";
import { Mitgliederleiste } from "./mitglieder";
import { Nachrichten } from "./nachrichten";
import { Rollen } from "./rollen";
import { sitzung, useSpeicher } from "./sitzung";
import { Verfassen } from "./verfassen";
import {
  Beitreten,
  Eigentumsuebergabe,
  Einladungen,
  Gebannte,
  Serverregeln,
} from "./verwaltung";

// Die Bits kommen aus dem erzeugten Schema. Eine zweite Liste neben
// `rechte.ts` liefe auseinander, und ein Knopf, der am falschen Bit
// haengt, erscheint dann fuer die falschen Leute.
const ROLLEN_VERWALTEN = BigInt(Permission.MANAGE_ROLES);
const KANAELE_VERWALTEN = BigInt(Permission.MANAGE_CHANNELS);
const SERVER_VERWALTEN = BigInt(Permission.MANAGE_GUILD);

export function App() {
  const nutzer = useSpeicher((z) => z.nutzer);
  const offen = useSpeicher((z) => z.offen);
  const [geprueft, setGeprueft] = useState(false);

  useEffect(() => {
    // Einmal beim Laden: gilt das gespeicherte Token noch?
    void sitzung.start().finally(() => setGeprueft(true));
  }, []);

  if (!geprueft) return <main className="tor"><p className="leise">…</p></main>;
  if (nutzer === null) return <Anmeldung />;

  // Kein Server und kein Kanal offen: das ist die Freundesliste. Es ist
  // nicht derselbe Fall wie "kein Kanal offen" in einem Server -- dort
  // fehlt etwas (die Vorlage `leer` legt keinen Kanal an), hier ist es
  // der Ort, an dem man steht.
  const beiFreunden = offen.gilde === null && offen.kanal === null;

  return (
    <div className="huelle">
      <Gildenleiste />
      {offen.gilde === null ? <Direktspalte /> : <Kanalspalte />}
      <section className="kanal">
        {beiFreunden ? (
          <Freunde />
        ) : (
          <>
            <Kanalkopf />
            <Nachrichten />
            <Verfassen />
          </>
        )}
      </section>
      {/* Die vierte Spalte steht nur bei einem offenen Server. Dass sie
          dann **fehlt** und nicht leer dasteht, traegt das Raster: die
          vierte Spur ist `auto` und faellt ohne Kind auf null zusammen.
          Siehe `.huelle` in `stil.css`. */}
      {offen.gilde === null ? null : <Mitgliederleiste gilde={offen.gilde} />}
      <Zustandszeile />
    </div>
  );
}

function Gildenleiste() {
  const folge = useSpeicher((z) => z.gildenFolge);
  const gilden = useSpeicher((z) => z.gilden);
  const offen = useSpeicher((z) => z.offen.gilde);
  const kanaele = useSpeicher((z) => z.kanaele);

  // Ein Feld fuer beide Flaechen und nicht zwei Schalter: sie stehen an
  // derselben Stelle neben der Leiste, und zwei offene Flaechen laegen
  // uebereinander.
  const [flaeche, setFlaeche] = useState<"anlegen" | "beitreten" | null>(null);

  return (
    // Die Flaeche zum Anlegen steht *neben* der Leiste und nicht in ihr.
    // Der Grund ist eine CSS-Falle: die Leiste scrollt (`overflow-y`), und
    // wer eine Achse auf `auto` setzt, bekommt die andere dazu -- ein
    // absolut gesetztes Kind waere an 4rem abgeschnitten, samt
    // Querbalken. Die Alternative waere, die Leiste nicht scrollen zu
    // lassen; die faellt mit dem zwanzigsten Server um.
    <>
      <nav className="gilden">
        {/* Der Weg zu den Direktnachrichten, oben und nicht unten: sie
            sind kein Server, aber sie stehen in derselben Leiste, weil
            sie dieselbe Frage beantworten -- wohin als Naechstes. */}
        <button
          className={offen === null ? "gilde heim offen" : "gilde heim"}
          title="Direktnachrichten"
          onClick={() => sitzung.speicher.getState().oeffnen(null, null)}
        >
          @
        </button>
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
          onClick={() => setFlaeche(flaeche === "anlegen" ? null : "anlegen")}
          title="Server anlegen"
          aria-expanded={flaeche === "anlegen"}
        >
          +
        </button>
        {/* Beitreten steht neben dem Anlegen und nicht darin: es ist der
            andere Weg zu demselben Ergebnis -- ein Server mehr in dieser
            Leiste -- und seit es Einladungen gibt, der **einzige** in
            einen fremden. Ein Pfeil hinein als Zeichen, kein Text: die
            Leiste ist 4rem breit, und "Beitreten" bricht darin um. Der
            `title` traegt das Wort. */}
        <button
          className="gilde neu"
          onClick={() =>
            setFlaeche(flaeche === "beitreten" ? null : "beitreten")
          }
          title="Server beitreten"
          aria-expanded={flaeche === "beitreten"}
        >
          {"→"}
        </button>
      </nav>
      {flaeche === "anlegen" ? (
        <ServerAnlegen onSchliessen={() => setFlaeche(null)} />
      ) : null}
      {flaeche === "beitreten" ? (
        <Beitreten onSchliessen={() => setFlaeche(null)} />
      ) : null}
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

  // Eine eigene Konstante und nicht `offen.gilde` an jeder Stelle: so
  // verengt der Uebersetzer den Typ einmal und behaelt die Verengung auch
  // im Rueckruf des Knopfes. Die Spalte zeigt nur Kanaele **eines Servers**
  // -- `kanaele` ist nach Server geschluesselt, und ein Kanal ohne Server
  // steht dort nicht. Darum ist der Server dieser Kanaele der offene und
  // nicht `k.guild_id`, das seit den Direktnachrichten fehlen darf.
  const server = offen.gilde;
  const gilde = server === null ? undefined : gilden[server];
  const liste = server === null ? [] : (kanaele[server] ?? []);

  // Ein Feld fuer beide Namensfelder und nicht zwei Schalter: sie stehen
  // an derselben Stelle, und zwei offene Felder laegen uebereinander.
  const [neu, setNeu] = useState<"kanal" | "kategorie" | null>(null);
  const [einstellungen, setEinstellungen] = useState(false);
  const [rollenOffen, setRollenOffen] = useState(false);

  // Gezeigt wird nur, was der Server auch erlaubt. Ein Knopf, der danach
  // mit 403 abgewiesen wird, ist ein Versprechen ohne Deckung -- und
  // gerechnet hat diese Rechte der Server, der Client liest sie nur.
  const darfRollen = hat(rechte, ROLLEN_VERWALTEN);
  const darfKanaele = hat(rechte, KANAELE_VERWALTEN);

  // Die Einstellungen haengen am Recht und nicht mehr am Besitz: der
  // Server prueft `MANAGE_GUILD` fuer Name, Beschreibung, Logo und Banner,
  // und der Eigentuemer hat es ohnehin immer.
  const darfEinstellen = gilde !== undefined && hat(rechte, SERVER_VERWALTEN);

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
        <Servereinstellungen
          gilde={gilde}
          onZu={() => setEinstellungen(false)}
        />
      ) : null}
      {rollenOffen && offen.gilde !== null ? (
        <Rollen gilde={offen.gilde} onZu={() => setRollenOffen(false)} />
      ) : null}
      {server === null ? null : (
        <Kanalliste
          gilde={server}
          liste={liste}
          offenerKanal={offen.kanal}
          darfVerwalten={darfKanaele}
        />
      )}
      {gilde !== undefined && darfKanaele ? (
        neu !== null ? (
          <NameFeld
            platzhalter={neu === "kanal" ? "Name des Kanals" : "Name der Kategorie"}
            onFertig={async (name) => {
              if (offen.gilde === null) return;
              if (neu === "kanal") await sitzung.kanalAnlegen(offen.gilde, name);
              else await sitzung.kategorieAnlegen(offen.gilde, name);
              setNeu(null);
            }}
            onAbbruch={() => setNeu(null)}
          />
        ) : (
          // Zwei Knoepfe nebeneinander, weil es zwei Dinge sind: ein Kanal
          // hat eine Nachrichtenliste, eine Kategorie ist eine
          // Ueberschrift. Die Kategorie wird erst **hier** anlegbar, weil
          // es bis zum Umsortieren nichts gab, womit man einen Kanal
          // hineinzoege -- eine Ueberschrift, unter die nie etwas kommt,
          // waere ein Knopf ohne Zweck gewesen.
          <div className="kanalanlegen">
            <button className="flach" onClick={() => setNeu("kanal")}>
              + Kanal
            </button>
            <button className="flach" onClick={() => setNeu("kategorie")}>
              + Kategorie
            </button>
          </div>
        )
      ) : null}
      <Spaltenfuss />
    </aside>
  );
}

/**
 * Wo der eingeklappte Zustand einer Kategorie liegt.
 *
 * **Im Browser und nirgends sonst.** Es gibt keinen Endpunkt dafuer und
 * kein Feld im Schema, und das ist eine Entscheidung: ob eine Ueberschrift
 * zugeklappt ist, ist die Sache des einzelnen Betrachters und nicht des
 * Servers. Ein Feld dafuer bliebe heute leer, und ein leeres Feld ist eine
 * Zusage, die niemand einloest.
 *
 * **Die benannte Folge:** der Zustand geht nicht zwischen Geraeten mit und
 * nicht einmal zwischen zwei Browsern auf demselben Rechner. Wer am Laptop
 * zuklappt, findet am Telefon alles offen. Das ist hinnehmbar — eine
 * zugeklappte Ueberschrift verliert keine Nachricht —, und es waere nicht
 * hinnehmbar, dafuer eine Serverschnittstelle zu erfinden, die niemand
 * verlangt hat.
 *
 * Geschluesselt je Server, damit zwei Server sich nicht in die Quere
 * kommen. Eine Liste der **zugeklappten** und nicht der offenen: eine neue
 * Kategorie ist dann offen, und das ist die richtige Vorgabe — wer sie
 * gerade angelegt hat, will sehen, was darin steht.
 */
const ZUGEKLAPPT_SCHLUESSEL = "rookery.zugeklappt";

/** Liest die zugeklappten Kategorien eines Servers. */
function zugeklappteLesen(gilde: Snowflake): Set<Snowflake> {
  try {
    const rohe = window.localStorage.getItem(`${ZUGEKLAPPT_SCHLUESSEL}.${gilde}`);
    if (rohe === null) return new Set();
    const gelesen: unknown = JSON.parse(rohe);
    // Geprueft und nicht geglaubt: in `localStorage` steht, was irgendwann
    // einmal eine aeltere Fassung dieses Clients hineingeschrieben hat.
    // Ein `as string[]` darauf waere eine Behauptung, und eine kaputte
    // Ablage riss dann die ganze Kanalliste mit.
    if (!Array.isArray(gelesen)) return new Set();
    return new Set(gelesen.filter((e): e is string => typeof e === "string"));
  } catch {
    // `localStorage` kann werfen: im privaten Fenster, bei gesperrten
    // Seitendaten, bei vollem Vorrat. Dann sind eben alle Kategorien
    // offen -- das ist die Vorgabe und kein Fehler, den der Nutzer sehen
    // muesste.
    return new Set();
  }
}

/** Schreibt sie zurueck, und schweigt, wenn das nicht geht. */
function zugeklappteSchreiben(gilde: Snowflake, menge: Set<Snowflake>): void {
  try {
    window.localStorage.setItem(
      `${ZUGEKLAPPT_SCHLUESSEL}.${gilde}`,
      JSON.stringify([...menge]),
    );
  } catch {
    /* siehe `zugeklappteLesen`: dann klappt es diesmal nicht wieder auf */
  }
}

/**
 * Die Kanalliste eines Servers, nach Kategorien gruppiert.
 *
 * **Eine Kategorie ist eine Ueberschrift und kein Kanal** — sie hat keine
 * Nachrichtenliste, und ein Klick darauf oeffnet keine. Seit dem
 * Umsortieren ist sie zusaetzlich ein Schalter: er klappt zu und wieder
 * auf, und mehr tut er nicht. Das ist der Unterschied, der hier den
 * Ausschlag gab — ein Knopf, der eine leere Nachrichtenliste zeigte, waere
 * eine Zusage ohne Deckung; einer, der eine Gruppe zuklappt, loest ein,
 * was er verspricht.
 *
 * Gruppiert wird nach `parent_id` und **nicht** nach der Reihenfolge der
 * flachen Liste. Beides zusammen waere zweimal dieselbe Auskunft: die
 * Vorlagen zaehlen `position` so, dass jede Kategorie vor ihren Kanaelen
 * steht, aber nach einer Umsortierung muss das nicht mehr gelten, und dann
 * entscheidet die Kategorie und nicht die Zaehlung.
 *
 * **Ziehen gibt es nicht**, und das ist bewusst weggelassen: ein
 * Ziehen-und-Ablegen braucht eine Treffer- und eine Einfuegeanzeige, einen
 * Weg mit der Tastatur und einen Weg auf dem Telefon, und ohne diese drei
 * waere es eine Bedienung, die nur mit der Maus und nur am Schreibtisch
 * funktioniert. „höher", „tiefer" und die Auswahl der Kategorie koennen
 * dasselbe, sind mit der Tastatur erreichbar und lesen sich vor. Wer das
 * Ziehen nachruestet, baut es daneben und nicht statt dessen.
 */
function Kanalliste({
  gilde,
  liste,
  offenerKanal,
  darfVerwalten,
}: {
  gilde: Snowflake;
  liste: readonly Channel[];
  offenerKanal: Snowflake | null;
  darfVerwalten: boolean;
}) {
  const [zugeklappt, setZugeklappt] = useState(() => zugeklappteLesen(gilde));
  // Die Bedienung zum Umsortieren steht nicht dauernd da: sie sind drei
  // Bedienelemente je Zeile in einer 15rem breiten Spalte, und die
  // Kanalliste ist der Weg in einen Kanal und nicht die Werkbank. Ein
  // Schalter kostet einen Klick und haelt die Liste lesbar.
  const [sortieren, setSortieren] = useState(false);

  // Beim Wechsel des Servers neu lesen, denn der Zustand haengt am Server.
  // Und das Sortieren zugeklappt lassen: es ist eine Handlung an *diesem*
  // Server, und offen zu bleiben hiesse, im naechsten gleich wieder
  // Pfeile vor sich zu haben.
  useEffect(() => {
    setZugeklappt(zugeklappteLesen(gilde));
    setSortieren(false);
  }, [gilde]);

  // Eine Fehlerzeile fuer die ganze Liste und nicht eine je Eintrag: es
  // ist immer nur eine Verschiebung unterwegs, und eine Zeile unter dem
  // Schalter wirft kein Raster um. Verschluckt wird der Fehler
  // ausdruecklich nicht -- ein Pfeil, der nichts tut und nichts sagt,
  // laesst den Nutzer nach dem Grund suchen.
  const [fehler, setFehler] = useState<string | null>(null);

  async function tun(lauf: () => Promise<void>) {
    setFehler(null);
    try {
      await lauf();
    } catch (e) {
      setFehler(meldung(e, "nicht verschoben"));
    }
  }

  function umklappen(kategorie: Snowflake) {
    setZugeklappt((vorher) => {
      const naechste = new Set(vorher);
      if (!naechste.delete(kategorie)) naechste.add(kategorie);
      zugeklappteSchreiben(gilde, naechste);
      return naechste;
    });
  }

  const kategorien = liste.filter((k) => !istBetretbar(k));
  // Die Kanaele ohne Kategorie stehen **vor** den Kategorien, unabhaengig
  // von ihrer `position`: eine Ueberschrift, unter der nichts steht, und
  // dahinter wieder lose Kanaele waere eine Liste, in der die Gruppierung
  // nichts mehr sagt. Die Vorlagen zaehlen ohnehin so.
  const lose = liste.filter((k) => istBetretbar(k) && k.parent_id === undefined);

  return (
    <ul className={sortieren ? "kanalliste sortieren" : "kanalliste"}>
      {darfVerwalten ? (
        <li className="sortierschalter">
          <button
            className="flach"
            aria-pressed={sortieren}
            onClick={() => setSortieren(!sortieren)}
          >
            {sortieren ? "fertig" : "umsortieren"}
          </button>
        </li>
      ) : null}
      {fehler !== null ? (
        <li>
          <p className="fehler">{fehler}</p>
        </li>
      ) : null}
      {lose.map((k) => (
        // Ein eigenes `li` je loser Kanal; die Kanaele einer Kategorie
        // stehen dagegen **im** `li` ihrer Ueberschrift. Ein `div` direkt
        // in einem `ul` waere kein `ul` mehr, und ein `ul` im `ul` waere
        // eine zweite Liste fuer dieselbe Sache.
        <li key={k.id}>
          <Kanalzeile
            gilde={gilde}
            kanal={k}
            kategorien={kategorien}
            offen={k.id === offenerKanal}
            sortieren={sortieren}
            tun={tun}
          />
        </li>
      ))}
      {kategorien.map((kategorie) => {
        const zu = zugeklappt.has(kategorie.id);
        const darin = liste.filter((k) => k.parent_id === kategorie.id);
        return (
          <li key={kategorie.id} className="kategorie">
            <div className="zeile">
              <button
                className="kategorieknopf"
                aria-expanded={!zu}
                onClick={() => umklappen(kategorie.id)}
              >
                {/* Das Dreieck ist aus Rahmen gebaut und kein Zeichen,
                    wie im Kopf der Spalte und aus demselben Grund: ein
                    Glyph wie "▾" ist je nach Schrift mal ein Pfeil, mal
                    ein Emoji und mal ein Kasten. */}
                <span className={zu ? "pfeil zu" : "pfeil"} />
                {kategorie.name}
              </button>
              {sortieren ? (
                <Schieber gilde={gilde} kanal={kategorie} tun={tun} />
              ) : null}
            </div>
            {/* Zugeklappt wird der Inhalt **nicht gezeichnet** und nicht
                nur verborgen: ein `display: none` liesse die Knoepfe in
                der Tabulatorfolge stehen, und wer mit der Tastatur geht,
                landete in einer Gruppe, die er zugeklappt hat.

                Der offene Kanal bleibt sichtbar, auch wenn seine
                Kategorie zu ist: sonst verschwindet aus der Liste genau
                der Eintrag, dessen Nachrichten daneben stehen -- und
                niemand findet zurueck. */}
            {darin
              .filter((k) => !zu || k.id === offenerKanal)
              .map((k) => (
                <Kanalzeile
                  key={k.id}
                  gilde={gilde}
                  kanal={k}
                  kategorien={kategorien}
                  offen={k.id === offenerKanal}
                  sortieren={sortieren}
                  tun={tun}
                  eingeruckt
                />
              ))}
          </li>
        );
      })}
    </ul>
  );
}

/**
 * Eine Zeile der Kanalliste: der Weg hinein, und beim Sortieren die
 * Bedienung dafuer.
 *
 * Steckt in der Kategorie-`li` und ist selbst keine: eine Liste in einer
 * Liste braeuchte ein zweites `ul`, und die Einrueckung macht die
 * Zugehoerigkeit schon sichtbar. Wer das fuer Screenreader genauer haben
 * will, braucht ein `role="group"` samt Beschriftung -- das gehoert zu
 * einem Durchgang ueber die ganze Oberflaeche und nicht hierher.
 */
function Kanalzeile({
  gilde,
  kanal,
  kategorien,
  offen,
  sortieren,
  tun,
  eingeruckt = false,
}: {
  gilde: Snowflake;
  kanal: Channel;
  kategorien: readonly Channel[];
  offen: boolean;
  sortieren: boolean;
  tun: (lauf: () => Promise<void>) => Promise<void>;
  eingeruckt?: boolean;
}) {
  return (
    <div className={eingeruckt ? "zeile eingeruckt" : "zeile"}>
      <button
        className={offen ? "offen" : ""}
        onClick={() => void sitzung.kanalOeffnen(gilde, kanal.id)}
      >
        <span className="raute">#</span>
        {kanal.name}
      </button>
      {sortieren ? (
        <>
          <Schieber gilde={gilde} kanal={kanal} tun={tun} />
          {/* Die Kategorie als Auswahlliste und nicht als Ziehen: sie
              nennt die Ziele beim Namen, geht mit der Tastatur und
              braucht keine Flaeche, die beim Darueberfahren aufgeht. */}
          <select
            aria-label={`Kategorie von ${kanal.name}`}
            value={kanal.parent_id ?? ""}
            onChange={(e) => {
              const ziel = e.target.value === "" ? undefined : e.target.value;
              void tun(() => sitzung.kanalInKategorie(gilde, kanal.id, ziel));
            }}
          >
            <option value="">keine Kategorie</option>
            {kategorien.map((kat) => (
              <option key={kat.id} value={kat.id}>
                {kat.name}
              </option>
            ))}
          </select>
        </>
      ) : null}
    </div>
  );
}

/**
 * „höher" und „tiefer" fuer einen Eintrag.
 *
 * Ein eigenes Stueck, weil eine Kategorie dieselben zwei Knoepfe braucht
 * wie ein Kanal — sie wird genauso verschoben, nur unter ihren
 * Geschwistern. Zweimal ausgeschrieben waere es zweimal dieselbe
 * Entscheidung.
 *
 * Ob der Knopf etwas bewegt, entscheidet `kanalVerschieben`: es findet
 * keinen Nachbarn und tut nichts. Hier steht darum kein `disabled` am
 * Rand der Liste -- das waere eine zweite Rechnung darueber, wer wessen
 * Nachbar ist, und zwei davon laufen auseinander.
 */
function Schieber({
  gilde,
  kanal,
  tun,
}: {
  gilde: Snowflake;
  kanal: Channel;
  tun: (lauf: () => Promise<void>) => Promise<void>;
}) {
  return (
    <>
      <button
        className="flach schieber"
        title="Eine Stelle höher"
        onClick={() =>
          void tun(() => sitzung.kanalVerschieben(gilde, kanal.id, "hoch"))
        }
      >
        ↑
      </button>
      <button
        className="flach schieber"
        title="Eine Stelle tiefer"
        onClick={() =>
          void tun(() => sitzung.kanalVerschieben(gilde, kanal.id, "runter"))
        }
      >
        ↓
      </button>
    </>
  );
}

/**
 * Die Servereinstellungen: Logo, Banner, Regeln, Eigentum, Sperren,
 * Einladungen.
 *
 * Die Flaeche selbst haengt an „Server verwalten" (`darfEinstellen` in der
 * `Kanalspalte` -- sie wird ohne dieses Recht gar nicht gezeichnet).
 * Darum prueft hier nichts dasselbe Recht ein zweites Mal; was an einem
 * **anderen** Recht haengt, prueft es selbst:
 *
 * - {@link Gebannte} braucht „Mitglieder bannen" und fragt danach selbst.
 * - Die Eigentumsuebergabe gibt es nur fuer den Inhaber, und das ist kein
 *   Recht, sondern eine Person: `gilde.owner_id === nutzer.id`. Ein
 *   Verwalter, der den Server verschenken koennte, waere ein
 *   Rechtesystem mit einer Tuer daneben -- der Server lehnt es ab, und
 *   diese Flaeche bietet es ihm nicht an.
 *
 * Die laengeren Flaechen stehen in `verwaltung.tsx`; hier bleibt, was die
 * Huelle angeht. **Name und Beschreibung aendern gehoeren auch hierher**
 * -- der Server kann es laengst (`PATCH /api/v1/guilds/{id}`), die
 * Oberflaeche noch nicht. Was es nicht gibt, steht hier auch nicht als
 * graues Feld herum: ein Eingabefeld, das nichts schickt, ist schlimmer
 * als eine Zeile, die fehlt.
 *
 * Sie ist seit der Serververwaltung eine Flaeche **ueber** der Oberflaeche
 * und nicht mehr ein Kaestchen in der 15rem breiten Spalte: eine
 * Sperrliste mit Namen, Grund, Datum und Knopf ist dort vier Zeilen
 * Umbruch je Eintrag. Darum derselbe Weg wie bei den Rollen, samt Knopf
 * zum Schliessen -- der Name im Kopf der Spalte liegt darunter und laesst
 * sich nicht mehr als Umschalter benutzen.
 */
function Servereinstellungen({
  gilde,
  onZu,
}: {
  gilde: Guild;
  onZu: () => void;
}) {
  const nutzer = useSpeicher((z) => z.nutzer);

  return (
    <section className="einstellungen" aria-label="Servereinstellungen">
      <header>
        <h2>Servereinstellungen — {gilde.name}</h2>
        <button className="flach" onClick={onZu}>
          schließen
        </button>
      </header>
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
      <Serverregeln gilde={gilde} />
      <Einladungen gilde={gilde} />
      <Gebannte gilde={gilde} />
      {nutzer !== null && gilde.owner_id === nutzer.id ? (
        <Eigentumsuebergabe gilde={gilde} />
      ) : null}
    </section>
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

/** Zwei Zeichen fuer die Gildenleiste: Anfangsbuchstaben der Woerter. */
function kuerzel(name: string): string {
  const teile = name.trim().split(/\s+/).slice(0, 2);
  return teile.map((t) => [...t][0] ?? "").join("").toUpperCase() || "?";
}
