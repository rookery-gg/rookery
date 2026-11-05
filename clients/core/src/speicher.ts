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
import { vergleicheIds } from "./ids";
import type {
  Channel,
  Guild,
  Member,
  Message,
  Overwrite,
  Relationship,
  Role,
  RoleView,
  Snowflake,
  User,
} from "./rest";

/**
 * Was ein `guildUpdate` am Eintrag einer Gilde aendert.
 *
 * Alle sechs Felder sind Pflicht, weil das Ereignis alle sechs traegt -- es
 * meldet laut Schema die ganze Gilde und nicht die geaenderten Felder. Ein
 * `Partial` waere die Gelegenheit, ein mitgeschicktes Feld zu uebersehen
 * und ein altes Bild stehen zu lassen.
 *
 * `undefined` bei `icon`/`banner` heisst "keins" und entfernt das Bild. Der
 * Leerstring, den der Draht dafuer benutzt, wird vorher umgerechnet -- in
 * `sitzung`, an derselben Stelle wie jede andere Umrechnung.
 *
 * `owner_id` und `rules` sind seit der Serververwaltung dabei: die
 * Eigentumsuebergabe und die Serverregeln reisen in **diesem** Ereignis und
 * haben kein eigenes im Dispatch-Oneof -- die Begruendung steht an
 * `GuildUpdate` im Schema. Beide sind darum hier Pflicht und nicht
 * freiwillig: ein `owner_id?`, das jemand weglaesst, waere ein Server, der
 * nach einer Uebergabe weiter dem Alten gehoert, und daran haengen die
 * Knoepfe der Servereinstellungen.
 */
export interface GildeAenderung {
  name: string;
  description: string;
  icon: string | undefined;
  banner: string | undefined;
  owner_id: Snowflake;
  /** Leerstring heisst „keine Regeln" -- wie in {@link Guild.rules}. */
  rules: string;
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
   * Server, den es nicht gibt; siehe `kanalSetzen`.
   */
  kanaele: Record<Snowflake, Channel[]>;
  /**
   * Kanaele **ohne** Server, je ID: Direktnachrichten und Gruppen.
   *
   * Eine eigene Ablage neben `kanaele` und kein Eintrag unter einem
   * erfundenen Serverschluessel. Flach nach ID und nicht als Liste, weil
   * `dmKanalDazu` aus einem Ereignis kommt und nur die ID kennt.
   */
  dmKanaele: Record<Snowflake, Channel>;
  /** Anzeigereihenfolge der Kanaele ohne Server, aeltester zuerst. */
  dmFolge: Snowflake[];
  /**
   * Meine Beziehungen, geschluesselt nach dem **anderen**.
   *
   * Nach `other_id` und nicht nach einer eigenen ID: zwischen zwei Nutzern
   * gibt es genau eine Beziehung aus meiner Sicht, und jede Frage der
   * Oberflaeche lautet "was ist zwischen mir und dem da". `user_id` ist in
   * jeder Zeile hier dieselbe -- ich.
   */
  beziehungen: Record<Snowflake, Relationship>;
  /**
   * Nutzer, deren Namen bekannt sind: ich, Freunde, Teilnehmer meiner
   * Gruppen, Autoren gelesener Nachrichten.
   *
   * Ein Vorrat und keine Zusage auf Vollstaendigkeit. Wer hier fehlt, wird
   * mit gekuerzter ID angezeigt und nicht mit einem geratenen Namen.
   */
  leute: Record<Snowflake, User>;
  /**
   * Meine stummen Kanaele.
   *
   * Nur die stummen stehen darin, und der Wert ist immer `true` -- das ist
   * die Form, in der der Server sie liefert (eine Liste von IDs), und ein
   * `false` je lautem Kanal waere eine Zeile je Kanal der Welt.
   */
  stumm: Record<Snowflake, true>;
  /** Die angepinnten Nachrichten je Kanal, neueste zuerst. */
  pins: Record<Snowflake, Message[]>;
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
  /**
   * Was gerade offen ist.
   *
   * `gilde === null` heisst: kein Server offen. Dann zeigt die Oberflaeche
   * die Direktnachrichten, und `kanal` ist entweder einer von ihnen oder
   * `null`. Ein eigenes Feld fuer "welche Ansicht" braucht es dafuer nicht
   * -- es waere ein zweiter Zustand, der mit diesem auseinanderlaufen kann.
   */
  offen: { gilde: Snowflake | null; kanal: Snowflake | null };
  status: GatewayStatus;

