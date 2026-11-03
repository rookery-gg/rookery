// Das Emoji-Auswahlfeld im Verfasser.
//
// Nach aussen ist das **ein** Knopf: `Emojiknopf` haelt seinen eigenen
// Zustand, klappt die Flaeche auf und meldet die Wahl. Der Verfasser
// erfaehrt davon nur ein Zeichen und setzt es an die Einfuegemarke --
// er muss nicht wissen, dass es eine Flaeche gibt, und sie nicht, dass
// es ein Textfeld gibt.
//
// Warum der Knopf und nicht nur die Flaeche hier wohnt: der Klick nach
// aussen muss den Knopf **mitzaehlen**. Liegt der Knopf draussen,
// schliesst der Klick darauf erst die Flaeche und oeffnet sie danach
// wieder -- sichtbar nichts, und nicht zu beheben, ohne die Ereignisse
// gegeneinander zu verzahnen.

import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";

import { GRUPPEN, nameZu, suchen, type Emoji } from "./emoji";

// Die Zahl der Spalten steht hier und nicht im Stil: die Pfeiltasten
// muessen wissen, wie weit "eine Zeile tiefer" ist. Der Stil holt sie
// sich von hier (als `grid-template-columns`), damit es nicht zwei
// Wahrheiten gibt, die auseinanderlaufen.
const SPALTEN = 9;

// Zwei Zeilen. Mehr waere eine Liste, die man durchsucht, und dafuer ist
// die Suche da; weniger faellt bei zwei Emoji hintereinander schon weg.
const ZULETZT_MAX = SPALTEN * 2;

const ABLAGE = "rookery.emoji.zuletzt";

interface Abschnitt {
  readonly titel: string;
  readonly emoji: readonly Emoji[];
}

/**
 * Der Knopf im Verfasser, der das Auswahlfeld aufklappt.
 *
 * `onWahl` bekommt das Zeichen und sonst nichts. Die Flaeche bleibt nach
 * einem Klick **offen**: wer ein Emoji sucht, sucht oft zwei, und ein
 * Feld, das nach jedem Treffer zufaellt, laesst einen dreimal klicken.
 */
export function Emojiknopf({
  onWahl,
  gesperrt,
}: {
  onWahl: (zeichen: string) => void;
  gesperrt: boolean;
}) {
  const [auf, setAuf] = useState(false);
  const huelle = useRef<HTMLDivElement>(null);
  const knopf = useRef<HTMLButtonElement>(null);

  // Klick nach aussen schliesst. `pointerdown` und nicht `click`: wer
  // neben die Flaeche tippt, will dorthin, und bis zum `click` steht die
  // Flaeche noch im Weg. In der Abfangphase, damit ein `stopPropagation`
  // irgendwo im Baum sie nicht offen laesst.
  useEffect(() => {
    if (!auf) return;
    function daneben(e: PointerEvent) {
      const ziel = e.target;
      if (ziel instanceof Node && huelle.current?.contains(ziel) === true) return;
      setAuf(false);
    }
    document.addEventListener("pointerdown", daneben, true);
    return () => document.removeEventListener("pointerdown", daneben, true);
  }, [auf]);

  function schliessen() {
    setAuf(false);
    // Zurueck auf den Knopf, von dem es ausging. Nicht ins Textfeld, so
    // verlockend das waere: dieser Baustein kennt das Textfeld nicht, und
    // ein Fokus, der ueber zwei Dateien hinweg wandert, ist der Anfang
    // einer Fokusfalle, die niemand mehr ueberblickt. Vom Knopf ist das
    // Feld ein Shift+Tab entfernt.
    knopf.current?.focus();
  }

  return (
    <div className="emojihuelle" ref={huelle}>
      <button
        type="button"
        ref={knopf}
        className="flach emojiauf"
        disabled={gesperrt}
        aria-expanded={auf}
        aria-label="Emoji einfuegen"
        title="Emoji einfuegen"
        onClick={() => setAuf(!auf)}
      >
        {"\u{1F642}"}
      </button>
      {auf ? <Emojiwahl onWahl={onWahl} onSchliessen={schliessen} /> : null}
    </div>
  );
}

