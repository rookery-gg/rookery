// Anhaenge anzeigen.
//
// Zwei Dinge unterscheiden das vom Serverlogo, und beide sind der Grund,
// warum es eine eigene Datei gibt:
//
// 1. **Die Adresse ist nicht aus dem Schluessel zu bauen.** Ein Anhang ist
//    privat; seine Adresse traegt eine Signatur, die nur der Server bilden
//    kann. Also wird sie geholt (`Rest.attachmentUrl`), und bis sie da
//    ist, steht ein Platzhalter. Ein `src`, das aus dem Schluessel
//    zusammengesetzt waere, gaebe stumm ein 404.
// 2. **Es gibt keine Masse.** `width` und `height` stehen in
//    `rookery.v1.Attachment`, bleiben aber 0, weil der Server im
//    Annahmepfad keinen Dekoder hat. Darum zeichnet die Oberflaeche kein
//    Kaestchen in einer erfundenen Groesse vor, und ein Nicht-Bild bekommt
//    gar keine Vorschau, sondern eine Zeile mit Name und Groesse. Eine
//    Kachel in einer Standardgroesse waere eine Aussage ueber den Inhalt,
//    die niemand gemessen hat.

import { type Attachment, type Snowflake } from "@rookery/client-core";
import { useEffect, useState } from "react";

import { meldung } from "./gemeinsam";
import { sitzung } from "./sitzung";

/**
 * Die Anhaenge einer Nachricht.
 *
 * Der Kanal steht als Parameter dabei und wird nicht aus dem Zustand
 * gelesen: die Adresse wird je Kanal freigegeben, und diese Liste soll
 * auch dann richtig sein, wenn sie einmal ausserhalb des offenen Kanals
 * gezeichnet wird (eine Pinnliste etwa).
 */
export function Anhaenge({
  kanal,
  anhaenge,
}: {
  kanal: Snowflake;
  anhaenge: readonly Attachment[];
}) {
  if (anhaenge.length === 0) return null;
  return (
    <ul className="anhaenge">
      {anhaenge.map((a) => (
        <li key={a.id}>
          {a.content_type.startsWith("image/") ? (
            <Anhangbild kanal={kanal} anhang={a} />
          ) : (
            <Anhangdatei kanal={kanal} anhang={a} />
          )}
        </li>
      ))}
    </ul>
  );
}

/**
 * Ein Bild, sobald seine signierte Adresse da ist.
 *
 * Geholt wird erst beim Zeichnen und nicht beim Laden der
 * Nachrichtenliste. Das ist Absicht: die Adresse gilt nur Minuten, und
 * eine beim Laden geholte waere bei fuenfzig Nachrichten fuenfzig Wege
 * zum Server, von denen die meisten abgelaufen sind, bevor jemand
 * hinsieht. Ein Sammelweg, der alle auf einmal holt, waere das Richtige
 * und fehlt -- benannte Luecke, sie steht auch an der Route des Servers.
 *
 * **Keine Erneuerung.** Laeuft die Adresse ab, waehrend das Bild zu sehen
 * ist, bleibt es im Zwischenspeicher des Browsers stehen; wer die Seite
 * neu laedt, bekommt eine frische. Ein Wecker, der im Hintergrund
 * nachsignieren liesse, waere eine zweite Lebensdauer neben der des
 * Servers.
 */
function Anhangbild({ kanal, anhang }: { kanal: Snowflake; anhang: Attachment }) {
  const [adresse, setAdresse] = useState<string | null>(null);
  const [fehler, setFehler] = useState<string | null>(null);

  useEffect(() => {
    let lebt = true;
    setAdresse(null);
    setFehler(null);
    sitzung.rest
      .attachmentUrl(kanal, anhang.file_key)
      .then((url) => {
        if (lebt) setAdresse(url);
      })
      .catch((e: unknown) => {
        if (lebt) setFehler(meldung(e, "Bild nicht geladen"));
      });
    // Aufgeraeumt wird ueber ein Flag und nicht ueber `AbortController`:
    // der Weg ist klein, und ein abgebrochener Abruf wuerde hier nur
    // bedeuten, dass die naechste Anzeige wieder von vorn anfaengt.
    return () => {
      lebt = false;
    };
  }, [kanal, anhang.file_key]);

  if (fehler !== null) {
    return (
      <span className="anhang fehler">
        {anhang.filename} – {fehler}
      </span>
    );
  }
  if (adresse === null) {
    // Kein Kaestchen in Platzhaltergroesse: die Masse des Bildes sind
    // unbekannt, und ein vorgezeichneter Rahmen wuerde beim Laden
    // springen. Ein Wort tut es.
    return (
      <span className="anhang leise">
        {anhang.filename} wird geladen …
      </span>
    );
  }
  return (
    <a className="anhang bild" href={adresse} target="_blank" rel="noreferrer">
      {/* `alt` ist der Dateiname und keine Beschreibung: eine
          Bildbeschreibung gibt es in Rookery noch nicht, und eine
          erfundene waere fuer einen Screenreader schlechter als der
          Name. */}
      <img src={adresse} alt={anhang.filename} loading="lazy" />
    </a>
  );
}

/**
 * Alles, was kein Bild ist: Name, Groesse, ein Weg zum Herunterladen.
 *
 * Die Adresse wird **erst beim Klick** geholt und nicht vorab. Bei einem
 * Bild muss sie vorliegen, damit etwas zu sehen ist; hier steht schon
 * alles da, was die Zeile braucht, und ein Weg zum Server je Datei waere
 * bezahlt, ohne dass jemand darauf klickt.
 */
function Anhangdatei({ kanal, anhang }: { kanal: Snowflake; anhang: Attachment }) {
  const [laeuft, setLaeuft] = useState(false);
  const [fehler, setFehler] = useState<string | null>(null);

  async function oeffnen() {
    setLaeuft(true);
    setFehler(null);
    try {
      const url = await sitzung.rest.attachmentUrl(kanal, anhang.file_key);
      globalThis.open(url, "_blank", "noreferrer");
    } catch (e) {
      setFehler(meldung(e, "nicht geöffnet"));
    } finally {
      setLaeuft(false);
    }
  }

  return (
    <span className="anhang datei">
      <button className="flach" disabled={laeuft} onClick={() => void oeffnen()}>
        {anhang.filename}
      </button>
      <span className="leise">{groesse(anhang.size)}</span>
      {fehler !== null ? <span className="fehler">{fehler}</span> : null}
    </span>
  );
}

/**
 * Eine Groesse in Bytes, lesbar.
 *
 * Tausenderschritte und nicht 1024er, obwohl die Grenzen des Servers in
 * MiB stehen: was hier steht, liest ein Mensch, und „2,4 MB" ist die
 * Zahl, die auf jedem Betriebssystem neben derselben Datei steht. Die
 * Grenzen nennt die Fehlermeldung des Clients in MiB, weil sie dort mit
 * der des Servers uebereinstimmen muss.
 */
export function groesse(bytes: number): string {
  if (bytes < 1000) return `${bytes} B`;
  const einheiten = ["kB", "MB", "GB"];
  let wert = bytes / 1000;
  let i = 0;
  while (wert >= 1000 && i < einheiten.length - 1) {
    wert /= 1000;
    i += 1;
  }
  return `${wert.toLocaleString("de-DE", { maximumFractionDigits: 1 })} ${einheiten[i]}`;
}
