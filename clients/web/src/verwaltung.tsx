// Die Verwaltungsflaechen eines Servers -- Regeln, Eigentum, Sperrliste,
// Einladungen -- und der Weg hinein: „Beitreten".
//
// Eine eigene Datei und nicht `app.tsx`, aus demselben Grund, aus dem
// `rollen.tsx` eine ist: `app.tsx` ist die Huelle, es entscheidet, welche
// Spalte steht und wer welchen Knopf sieht. Die vier Flaechen hier sind
// jede fuer sich eine kleine Anwendung mit eigenem Ladezustand, eigener
// Rueckfrage und eigener Fehlerzeile; nebeneinander in `app.tsx` waere die
// Huelle die laengste Datei im Client, und was dort die Spalten baut,
// stuende zwischen zwei Sperrlisten.
//
// Warum „Beitreten" **hier** steht, obwohl der Knopf dazu in der
// Serverleiste sitzt: ein Code und eine Einladungsadresse sind dieselbe
// Entscheidung von zwei Seiten -- {@link einladungstext} gibt heraus, was
// man weitergibt, {@link codeAus} liest es wieder ein. Zwei Dateien
// dafuer waeren zwei Stellen, an denen sich die Form aendern kann, und die
// eine bemerkt die andere nicht.
//
// Was hier **nicht** steht und warum:
//
// - **Kein Audit-Log.** Wer wen gekickt oder gebannt hat, steht im
//   `tracing`-Log des Servers und in keiner Liste, die jemand durchsehen
//   kann. Die Sperrliste nennt als einzige ihren Urheber (`banned_by`).
// - **Keine erneute Annahme geaenderter Regeln.** Wer schon drin ist,
//   wird nicht erneut gefragt. Dafuer braeuchte es eine Fassung je
//   Regelwerk und eine Mitgliedschaft im Zustand „wartet"; beides gibt es
//   nicht, und ein Haken ohne diese Fassung waere eine Zusage, die
//   niemand einloest.
// - **Kein Ereignis fuer Sperren.** Die Liste wird per REST geholt und
//   nach jeder Aenderung in der eigenen Flaeche nachgefuehrt. Ein
//   Ereignis dafuer braeuchte eine Drahtform fuer etwas, das nur
//   Verwalter sehen.

import {
  hat,
  KEINE_RECHTE,
  type Ban,
  type Guild,
  type Invite,
  type InvitePreview,
  type Member,
} from "@rookery/client-core";
import { Permission } from "@rookery/proto";
import { useEffect, useState, type FormEvent } from "react";

import { nameVon, useTat, zeitpunkt } from "./gemeinsam";
import { sitzung, useSpeicher } from "./sitzung";

const MITGLIEDER_BANNEN = BigInt(Permission.BAN_MEMBERS);

// Ein Selektor muss bei gleichem Zustand dieselbe Referenz liefern.
const LEERE_MITGLIEDER: readonly Member[] = [];

/**
 * Die Serverregeln bearbeiten.
 *
 * Steht in den Servereinstellungen, und die gibt es nur mit „Server
 * verwalten" (`darfEinstellen` in `app.tsx`). Darum wird das Recht hier
 * nicht zum zweiten Mal geprueft -- zwei Pruefungen fuer eine Flaeche
 * waeren zwei Stellen, an denen eine vergessen wird.
 */
