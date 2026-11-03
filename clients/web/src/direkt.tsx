// Freunde und Direktnachrichten.
//
// Zwei Flaechen: die zweite Spalte mit den Gespraechen und die grosse
// Flaeche mit den Reitern. Sie stehen zusammen in einer Datei, weil sie
// dieselben Daten lesen und dieselben Taten ausloesen -- ein Klick auf
// "Nachricht" in der Freundesliste legt den Eintrag an, der in der Spalte
// erscheint.
//
// Was es hier **nicht** gibt und warum:
//
// - **Keine Nutzersuche.** Eine Anfrage geht an einen exakten
//   Benutzernamen, und das ist eine Entscheidung und keine fehlende
//   Funktion: eine Namenssuche macht jeden Nutzer auffindbar, und wer den
//   Namen nicht genau kennt, soll niemanden finden. Der Server hat darum
//   auch keinen Suchweg; er wuerde hier nur benutzt.
// - **Keine Anwesenheit.** Der Reiter "Online" sagt hin, dass es sie noch
//   nicht gibt, statt alle Freunde als online auszugeben. Das Protokoll
//   kennt `PRESENCE_UPDATE`, der Server schickt es nicht, und eine Liste
//   mit gruenen Punkten waere eine Zusage ohne Deckung.
// - **Kein Gruppenbild.** Dazu braeuchte `Channel` ein Feld, das bei
//   jedem Server-Kanal bedeutungslos ist; wohin es gehoert, ist eine
//   eigene Entscheidung und kein Anhang an diesen Schritt.

import {
  direktbeschriftung,
  istOhneServer,
  type Relationship,
  type RelationshipState,
  type Snowflake,
} from "@rookery/client-core";
import { useState, type FormEvent } from "react";

import { nameVon, Spaltenfuss, useTat } from "./gemeinsam";
import { sitzung, useSpeicher } from "./sitzung";

/** Die zweite Spalte, wenn kein Server offen ist: die Gespraeche. */
export function Direktspalte() {
  const dmFolge = useSpeicher((z) => z.dmFolge);
  const dmKanaele = useSpeicher((z) => z.dmKanaele);
  const leute = useSpeicher((z) => z.leute);
  const stumm = useSpeicher((z) => z.stumm);
  const offen = useSpeicher((z) => z.offen.kanal);
  const ich = useSpeicher((z) => z.nutzer);

  const [gruppe, setGruppe] = useState(false);
  const tat = useTat();

  return (
    <aside className="spalte">
      <header>
        <span className="name">Direktnachrichten</span>
      </header>
      {/* Der Weg zu den Reitern. Ein Knopf und kein Eintrag in der Liste
          darunter: die Liste traegt Gespraeche, und "Freunde" ist keines. */}
      <button
        className={offen === null ? "freundeknopf offen" : "freundeknopf"}
        onClick={() => sitzung.speicher.getState().oeffnen(null, null)}
      >
        Freunde
      </button>
      {gruppe ? (
        <Gruppenfeld onFertig={() => setGruppe(false)} />
      ) : (
        <button className="flach" onClick={() => setGruppe(true)}>
          + Gruppe
        </button>
      )}
      <ul>
        {dmFolge.length === 0 ? (
          <li className="kategorie">noch keine Gespraeche</li>
        ) : null}
        {dmFolge.map((id) => {
          const kanal = dmKanaele[id];
          if (kanal === undefined || ich === null) return null;
          return (
            <li key={id}>
              <button
                className={id === offen ? "offen" : ""}
                onClick={() =>
                  tat.fuehren(
                    () => sitzung.kanalOeffnen(null, id),
                    "nicht geoeffnet",
                  )
                }
              >
                {/* Die Glocke steht vor dem Namen und ist durchgestrichen,
                    wenn der Kanal stumm ist. Nur dann -- ein Symbol an
                    jedem Eintrag waere eine Spalte aus Glocken. */}
                {stumm[id] === true ? (
                  <span className="raute" title="stummgeschaltet">
                    &#128277;
                  </span>
                ) : null}
                {direktbeschriftung(kanal, ich.id, (n) => leute[n]?.display_name)}
              </button>
            </li>
          );
        })}
      </ul>
      {tat.fehler !== null ? <p className="fehler">{tat.fehler}</p> : null}
      <Spaltenfuss />
    </aside>
  );
}

