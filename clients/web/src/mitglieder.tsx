// Die Mitgliederleiste: wer in diesem Server ist und was man mit ihm tun
// darf.
//
// Die vierte Spalte, und sie steht nur bei einem offenen Server. Bei
// Direktnachrichten gibt es sie nicht: ein Kanal ohne Server hat keine
// Mitgliedschaften, seine Teilnehmer stehen im Kopf, und eine Spalte, die
// sie dort wiederholte, waere dieselbe Liste an zwei Stellen.
//
// Drei Luecken sind Absicht und keine unfertige Arbeit:
//
// **Kein Online-Status.** Der Server fuehrt kein Praesenzregister und
// schickt keine Anwesenheit. Die Liste sortiert darum nach Rollen, und die
// leise Zeile oben sagt das hin, statt alle als online auszugeben -- ein
// gruener Punkt waere geraten.
//
// **Kein Ereignis fuer das Ablaufen eines Timeouts.** Es gibt eines fuers
// Setzen und Aufheben (`memberUpdate`), aber keines fuer den Augenblick, in
// dem die Frist verstreicht -- dafuer braeuchte der Server eine Uhr, die
// jede Mitgliedschaft im Auge behaelt. Der gesetzte Zeitpunkt bleibt also
// stehen, und diese Anzeige vergleicht ihn beim Zeichnen gegen `Date.now()`.
// Daraus wird **kein** Zustand: kein Feld im Speicher, kein `timed_out`,
// auch kein Zeitgeber, der jede Minute neu zeichnet. Die Folge ist, dass
// eine Zeile „stumm bis" eine Weile zu lange stehenbleiben kann, bis
// irgendetwas diese Spalte neu zeichnet. Was wirklich gilt, entscheidet der
// Server auf dem Schreibpfad.
//
// **Ein Name kann trotzdem fehlen.** `sitzung.mitgliederLaden` holt die
// Namen zur Liste mit, aber eine einzelne Abfrage darf scheitern -- ein
// geloeschter Nutzer antwortet mit 404. Dann zeigt `nameVon` die gekuerzte
// ID, und das ist die ehrliche Anzeige: erfunden wird hier nichts.

import {
  hat,
  KEINE_RECHTE,
  type Member,
  type Role,
  type Snowflake,
} from "@rookery/client-core";
import { Permission } from "@rookery/proto";
import { useEffect, useState } from "react";

import { nameVon, useTat, zeitpunkt } from "./gemeinsam";
import { alsHex } from "./rollen";
import { sitzung, useSpeicher } from "./sitzung";

// Ein Selektor muss bei gleichem Zustand dieselbe Referenz liefern; ein
// frisches `[]` sieht fuer React jedes Mal nach einer Aenderung aus.
const LEERE_MITGLIEDER: readonly Member[] = [];
const LEERE_ROLLEN: readonly Role[] = [];

// Die Bits kommen aus dem erzeugten Schema, wie in `app.tsx`. Eine zweite
// Liste liefe auseinander, und ein Eintrag am falschen Bit erscheint dann
// fuer die falschen Leute.
const MITGLIEDER_KICKEN = BigInt(Permission.KICK_MEMBERS);
const MITGLIEDER_BANNEN = BigInt(Permission.BAN_MEMBERS);

const MINUTE = 60_000;
const STUNDE = 60 * MINUTE;
const TAG = 24 * STUNDE;

/**
 * Die Dauern, aus denen ein Timeout gewaehlt wird.
 *
 * Eine kurze Liste und kein Feld fuer Minuten: der Server nimmt einen
 * **Zeitpunkt**, und wer eine Dauer eintippt, tippt irgendwann eine, die
 * ueber der Grenze des Servers liegt (28 Tage) -- dann scheitert der
 * Knopf, statt gar nichts anzubieten. Alle fuenf liegen darunter.
 */
const DAUERN: readonly { label: string; ms: number }[] = [
  { label: "60 Sekunden", ms: MINUTE },
  { label: "5 Minuten", ms: 5 * MINUTE },
  { label: "1 Stunde", ms: STUNDE },
  { label: "1 Tag", ms: TAG },
  { label: "1 Woche", ms: 7 * TAG },
];

/** Vorausgewaehlt, weil es die Dauer ist, die man meint, wenn man nichts meint. */
const DAUER_VORGABE = STUNDE;