export function Serverregeln({ gilde }: { gilde: Guild }) {
  const [text, setText] = useState(gilde.rules);
  const tat = useTat();

  // Der Vergleich gegen den Server und nicht gegen den Anfangswert: kommt
  // eine Aenderung von einem anderen Verwalter als `guildUpdate` herein,
  // steht sie sofort im Vergleich -- und „speichern" ist dann nicht mehr
  // grau, weil im Feld etwas anderes steht als im Server.
  const geaendert = text !== gilde.rules;

  return (
    <div className="verwaltungsfeld">
      <label>
        Serverregeln
        <textarea
          value={text}
          disabled={tat.laeuft}
          rows={5}
          placeholder="Keine Regeln"
          onChange={(e) => setText(e.target.value)}
        />
      </label>
      <p className="leise">
        Sind Regeln gesetzt, muss jeder sie vor dem Beitritt annehmen. Ein
        leeres Feld schafft sie ab — dann kommt man ohne Haken herein. Wer
        schon drin ist, wird nicht erneut gefragt.
      </p>
      <div className="knopfreihe">
        <button
          disabled={tat.laeuft || !geaendert}
          onClick={() =>
            tat.fuehren(async () => {
              // Die Antwort selbst eintragen, obwohl dasselbe als
              // `guildUpdate` wiederkommt: ist das Gateway getrennt, saehe
              // die Flaeche ihre eigene Aenderung sonst nicht und hielte
              // „speichern" fuer ungespeichert. Dieselbe Begruendung wie
              // bei den Bildfeldern im Kern.
              const neu = await sitzung.rest.setGuildRules(gilde.id, text);
              sitzung.speicher.getState().gildeDazu(neu);
            }, "nicht gespeichert")
          }
        >
          speichern
        </button>
        {geaendert ? (
          <button className="flach" onClick={() => setText(gilde.rules)}>
            verwerfen
          </button>
        ) : null}
      </div>
      {/* Die Laengengrenze steht im Server (`GUILD_RULES_MAX`) und nicht
          hier: eine zweite Zahl im Client liefe auseinander, und was zu
          lang ist, sagt die Meldung des Servers in dieser Zeile. */}
      {tat.fehler !== null ? <p className="fehler">{tat.fehler}</p> : null}
    </div>
  );
}

/**
 * Das Eigentum an einem anderen uebergeben.
 *
 * Nur der Inhaber selbst sieht diese Flaeche -- nicht, wer „Server
 * verwalten" hat. Das ist keine Hoeflichkeit: der Server laesst die
 * Uebergabe ausschliesslich den Inhaber machen, und ein Verwalter, der
 * den Server verschenken koennte, waere ein Rechtesystem mit einer Tuer
 * daneben. Die Pruefung, wer sie sieht, macht `app.tsx` an
 * `gilde.owner_id`; hier steht nur die Flaeche.
 */