/**
 * Eine Gruppe anlegen: Freunde auswaehlen, Name freiwillig.
 *
 * Nur Freunde stehen zur Wahl, und das ist nicht die Oberflaeche, die
 * hoeflich ist -- der Server nimmt nur Freunde in eine Gruppe auf und
 * antwortet sonst mit 404. Eine Liste, die auch andere anbietet, waere
 * eine Auswahl, die beim Absenden scheitert.
 *
 * Mit **einem** ausgewaehlten Freund entsteht keine Gruppe, sondern das
 * 1:1-Gespraech. Das entscheidet der Server; hier steht es als Satz, weil
 * es sonst eine Ueberraschung waere.
 */
function Gruppenfeld({ onFertig }: { onFertig: () => void }) {
  const beziehungen = useSpeicher((z) => z.beziehungen);
  const leute = useSpeicher((z) => z.leute);
  const [gewaehlt, setGewaehlt] = useState<readonly Snowflake[]>([]);
  const [name, setName] = useState("");
  const tat = useTat();

  const freunde = Object.values(beziehungen).filter((b) => b.state === "friend");

  function umschalten(id: Snowflake) {
    setGewaehlt((alt) =>
      alt.includes(id) ? alt.filter((x) => x !== id) : [...alt, id],
    );
  }

  function absenden(e: FormEvent) {
    e.preventDefault();
    if (gewaehlt.length === 0) return;
    tat.fuehren(async () => {
      await sitzung.gruppeAnlegen(gewaehlt, name.trim());
      onFertig();
    }, "nicht angelegt");
  }

  return (
    <form className="gruppenfeld" onSubmit={absenden}>
      {freunde.length === 0 ? (
        <p className="leise">
          Eine Gruppe besteht aus Freunden. Du hast noch keine.
        </p>
      ) : (
        <ul className="wahl">
          {freunde.map((b) => (
            <li key={b.other_id}>
              <label>
                <input
                  type="checkbox"
                  checked={gewaehlt.includes(b.other_id)}
                  onChange={() => umschalten(b.other_id)}
                />
                {nameVon(leute, b.other_id)}
              </label>
            </li>
          ))}
        </ul>
      )}
      <input
        type="text"
        value={name}
        placeholder="Name (freiwillig)"
        onChange={(e) => setName(e.target.value)}
      />
      {gewaehlt.length === 1 ? (
        <p className="leise">
          Mit einem anderen entsteht das gewoehnliche Gespraech und keine
          Gruppe.
        </p>
      ) : null}
      {tat.fehler !== null ? <p className="fehler">{tat.fehler}</p> : null}
      <div className="knopfreihe">
        <button type="submit" disabled={tat.laeuft || gewaehlt.length === 0}>
          anlegen
        </button>
        <button type="button" className="flach" onClick={onFertig}>
          abbrechen
        </button>
      </div>
    </form>
  );
}

/** Die Reiter der Freundesliste, in der Reihenfolge der Oberflaeche. */
const REITER = ["Online", "Alle", "Ausstehend", "Blockiert", "Hinzufuegen"] as const;

type Reiter = (typeof REITER)[number];

/** Die grosse Flaeche, wenn kein Kanal offen ist: Freunde. */
export function Freunde() {
  const [reiter, setReiter] = useState<Reiter>("Alle");

  return (
    <div className="freunde">
      <nav className="reiter">
        {REITER.map((r) => (
          <button
            key={r}
            className={r === reiter ? "offen" : "flach"}
            aria-current={r === reiter}
            onClick={() => setReiter(r)}
          >
            {r}
          </button>
        ))}
      </nav>
      {reiter === "Hinzufuegen" ? <Hinzufuegen /> : <Liste reiter={reiter} />}
    </div>
  );
}

/**
 * Eine Liste von Beziehungen, gefiltert nach Reiter.
 *
 * "Online" filtert nicht, sondern sagt, dass es nichts zu filtern gibt:
 * der Server schickt keine Anwesenheit. Alle Freunde dort als online
 * auszugeben waere eine Behauptung, die der Client nicht pruefen kann.
 */
function Liste({ reiter }: { reiter: Exclude<Reiter, "Hinzufuegen"> }) {
  const beziehungen = useSpeicher((z) => z.beziehungen);

  if (reiter === "Online") {
    return (
      <p className="leise mitte">
        Wer gerade online ist, weiss noch niemand: der Server schickt keine
        Anwesenheit. Dieser Reiter bleibt leer, bis es sie gibt -- alle
        Freunde hier als online zu zeigen waere geraten.
      </p>
    );
  }

  const zustaende: readonly RelationshipState[] =
    reiter === "Alle"
      ? ["friend"]
      : reiter === "Ausstehend"
        ? ["pending_incoming", "pending_outgoing"]
        : ["blocked"];

  // Eingehende Anfragen zuerst: dort wartet eine Entscheidung, bei den
  // eigenen wartet nur der andere.
  const liste = Object.values(beziehungen)
    .filter((b) => zustaende.includes(b.state))
    .sort((a, b) => rang(a.state) - rang(b.state));

  if (liste.length === 0) {
    return <p className="leise mitte">{leerText(reiter)}</p>;
  }

  return (
    <ul className="beziehungen">
      {liste.map((b) => (
        <Zeile key={b.other_id} beziehung={b} />
      ))}
    </ul>
  );
}