export function Mitgliederleiste({ gilde }: { gilde: Snowflake }) {
  // `geladen` liest denselben Eintrag wie `mitglieder`, aber die Frage ist
  // eine andere: eine leere Liste heisst "dieser Server hat keine
  // Mitglieder" (was es nicht gibt -- der Inhaber ist immer eines), ein
  // fehlender Eintrag heisst "noch nicht geholt". Wer beides
  // zusammenwirft, zeigt beim Laden einen leeren Server.
  const mitglieder = useSpeicher((z) => z.mitglieder[gilde] ?? LEERE_MITGLIEDER);
  const geladen = useSpeicher((z) => z.mitglieder[gilde] !== undefined);
  const rollen = useSpeicher((z) => z.rollen[gilde] ?? LEERE_ROLLEN);
  const leute = useSpeicher((z) => z.leute);
  const rechte = useSpeicher((z) => z.rechte[gilde] ?? KEINE_RECHTE);
  const inhaber = useSpeicher((z) => z.gilden[gilde]?.owner_id ?? null);
  const ich = useSpeicher((z) => z.nutzer);

  const [menue, setMenue] = useState<Snowflake | null>(null);
  const laden = useTat();

  useEffect(() => {
    // Beim Oeffnen eines Servers holen, und zwar ueber den Weg, den die
    // Sitzung dafuer hat: `mitgliederLaden` holt die Liste **und die
    // Namen dazu**. Nicht `rollenLaden` -- der holt zusaetzlich Rollen
    // und die eigenen Rechte, und beide stehen beim Oeffnen eines Servers
    // schon da.
    //
    // Geholt werden **muss** sie: `mitgliedDazu` im Speicher legt
    // absichtlich keine Liste an, die es nicht gibt, sonst saehe eine
    // Liste mit genau einem Mitglied vollstaendig aus. Ohne diesen Lauf
    // liefen `memberAdd` und `memberUpdate` also ins Leere.
    setMenue(null);
    laden.fuehren(() => sitzung.mitgliederLaden(gilde), "nicht geladen");
    // `laden` gehoert nicht in die Abhaengigkeiten: `fuehren` ist bei
    // jedem Zeichnen eine neue Funktion, und die Liste wuerde endlos neu
    // geholt.
  }, [gilde]);

  const darfKicken = hat(rechte, MITGLIEDER_KICKEN);
  const darfBannen = hat(rechte, MITGLIEDER_BANNEN);

  const gruppen = gruppiert(mitglieder, rollen);

  return (
    <aside className="mitgliederleiste" aria-label="Mitglieder">
      <header>
        <span className="name">Mitglieder</span>
        {/* Die Zahl erst, wenn die Liste da ist: eine 0 waehrend des
            Ladens waere eine Auskunft, die gleich wieder falsch ist. */}
        {geladen ? <span className="leise">{mitglieder.length}</span> : null}
      </header>
      <p className="leise hinweis">
        Sortiert nach Rollen und nicht nach Anwesenheit: einen Online-Status
        gibt es nicht, der Server schickt keine Anwesenheit. Wer noch keinen
        Namen hat, steht mit gekuerzter ID da.
      </p>
      {laden.fehler !== null ? <p className="fehler">{laden.fehler}</p> : null}
      {!geladen ? (
        // Nach einem Fehlschlag steht hier **nicht** weiter "wird
        // geladen": die Zeile darueber sagt, dass es schiefging, und
        // beides zusammen waere eine Auskunft, die sich selbst
        // widerspricht.
        laden.fehler === null ? (
          <p className="leise">Mitglieder werden geladen …</p>
        ) : null
      ) : (
        <div className="gruppen">
          {gruppen.map((g) => (
            <section key={g.rolle?.id ?? "ohne-rolle"}>
              <h3>
                {g.rolle === null ? "Ohne Rolle" : g.rolle.name}
                <span className="leise"> {g.leute.length}</span>
              </h3>
              <ul>
                {g.leute.map((e) => (
                  <Zeile
                    key={e.mitglied.user_id}
                    gilde={gilde}
                    mitglied={e.mitglied}
                    farbe={e.farbe}
                    name={nameVon(leute, e.mitglied.user_id)}
                    istInhaber={e.mitglied.user_id === inhaber}
                    istIch={e.mitglied.user_id === ich?.id}
                    darfKicken={darfKicken}
                    darfBannen={darfBannen}
                    auf={menue === e.mitglied.user_id}
                    onAuf={(an) => setMenue(an ? e.mitglied.user_id : null)}
                  />
                ))}
              </ul>
            </section>
          ))}
        </div>
      )}
    </aside>
  );
}