export function Eigentumsuebergabe({ gilde }: { gilde: Guild }) {
  const mitglieder = useSpeicher(
    (z) => z.mitglieder[gilde.id] ?? LEERE_MITGLIEDER,
  );
  const geladen = useSpeicher((z) => z.mitglieder[gilde.id] !== undefined);
  const leute = useSpeicher((z) => z.leute);
  const [ziel, setZiel] = useState("");
  const [frage, setFrage] = useState(false);
  const tat = useTat();

  // Sich selbst kann man den Server nicht uebergeben; der Server lehnt es
  // ab, und ein Eintrag, der beim Klick scheitert, ist kein Angebot.
  const andere = mitglieder.filter((m) => m.user_id !== gilde.owner_id);
  const name = ziel === "" ? null : nameVon(leute, ziel);

  if (!geladen) {
    // Die Liste holt die Mitgliederleiste beim Oeffnen des Servers. Steht
    // sie noch nicht, wird hier nichts nachgeholt: ein zweiter Ladeweg
    // waere eine zweite Stelle, die weiss, was zu einer vollstaendigen
    // Liste gehoert.
    return (
      <div className="verwaltungsfeld">
        <p className="leise">
          Eigentum uebergeben: die Mitgliederliste ist noch nicht geladen.
        </p>
      </div>
    );
  }

  return (
    <div className="verwaltungsfeld">
      <label>
        Eigentum uebergeben
        <select
          value={ziel}
          disabled={tat.laeuft || andere.length === 0}
          onChange={(e) => {
            setZiel(e.target.value);
            setFrage(false);
          }}
        >
          <option value="">
            {andere.length === 0 ? "niemand sonst da" : "Mitglied waehlen …"}
          </option>
          {andere.map((m) => (
            <option key={m.user_id} value={m.user_id}>
              {nameVon(leute, m.user_id)}
            </option>
          ))}
        </select>
      </label>
      {frage && name !== null ? (
        <>
          <p className="leise">
            {name} wird Inhaber dieses Servers. Du bleibst Mitglied, verlierst
            aber alles, was am Eigentum haengt — <strong>und das ist nicht
            zurueckzunehmen</strong>: nur der neue Inhaber kann es dir
            zurueckgeben.
          </p>
          <div className="knopfreihe">
            <button
              className="gefahr"
              disabled={tat.laeuft}
              onClick={() =>
                tat.fuehren(async () => {
                  const neu = await sitzung.rest.transferOwner(gilde.id, ziel);
                  sitzung.speicher.getState().gildeDazu(neu);
                  setFrage(false);
                  setZiel("");
                  // Was ich danach noch darf, rechnet der Server. Der Kern
                  // holt die eigenen Rechte beim `guildUpdate` zu dieser
                  // Uebergabe nach -- ist das Gateway getrennt, stehen
                  // Knoepfe also eine Weile zu lange da. Sie laufen dann
                  // in ein 403, und nachgerechnet wird hier nichts; eine
                  // zweite Auswertung im Client waere genau die, auf die
                  // sich niemand verlassen darf.
                }, "nicht uebergeben")
              }
            >
              ja, {name} zum Inhaber machen
            </button>
            <button className="flach" onClick={() => setFrage(false)}>
              abbrechen
            </button>
          </div>
        </>
      ) : (
        <button
          className="flach gefahr"
          disabled={ziel === ""}
          onClick={() => setFrage(true)}
        >
          uebergeben …
        </button>
      )}
      {tat.fehler !== null ? <p className="fehler">{tat.fehler}</p> : null}
    </div>
  );
}

/**
 * Die Sperrliste: wer nicht mehr herein darf, und warum.
 *
 * Prueft ihr Recht selbst, anders als {@link Serverregeln}: die Flaeche,
 * in der sie steht, haengt an „Server verwalten", die Liste aber an
 * „Mitglieder bannen" — zwei verschiedene Rechte, und der Server liefert
 * die Liste nur mit dem zweiten. Ohne es erscheint hier nichts; eine
 * leere Liste statt einer fehlenden waere die Auskunft „niemand gesperrt",
 * und die waere geraten.
 */
export function Gebannte({ gilde }: { gilde: Guild }) {
  const rechte = useSpeicher((z) => z.rechte[gilde.id] ?? KEINE_RECHTE);
  const leute = useSpeicher((z) => z.leute);
  // Eine Ablage in dieser Flaeche und keine im Speicher: es gibt kein
  // Ereignis fuer Sperren, also kann niemand sie frisch halten. Im
  // Speicher saehe sie aus wie etwas, das mitlaeuft.
  const [liste, setListe] = useState<Ban[] | null>(null);
  const laden = useTat();
  const tat = useTat();

  const darfBannen = hat(rechte, MITGLIEDER_BANNEN);

  useEffect(() => {
    if (!darfBannen) return;
    setListe(null);
    laden.fuehren(async () => {
      const sperren = await sitzung.rest.bans(gilde.id);
      setListe(sperren);
      // Die Namen dazu: ein Gesperrter ist gerade **nicht** Mitglied, er
      // steht also in keiner Mitgliederliste, und ohne diesen Zug stuende
      // in jeder Zeile eine gekuerzte ID. Der Sperrende kommt mit -- er
      // ist der einzige Urheber, den eine Massnahme dieses Systems nennt.
      await sitzung.namenLaden([
        ...sperren.map((b) => b.user_id),
        ...sperren.map((b) => b.banned_by),
      ]);
    }, "nicht geladen");
  }, [gilde.id, darfBannen]);

  if (!darfBannen) return null;

  return (
    <div className="verwaltungsfeld">
      <h3>Gebannte</h3>
      {laden.fehler !== null ? <p className="fehler">{laden.fehler}</p> : null}
      {liste === null ? (
        <p className="leise">Sperrliste wird geladen …</p>
      ) : liste.length === 0 ? (
        <p className="leise">Niemand gesperrt.</p>
      ) : (
        <ul className="sperrliste">
          {liste.map((b) => (
            <li key={b.user_id}>
              <span className="wer" title={b.user_id}>
                {nameVon(leute, b.user_id)}
              </span>
              {/* Leerstring heisst „kein Grund angegeben" und nicht „der
                  Grund fehlt uns": wer aussperrt, muss sich nicht
                  erklaeren. */}
              <span className="leise grund">
                {b.reason === "" ? "kein Grund angegeben" : b.reason}
              </span>
              <span className="leise">
                {zeitpunkt(b.created_at_ms)} von {nameVon(leute, b.banned_by)}
              </span>
              <button
                className="flach"
                disabled={tat.laeuft}
                title="Hebt die Sperre auf. Mitglied wird dadurch niemand wieder — dafuer braucht es eine Einladung."
                onClick={() =>
                  tat.fuehren(async () => {
                    await sitzung.rest.unbanUser(gilde.id, b.user_id);
                    setListe((alt) =>
                      alt === null
                        ? null
                        : alt.filter((e) => e.user_id !== b.user_id),
                    );
                  }, "nicht entsperrt")
                }
              >
                entbannen
              </button>
            </li>
          ))}
        </ul>
      )}
      {tat.fehler !== null ? <p className="fehler">{tat.fehler}</p> : null}
    </div>
  );
}