function rang(state: RelationshipState): number {
  return state === "pending_incoming" ? 0 : 1;
}

function leerText(reiter: Exclude<Reiter, "Hinzufuegen" | "Online">): string {
  switch (reiter) {
    case "Alle":
      return "Noch keine Freunde. Unter „Hinzufuegen“ geht es los.";
    case "Ausstehend":
      return "Keine offenen Anfragen.";
    case "Blockiert":
      return "Niemand blockiert.";
  }
}

/**
 * Eine Zeile mit den Knoepfen, die ihr Zustand erlaubt.
 *
 * `beziehungLoeschen` steht hinter drei verschiedenen Woertern --
 * "ablehnen", "zurueckziehen", "entfernen" --, weil es derselbe Vorgang
 * ist: danach gibt es die Beziehung nicht mehr. Drei Wege dafuer waeren
 * drei Namen fuer eine Wirkung.
 */
function Zeile({ beziehung }: { beziehung: Relationship }) {
  const leute = useSpeicher((z) => z.leute);
  const tat = useTat();
  const id = beziehung.other_id;
  const nutzer = leute[id];

  return (
    <li className="beziehung">
      <span className="wer">
        <span className="anzeigename">{nameVon(leute, id)}</span>
        {/* Der Benutzername daneben, sobald er bekannt ist: er ist das,
            was ein anderer eintippen muss, und zwei Menschen duerfen
            denselben Anzeigenamen tragen. */}
        {nutzer === undefined ? null : (
          <span className="leise">@{nutzer.username}</span>
        )}
      </span>
      <span className="knopfreihe">
        {beziehung.state === "friend" ? (
          <>
            <button
              className="flach"
              disabled={tat.laeuft}
              onClick={() =>
                tat.fuehren(() => sitzung.direktOeffnen(id), "nicht geoeffnet")
              }
            >
              Nachricht
            </button>
            <button
              className="flach"
              disabled={tat.laeuft}
              onClick={() =>
                tat.fuehren(
                  () => sitzung.beziehungLoeschen(id),
                  "nicht entfernt",
                )
              }
            >
              entfernen
            </button>
          </>
        ) : null}
        {beziehung.state === "pending_incoming" ? (
          <>
            <button
              disabled={tat.laeuft}
              onClick={() =>
                tat.fuehren(
                  () => sitzung.freundAnnehmen(id),
                  "nicht angenommen",
                )
              }
            >
              annehmen
            </button>
            <button
              className="flach"
              disabled={tat.laeuft}
              onClick={() =>
                tat.fuehren(
                  () => sitzung.beziehungLoeschen(id),
                  "nicht abgelehnt",
                )
              }
            >
              ablehnen
            </button>
          </>
        ) : null}
        {beziehung.state === "pending_outgoing" ? (
          <>
            <span className="leise">angefragt</span>
            <button
              className="flach"
              disabled={tat.laeuft}
              onClick={() =>
                tat.fuehren(
                  () => sitzung.beziehungLoeschen(id),
                  "nicht zurueckgezogen",
                )
              }
            >
              zurueckziehen
            </button>
          </>
        ) : null}
        {beziehung.state === "blocked" ? (
          <button
            className="flach"
            disabled={tat.laeuft}
            onClick={() =>
              tat.fuehren(() => sitzung.entblocken(id), "nicht aufgehoben")
            }
          >
            Block aufheben
          </button>
        ) : (
          <button
            className="flach"
            disabled={tat.laeuft}
            onClick={() =>
              tat.fuehren(() => sitzung.blockieren(id), "nicht blockiert")
            }
          >
            blockieren
          </button>
        )}
      </span>
      {tat.fehler !== null ? <p className="fehler">{tat.fehler}</p> : null}
    </li>
  );
}

/**
 * Eine Anfrage an einen exakten Benutzernamen.
 *
 * Ein Feld und kein Suchfeld: es gibt keine Vorschlagsliste, weil es
 * keinen Suchweg gibt, und das ist der Zweck. Der Hinweis darueber sagt
 * das hin -- ein Feld, das aussieht wie eine Suche und keine ist, laesst
 * den Nutzer nach dem Fehler suchen.
 *
 * Ein unbekannter Name und ein Block antworten gleich. Die Meldung des
 * Servers wird darum unveraendert gezeigt und nicht ausgelegt: "diesen
 * Nutzer gibt es nicht" waere im zweiten Fall falsch, und "du bist
 * blockiert" waere die Auskunft, die der Server gerade vermeidet.
 */