/** Woran eine Rueckfrage haengt, oder `null` fuer „keine offen". */
type Frage = "timeout" | "kick" | "ban" | null;

/**
 * Ein Mitglied, sein Timeout und sein Kontextmenue.
 *
 * Eine eigene Flaeche je Zeile, damit `useTat` und die Rueckfrage zu
 * **diesem** Mitglied gehoeren: eine Meldung an der Spalte liesse offen,
 * wen sie betrifft, und ein gemeinsamer Laufzustand sperrte alle Zeilen,
 * weil eine wartet.
 */
function Zeile({
  gilde,
  mitglied,
  farbe,
  name,
  istInhaber,
  istIch,
  darfKicken,
  darfBannen,
  auf,
  onAuf,
}: {
  gilde: Snowflake;
  mitglied: Member;
  farbe: string | null;
  name: string;
  istInhaber: boolean;
  istIch: boolean;
  darfKicken: boolean;
  darfBannen: boolean;
  auf: boolean;
  onAuf: (an: boolean) => void;
}) {
  const [frage, setFrage] = useState<Frage>(null);
  const [dauer, setDauer] = useState(DAUER_VORGABE);
  const [grund, setGrund] = useState("");
  const tat = useTat();

  // Der Vergleich gegen die Uhr steht hier und wird nicht gespeichert; die
  // Begruendung steht im Kopf dieser Datei. `null` heisst "laeuft gerade
  // keiner" und deckt damit beides ab: keiner gesetzt und einer, dessen
  // Zeitpunkt vorbei ist -- die Oberflaeche unterscheidet die zwei nicht,
  // weil sie dasselbe bedeuten, naemlich dass dieses Mitglied schreiben
  // darf.
  const bis = mitglied.timeout_until_ms;
  const stummBis = bis !== undefined && bis > Date.now() ? bis : null;

  // Am Inhaber erscheint kein Eintrag -- der Server lehnt jede Massnahme
  // gegen ihn ab, und ein Menue, aus dem jeder Klick mit einem Fehler
  // zurueckkommt, ist ein Versprechen ohne Deckung. An mir selbst auch
  // keiner: der Server antwortet mit 400, und "gehen" hat seinen eigenen
  // Weg (Server verlassen) und ist kein Kick gegen sich selbst.
  const massnahmen = !istInhaber && !istIch && (darfKicken || darfBannen);

  function tun(lauf: () => Promise<void>, ersatz: string): void {
    tat.fuehren(async () => {
      await lauf();
      setFrage(null);
      onAuf(false);
    }, ersatz);
  }

  const speicher = sitzung.speicher.getState();

  return (
    <li className={auf ? "mitglied auf" : "mitglied"}>
      {massnahmen ? (
        <button
          className="wer"
          aria-expanded={auf}
          // Die volle ID im `title`, wie ueberall im Bestand -- und dazu,
          // was der Klick tut, weil ein Name allein nicht nach Knopf
          // aussieht.
          title={`${mitglied.user_id} — Massnahmen`}
          onClick={() => {
            onAuf(!auf);
            setFrage(null);
          }}
        >
          <Mitgliedsname farbe={farbe} name={name} />
        </button>
      ) : (
        // Ohne Massnahmen ist der Name Text und kein Knopf: ein Knopf, der
        // ein leeres Menue aufklappt, laesst nach dem fehlenden Eintrag
        // suchen.
        <span className="wer" title={mitglied.user_id}>
          <Mitgliedsname farbe={farbe} name={name} />
        </span>
      )}
      {istInhaber ? <span className="leise marke">Inhaber</span> : null}
      {istIch ? <span className="leise marke">du</span> : null}
      {stummBis === null ? null : (
        <span className="leise marke">stumm bis {zeitpunkt(stummBis)}</span>
      )}

      {auf && massnahmen ? (
        <div className="mitgliedermenue">
          {/* Eine Rueckfrage in der Flaeche und kein `confirm()`: dasselbe
              Argument wie am `NameFeld` in `app.tsx` gegen `prompt()` --
              es haelt den ganzen Tab an, laesst sich nicht gestalten und
              nennt weder die Dauer noch den Grund, um die es hier geht.
              Der Bestand hat `confirm` nirgends, und diese Flaeche fuehrt
              es nicht ein. */}
          {frage === null ? (
            <>
              {darfKicken ? (
                <>
                  <button className="flach" onClick={() => setFrage("timeout")}>
                    Timeout
                  </button>
                  {stummBis !== null ? (
                    <button
                      className="flach"
                      disabled={tat.laeuft}
                      onClick={() =>
                        tun(async () => {
                          const m = await sitzung.rest.clearTimeout(
                            gilde,
                            mitglied.user_id,
                          );
                          speicher.mitgliedDazu(gilde, m);
                        }, "nicht aufgehoben")
                      }
                    >
                      Timeout aufheben
                    </button>
                  ) : null}
                  <button className="flach gefahr" onClick={() => setFrage("kick")}>
                    Kick
                  </button>
                </>
              ) : null}
              {darfBannen ? (
                <button className="flach gefahr" onClick={() => setFrage("ban")}>
                  Bannen
                </button>
              ) : null}
            </>
          ) : null}

          {frage === "timeout" ? (
            <>
              <label>
                Dauer
                <select
                  value={String(dauer)}
                  disabled={tat.laeuft}
                  onChange={(e) => setDauer(Number(e.target.value))}
                >
                  {DAUERN.map((d) => (
                    <option key={d.ms} value={String(d.ms)}>
                      {d.label}
                    </option>
                  ))}
                </select>
              </label>
              <p className="leise">
                {name} darf dann nichts schreiben. Aus der Dauer wird hier ein
                Zeitpunkt; aufheben kannst du ihn jederzeit.
              </p>
              <div className="knopfreihe">
                <button
                  disabled={tat.laeuft}
                  onClick={() =>
                    tun(async () => {
                      // Die Umrechnung Dauer → Zeitpunkt macht die
                      // Oberflaeche, weil nur sie die gewaehlte Dauer
                      // kennt; die Begruendung steht an
                      // `Rest.timeoutMember`.
                      const m = await sitzung.rest.timeoutMember(
                        gilde,
                        mitglied.user_id,
                        Date.now() + dauer,
                      );
                      speicher.mitgliedDazu(gilde, m);
                    }, "nicht stummgestellt")
                  }
                >
                  stumm stellen
                </button>
                <button className="flach" onClick={() => setFrage(null)}>
                  abbrechen
                </button>
              </div>
            </>
          ) : null}

          {frage === "kick" ? (
            <>
              <p className="leise">
                {name} aus dem Server werfen? Mit einer gueltigen Einladung
                steht der Weg zurueck sofort wieder offen — wer das nicht
                will, bannt.
              </p>
              <div className="knopfreihe">
                <button
                  className="gefahr"
                  disabled={tat.laeuft}
                  onClick={() =>
                    tun(async () => {
                      await sitzung.rest.kickMember(gilde, mitglied.user_id);
                      // Auch selbst eintragen, obwohl `memberRemove`
                      // dasselbe sagt: ist das Gateway gerade getrennt,
                      // saehe die Spalte ihre eigene Aenderung sonst
                      // nicht. Dieselbe Begruendung wie im Kern.
                      speicher.mitgliedWeg(gilde, mitglied.user_id);
                    }, "nicht gekickt")
                  }
                >
                  ja, kicken
                </button>
                <button className="flach" onClick={() => setFrage(null)}>
                  abbrechen
                </button>
              </div>
            </>
          ) : null}

          {frage === "ban" ? (
            <>
              <label>
                Grund (freiwillig)
                <input
                  value={grund}
                  disabled={tat.laeuft}
                  placeholder="kein Grund angegeben"
                  onChange={(e) => setGrund(e.target.value)}
                />
              </label>
              <p className="leise">
                {name} bannen? Die Mitgliedschaft ist dann weg, und auch eine
                Einladung fuehrt nicht mehr herein. Der Grund steht danach in
                der Sperrliste in den Servereinstellungen.
              </p>
              <div className="knopfreihe">
                <button
                  className="gefahr"
                  disabled={tat.laeuft}
                  onClick={() =>
                    tun(async () => {
                      await sitzung.rest.banUser(
                        gilde,
                        mitglied.user_id,
                        grund.trim(),
                      );
                      speicher.mitgliedWeg(gilde, mitglied.user_id);
                    }, "nicht gesperrt")
                  }
                >
                  ja, bannen
                </button>
                <button className="flach" onClick={() => setFrage(null)}>
                  abbrechen
                </button>
              </div>
            </>
          ) : null}

          {tat.fehler !== null ? <p className="fehler">{tat.fehler}</p> : null}
        </div>
      ) : null}
    </li>
  );
}