  setNutzer: (nutzer: User | null) => void;
  setGilden: (gilden: Guild[]) => void;
  gildeDazu: (gilde: Guild) => void;
  gildeAendern: (id: Snowflake, aenderung: GildeAenderung) => void;
  setKanaele: (guildId: Snowflake, kanaele: Channel[]) => void;
  /** Legt einen Kanal **mit** Server an oder ersetzt ihn. */
  kanalSetzen: (kanal: Channel) => void;
  setDmKanaele: (kanaele: Channel[]) => void;
  /** Legt einen Kanal ohne Server an oder ersetzt ihn. */
  dmKanalDazu: (kanal: Channel) => void;
  dmKanalWeg: (channelId: Snowflake) => void;
  setBeziehungen: (beziehungen: Relationship[]) => void;
  beziehungDazu: (beziehung: Relationship) => void;
  beziehungWeg: (otherId: Snowflake) => void;
  leuteDazu: (leute: User[]) => void;
  setStumm: (channelIds: Snowflake[]) => void;
  stummSetzen: (channelId: Snowflake, muted: boolean) => void;
  setPins: (channelId: Snowflake, pins: Message[]) => void;
  /** Traegt einen Pin ein oder nimmt ihn heraus, in beiden Ablagen. */
  pinSetzen: (channelId: Snowflake, messageId: Snowflake, pinned: boolean) => void;
  setNachrichten: (channelId: Snowflake, nachrichten: Message[]) => void;
  nachrichtDazu: (nachricht: Message) => void;
  setRollen: (guildId: Snowflake, rollen: Role[]) => void;
  /** Legt an oder ersetzt -- `ROLE_CREATE` und `ROLE_UPDATE` enden hier. */
  rolleDazu: (rolle: Role) => void;
  rolleWeg: (guildId: Snowflake, roleId: Snowflake) => void;
  setMitglieder: (guildId: Snowflake, mitglieder: Member[]) => void;
  /** Legt eine Mitgliedschaft an oder ersetzt sie -- `memberAdd` und `memberUpdate` enden hier. */
  mitgliedDazu: (guildId: Snowflake, mitglied: Member) => void;
  mitgliedWeg: (guildId: Snowflake, userId: Snowflake) => void;
  /** Nimmt einen ganzen Server aus dem Zustand: geloescht, verlassen, gekickt, gesperrt. */
  gildeWeg: (guildId: Snowflake) => void;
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
  dmKanaele: {},
  dmFolge: [],
  beziehungen: {},
  leute: {},
  stumm: {},
  pins: {},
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
  | "kanalSetzen"
  | "setDmKanaele"
  | "dmKanalDazu"
  | "dmKanalWeg"
  | "setBeziehungen"
  | "beziehungDazu"
  | "beziehungWeg"
  | "leuteDazu"
  | "setStumm"
  | "stummSetzen"
  | "setPins"
  | "pinSetzen"
  | "setNachrichten"
  | "nachrichtDazu"
  | "setRollen"
  | "rolleDazu"
  | "rolleWeg"
  | "setMitglieder"
  | "mitgliedDazu"
  | "mitgliedWeg"
  | "gildeWeg"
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

