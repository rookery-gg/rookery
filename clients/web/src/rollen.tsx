// Die Rollenverwaltung.
//
// Was diese Ansicht zeigt, hat der Server gerechnet. Sie liest
// `permissions/@me` fuer die eigenen Rechte und die Rollensicht fuer die
// Vorschau; sie rechnet nichts nach. Eine zweite Auswertung im Client
// liefe auseinander, und das waere die, auf die sich niemand verlassen
// darf -- siehe den Kopf von `@rookery/client-core`.
//
// Drei Luecken sind Absicht und keine unfertige Arbeit:
//
// Fremde Nutzer stehen mit einer gekuerzten ID da, die volle im `title`.
// Es gibt keinen Endpunkt, der zu einer Nutzer-ID einen Namen liefert,
// und ein erfundener Name waere schlimmer als die sichtbare Luecke.
//
// Die Kanal-Ueberschreibungen lassen sich hier nicht bearbeiten. Der Kern
// kann es (`ueberschreibungSetzen`, `ueberschreibungLoeschen`), die
// Oberflaeche dafuer gehoert in die Kanaleinstellungen und nicht in die
// Rollenliste -- eine Ueberschreibung gilt einem Kanal, nicht einer
// Rolle. Was sie bewirken, ist hier trotzdem zu sehen: in der Vorschau.
//
// Die sechs Sprachrechte sind bedienbar und wirkungslos, weil es keine
// Sprachuebertragung gibt. Darum steht das in der Gruppenbeschriftung.

import {
  alsMenge,
  GRUPPEN,
  GRUPPEN_TEXT,
  hat,
  istApiFehler,
  KEINE_RECHTE,
  RECHTE,
  setze,
  type Channel,
  type Member,
  type Role,
  type Snowflake,
} from "@rookery/client-core";
import { Permission } from "@rookery/proto";
import { useEffect, useState } from "react";

import { sitzung, useSpeicher } from "./sitzung";

// Ein Selektor muss bei gleichem Zustand dieselbe Referenz liefern; ein
// frisches `[]` sieht fuer React jedes Mal nach einer Aenderung aus.
const LEERE_ROLLEN: readonly Role[] = [];
const LEERE_MITGLIEDER: readonly Member[] = [];
const LEERE_KANAELE: readonly Channel[] = [];

const ROLLEN_VERWALTEN = BigInt(Permission.MANAGE_ROLES);
const KANAL_ANSEHEN = BigInt(Permission.VIEW_CHANNEL);

/** Vorgabe fuer den Farbwaehler, solange eine Rolle keine Farbe hat. */
const OHNE_FARBE = "#99aab5";

