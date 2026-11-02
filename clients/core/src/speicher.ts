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
import type { Channel, Guild, Message, Snowflake, User } from "./rest";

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
  /**
   * Kanaele je Server, in der Reihenfolge des Servers.
   *
   * Nur Kanaele **mit** Server. Ein Kanal ohne Server hat keinen Schluessel,
   * unter dem er hier stehen koennte, und `"0"` oder `"undefined"` waere ein
   * Server, den es nicht gibt; siehe `kanalDazu`.
   */
  kanaele: Record<Snowflake, Channel[]>;
  /** Nachrichten je Kanal, aelteste zuerst. */
  nachrichten: Record<Snowflake, Message[]>;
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

      // Ein Kanal ohne Server wird hier **nicht** einsortiert, und das ist
      // die sichtbare Luecke und kein `?? "0"`: `kanaele` ist nach Server
      // geschluesselt, und ein Kanal ohne Server hat keinen. Unter `"0"`
      // oder `"undefined"` stuende er in einer Kanalliste, die zu keinem
      // Server gehoert -- und die Kanalspalte wuerde ihn dort anzeigen, wo
      // er nicht hingehoert.
      //
      // Er gehoert in eine eigene Ablage neben `kanaele`, zusammen mit dem
      // Weg, auf dem er entsteht (`POST /api/v1/users/@me/channels`) und
      // dem Ereignis, das ihn ankuendigt (`DM_CHANNEL_CREATE`). Beides baut
      // ein naechster Schritt; bis dahin kann es keinen solchen Kanal
      // geben, und stillschweigend wegzuwerfen, was es nicht gibt, ist
      // ehrlicher als ein Platz, auf dem er falsch liegt.
      kanalDazu: (kanal) =>
        set((z) => {
          const server = kanal.guild_id;
          if (server === undefined) return;
          const liste = (z.kanaele[server] ??= []);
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

/** Ob `a` spaeter entstanden ist als `b`. Beide sind Dezimalzahlen als Text. */
export function jungerAls(a: Snowflake, b: Snowflake): boolean {
  if (a.length !== b.length) return a.length > b.length;
  return a > b;
}
