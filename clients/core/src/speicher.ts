// Der Zustand, auf den die Oberflaeche schaut.
//
// Normalisiert und nicht verschachtelt: Gilden, Kanaele und Nachrichten
// liegen je in einer eigenen Ablage, verbunden ueber IDs. Der Grund ist
// nicht Ordnungsliebe -- ein `DISPATCH` traegt eine Nachricht und eine
// Kanal-ID, und nichts sonst. Lag die Nachricht in einem Baum unter der
// Gilde, muesste jedes Ereignis erst den Weg dorthin suchen.
//
// Ein Vanilla-Store und kein React-Hook: derselbe Kern laeuft spaeter in
// Electron und React Native, und der Zustand soll auch ohne Zeichnen
// pruefbar sein. React bindet sich im Web mit `useStore` an.

import { createStore, type StoreApi } from "zustand/vanilla";
import { immer } from "zustand/middleware/immer";

import type { GatewayStatus } from "./gateway";
import type {
  Channel,
  Guild,
  Member,
  Message,
  Overwrite,
  Role,
  RoleView,
  Snowflake,
  User,
} from "./rest";

/**
 * Was ein `guildUpdate` am Eintrag einer Gilde aendert.
 *
 * Alle vier Felder sind Pflicht, weil das Ereignis alle vier traegt -- es
 * meldet laut Schema die ganze Gilde und nicht die geaenderten Felder. Ein
 * `Partial` waere die Gelegenheit, ein mitgeschicktes Feld zu uebersehen
 * und ein altes Bild stehen zu lassen.
 *
 * `undefined` bei `icon`/`banner` heisst "keins" und entfernt das Bild. Der
 * Leerstring, den der Draht dafuer benutzt, wird vorher umgerechnet -- in
 * `sitzung`, an derselben Stelle wie jede andere Umrechnung.
 */
export interface GildeAenderung {
  name: string;
  description: string;
  icon: string | undefined;
  banner: string | undefined;
}

export interface SpeicherZustand {
  /** Das eigene Konto, sobald angemeldet. */
  nutzer: User | null;
  gilden: Record<Snowflake, Guild>;
  /** Anzeigereihenfolge der Gilden. Spaeter sortiert der Nutzer selbst. */
  gildenFolge: Snowflake[];
  /** Kanaele je Gilde, in der Reihenfolge des Servers. */
  kanaele: Record<Snowflake, Channel[]>;
  /** Nachrichten je Kanal, aelteste zuerst. */
  nachrichten: Record<Snowflake, Message[]>;
  /** Rollen je Server, aufsteigend nach `position`. @everyone sitzt auf 0. */
  rollen: Record<Snowflake, Role[]>;
  /** Mitglieder je Server, in der Reihenfolge des Servers. */
  mitglieder: Record<Snowflake, Member[]>;
  /**
   * Die **eigenen** Rechte je Server, als Dezimalstring.
   *
   * Gerechnet hat sie der Server. Hier steht sein Ergebnis und nichts
   * Nachgerechnetes: zwei Auswertungen laufen auseinander, und die des
   * Clients waere die, auf die sich niemand verlassen darf.
   */
  rechte: Record<Snowflake, string>;
  /**
   * Die **eigenen** Rechte je Kanal, als Dezimalstring.
   *
   * Nicht aus `rechte` ableitbar und darum ein eigenes Feld: dort fehlen
   * die Kanal-Ueberschreibungen, und genau die entscheiden, ob man in
   * diesem Kanal schreiben darf. Gerechnet hat beides der Server; der
   * Client haelt zwei Ergebnisse und nicht eine Rechnung.
   *
   * Nur fuer Kanaele, die schon einmal offen waren. Ein fehlender Eintrag
   * heisst "noch nicht gefragt" und nicht "keine Rechte" -- wer daraus
   * eine Sperre macht, sperrt beim Laden.
   */
  kanalRechte: Record<Snowflake, string>;
  /** Ueberschreibungen je Kanal, vollstaendig oder gar nicht. */
  ueberschreibungen: Record<Snowflake, Overwrite[]>;
  /**
   * „Als Rolle anzeigen": welche Rolle gerade vorgeschaut wird.
   *
   * Eine Vorschau und keine Rolle, die man annimmt -- `rechte` bleibt
   * davon unberuehrt. Eine Vorschau, die die eigenen Rechte aenderte,
   * waere eine Erlaubnis.
   */
  sichtRolle: { gilde: Snowflake; rolle: Snowflake; ansicht: RoleView } | null;
  /** Was gerade offen ist. */
  offen: { gilde: Snowflake | null; kanal: Snowflake | null };
  status: GatewayStatus;