/** Gueltigkeiten, aus denen ein Einladungslink gewaehlt wird. */
const GUELTIG: readonly { label: string; s: number }[] = [
  { label: "laeuft nie ab", s: 0 },
  { label: "30 Minuten", s: 30 * 60 },
  { label: "1 Stunde", s: 60 * 60 },
  { label: "1 Tag", s: 24 * 60 * 60 },
  { label: "1 Woche", s: 7 * 24 * 60 * 60 },
];

/** Verwendungen, aus denen gewaehlt wird. 0 heisst unbegrenzt. */
const VERWENDUNGEN: readonly { label: string; n: number }[] = [
  { label: "unbegrenzt", n: 0 },
  { label: "1 Verwendung", n: 1 },
  { label: "5 Verwendungen", n: 5 },
  { label: "10 Verwendungen", n: 10 },
  { label: "100 Verwendungen", n: 100 },
];

/**
 * Einladungen: anlegen, weitergeben, widerrufen.
 *
 * Steht in den Servereinstellungen und haengt damit an „Server
 * verwalten" -- dasselbe Recht, das der Server fuer die Liste verlangt.
 * Darum keine zweite Pruefung hier.
 */
export function Einladungen({ gilde }: { gilde: Guild }) {
  const leute = useSpeicher((z) => z.leute);
  const [liste, setListe] = useState<Invite[] | null>(null);
  const [gueltig, setGueltig] = useState(0);
  const [verwendungen, setVerwendungen] = useState(0);
  const [frisch, setFrisch] = useState<string | null>(null);
  const laden = useTat();
  const tat = useTat();

  useEffect(() => {
    setListe(null);
    setFrisch(null);
    laden.fuehren(async () => {
      const einladungen = await sitzung.rest.invites(gilde.id);
      setListe(einladungen);
      // Wer eine Einladung angelegt hat, ist zwar Mitglied, aber diese
      // Flaeche steht auch, bevor jemand die Mitgliederleiste aufgeschlagen
      // hat -- und dann fehlt sein Name.
      await sitzung.namenLaden(einladungen.map((e) => e.inviter_id));
    }, "nicht geladen");
  }, [gilde.id]);

  return (
    <div className="verwaltungsfeld">
      <h3>Einladungen</h3>
      <div className="einladungsform">
        <label>
          Gueltigkeit
          <select
            value={String(gueltig)}
            disabled={tat.laeuft}
            onChange={(e) => setGueltig(Number(e.target.value))}
          >
            {GUELTIG.map((g) => (
              <option key={g.s} value={String(g.s)}>
                {g.label}
              </option>
            ))}
          </select>
        </label>
        <label>
          Verwendungen
          <select
            value={String(verwendungen)}
            disabled={tat.laeuft}
            onChange={(e) => setVerwendungen(Number(e.target.value))}
          >
            {VERWENDUNGEN.map((v) => (
              <option key={v.n} value={String(v.n)}>
                {v.label}
              </option>
            ))}
          </select>
        </label>
        <button
          disabled={tat.laeuft}
          onClick={() =>
            tat.fuehren(async () => {
              const neu = await sitzung.rest.createInvite(gilde.id, {
                max_uses: verwendungen,
                max_age_s: gueltig,
              });
              // Neueste zuerst, wie der Server die Liste liefert.
              setListe((alt) => [neu, ...(alt ?? [])]);
              setFrisch(neu.code);
            }, "nicht angelegt")
          }
        >
          Einladung erzeugen
        </button>
      </div>
      {tat.fehler !== null ? <p className="fehler">{tat.fehler}</p> : null}
      {frisch !== null ? <Weitergeben code={frisch} /> : null}

      {laden.fehler !== null ? <p className="fehler">{laden.fehler}</p> : null}
      {liste === null ? (
        <p className="leise">Einladungen werden geladen …</p>
      ) : liste.length === 0 ? (
        <p className="leise">Keine Einladung offen.</p>
      ) : (
        <ul className="einladungsliste">
          {liste.map((e) => (
            <li key={e.code}>
              <code>{e.code}</code>
              {/* 0 heisst unbegrenzt -- „3/0" waere eine aufgebrauchte
                  Einladung, und genau das Gegenteil ist der Fall. */}
              <span className="leise">
                {e.max_uses === 0
                  ? `${e.uses}× verwendet, unbegrenzt`
                  : `${e.uses}/${e.max_uses} verwendet`}
              </span>
              <span className="leise">
                {e.expires_at_ms === null
                  ? "laeuft nie ab"
                  : e.expires_at_ms <= Date.now()
                    ? `abgelaufen am ${zeitpunkt(e.expires_at_ms)}`
                    : `laeuft ab ${zeitpunkt(e.expires_at_ms)}`}
              </span>
              <span className="leise">von {nameVon(leute, e.inviter_id)}</span>
              <button
                className="flach"
                disabled={tat.laeuft}
                onClick={() =>
                  tat.fuehren(async () => {
                    await sitzung.rest.revokeInvite(e.code);
                    setListe((alt) =>
                      alt === null ? null : alt.filter((a) => a.code !== e.code),
                    );
                    if (frisch === e.code) setFrisch(null);
                  }, "nicht widerrufen")
                }
              >
                widerrufen
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/**
 * Was man weitergibt: der Code.
 *
 * **Kein Link.** Der Client kennt seine eigene Herkunft
 * (`location.origin`), und daraus liesse sich leicht
 * `https://…/einladung/abc` bauen -- nur gibt es diese Seite nicht. Dieser
 * Client hat kein Routing: `main.tsx` haengt `App` an die Wurzel, und
 * jeder Pfad unter derselben Herkunft liefert dieselbe Anwendung, die den
 * Pfad gar nicht ansieht. Eine Adresse waere also ein Link, der aussieht
 * wie einer und beim Empfaenger in der Serverliste landet, ohne ihm etwas
 * zu sagen -- ein Versprechen ohne Deckung. Dazu: der Server kann hinter
 * einer anderen Adresse stehen als diese Oberflaeche, und welche davon ein
 * Eingeladener oeffnen soll, weiss hier niemand.
 *
 * Darum der Code und ein Satz, wohin er gehoert. Gibt es eines Tages eine
 * Beitrittsseite, wird aus dieser Flaeche eine Adresse -- und
 * {@link codeAus} liest sie schon heute, damit ein Code aus einer fremden
 * Adresse jetzt nicht am Einfuegen scheitert.
 */
function Weitergeben({ code }: { code: string }) {
  const tat = useTat();
  const [kopiert, setKopiert] = useState(false);

  return (
    <div className="weitergeben">
      <label>
        Diesen Code weitergeben
        <input
          readOnly
          value={code}
          onFocus={(e) => e.currentTarget.select()}
        />
      </label>
      <div className="knopfreihe">
        <button
          className="flach"
          disabled={tat.laeuft}
          onClick={() =>
            tat.fuehren(async () => {
              // Ohne sicheren Kontext und in manchen Browsern gibt es
              // `navigator.clipboard` nicht; dann sagt die Zeile darunter,
              // dass man das Feld markieren kann -- der Code steht
              // ohnehin da.
              await navigator.clipboard.writeText(code);
              setKopiert(true);
            }, "nicht kopiert — markier das Feld und kopier von Hand")
          }
        >
          {kopiert ? "kopiert" : "kopieren"}
        </button>
      </div>
      <p className="leise">
        Der Empfaenger gibt ihn in der Serverleiste unter „Beitreten" ein.
        Eine Einladungsseite im Netz gibt es nicht, also auch keinen Link.
      </p>
      {tat.fehler !== null ? <p className="fehler">{tat.fehler}</p> : null}
    </div>
  );
}

/**
 * Beitreten: Code oder Adresse, Vorschau, Regeln, hinein.
 *
 * Zwei Schritte und nicht einer: wer einen Code hat, weiss oft nicht, zu
 * welchem Server er gehoert, und ein Beitritt, der das erst danach zeigt,
 * ist eine Tuer ohne Schild. Die Vorschau ist der Blick hinein --
 * `invitePreview` liefert nur, worauf jemand ein Recht hat, der noch
 * nicht drin ist: Name, Beschreibung, Logo und die Regeln.
 */
export function Beitreten({ onSchliessen }: { onSchliessen: () => void }) {
  const [eingabe, setEingabe] = useState("");
  const [vorschau, setVorschau] = useState<InvitePreview | null>(null);
  const [haken, setHaken] = useState(false);
  const [drin, setDrin] = useState<string | null>(null);
  const tat = useTat();

  function schauen(e: FormEvent) {
    e.preventDefault();
    const code = codeAus(eingabe);
    if (code === "") return;
    setVorschau(null);
    setHaken(false);
    setDrin(null);
    // Der Code wird hier **nicht** auf sein Alphabet geprueft. Das macht
    // der Server, und zwar vor der Abfrage; eine zweite Pruefung waere
    // die zweite Stelle, an der sich das Alphabet aendern kann. Die
    // Begruendung steht an `einladungsweg` im Kern.
    tat.fuehren(async () => {
      setVorschau(await sitzung.rest.invitePreview(code));
    }, "nicht gefunden");
  }

  const regeln = vorschau?.guild.rules ?? "";
  const bereit = vorschau !== null && (regeln === "" || haken);

  return (
    <div className="beitreten">
      <form onSubmit={schauen}>
        <label>
          Einladung
          <input
            autoFocus
            value={eingabe}
            disabled={tat.laeuft}
            placeholder="Code oder Adresse"
            onChange={(e) => setEingabe(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") onSchliessen();
            }}
          />
        </label>
        <button type="submit" disabled={tat.laeuft || codeAus(eingabe) === ""}>
          nachsehen
        </button>
      </form>

      {vorschau !== null ? (
        <div className="einladungsschau">
          <div className="kopf">
            {/* Ohne Logo bleibt kein Platzhalter: der Name steht daneben,
                und ein graues Quadrat sagt nichts. Leeres `alt`, weil der
                Name direkt dahinter steht. */}
            {vorschau.guild.icon === undefined ? null : (
              <img src={sitzung.rest.dateiUrl(vorschau.guild.icon)} alt="" />
            )}
            <strong>{vorschau.guild.name}</strong>
          </div>
          {vorschau.guild.description === "" ? null : (
            <p className="leise">{vorschau.guild.description}</p>
          )}
          <p className="leise">
            {vorschau.max_uses === 0
              ? `${vorschau.uses}× verwendet, unbegrenzt`
              : `${vorschau.uses}/${vorschau.max_uses} verwendet`}
            {vorschau.expires_at_ms === null
              ? ", laeuft nie ab"
              : `, laeuft ab ${zeitpunkt(vorschau.expires_at_ms)}`}
          </p>
          {regeln === "" ? (
            <p className="leise">Dieser Server hat keine Regeln hinterlegt.</p>
          ) : (
            <>
              <p className="regeln">{regeln}</p>
              {/* Der Haken ist die Oberflaeche zu einer Pruefung, die der
                  Server selbst macht: ohne Annahme antwortet er auf den
                  Beitritt mit 400 und nennt das Feld. Er ist **nicht** die
                  Pruefung -- ein Client, der ihn weglaesst, kommt genauso
                  wenig herein. Er steht hier, damit niemand etwas annimmt,
                  ohne es gelesen zu haben, und nicht als Schloss. */}
              <label className="hakenzeile">
                <input
                  type="checkbox"
                  checked={haken}
                  disabled={tat.laeuft}
                  onChange={(e) => setHaken(e.target.checked)}
                />
                Ich habe die Regeln gelesen
              </label>
            </>
          )}
          <button
            disabled={tat.laeuft || !bereit}
            title={
              bereit
                ? "Tritt diesem Server bei"
                : "Setz den Haken: ohne Annahme der Regeln lehnt der Server den Beitritt ab."
            }
            onClick={() =>
              tat.fuehren(async () => {
                await sitzung.rest.redeemInvite(vorschau.code, true);
                setDrin(vorschau.guild.name);
                setVorschau(null);
                setEingabe("");
              }, "nicht beigetreten")
            }
          >
            beitreten
          </button>
        </div>
      ) : null}

      {/* Der Server erscheint ueber `guildCreate` in der Leiste und wird
          hier nicht selbst eingetragen: der Beitritt antwortet mit der
          **Mitgliedschaft**, und den Server zweimal zu holen waere eine
          zweite Quelle fuer denselben Eintrag. Ist das Gateway getrennt,
          kommt er beim naechsten READY -- darum dieser Satz und kein
          stilles Schliessen. */}
      {drin !== null ? (
        <p className="gut">Beigetreten: {drin}. Er erscheint in der Leiste.</p>
      ) : null}
      {tat.fehler !== null ? <p className="fehler">{tat.fehler}</p> : null}
      <button className="flach" onClick={onSchliessen}>
        schliessen
      </button>
    </div>
  );
}

/**
 * Der Code aus dem, was jemand eingefuegt hat.
 *
 * **Die einzige Stelle**, an der aus einer Adresse ein Code wird. Genommen
 * wird das letzte Pfadsegment: `https://wo.auch/einladung/abc` und `abc`
 * ergeben beide `abc`, Abfrage und Anker fallen weg. Das ist bewusst
 * grosszuegig -- die Adresse kann von einem anderen Client stammen, und
 * welche Form der traegt, weiss hier niemand.
 *
 * Geprueft wird der Code nicht: das Alphabet kennt der Server (siehe
 * `einladungsweg` im Kern), und eine zweite Pruefung hier liesse eine
 * gueltige Einladung an einem Client-Irrtum scheitern. Der Leerstring
 * heisst „da war nichts" und schickt nichts hinaus.
 */
export function codeAus(text: string): string {
  const roh = text.trim();
  if (roh === "") return "";
  // Erst Anker und Abfrage weg, dann das letzte nichtleere Segment: ein
  // abschliessender Schraegstrich ist in einer kopierten Adresse haeufig.
  const ohneRest = roh.split("#")[0]?.split("?")[0] ?? "";
  const teile = ohneRest.split("/").filter((t) => t !== "");
  return teile[teile.length - 1] ?? "";
}