export function Rollen({
  gilde,
  onZu,
}: {
  gilde: Snowflake;
  onZu: () => void;
}) {
  const name = useSpeicher((z) => z.gilden[gilde]?.name ?? null);
  const rollen = useSpeicher((z) => z.rollen[gilde] ?? LEERE_ROLLEN);
  const meine = useSpeicher((z) => z.rechte[gilde] ?? KEINE_RECHTE);
  const sichtRolle = useSpeicher((z) => z.sichtRolle);

  const [gewaehlt, setGewaehlt] = useState<Snowflake | null>(null);
  const [fehler, setFehler] = useState<string | null>(null);
  const [laeuft, setLaeuft] = useState(false);
  const [neueRolle, setNeueRolle] = useState("");

  useEffect(() => {
    // Rollen und Mitglieder frisch holen: die Mitgliederliste steht nicht
    // im Grundbestand, weil die Hauptansicht sie nicht braucht.
    void sitzung.rollenLaden(gilde).catch((e: unknown) => {
      setFehler(istApiFehler(e) ? e.message : "nicht geladen");
    });
    // Eine Vorschau ueberlebt das Schliessen nicht. Sie ist an diese
    // Ansicht gebunden, und eine, die im Hintergrund weiterliefe, waere
    // ein Zustand, den niemand mehr sieht und niemand mehr beendet.
    return () => sitzung.rollensichtVerlassen();
  }, [gilde]);

  const darfVerwalten = hat(meine, ROLLEN_VERWALTEN);
  const vorschau = sichtRolle !== null && sichtRolle.gilde === gilde;

  // Hoechste Position oben: das ist die Reihenfolge der Hierarchie, und
  // die Hierarchie entscheidet, wer wen anfassen darf. Der Speicher
  // fuehrt die Liste aufsteigend, wie der Server.
  const absteigend = [...rollen].reverse();
  const rolle =
    absteigend.find((r) => r.id === gewaehlt) ?? absteigend[0] ?? null;

  async function tun(lauf: () => Promise<unknown>): Promise<void> {
    setLaeuft(true);
    setFehler(null);
    try {
      await lauf();
    } catch (e) {
      setFehler(istApiFehler(e) ? e.message : "nicht gespeichert");
    } finally {
      setLaeuft(false);
    }
  }

  return (
    <section className="rollen" aria-label="Rollen">
      <header>
        <h2>Rollen{name === null ? "" : ` — ${name}`}</h2>
        <button className="flach" onClick={onZu}>
          schliessen
        </button>
      </header>

      {fehler !== null ? <p className="fehler">{fehler}</p> : null}

      {vorschau ? (
        <Vorschaubanner
          gilde={gilde}
          rolle={rollen.find((r) => r.id === sichtRolle.rolle)?.name ?? "?"}
        />
      ) : null}

      <div className="rollen-raster">
        <nav className="rollenliste">
          <ul>
            {absteigend.map((r) => (
              <li key={r.id}>
                <button
                  className={r.id === rolle?.id ? "offen" : ""}
                  onClick={() => setGewaehlt(r.id)}
                >
                  <Farbpunkt farbe={r.color} />
                  <span className="rollenname">{r.name}</span>
                  <span className="leise">{r.position}</span>
                </button>
              </li>
            ))}
          </ul>
          <form
            className="namensfeld"
            onSubmit={(e) => {
              e.preventDefault();
              const n = neueRolle.trim();
              if (n.length === 0) return;
              void tun(async () => {
                const angelegt = await sitzung.rolleAnlegen(gilde, n);
                setNeueRolle("");
                setGewaehlt(angelegt.id);
              });
            }}
          >
            <input
              value={neueRolle}
              disabled={!darfVerwalten || vorschau || laeuft}
              placeholder="Neue Rolle"
              title={
                vorschau
                  ? "Waehrend der Vorschau wird nichts geschrieben."
                  : darfVerwalten
                    ? "Name der neuen Rolle"
                    : "Dazu fehlt dir das Recht Rollen verwalten."
              }
              onChange={(e) => setNeueRolle(e.target.value)}
            />
          </form>
        </nav>

        {rolle === null ? (
          <p className="leise">Noch keine Rollen geladen.</p>
        ) : (
          <Rollendetail
            key={rolle.id}
            gilde={gilde}
            rolle={rolle}
            rollen={rollen}
            meine={meine}
            darfVerwalten={darfVerwalten}
            vorschau={vorschau}
            laeuft={laeuft}
            tun={tun}
            onWeg={() => setGewaehlt(null)}
          />
        )}
      </div>

      <Mitgliederliste
        gilde={gilde}
        rollen={rollen}
        darfVerwalten={darfVerwalten}
        vorschau={vorschau}
        laeuft={laeuft}
        tun={tun}
      />
    </section>
  );
}

/**
 * Was die Vorschau ist und was sie nicht ist.
 *
 * Sichtbar und nicht nur im Kommentar: „Als Rolle anzeigen" ist eine
 * Vorschau und keine Rolle, die man annimmt. Gerechnet hat sie der
 * Server, sie aendert die eigenen Rechte nicht, und solange sie laeuft,
 * schreibt diese Ansicht nichts -- eine Vorschau, die Schreibpfade
 * beeinflusst, waere eine Erlaubnis.
 */
function Vorschaubanner({ gilde, rolle }: { gilde: Snowflake; rolle: string }) {
  const sichtRolle = useSpeicher((z) => z.sichtRolle);
  const kanaele = useSpeicher((z) => z.kanaele[gilde] ?? LEERE_KANAELE);
  if (sichtRolle === null) return null;

  const alle = sichtRolle.ansicht.channels;
  const sichtbar = alle.filter((c) => hat(c.permissions, KANAL_ANSEHEN));
  const verborgen = alle.length - sichtbar.length;

  return (
    <div className="vorschau">
      <p>
        <strong>Vorschau: {rolle}</strong> -- nur lesend. Gerechnet hat der
        Server; deine eigenen Rechte aendert die Vorschau nicht, und solange
        sie laeuft, wird hier nichts geschrieben.
      </p>
      <p className="leise">
        {sichtbar.length === 0
          ? "Diese Rolle sieht keinen Kanal."
          : `Diese Rolle sieht ${sichtbar.length} von ${alle.length} Kanaelen:`}
      </p>
      <ul className="kanalvorschau">
        {sichtbar.map((c) => {
          const kanal = kanaele.find((k) => k.id === c.channel_id);
          return (
            <li key={c.channel_id} title={c.channel_id}>
              <span className="raute">#</span>
              {kanal?.name ?? c.channel_id.slice(-4)}
            </li>
          );
        })}
      </ul>
      {verborgen > 0 ? (
        <p className="leise">
          {verborgen} Kanaele sieht sie nicht -- dort fehlt ihr "Kanal
          ansehen", und damit sind alle anderen Rechte in diesen Kanaelen
          wirkungslos.
        </p>
      ) : null}
      <button className="flach" onClick={() => sitzung.rollensichtVerlassen()}>
        Vorschau verlassen
      </button>
    </div>
  );
}