function Emojiwahl({
  onWahl,
  onSchliessen,
}: {
  onWahl: (zeichen: string) => void;
  onSchliessen: () => void;
}) {
  const [suche, setSuche] = useState("");
  const [markiert, setMarkiert] = useState(0);
  // Zaehlt die Klicks auf die Sprungknoepfe. Ohne ihn blieb ein zweiter
  // Klick auf dieselbe Gruppe wirkungslos: der Zustand aendert sich
  // nicht, also zeichnet React nicht, also laeuft der Sprung nicht.
  const [sprungZaehler, setSprungZaehler] = useState(0);

  // Eingefroren, solange die Flaeche offen ist. Jeder Klick schreibt die
  // Liste fort, aber wenn sie sich dabei **sichtbar** neu ordnete, sprang
  // die erste Zeile unter dem Zeiger weg -- und der zweite Klick traefe
  // ein anderes Emoji als das angeklickte. Beim naechsten Aufklappen ist
  // sie aktuell, und dazwischen schaut niemand hin.
  const [zuletzt] = useState(zuletztLesen);

  const liste = useRef<HTMLDivElement>(null);
  const feld = useRef<HTMLInputElement>(null);
  // Der Fokus folgt der Markierung nur, wenn die Markierung von der
  // Tastatur kommt. Beim Aufklappen gehoert er dem Suchfeld, und ein
  // Raster, das ihn sich beim Zeichnen nimmt, macht das Tippen unmoeglich.
  const fokussieren = useRef(false);
  // Ein Sprung zu einer Gruppe wartet auf das naechste Zeichnen: er kann
  // die Suche loeschen, und dann steht der Abschnitt, zu dem er will,
  // noch nicht im Baum.
  const sprung = useRef<string | null>(null);

  const abschnitte = useMemo<Abschnitt[]>(() => {
    const begriff = suche.trim();
    if (begriff.length > 0) {
      const treffer = suchen(begriff);
      return treffer.length === 0 ? [] : [{ titel: "Treffer", emoji: treffer }];
    }
    const vorne: Abschnitt[] =
      zuletzt.length === 0 ? [] : [{ titel: "Zuletzt benutzt", emoji: zuletzt }];
    return [...vorne, ...GRUPPEN.map((g) => ({ titel: g.titel, emoji: g.emoji }))];
  }, [suche, zuletzt]);

  const gesamt = abschnitte.reduce((n, a) => n + a.emoji.length, 0);

  // Nach einer Suche zeigt die Markierung auf einen anderen Eintrag --
  // oder auf keinen. Also zurueck auf den ersten, ohne den Fokus
  // mitzunehmen: wer tippt, tippt weiter.
  useEffect(() => {
    setMarkiert(0);
  }, [suche]);

  useEffect(() => {
    if (!fokussieren.current) return;
    fokussieren.current = false;
    // Gesucht wird im Baum und nicht in einer Liste von Verweisen: ein
    // Verweis je Knopf waere bei elfhundert Knoepfen elfhundert Rueckrufe
    // bei jedem Zeichnen, nur damit die Pfeiltaste einen davon findet.
    liste.current
      ?.querySelector<HTMLButtonElement>(`[data-flach="${markiert}"]`)
      ?.focus();
  }, [markiert]);

  useEffect(() => {
    const titel = sprung.current;
    if (titel === null) return;
    sprung.current = null;
    liste.current
      ?.querySelector(`[data-abschnitt="${titel}"]`)
      ?.scrollIntoView({ block: "start" });
  }, [abschnitte, sprungZaehler]);

  function waehlen(zeichen: string) {
    onWahl(zeichen);
    zuletztMerken(zeichen);
  }

  function taste(e: KeyboardEvent<HTMLDivElement>) {
    if (e.key === "Escape") {
      e.preventDefault();
      onSchliessen();
      return;
    }
    const schritt =
      e.key === "ArrowRight"
        ? 1
        : e.key === "ArrowLeft"
          ? -1
          : e.key === "ArrowDown"
            ? SPALTEN
            : e.key === "ArrowUp"
              ? -SPALTEN
              : 0;
    if (schritt !== 0) {
      if (gesamt === 0) return;
      e.preventDefault();
      fokussieren.current = true;
      setMarkiert(bewegen(abschnitte, markiert, schritt));
      return;
    }
    // Enter im Suchfeld nimmt den markierten Eintrag. Steht der Fokus
    // schon auf einem Knopf, macht der Browser das selbst -- dann darf
    // hier nichts passieren, sonst waere es zweimal.
    if (e.key === "Enter" && e.target === feld.current) {
      e.preventDefault();
      const zeichen = flachesZeichen(abschnitte, markiert);
      if (zeichen !== undefined) waehlen(zeichen);
    }
  }

  // Der laufende Zaehler ueber alle Abschnitte. Die Pfeiltasten rechnen
  // auf dieser flachen Nummer, weil ein Sprung ueber eine Abschnittsgrenze
  // dann einfach der naechste Index ist.
  let lauf = -1;

  return (
    /* `onKeyDown` auf der ganzen Flaeche und nicht an jedem Knopf: die
       Pfeiltasten sollen auch im Suchfeld ins Raster fuehren, und Esc
       ueberall schliessen. */
    <div className="emojiwahl" role="group" aria-label="Emoji" onKeyDown={taste}>
      <input
        type="text"
        autoFocus
        ref={feld}
        value={suche}
        placeholder="Suchen"
        aria-label="Emoji suchen"
        onChange={(e) => setSuche(e.target.value)}
      />
      {/* Die Sprungknoepfe nennen die Gruppe im `title` und zeigen ein
          Zeichen daraus: neun deutsche Woerter nebeneinander waeren
          breiter als die ganze Flaeche. */}
      <div className="emojireiter">
        {GRUPPEN.map((g) => (
          <button
            type="button"
            key={g.titel}
            title={g.titel}
            aria-label={g.titel}
            onClick={() => {
              sprung.current = g.titel;
              setSuche("");
              setSprungZaehler((n) => n + 1);
            }}
          >
            {g.reiter}
          </button>
        ))}
      </div>
      <div className="emojiliste" ref={liste}>
        {abschnitte.length === 0 ? (
          <p className="leise emojileer">Kein Emoji zu diesem Wort.</p>
        ) : (
          abschnitte.map((a) => (
            <div key={a.titel}>
              <h3 data-abschnitt={a.titel}>{a.titel}</h3>
              <div
                className="emojiraster"
                style={{ gridTemplateColumns: `repeat(${SPALTEN}, 1fr)` }}
              >
                {a.emoji.map(([zeichen, name]) => {
                  lauf += 1;
                  const hier = lauf;
                  return (
                    <button
                      type="button"
                      key={zeichen}
                      data-flach={hier}
                      title={name}
                      aria-label={name}
                      // Ein wanderndes `tabIndex`: das Raster ist **ein**
                      // Halt im Tabulatorlauf, nicht elfhundert. Drinnen
                      // bewegen die Pfeiltasten.
                      tabIndex={hier === markiert ? 0 : -1}
                      onClick={() => waehlen(zeichen)}
                    >
                      {zeichen}
                    </button>
                  );
                })}
              </div>
            </div>
          ))
        )}
      </div>
    </div>
  );
}