      // Warum das nicht `gildeDazu` tut: ein `guildUpdate` traegt den
      // Gruendungszeitpunkt nicht. Ein Eintrag, der den ganzen alten
      // ersetzt, verliert ihn damit, und `created_at_ms` aus einer
      // Momentaufnahme neu zu rechnen waere ein erfundenes Datum. Also
      // aendert dies nur die Felder, die das Ereignis bringt.
      //
      // `owner_id` **bringt** es seit der Serververwaltung -- bis dahin
      // stand hier, es trage sie nicht, und genau das hat sich geaendert:
      // seit es eine Eigentumsuebergabe gibt, muss sie ankommen, und zwar
      // in diesem Ereignis und nicht in einem zweiten fuer dieselbe
      // Tatsache.
      //
      // Die Kanalliste liegt ohnehin in einer eigenen Ablage und war von
      // keinem der beiden Wege betroffen.
      gildeAendern: (id, aenderung) =>
        set((z) => {
          const gilde = z.gilden[id];
          // Eine unbekannte Gilde wird hier nicht erfunden: den
          // Gruendungszeitpunkt haette niemand, und ein Eintrag mit
          // geratenen Feldern ist schlechter als keiner. Sie kommt mit dem
          // Grundbestand beim naechsten frischen `READY`.
          if (gilde === undefined) return;
          gilde.name = aenderung.name;
          gilde.description = aenderung.description;
          gilde.owner_id = aenderung.owner_id;
          gilde.rules = aenderung.rules;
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

      // Ein Kanal ohne Server wird hier **nicht** einsortiert und auch
      // nicht unter `"0"` abgelegt: `kanaele` ist nach Server
      // geschluesselt, und ein Kanal ohne Server hat keinen. Er gehoert
      // nach `dmKanaele`, und dorthin bringt ihn `dmKanalDazu`.
      //
      // Hier wird er weggelassen und nicht umgeleitet. Ein `kanalSetzen`,
      // das je nach Feld in die eine oder andere Ablage schreibt, waere
      // bequem und genau die Stelle, an der ein Aufrufer nicht mehr weiss,
      // was er eigentlich eintraegt. Die beiden Wege sind getrennt, weil
      // die beiden Arten von Kanal getrennt sind.
      //
      // Anlegen **und** ersetzen in einem Setzer, und danach sortiert:
      // „dieser Kanal ist jetzt so" ist eine Aussage, und zwei Setzer
      // dafuer waeren zwei Ablagen derselben Liste, von denen eine
      // irgendwann eine Aenderung verschluckt. Bis zum Umsortieren stand
      // hier ein reines `kanalDazu`, das einen vorhandenen Kanal liegen
      // liess -- ein `CHANNEL_UPDATE` haette damit nichts getan.
      //
      // Sortiert wird nach Stelle und **dann** nach ID, genau wie
      // `ChannelStore::for_guild` auf dem Server: so ist die Ordnung auch
      // bei Gleichstand eindeutig, und eine Umsortierung landet ohne
      // Nachfrage an der richtigen Stelle der Liste.
      kanalSetzen: (kanal) =>
        set((z) => {
          const server = kanal.guild_id;
          if (server === undefined) return;
          const liste = (z.kanaele[server] ??= []);
          const stelle = liste.findIndex((k) => k.id === kanal.id);
          if (stelle === -1) liste.push(kanal);
          else liste[stelle] = kanal;
          liste.sort((a, b) =>
            a.position !== b.position
              ? a.position - b.position
              : vergleicheIds(a.id, b.id),
          );
        }),

      setDmKanaele: (kanaele) =>
        set((z) => {
          z.dmKanaele = {};
          z.dmFolge = [];
          for (const k of kanaele) {
            z.dmKanaele[k.id] = k;
            z.dmFolge.push(k.id);
          }
        }),

      // Ein Kanal **mit** Server gehoert hier nicht herein und wird
      // weggelassen statt stillschweigend einsortiert: die Ablage ist nach
      // ihrer Bedeutung geschnitten, nicht nach ihrer Form, und ein
      // Server-Kanal in `dmKanaele` stuende in der Liste der Gespraeche.
      dmKanalDazu: (kanal) =>
        set((z) => {
          if (kanal.guild_id !== undefined) return;
          const neu = z.dmKanaele[kanal.id] === undefined;
          z.dmKanaele[kanal.id] = kanal;
          if (neu) z.dmFolge.push(kanal.id);
        }),

      // Was dabei **nicht** passiert: der Verlauf unter `nachrichten`
      // bleibt stehen. Ein verlassener Gruppenkanal verschwindet aus der
      // Liste, aber wer ihn in diesem Moment offen hat, soll nicht auf
      // einen leeren Bildschirm sehen; beim naechsten Laden ist er weg.
      dmKanalWeg: (channelId) =>
        set((z) => {
          delete z.dmKanaele[channelId];
          z.dmFolge = z.dmFolge.filter((id) => id !== channelId);
        }),

      setBeziehungen: (beziehungen) =>
        set((z) => {
          z.beziehungen = {};
          for (const b of beziehungen) z.beziehungen[b.other_id] = b;
        }),

      beziehungDazu: (beziehung) =>
        set((z) => {
          z.beziehungen[beziehung.other_id] = beziehung;
        }),

      beziehungWeg: (otherId) =>
        set((z) => {
          delete z.beziehungen[otherId];
        }),

      leuteDazu: (leute) =>
        set((z) => {
          for (const n of leute) z.leute[n.id] = n;
        }),

      setStumm: (channelIds) =>
        set((z) => {
          z.stumm = {};
          for (const id of channelIds) z.stumm[id] = true;
        }),

      // Laut ist die Abwesenheit des Eintrags und nicht `false`: so sagt
      // `z.stumm[id] === true` dasselbe wie `id in z.stumm`, und es gibt
      // keinen dritten Zustand, der aussieht wie ein vierter.
      stummSetzen: (channelId, muted) =>
        set((z) => {
          if (muted) z.stumm[channelId] = true;
          else delete z.stumm[channelId];
        }),

      setPins: (channelId, pins) =>
        set((z) => {
          z.pins[channelId] = pins;
        }),

      // Zwei Ablagen, ein Vorgang: die Pinnwand des Kanals und das Bit an
      // der Nachricht im Verlauf. Beide zu fuehren ist kein Doppel --
      // `pins` traegt auch Nachrichten, die im geladenen Verlauf gar nicht
      // vorkommen, und der Verlauf zeigt die Nadel an einer Nachricht, die
      // niemand in der Pinnwand aufgeschlagen hat.
      pinSetzen: (channelId, messageId, pinned) =>
        set((z) => {
          const verlauf = z.nachrichten[channelId];
          const nachricht = verlauf?.find((m) => m.id === messageId);
          if (nachricht !== undefined) nachricht.pinned = pinned;

          const liste = (z.pins[channelId] ??= []);
          if (!pinned) {
            z.pins[channelId] = liste.filter((m) => m.id !== messageId);
            return;
          }
          if (liste.some((m) => m.id === messageId)) return;
          // Nur eintragen, was wir haben: ohne die Nachricht waere es eine
          // Zeile ohne Text. Fehlt sie, bleibt die Pinnwand unveraendert
          // und wird beim Aufschlagen neu geholt.
          if (nachricht === undefined) return;
          liste.unshift({ ...nachricht, pinned: true });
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

      // Anlegen und ersetzen in einem Weg: ein `memberUpdate` trifft ein
      // Mitglied, das schon dasteht (heute ist es genau der Timeout), ein
      // `memberAdd` eines, das noch fehlt. Zwei Wege waeren zwei Stellen
      // fuer eine Zeile -- und der `memberUpdate`-Weg muesste trotzdem
      // anlegen koennen, denn ein Client, der das `memberAdd` verpasst
      // hat, bekommt sonst nie eine Zeile.
      //
      // Eine Liste, die es **nicht** gibt, wird hier nicht angelegt, und
      // das ist der Unterschied zu `rolleDazu` daneben: Rollen holt der
      // Grundbestand fuer jeden Server, Mitglieder nicht -- sie sind bei
      // grossen Servern lang und kommen erst, wenn jemand die Liste
      // aufschlaegt. Ein `??= []` legte hier eine Liste mit genau einem
      // Mitglied an, und die saehe vollstaendig aus. Wer sie aufschlaegt,
      // holt sie frisch; dieselbe Entscheidung wie bei `setMemberRollen`.
      mitgliedDazu: (guildId, mitglied) =>
        set((z) => {
          const liste = z.mitglieder[guildId];
          if (liste === undefined) return;
          const stelle = liste.findIndex((m) => m.user_id === mitglied.user_id);
          if (stelle < 0) liste.push(mitglied);
          else liste[stelle] = mitglied;
        }),

      mitgliedWeg: (guildId, userId) =>
        set((z) => {
          const liste = z.mitglieder[guildId];
          if (liste === undefined) return;
          z.mitglieder[guildId] = liste.filter((m) => m.user_id !== userId);
        }),

      // Ein ganzer Server geht weg: geloescht, verlassen, gekickt oder
      // gesperrt. Ein Setter und keine Zeilenfolge in `sitzung`, weil es
      // **zwei** Aufrufstellen gibt (`memberRemove` fuer mich selbst und
      // `guildDelete`) und weil die Liste der Ablagen, die zu einem Server
      // gehoeren, an einer Stelle stehen muss: eine vergessene Ablage ist
      // ein Leck, das erst beim naechsten Laden auffaellt -- oder gar
      // nicht, weil die Oberflaeche ohne den Eintrag in `gilden` nicht
      // mehr hinsieht.
      //
      // Was **nicht** geraeumt wird, und warum:
      //
      // `leute` -- derselbe Nutzer kann in einem anderen Server sein, in
      // dem ich auch bin, und seinen Namen dort brauche ich weiter. Welche
      // Namen nur wegen dieses Servers geladen waren, weiss hier niemand;
      // dafuer braeuchte es einen Zaehler je Nutzer. Der Vorrat waechst
      // damit um die Namen eines Servers, den es nicht mehr gibt, und das
      // ist die bewusste Luecke: ein zu grosser Namensvorrat kostet
      // Speicher, ein zu kleiner zeigt gekuerzte IDs.
      //
      // `stumm` -- das sind **meine** Einstellungen, und der Server fuehrt
      // sie weiter. Sie hier zu loeschen hiesse, seinen Stand mit einer
      // Annahme zu ueberschreiben.
      gildeWeg: (guildId) =>
        set((z) => {
          // Die Kanal-IDs vor dem Loeschen merken: danach weiss niemand
          // mehr, welche Kanaele zu diesem Server gehoerten, und ihre
          // Verlaeufe blieben als Eintraege ohne Herkunft stehen.
          const kanaele = z.kanaele[guildId] ?? [];
          for (const k of kanaele) {
            delete z.nachrichten[k.id];
            delete z.pins[k.id];
            delete z.kanalRechte[k.id];
            delete z.ueberschreibungen[k.id];
          }
          delete z.kanaele[guildId];
          delete z.gilden[guildId];
          z.gildenFolge = z.gildenFolge.filter((id) => id !== guildId);
          delete z.rollen[guildId];
          delete z.mitglieder[guildId];
          delete z.rechte[guildId];
          // Die Rollenvorschau galt einem Server, den es nicht mehr gibt.
          if (z.sichtRolle?.gilde === guildId) z.sichtRolle = null;
          // War er offen, ist danach nichts offen -- und `gilde === null`
          // heisst in diesem Zustand: die Direktnachrichten. Das ist die
          // ehrliche Anzeige; den letzten Verlauf eines Servers stehen zu
          // lassen, in dem man nicht mehr ist, waere ein Fenster in etwas,
          // das man nicht mehr lesen darf, und das erste `send_message`
          // darin antwortete mit 404.
          if (z.offen.gilde === guildId) z.offen = { gilde: null, kanal: null };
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

/**
 * Der offene Kanal -- aus einem Server oder aus den Direktnachrichten.
 *
 * Eine Funktion und keine zweite Ablage: wo der Kanal liegt, sagt
 * `offen.gilde`, und eine dritte Stelle, die "der offene Kanal" nennt,
 * waere die, die nach einem `dmKanalWeg` noch auf ihn zeigt.
 *
 * `undefined`, wenn nichts offen ist -- und auch dann, wenn ein Kanal
 * offen ist, den dieser Client noch nicht geladen hat. Das ist kein
 * Fehler, sondern der Moment zwischen dem Klick und der Antwort.
 */
export function offenerKanal(z: SpeicherZustand): Channel | undefined {
  const { gilde, kanal } = z.offen;
  if (kanal === null) return undefined;
  if (gilde === null) return z.dmKanaele[kanal];
  return z.kanaele[gilde]?.find((k) => k.id === kanal);
}

/** Ob `a` spaeter entstanden ist als `b`. Beide sind Dezimalzahlen als Text. */
export function jungerAls(a: Snowflake, b: Snowflake): boolean {
  if (a.length !== b.length) return a.length > b.length;
  return a > b;
}