function Rollendetail({
  gilde,
  rolle,
  rollen,
  meine,
  darfVerwalten,
  vorschau,
  laeuft,
  tun,
  onWeg,
}: {
  gilde: Snowflake;
  rolle: Role;
  rollen: readonly Role[];
  meine: string;
  darfVerwalten: boolean;
  vorschau: boolean;
  laeuft: boolean;
  tun: (lauf: () => Promise<unknown>) => Promise<void>;
  onWeg: () => void;
}) {
  const [name, setName] = useState(rolle.name);
  const [farbe, setFarbe] = useState(
    rolle.color === 0 ? OHNE_FARBE : alsHex(rolle.color),
  );

  // @everyone hat `id == guild_id`. Das ist kein Zufallsgriff, sondern
  // spart die Sonderbehandlung an jeder anderen Stelle -- hier braucht
  // es sie: die Standardrolle ist die Untergrenze aller Rechte, ihre
  // Position ist definitionsgemaess 0, und ein umbenanntes @everyone
  // wuerde in jeder Rollenliste luegen. Der Server lehnt das alles ab;
  // die Oberflaeche zeigt es, statt den Fehler abzuwarten.
  const istEveryone = rolle.id === gilde;
  const gesperrt = !darfVerwalten || vorschau || laeuft;

  const grund = vorschau
    ? "Waehrend der Vorschau wird nichts geschrieben."
    : darfVerwalten
      ? null
      : "Dazu fehlt dir das Recht Rollen verwalten.";

  const everyoneGrund =
    "Die Standardrolle @everyone hat jedes Mitglied. Ihr Name, ihre Farbe " +
    "und ihre Position sind festgelegt — ihre Rechte sind die " +
    "Untergrenze aller Rechte dieses Servers. Aenderbar sind hier also nur " +
    "die Schalter.";

  const stelle = rollen.findIndex((r) => r.id === rolle.id);
  const kannHoch = !istEveryone && stelle >= 0 && stelle < rollen.length - 1;
  // Eine Position unter @everyone gibt es nicht: die sitzt auf 0.
  const kannRunter =
    !istEveryone && stelle > 0 && rollen[stelle - 1]?.id !== gilde;

  const geaendert =
    name !== rolle.name ||
    farbe !== (rolle.color === 0 ? OHNE_FARBE : alsHex(rolle.color));

  // Der Server prueft bei `permissions` die **ganze** neue Menge und nicht
  // nur, was dazukommt -- sonst koennte man ein Recht, das man selbst
  // nicht hat, einfach stehenlassen und damit bestaetigen. Traegt diese
  // Rolle also irgendein Bit, das mir fehlt, lehnt er **jede** Aenderung
  // an ihren Rechten mit 403 ab. Dann sind alle Schalter aus, mit
  // Begruendung -- ein Haken, der zurueckspringt, erklaert nichts.
  const fremdeBits = (alsMenge(rolle.permissions) & ~alsMenge(meine)) !== 0n;
  const fremdGrund =
    "Diese Rolle traegt Rechte, die du selbst nicht hast. Der Server prueft " +
    "die ganze Menge und lehnt jede Aenderung an ihren Rechten ab.";

  return (
    <div className="rollendetail">
      <label>
        Name
        <input
          value={name}
          disabled={gesperrt || istEveryone}
          title={istEveryone ? everyoneGrund : (grund ?? "Name der Rolle")}
          onChange={(e) => setName(e.target.value)}
        />
      </label>

      <div className="farbzeile">
        <label>
          Farbe
          <input
            type="color"
            value={farbe}
            disabled={gesperrt || istEveryone}
            title={istEveryone ? everyoneGrund : (grund ?? "Farbe der Rolle")}
            onChange={(e) => setFarbe(e.target.value)}
          />
        </label>
        <button
          className="flach"
          disabled={gesperrt || istEveryone || rolle.color === 0}
          title={
            istEveryone
              ? everyoneGrund
              : "0 heisst keine Farbe und nicht Schwarz — darum ein eigener Knopf."
          }
          onClick={() => void tun(() => sitzung.rolleAendern(gilde, rolle.id, { color: 0 }))}
        >
          Farbe entfernen
        </button>
      </div>

      <div className="knopfzeile">
        <button
          disabled={gesperrt || istEveryone || !geaendert}
          title={istEveryone ? everyoneGrund : (grund ?? "Name und Farbe speichern")}
          onClick={() =>
            void tun(() =>
              sitzung.rolleAendern(gilde, rolle.id, {
                name: name.trim(),
                color: alsZahl(farbe),
              }),
            )
          }
        >
          Speichern
        </button>
        <button
          className="flach"
          disabled={gesperrt || !kannHoch}
          title={istEveryone ? everyoneGrund : (grund ?? "Eine Position hoeher")}
          onClick={() => void tun(() => sitzung.rolleVerschieben(gilde, rolle.id, "hoch"))}
        >
          hoeher
        </button>
        <button
          className="flach"
          disabled={gesperrt || !kannRunter}
          title={istEveryone ? everyoneGrund : (grund ?? "Eine Position tiefer")}
          onClick={() => void tun(() => sitzung.rolleVerschieben(gilde, rolle.id, "runter"))}
        >
          tiefer
        </button>
        <button
          className="flach"
          disabled={!darfVerwalten || vorschau || laeuft}
          title={
            vorschau
              ? "Waehrend der Vorschau wird nichts geschrieben."
              : (grund ??
                "Zeigt, was diese Rolle duerfte. Gerechnet auf dem Server, nur lesend.")
          }
          onClick={() => void tun(() => sitzung.rollensichtHolen(gilde, rolle.id))}
        >
          Als Rolle anzeigen
        </button>
        <button
          className="flach gefahr"
          disabled={gesperrt || istEveryone}
          title={istEveryone ? everyoneGrund : (grund ?? "Rolle loeschen")}
          onClick={() =>
            void tun(async () => {
              await sitzung.rolleLoeschen(gilde, rolle.id);
              onWeg();
            })
          }
        >
          loeschen
        </button>
      </div>

      {istEveryone ? <p className="leise">{everyoneGrund}</p> : null}
      {fremdeBits ? <p className="leise">{fremdGrund}</p> : null}
      {/* Die Hierarchie rechnet der Server, nicht der Client -- hier steht
          nur, dass es sie gibt. Sie selbst nachzurechnen waere eine
          zweite Auswertung, und zwar genau die, die sicherheitsrelevant
          ist. */}
      <p className="leise">
        Rollen ab deiner hoechsten Rolle kannst du nicht anfassen; der Server
        lehnt das ab. Die Reihenfolge in der Liste ist die Hierarchie.
      </p>

      {GRUPPEN.map((g) => (
        <fieldset key={g} className="rechtegruppe">
          <legend>{GRUPPEN_TEXT[g]}</legend>
          {RECHTE.filter((r) => r.gruppe === g).map((r) => {
            // Ein Bit, das der Handelnde selbst nicht hat, kann er nicht
            // vergeben -- sonst waere „Rollen verwalten" die Erlaubnis,
            // sich „Administrator" zu geben. Der Server lehnt es mit 403
            // ab; der Schalter sagt es vorher.
            const fehltMir = !hat(meine, r.bit);
            const aus = gesperrt || fehltMir || fremdeBits;
            return (
              <label key={r.name} className={aus ? "leise" : ""}>
                <input
                  type="checkbox"
                  checked={hat(rolle.permissions, r.bit)}
                  disabled={aus}
                  title={
                    grund ??
                    (fehltMir
                      ? "Du kannst nur Rechte vergeben, die du selbst hast."
                      : fremdeBits
                        ? fremdGrund
                        : r.name)
                  }
                  onChange={(e) =>
                    void tun(() =>
                      sitzung.rolleAendern(gilde, rolle.id, {
                        permissions: setze(
                          rolle.permissions,
                          r.bit,
                          e.target.checked,
                        ),
                      }),
                    )
                  }
                />
                {r.label}
              </label>
            );
          })}
        </fieldset>
      ))}
    </div>
  );
}

