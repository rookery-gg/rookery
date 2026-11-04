// Das Eingabefeld.
//
// Noch ohne Markdown und Mentions: der Renderer dafuer braucht eine
// strikte Allowlist, und eine halbe Allowlist ist eine Luecke.
// Was es hier gibt, ist das Verhalten, das man erwartet -- Enter
// schickt, Shift+Enter bricht die Zeile um -- und eine ehrliche
// Fehlermeldung, wenn der Server ablehnt.
//
// Anhaenge gibt es: auswaehlen ueber den Knopf, ablegen ueber die
// Flaeche. Was dabei ausdruecklich fehlt, ist eine Vorschau der
// ausgewaehlten Bilder -- die braeuchte je Datei eine `blob:`-Adresse und
// deren Freigabe, und der Gewinn waere ein Bild, das man gerade selbst
// angeklickt hat. Name und Groesse sagen, was mitgeht.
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
  istClientFehler,
  istOhneServer,
  KEINE_RECHTE,
  MAX_ATTACHMENTS,
  offenerKanal,
} from "@rookery/client-core";
import { Permission } from "@rookery/proto";
import {
  useEffect,
  useRef,
  useState,
  type DragEvent,
  type KeyboardEvent,
} from "react";

import { groesse } from "./anhaenge";
import { Emojiknopf } from "./emojiwahl";
import { sitzung, useSpeicher } from "./sitzung";

const SENDEN = BigInt(Permission.SEND_MESSAGES);
// `ATTACH_FILES`. Gelesen wird es wie jedes andere Recht: der Server hat
// gerechnet, der Client faerbt nur den Knopf. Eine zweite Auswertung hier
// waere die Luecke, die das Rechtesystem gerade geschlossen hat.
const ANHAENGEN = BigInt(Permission.ATTACH_FILES);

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
  // Die ausgewaehlten Dateien. Ein Array und kein `FileList`: aus einer
  // `FileList` laesst sich nichts entfernen, und wer eine Datei zu viel
  // ausgewaehlt hat, soll sie wieder herausnehmen koennen, ohne von vorn
  // anzufangen.
  const [dateien, setDateien] = useState<File[]>([]);
  // Ob gerade etwas ueber der Flaeche haengt. Ein Zaehler und kein
  // `boolean`: `dragleave` feuert auch beim Wechsel zwischen
  // Kindelementen, und ein Flag waere dabei still ausgegangen.
  const [ueber, setUeber] = useState(0);
  const feld = useRef<HTMLTextAreaElement>(null);
  const dateiwahl = useRef<HTMLInputElement>(null);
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
  const darfAnhaengen = hat(rechte, ANHAENGEN);
  const gesperrt = kanal === null || !darfSenden;

  async function schicken() {
    const inhalt = text.trim();
    // Leer **oder** mit Anhang: ein Bild ohne Begleittext ist eine
    // gueltige Nachricht, und genau diese Regel steht auch im
    // `send_message` des Servers.
    if ((inhalt.length === 0 && dateien.length === 0) || kanal === null || !darfSenden) {
      return;
    }
    // Das Feld sofort leeren: wer getippt hat, will weitertippen. Geht
    // es schief, kommen Text und Dateien zurueck -- verloren ist nichts.
    const mitgeben = dateien;
    setText("");
    setDateien([]);
    setFehler(null);
    try {
      await sitzung.senden(inhalt, mitgeben);
    } catch (e) {
      setText(inhalt);
      setDateien(mitgeben);
      // Ein `ClientError` kommt aus der Pruefung im Kern -- zu viele
      // Dateien, zu gross -- und sagt auf Deutsch, was nicht geht. Seine
      // Meldung ist hier die bessere: sie nennt die Grenze.
      setFehler(
        istClientFehler(e) || istApiFehler(e) ? e.message : "nicht gesendet",
      );
    }
  }

  /**
   * Nimmt Dateien dazu, egal woher sie kommen.
   *
   * Dazu und nicht statt: wer zweimal auswaehlt, meint beide Male. Die
   * Grenze wird hier **nicht** geprueft -- das tut der Kern beim Senden,
   * und zwei Pruefungen mit zwei Meldungen laufen auseinander, sobald
   * eine Zahl sich aendert. Was hier steht, ist nur die Anzeige, wie weit
   * es noch reicht.
   */
  function dazu(neue: FileList | null) {
    if (neue === null || neue.length === 0) return;
    setFehler(null);
    setDateien((bisher) => [...bisher, ...Array.from(neue)]);
  }

  function weg(index: number) {
    setDateien((bisher) => bisher.filter((_, i) => i !== index));
  }

  function ablegen(e: DragEvent<HTMLDivElement>) {
    e.preventDefault();
    setUeber(0);
    if (!darfAnhaengen || gesperrt) return;
    dazu(e.dataTransfer.files);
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
    <div
      className={["verfassen", ueber > 0 ? "darueber" : ""]
        .filter((c) => c.length > 0)
        .join(" ")}
      onDragEnter={(e) => {
        // Nur fuer Dateien. Wer Text aus einer anderen Stelle zieht, soll
        // keine Ablegeflaeche aufleuchten sehen.
        if (!e.dataTransfer.types.includes("Files")) return;
        setUeber((n) => n + 1);
      }}
      onDragOver={(e) => {
        // Ohne dieses `preventDefault` nimmt der Browser das Ablegen
        // selbst an und oeffnet die Datei in einem Reiter.
        if (e.dataTransfer.types.includes("Files")) e.preventDefault();
      }}
      onDragLeave={() => setUeber((n) => Math.max(0, n - 1))}
      onDrop={ablegen}
    >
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
      {/* Was mitgeht, bevor es mitgeht. Kein Vorschaubild: dafuer
          braeuchte jede Datei eine `blob:`-Adresse samt Freigabe, und zu
          sehen waere ein Bild, das man gerade selbst ausgewaehlt hat. */}
      {dateien.length > 0 ? (
        <ul className="anhangwahl">
          {dateien.map((datei, i) => (
            <li key={`${datei.name}-${i}`}>
              <span>{datei.name}</span>
              <span className="leise">{groesse(datei.size)}</span>
              <button
                className="flach"
                title="Anhang entfernen"
                onClick={() => weg(i)}
              >
                ×
              </button>
            </li>
          ))}
          <li className="leise">
            {dateien.length} von {MAX_ATTACHMENTS}
          </li>
        </ul>
      ) : null}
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
        {/* Das Feld selbst bleibt unsichtbar; bedient wird der Knopf.
            Ein `<input type="file">` laesst sich nicht so beschriften,
            dass es neben dem Emoji-Knopf nicht aus der Zeile faellt. */}
        <input
          ref={dateiwahl}
          type="file"
          multiple
          hidden
          onChange={(e) => {
            dazu(e.target.files);
            // Zuruecksetzen, sonst meldet das Feld dieselbe Datei beim
            // zweiten Mal nicht mehr -- `change` feuert nur bei einem
            // anderen Wert.
            e.target.value = "";
          }}
        />
        <button
          className="flach anhangknopf"
          disabled={gesperrt || !darfAnhaengen}
          title={
            darfAnhaengen
              ? "Dateien anhängen"
              : "Dir fehlt in diesem Kanal das Recht „Dateien anhängen“"
          }
          onClick={() => dateiwahl.current?.click()}
        >
          {"\u{1F4C4}"}
        </button>
        <Emojiknopf onWahl={emojiEinfuegen} gesperrt={gesperrt} />
      </div>
    </div>
  );
}