/**
 * Der Name in seiner Rollenfarbe, oder in der des Textes.
 *
 * `null` heisst: keine farbige Rolle. Dann bleibt die Schriftfarbe der
 * Oberflaeche stehen -- eine Vorgabefarbe waere eine Farbe, die niemand
 * gesetzt hat, und bei `color: 0` heisst das Fehlen genau „keine".
 */
function Mitgliedsname({
  farbe,
  name,
}: {
  farbe: string | null;
  name: string;
}) {
  if (farbe === null) return <span className="anzeigename">{name}</span>;
  return (
    <span className="anzeigename" style={{ color: farbe }}>
      {name}
    </span>
  );
}

/** Eine Gruppe der Liste: ihre Rolle (oder keine) und wer darin steht. */
interface Gruppe {
  rolle: Role | null;
  leute: { mitglied: Member; farbe: string | null }[];
}

/**
 * Nach der hoechsten Rolle gruppieren und die Namensfarbe bestimmen.
 *
 * **Die einzige Stelle**, an der aus Rollen eine Gruppe und eine Farbe
 * wird -- beides in einem Durchgang, weil es zwei Fragen an dieselben
 * Rollen sind und zwei Funktionen die Gelegenheit waeren, sie verschieden
 * zu beantworten:
 *
 * - Die **Gruppe** ist die Rolle mit der hoechsten `position`, egal ob sie
 *   eine Farbe hat.
 * - Die **Farbe** ist die der hoechsten Rolle mit `color !== 0`. Das ist
 *   dieselbe Regel wie bei Discord, und sie ist nicht dasselbe wie die
 *   Gruppe: wer „Admin" (ohne Farbe) und „Kraehe" (gruen) traegt, steht
 *   unter „Admin" und heisst gruen.
 *
 * `@everyone` steht in `role_ids` nie (siehe `Member`), also gruppiert
 * niemand unter ihr -- wer nichts weiter traegt, steht unter „Ohne Rolle".
 * Ihre Farbe wird damit auch nicht gelesen; sie ist festgelegt auf keine.
 *
 * Die Reihenfolge der Gruppen ist absteigend nach `position`, wie die
 * Rollenliste in `rollen.tsx`; „Ohne Rolle" steht zuletzt. Leere Gruppen
 * fallen heraus: eine Rolle, die niemand traegt, ist in dieser Liste keine
 * Ueberschrift, sondern eine Leerstelle.
 *
 * **Innerhalb** einer Gruppe bleibt die Reihenfolge, die der Server
 * liefert, und es wird nicht nach dem Anzeigenamen sortiert: die Namen
 * laden nach, und eine alphabetische Liste sprang dann bei jedem
 * eintreffenden Namen -- bis dahin stuende sie nach gekuerzten IDs
 * sortiert, also nach nichts.
 */
function gruppiert(
  mitglieder: readonly Member[],
  rollen: readonly Role[],
): Gruppe[] {
  const absteigend = [...rollen].sort((a, b) => b.position - a.position);

  const bild = mitglieder.map((m) => {
    const seine = absteigend.filter((r) => m.role_ids.includes(r.id));
    const oberste = seine[0] ?? null;
    const farbige = seine.find((r) => r.color !== 0);
    return {
      mitglied: m,
      oberste,
      farbe: farbige === undefined ? null : alsHex(farbige.color),
    };
  });

  const gruppen: Gruppe[] = [];
  for (const rolle of absteigend) {
    const leute = bild.filter((e) => e.oberste?.id === rolle.id);
    if (leute.length === 0) continue;
    gruppen.push({
      rolle,
      leute: leute.map(({ mitglied, farbe }) => ({ mitglied, farbe })),
    });
  }
  const ohne = bild.filter((e) => e.oberste === null);
  if (ohne.length > 0) {
    gruppen.push({
      rolle: null,
      leute: ohne.map(({ mitglied, farbe }) => ({ mitglied, farbe })),
    });
  }
  return gruppen;
}