function Mitgliederliste({
  gilde,
  rollen,
  darfVerwalten,
  vorschau,
  laeuft,
  tun,
}: {
  gilde: Snowflake;
  rollen: readonly Role[];
  darfVerwalten: boolean;
  vorschau: boolean;
  laeuft: boolean;
  tun: (lauf: () => Promise<unknown>) => Promise<void>;
}) {
  const mitglieder = useSpeicher((z) => z.mitglieder[gilde] ?? LEERE_MITGLIEDER);
  const ich = useSpeicher((z) => z.nutzer);
  const gesperrt = !darfVerwalten || vorschau || laeuft;

  return (
    <section className="mitglieder">
      <h3>Mitglieder</h3>
      <p className="leise">
        Fremde Mitglieder stehen mit einer gekuerzten ID da. Es gibt keinen
        Endpunkt, der zu einer Nutzer-ID einen Namen liefert, und ein
        erfundener Name waere schlimmer als die Luecke.
      </p>
      <ul>
        {mitglieder.map((m) => {
          const frei = rollen.filter(
            (r) => r.id !== gilde && !m.role_ids.includes(r.id),
          );
          return (
            <li key={m.user_id}>
              <span className="wer" title={m.user_id}>
                {m.user_id === ich?.id
                  ? (ich?.display_name ?? "ich")
                  : `#${m.user_id.slice(-4)}`}
              </span>
              <span className="chips">
                <span
                  className="chip implizit"
                  title="Die Standardrolle hat jedes Mitglied; sie steht darum in keiner Zuweisung."
                >
                  @everyone
                </span>
                {m.role_ids.map((id) => {
                  const r = rollen.find((e) => e.id === id);
                  if (r === undefined) return null;
                  return (
                    <span key={id} className="chip">
                      <Farbpunkt farbe={r.color} />
                      {r.name}
                      <button
                        className="flach"
                        disabled={gesperrt}
                        title={
                          vorschau
                            ? "Waehrend der Vorschau wird nichts geschrieben."
                            : darfVerwalten
                              ? `${r.name} wegnehmen`
                              : "Dazu fehlt dir das Recht Rollen verwalten."
                        }
                        onClick={() =>
                          void tun(() =>
                            sitzung.rolleWegnehmen(gilde, m.user_id, r.id),
                          )
                        }
                      >
                        {"×"}
                      </button>
                    </span>
                  );
                })}
              </span>
              <select
                value=""
                disabled={gesperrt || frei.length === 0}
                title={
                  vorschau
                    ? "Waehrend der Vorschau wird nichts geschrieben."
                    : darfVerwalten
                      ? "Rolle zuweisen"
                      : "Dazu fehlt dir das Recht Rollen verwalten."
                }
                onChange={(e) => {
                  const id = e.target.value;
                  if (id.length === 0) return;
                  void tun(() => sitzung.rolleZuweisen(gilde, m.user_id, id));
                }}
              >
                <option value="">Rolle zuweisen …</option>
                {frei.map((r) => (
                  <option key={r.id} value={r.id}>
                    {r.name}
                  </option>
                ))}
              </select>
            </li>
          );
        })}
      </ul>
    </section>
  );
}

/** Der Punkt vor dem Rollennamen. Hohl heisst: keine Farbe. */
function Farbpunkt({ farbe }: { farbe: number }) {
  if (farbe === 0) {
    return <span className="farbpunkt hohl" title="keine Farbe" />;
  }
  return (
    <span
      className="farbpunkt"
      style={{ background: alsHex(farbe) }}
      title={alsHex(farbe)}
    />
  );
}

/**
 * `0xRRGGBB` als `#rrggbb`.
 *
 * Nach draussen gegeben, weil die Mitgliederleiste Namen in derselben
 * Rollenfarbe faerbt. Eine zweite Umrechnung dort liefe irgendwann
 * auseinander -- und zwar an der fuehrenden Null, die `padStart` hier
 * nachtraegt.
 */
export function alsHex(farbe: number): string {
  return `#${farbe.toString(16).padStart(6, "0")}`;
}

/** `#rrggbb` als `0xRRGGBB`. Ungueltiges wird zu „keine Farbe". */
function alsZahl(hex: string): number {
  const wert = Number.parseInt(hex.replace(/^#/, ""), 16);
  return Number.isNaN(wert) ? 0 : wert & 0x00ff_ffff;
}