  setNutzer: (nutzer: User | null) => void;
  setGilden: (gilden: Guild[]) => void;
  gildeDazu: (gilde: Guild) => void;
  gildeAendern: (id: Snowflake, aenderung: GildeAenderung) => void;
  setKanaele: (guildId: Snowflake, kanaele: Channel[]) => void;
  kanalDazu: (kanal: Channel) => void;
  setNachrichten: (channelId: Snowflake, nachrichten: Message[]) => void;
  nachrichtDazu: (nachricht: Message) => void;
  setRollen: (guildId: Snowflake, rollen: Role[]) => void;
  /** Legt an oder ersetzt -- `ROLE_CREATE` und `ROLE_UPDATE` enden hier. */
  rolleDazu: (rolle: Role) => void;
  rolleWeg: (guildId: Snowflake, roleId: Snowflake) => void;
  setMitglieder: (guildId: Snowflake, mitglieder: Member[]) => void;
  setMemberRollen: (
    guildId: Snowflake,
    userId: Snowflake,
    roleIds: Snowflake[],
  ) => void;
  setRechte: (guildId: Snowflake, rechte: string) => void;
  setKanalRechte: (channelId: Snowflake, rechte: string) => void;
  setUeberschreibungen: (
    channelId: Snowflake,
    ueberschreibungen: Overwrite[],
  ) => void;
  setSichtRolle: (sicht: SpeicherZustand["sichtRolle"]) => void;
  oeffnen: (gilde: Snowflake | null, kanal: Snowflake | null) => void;
  setStatus: (status: GatewayStatus) => void;
  /** Nach dem Abmelden, und nach einem `READY` mit `frisch`. */
  leeren: () => void;
}

export type Speicher = StoreApi<SpeicherZustand>;

const LEER = {
  nutzer: null,
  gilden: {},
  gildenFolge: [],
  kanaele: {},
  nachrichten: {},
  rollen: {},
  mitglieder: {},
  rechte: {},
  kanalRechte: {},
  ueberschreibungen: {},
  sichtRolle: null,
  offen: { gilde: null, kanal: null },
} satisfies Omit<
  SpeicherZustand,
  | "status"
  | "setNutzer"
  | "setGilden"
  | "gildeDazu"
  | "gildeAendern"
  | "setKanaele"
  | "kanalDazu"
  | "setNachrichten"
  | "nachrichtDazu"
  | "setRollen"
  | "rolleDazu"
  | "rolleWeg"
  | "setMitglieder"
  | "setMemberRollen"
  | "setRechte"
  | "setKanalRechte"
  | "setUeberschreibungen"
  | "setSichtRolle"
  | "oeffnen"
  | "setStatus"
  | "leeren"
>;