/**
 * Wohin die Pfeiltaste die Markierung setzt.
 *
 * Links und rechts gehen ueber Abschnittsgrenzen hinweg, weil die flache
 * Nummer genau das ist. Oben und unten muessen rechnen: jeder Abschnitt
 * ist sein **eigenes** Raster, und seine letzte Zeile ist meist nicht
 * voll. Ohne diese Rechnung landete ein Pfeil nach unten am Ende eines
 * Abschnitts irgendwo mitten in der ersten Zeile des naechsten.
 */
function bewegen(
  abschnitte: readonly Abschnitt[],
  index: number,
  schritt: number,
): number {
  const gesamt = abschnitte.reduce((n, a) => n + a.emoji.length, 0);
  if (gesamt === 0) return 0;
  if (schritt === 1 || schritt === -1) {
    return Math.min(Math.max(index + schritt, 0), gesamt - 1);
  }

  const stelle = finden(abschnitte, index);
  if (stelle === null) return index;
  const { nummer, beginn, lokal } = stelle;
  const laenge = abschnitte[nummer]?.emoji.length ?? 0;
  const spalte = lokal % SPALTEN;
  const ziel = lokal + schritt;
  if (ziel >= 0 && ziel < laenge) return beginn + ziel;

  // Ueber den Rand des Abschnitts hinaus: in den Nachbarn, und dort in
  // dieselbe Spalte. Ist sie in dessen Zeile nicht besetzt, in den
  // letzten Eintrag -- das ist naeher an dem, wohin der Finger zeigte,
  // als ein Sprung an den Anfang.
  const nachbar = nummer + (schritt > 0 ? 1 : -1);
  const naechster = abschnitte[nachbar];
  if (naechster === undefined) return index;
  const nBeginn = anfang(abschnitte, nachbar);
  if (schritt > 0) return nBeginn + Math.min(spalte, naechster.emoji.length - 1);
  const letzteZeile =
    Math.floor((naechster.emoji.length - 1) / SPALTEN) * SPALTEN;
  return nBeginn + Math.min(letzteZeile + spalte, naechster.emoji.length - 1);
}