function Hinzufuegen() {
  const [name, setName] = useState("");
  const [geschafft, setGeschafft] = useState<string | null>(null);
  const tat = useTat();

  function absenden(e: FormEvent) {
    e.preventDefault();
    const wunsch = name.trim();
    if (wunsch.length === 0) return;
    setGeschafft(null);
    tat.fuehren(async () => {
      await sitzung.freundAnfragen(wunsch);
      setName("");
      setGeschafft(wunsch);
    }, "nicht angefragt");
  }

  return (
    <form className="hinzufuegen" onSubmit={absenden}>
      <p className="leise">
        Gib den Benutzernamen genau ein. Es gibt keine Suche: wer den Namen
        nicht kennt, soll niemanden finden.
      </p>
      <label>
        Benutzername
        <input
          type="text"
          value={name}
          autoComplete="off"
          placeholder="kraehe"
          onChange={(e) => {
            setName(e.target.value);
            setGeschafft(null);
          }}
        />
      </label>
      <button type="submit" disabled={tat.laeuft || name.trim().length === 0}>
        anfragen
      </button>
      {tat.fehler !== null ? <p className="fehler">{tat.fehler}</p> : null}
      {geschafft !== null ? (
        <p className="gut">Anfrage an {geschafft} ist unterwegs.</p>
      ) : null}
    </form>
  );
}

/**
 * Die Teilnehmer einer Gruppe, und wie man sie erweitert oder verlaesst.
 *
 * Nur die aufgeklappte Flaeche; den Knopf dazu traegt der Kanalkopf. So
 * stehen alle Knoepfe des Kopfes in einer Zeile nebeneinander, und die
 * Flaechen, die sie aufklappen, darunter -- mit `display: contents` an
 * dieser Stelle waere der Knopf in der Zeile geblieben und haette seine
 * eigene Flaeche zwischen sich und die Nachbarknoepfe geschoben.
 *
 * Hinzufuegen darf jeder Teilnehmer, und nur einen eigenen Freund -- so
 * haelt es der Server, und eine Besitzerrolle fuer Gruppen gibt es nicht.
 * Hinauswerfen kann niemand: das braeuchte ein Recht, und ein Kanal ohne
 * Server hat keine Rollen, an denen eines haengen koennte.
 */
export function Teilnehmerleiste({ channelId }: { channelId: Snowflake }) {
  const dmKanaele = useSpeicher((z) => z.dmKanaele);
  const beziehungen = useSpeicher((z) => z.beziehungen);
  const leute = useSpeicher((z) => z.leute);
  const ich = useSpeicher((z) => z.nutzer);
  const tat = useTat();

  const kanal = dmKanaele[channelId];
  if (kanal === undefined || ich === null || !istOhneServer(kanal)) return null;

  // Nur Freunde, die noch nicht dabei sind: der Server nimmt keine
  // anderen auf, und ein Eintrag, der beim Klick scheitert, ist kein
  // Angebot.
  const dazu = Object.values(beziehungen).filter(
    (b) => b.state === "friend" && !kanal.recipient_ids.includes(b.other_id),
  );

  return (
    <div className="teilnehmer">
      <ul>
        {kanal.recipient_ids.map((id) => (
          <li key={id}>
            {nameVon(leute, id)}
            {id === ich.id ? <span className="leise"> (du)</span> : null}
          </li>
        ))}
      </ul>
      {dazu.length === 0 ? (
        <p className="leise">
          Keine Freunde uebrig, die noch nicht dabei sind.
        </p>
      ) : (
        <ul className="wahl">
          {dazu.map((b) => (
            <li key={b.other_id}>
              <button
                className="flach"
                disabled={tat.laeuft}
                onClick={() =>
                  tat.fuehren(
                    () => sitzung.gruppeErweitern(channelId, b.other_id),
                    "nicht aufgenommen",
                  )
                }
              >
                + {nameVon(leute, b.other_id)}
              </button>
            </li>
          ))}
        </ul>
      )}
      <button
        className="flach verlassen"
        disabled={tat.laeuft}
        onClick={() =>
          tat.fuehren(
            () => sitzung.direktVerlassen(channelId),
            "nicht verlassen",
          )
        }
      >
        Gespraech verlassen
      </button>
      {tat.fehler !== null ? <p className="fehler">{tat.fehler}</p> : null}
    </div>
  );
}