export function erzeugeSpeicher(): Speicher {
  return createStore<SpeicherZustand>()(
    immer((set) => ({
      ...LEER,
      status: { art: "getrennt" },

      setNutzer: (nutzer) =>
        set((z) => {
          z.nutzer = nutzer;
        }),

      setGilden: (gilden) =>
        set((z) => {
          z.gilden = {};
          z.gildenFolge = [];
          for (const g of gilden) {
            z.gilden[g.id] = g;
            z.gildenFolge.push(g.id);
          }
        }),

      gildeDazu: (gilde) =>
        set((z) => {
          const neu = z.gilden[gilde.id] === undefined;
          z.gilden[gilde.id] = gilde;
          if (neu) z.gildenFolge.push(gilde.id);
        }),

      // Warum das nicht `gildeDazu` tut: ein `guildUpdate` traegt weder
      // `owner_id` noch den Zeitpunkt. Ein Eintrag, der den ganzen alten
      // ersetzt, verliert damit genau das Feld, an dem die Oberflaeche den
      // Besitzer erkennt -- die Servereinstellungen verschwaenden nach
      // jeder Aenderung, die man in ihnen vornimmt. Die Alternative waere,
      // `owner_id` ins Ereignis zu legen; das haette denselben Wert
      // zweimal auf den Draht gelegt, nur damit der Client nicht nachsehen
      // muss. Also aendert dies nur die Felder, die das Ereignis bringt.
      //
      // Die Kanalliste liegt ohnehin in einer eigenen Ablage und war von
      // keinem der beiden Wege betroffen.
      gildeAendern: (id, aenderung) =>
        set((z) => {
          const gilde = z.gilden[id];
          // Eine unbekannte Gilde wird hier nicht erfunden: `owner_id` und
          // den Zeitpunkt haette niemand, und ein Eintrag mit geratenen
          // Feldern ist schlechter als keiner. Sie kommt mit dem
          // Grundbestand beim naechsten frischen `READY`.
          if (gilde === undefined) return;
          gilde.name = aenderung.name;
          gilde.description = aenderung.description;
          // Weggenommen wird durch Loeschen und nicht durch `undefined`:
          // `Guild.icon` ist ein Feld, das es gibt oder nicht gibt, und
          // ein gesetztes `undefined` haette beim naechsten Vergleich
          // dasselbe gesagt und beim naechsten `JSON.stringify` nicht.
          if (aenderung.icon === undefined) delete gilde.icon;
          else gilde.icon = aenderung.icon;
          if (aenderung.banner === undefined) delete gilde.banner;
          else gilde.banner = aenderung.banner;
        }),

      setKanaele: (guildId, kanaele) =>
        set((z) => {
          z.kanaele[guildId] = kanaele;
        }),

      kanalDazu: (kanal) =>
        set((z) => {
          const liste = (z.kanaele[kanal.guild_id] ??= []);
          if (!liste.some((k) => k.id === kanal.id)) liste.push(kanal);
        }),

      setNachrichten: (channelId, nachrichten) =>
        set((z) => {
          z.nachrichten[channelId] = nachrichten;
        }),

      // Zwei Wege fuehren hierher: die Antwort auf das eigene POST und
      // das `DISPATCH` desselben Vorgangs. Beide zu nehmen ist richtig
      // -- sonst fehlt die eigene Nachricht, wenn das Gateway gerade
      // getrennt ist. Darum wird hier ueber die ID entdoppelt, und zwar
      // von hinten: die eigene Nachricht ist fast immer die letzte.
      nachrichtDazu: (nachricht) =>
        set((z) => {
          const liste = (z.nachrichten[nachricht.channel_id] ??= []);
          for (let i = liste.length - 1; i >= 0; i -= 1) {
            if (liste[i]!.id === nachricht.id) {
              liste[i] = nachricht;
              return;
            }
          }
          // Snowflakes steigen mit der Zeit, aber sie sind Zeichenketten
          // unterschiedlicher Laenge -- "9" ist lexikalisch groesser als
          // "10". Verglichen wird darum erst die Laenge.
          const spaeter = liste.length === 0 || jungerAls(nachricht.id, liste[liste.length - 1]!.id);
          if (spaeter) {
            liste.push(nachricht);
            return;
          }
          const stelle = liste.findIndex((m) => jungerAls(m.id, nachricht.id) === false);
          liste.splice(stelle < 0 ? liste.length : stelle, 0, nachricht);
        }),

      setRollen: (guildId, rollen) =>
        set((z) => {
          z.rollen[guildId] = [...rollen].sort(nachPosition);
        }),

      // Angelegt und geaendert landen beide hier: ein `ROLE_UPDATE` kann
      // die Position verschieben, und eine Liste, die danach noch in der
      // alten Reihenfolge stuende, zeigte die Hierarchie falsch -- und
      // genau die entscheidet, wer wen anfassen darf. Darum wird nach
      // jedem Eintrag neu sortiert und nicht nur angehaengt.
      rolleDazu: (rolle) =>
        set((z) => {
          const liste = (z.rollen[rolle.guild_id] ??= []);
          const stelle = liste.findIndex((r) => r.id === rolle.id);
          if (stelle < 0) liste.push(rolle);
          else liste[stelle] = rolle;
          liste.sort(nachPosition);
        }),

      rolleWeg: (guildId, roleId) =>
        set((z) => {
          const liste = z.rollen[guildId];
          if (liste !== undefined) {
            z.rollen[guildId] = liste.filter((r) => r.id !== roleId);
          }
          // Eine gestrichene Rolle aus den Zuweisungen mitnehmen: der
          // Server schickt kein `MEMBER_ROLES_UPDATE` je Mitglied, weil
          // das bei grossen Servern ein Ereignissturm waere. Die Chips
          // in der Mitgliederliste wuerden sonst eine Rolle zeigen, die
          // es nicht mehr gibt.
          const leute = z.mitglieder[guildId];
          if (leute === undefined) return;
          for (const m of leute) {
            m.role_ids = m.role_ids.filter((id) => id !== roleId);
          }
        }),

      setMitglieder: (guildId, mitglieder) =>
        set((z) => {
          z.mitglieder[guildId] = mitglieder;
        }),

      setMemberRollen: (guildId, userId, roleIds) =>
        set((z) => {
          const liste = z.mitglieder[guildId];
          if (liste === undefined) return;
          const m = liste.find((e) => e.user_id === userId);
          // Kein Eintrag heisst: die Mitgliederliste dieses Servers ist
          // nie geladen worden. Dann ist nichts zu heilen -- wer sie
          // oeffnet, holt sie frisch.
          if (m !== undefined) m.role_ids = roleIds;
        }),

      setRechte: (guildId, rechte) =>
        set((z) => {
          z.rechte[guildId] = rechte;
        }),

      setKanalRechte: (channelId, rechte) =>
        set((z) => {
          z.kanalRechte[channelId] = rechte;
        }),

      setUeberschreibungen: (channelId, ueberschreibungen) =>
        set((z) => {
          z.ueberschreibungen[channelId] = ueberschreibungen;
        }),

      setSichtRolle: (sicht) =>
        set((z) => {
          z.sichtRolle = sicht;
        }),

      oeffnen: (gilde, kanal) =>
        set((z) => {
          z.offen = { gilde, kanal };
        }),

      setStatus: (status) =>
        set((z) => {
          z.status = status;
        }),

      leeren: () =>
        set((z) => {
          Object.assign(z, structuredClone(LEER));
        }),
    })),
  );
}

/**
 * Rollen aufsteigend nach `position`, bei Gleichstand nach `id`.
 *
 * Dieselbe Ordnung wie im `RoleStore` des Servers. Gleichstand gibt es:
 * waehrend einer Umsortierung kann er kurz sichtbar sein, und zwei Listen,
 * die ihn verschieden aufloesen, zeigten die Hierarchie verschieden.
 */
function nachPosition(a: Role, b: Role): number {
  if (a.position !== b.position) return a.position - b.position;
  return jungerAls(a.id, b.id) ? 1 : -1;
}

/** Ob `a` spaeter entstanden ist als `b`. Beide sind Dezimalzahlen als Text. */
export function jungerAls(a: Snowflake, b: Snowflake): boolean {
  if (a.length !== b.length) return a.length > b.length;
  return a > b;
}