function finden(
  abschnitte: readonly Abschnitt[],
  index: number,
): { nummer: number; beginn: number; lokal: number } | null {
  let beginn = 0;
  for (let n = 0; n < abschnitte.length; n += 1) {
    const laenge = abschnitte[n]?.emoji.length ?? 0;
    if (index < beginn + laenge) return { nummer: n, beginn, lokal: index - beginn };
    beginn += laenge;
  }
  return null;
}

function anfang(abschnitte: readonly Abschnitt[], nummer: number): number {
  let beginn = 0;
  for (let n = 0; n < nummer; n += 1) beginn += abschnitte[n]?.emoji.length ?? 0;
  return beginn;
}

function flachesZeichen(
  abschnitte: readonly Abschnitt[],
  index: number,
): string | undefined {
  const stelle = finden(abschnitte, index);
  if (stelle === null) return undefined;
  return abschnitte[stelle.nummer]?.emoji[stelle.lokal]?.[0];
}

/**
 * Die zuletzt benutzten Emoji, aeltestes zuletzt.
 *
 * Gespeichert werden nur die **Zeichen**, nicht die Namen: der Name
 * gehoert der Liste in `emoji.ts` und kann sich mit ihr aendern. Ein
 * Zeichen, das dort nicht mehr steht, fliegt beim Lesen heraus -- lieber
 * verschwindet ein Eintrag, als dass er ohne Namen in der Flaeche steht.
 *
 * Alles in `try`: in einem privaten Fenster und bei blockierten Speichern
 * wirft schon der Zugriff. Dann gibt es eben keine Liste, und das ist
 * dieselbe Abwaegung wie beim Token in `sitzung.ts`.
 */
function zuletztLesen(): readonly Emoji[] {
  try {
    const roh = globalThis.localStorage.getItem(ABLAGE);
    if (roh === null) return [];
    const gelesen: unknown = JSON.parse(roh);
    if (!Array.isArray(gelesen)) return [];
    const liste: Emoji[] = [];
    for (const z of gelesen) {
      if (typeof z !== "string") continue;
      const name = nameZu(z);
      if (name !== undefined) liste.push([z, name]);
      if (liste.length === ZULETZT_MAX) break;
    }
    return liste;
  } catch {
    return [];
  }
}

function zuletztMerken(zeichen: string): void {
  try {
    const roh = globalThis.localStorage.getItem(ABLAGE);
    const gelesen: unknown = roh === null ? [] : JSON.parse(roh);
    const alt: string[] = Array.isArray(gelesen)
      ? gelesen.filter((z): z is string => typeof z === "string")
      : [];
    const neu = [zeichen, ...alt.filter((z) => z !== zeichen)].slice(
      0,
      ZULETZT_MAX,
    );
    globalThis.localStorage.setItem(ABLAGE, JSON.stringify(neu));
  } catch {
    /* siehe `zuletztLesen` */
  }
}
