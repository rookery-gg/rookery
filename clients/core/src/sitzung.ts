// Was Rest, Gateway und Speicher zusammenhaelt.
//
// Jeder Client braucht dieselben fuenf Abläufe -- anmelden, Bestand
// laden, Kanal oeffnen, senden, abmelden -- und in jedem waere es
// derselbe Code. Hier steht er einmal. Die Oberflaeche ruft Methoden und
// liest den Speicher; sie kennt weder Opcodes noch Endpunkte.
//
// Die Ablage ist eingehängt und nicht festgelegt: im Web ist es
// `localStorage`, in Electron und React Native etwas anderes. Deshalb
// steht hier kein `window`.

import { Gateway, type GatewayStatus } from "./gateway";
import { alsSnowflake, entstanden } from "./ids";
import { ersterKanal, Rest, type CreateGuild, type Message, type Snowflake } from "./rest";
import { erzeugeSpeicher, type Speicher } from "./speicher";
import type { Dispatch, Message as DrahtNachricht } from "@rookery/proto";

/** Wo das Token zwischen zwei Starts liegt. */
export interface Ablage {
  lesen: (schluessel: string) => string | null;
  schreiben: (schluessel: string, wert: string) => void;
  loeschen: (schluessel: string) => void;
}

/** Eine Ablage, die nichts behaelt. Vorgabe, und fuer Tests. */
export const ohneAblage: Ablage = {
  lesen: () => null,
  schreiben: () => {},
  loeschen: () => {},
};

const SCHLUESSEL = "rookery.token";

export interface SitzungOptions {
  /** Basis der REST-API. Vorgabe `/api/v1`. */
  apiBasis?: string;
  /** Adresse des Gateways. Vorgabe `/gateway`, also ueber denselben Ursprung. */
  gatewayUrl?: string;
  ablage?: Ablage;
}

export class Sitzung {
  readonly rest: Rest;
  readonly speicher: Speicher;
  #gateway: Gateway | null = null;
  #ablage: Ablage;
  #gatewayUrl: string;

  constructor(optionen: SitzungOptions = {}) {
    this.#ablage = optionen.ablage ?? ohneAblage;
    this.#gatewayUrl = optionen.gatewayUrl ?? "/gateway";
    this.speicher = erzeugeSpeicher();
    this.rest = new Rest({
      ...(optionen.apiBasis !== undefined ? { basis: optionen.apiBasis } : {}),
      token: this.#ablage.lesen(SCHLUESSEL),
    });
  }

  /**
   * Nimmt ein gespeichertes Token auf, falls es noch gilt.
   *
   * Gibt `false` zurueck, wenn keines da war oder es abgelehnt wurde --
   * dann zeigt die Oberflaeche die Anmeldung. Ein abgelehntes Token wird
   * weggeraeumt, damit derselbe Fehlschlag nicht bei jedem Laden wieder
   * passiert.
   */
  async start(): Promise<boolean> {
    if (this.rest.token === null) return false;
    try {
      const nutzer = await this.rest.me();
      this.speicher.getState().setNutzer(nutzer);
    } catch {
      this.#ablage.loeschen(SCHLUESSEL);
      this.rest.token = null;
      return false;
    }
    await this.#anlaufen();
    return true;
  }

  async anmelden(identifier: string, password: string): Promise<void> {
    const antwort = await this.rest.login(identifier, password);
    this.#ablage.schreiben(SCHLUESSEL, antwort.token);
    this.speicher.getState().setNutzer(antwort.user);
    await this.#anlaufen();
  }

  async abmelden(): Promise<void> {
    this.#gateway?.close();
    this.#gateway = null;
    try {
      await this.rest.logout();
    } finally {
      this.#ablage.loeschen(SCHLUESSEL);
      this.speicher.getState().leeren();
    }
  }

  /** Laedt die Nachrichten eines Kanals und merkt ihn als offen. */
  async kanalOeffnen(guildId: Snowflake, channelId: Snowflake): Promise<void> {
    const z = this.speicher.getState();
    z.oeffnen(guildId, channelId);
    // Der Server liefert neueste zuerst; angezeigt wird aelteste zuerst.
    const neueste = await this.rest.messages(channelId, { limit: 50 });
    this.speicher.getState().setNachrichten(channelId, [...neueste].reverse());
  }

  /**
   * Schickt eine Nachricht in den offenen Kanal.
   *
   * Die Antwort wird eingetragen, obwohl dasselbe gleich als `DISPATCH`
   * kommt. Das ist kein Versehen: ist das Gateway gerade getrennt,
   * waere die eigene Nachricht sonst nicht zu sehen. Entdoppelt wird
   * ueber die ID im Speicher.
   */
  async senden(text: string): Promise<void> {
    const kanal = this.speicher.getState().offen.kanal;
    if (kanal === null) throw new Error("kein Kanal offen");
    const nachricht = await this.rest.sendMessage(kanal, text);
    this.speicher.getState().nachrichtDazu(nachricht);
  }

  /**
   * Legt eine Gilde an, tritt ihr damit bei und oeffnet sie.
   *
   * Oeffnen gehoert dazu: wer gerade etwas angelegt hat, will hinein.
   * Es stehen zu lassen und auf einen zweiten Klick zu warten waere
   * eine Hoeflichkeit, die niemand bestellt hat.
   *
   * Hinein geht es aber nur, wenn es wohin gibt: die Vorlage `leer` legt
   * ausdruecklich keinen Kanal an. Dann bleibt der Kanal `null`, und die
   * Gilde ist trotzdem offen -- das ist der Zweig weiter unten und kein
   * Sonderfall, den jemand vergessen durfte.
   */
  async gildeAnlegen(name: string, optionen: CreateGuild = {}): Promise<void> {
    const gilde = await this.rest.createGuild(name, optionen);
    const z = this.speicher.getState();
    z.gildeDazu(gilde);
    // Das `GUILD_CREATE` kommt auch ueber das Gateway; die Kanaele holt
    // es aber nicht mit, und ohne Kanal ist eine Gilde nicht benutzbar.
    const kanaele = await this.rest.channels(gilde.id);
    this.speicher.getState().setKanaele(gilde.id, kanaele);
    const erster = ersterKanal(kanaele);
    if (erster === undefined) {
      this.speicher.getState().oeffnen(gilde.id, null);
      return;
    }
    await this.kanalOeffnen(gilde.id, erster.id);
  }

  /** Legt einen Kanal an und oeffnet ihn, aus demselben Grund. */
  async kanalAnlegen(guildId: Snowflake, name: string): Promise<void> {
    const kanal = await this.rest.createChannel(guildId, { name });
    this.speicher.getState().kanalDazu(kanal);
    await this.kanalOeffnen(guildId, kanal.id);
  }

  /**
   * Setzt das Serverlogo.
   *
   * Die Antwort wird eingetragen, obwohl das `guildUpdate` gleich dasselbe
   * bringt -- derselbe Grund wie bei `senden`: ist das Gateway gerade
   * getrennt, saehe man vom eigenen Hochladen gar nichts, und niemand
   * wuesste, ob es geklappt hat. Die Antwort ist die ganze Gilde, also
   * traegt sie auch `owner_id`; `gildeDazu` genuegt hier.
   */
  async logoSetzen(guildId: Snowflake, datei: Blob): Promise<void> {
    const gilde = await this.rest.setGuildIcon(guildId, datei);
    this.speicher.getState().gildeDazu(gilde);
  }

  /** Nimmt das Serverlogo weg. */
  async logoEntfernen(guildId: Snowflake): Promise<void> {
    const gilde = await this.rest.removeGuildIcon(guildId);
    this.speicher.getState().gildeDazu(gilde);
  }

  /** Setzt das Serverbanner. Wie `logoSetzen`. */
  async bannerSetzen(guildId: Snowflake, datei: Blob): Promise<void> {
    const gilde = await this.rest.setGuildBanner(guildId, datei);
    this.speicher.getState().gildeDazu(gilde);
  }

  /** Nimmt das Serverbanner weg. */
  async bannerEntfernen(guildId: Snowflake): Promise<void> {
    const gilde = await this.rest.removeGuildBanner(guildId);
    this.speicher.getState().gildeDazu(gilde);
  }

  async #anlaufen(): Promise<void> {
    await this.#grundbestand();
    const token = this.rest.token;
    if (token === null) return;

    this.#gateway?.close();
    this.#gateway = new Gateway({
      url: this.#gatewayUrl,
      token,
      onDispatch: (ereignis) => this.#ereignis(ereignis),
      onReady: (_ready, frisch) => {
        // Nach einem frischen `IDENTIFY` liegt zwischen dem letzten
        // Ereignis und jetzt eine Luecke, die kein Zaehler schliesst.
        // Darum wird der Bestand neu geholt, statt auf Ereignisse zu
        // hoffen, die nie kommen.
        if (frisch) void this.#grundbestand();
      },
      onStatus: (status: GatewayStatus) =>
        this.speicher.getState().setStatus(status),
    });
    this.#gateway.open();
  }

  async #grundbestand(): Promise<void> {
    const gilden = await this.rest.myGuilds();
    this.speicher.getState().setGilden(gilden);
    // Die Kanallisten gleich mit: ohne sie zeigt die Gildenliste
    // Namen, auf die man nicht klicken kann.
    const listen = await Promise.all(
      gilden.map(async (g) => [g.id, await this.rest.channels(g.id)] as const),
    );
    const z = this.speicher.getState();
    for (const [id, kanaele] of listen) z.setKanaele(id, kanaele);

    const offen = z.offen;
    if (offen.kanal !== null && offen.gilde !== null) {
      await this.kanalOeffnen(offen.gilde, offen.kanal);
      return;
    }
    // Beim ersten Laden ist nichts offen. Dann den ersten Kanal der
    // ersten Gilde -- ein leerer Bildschirm nach jedem Neuladen waere
    // zwar ehrlich, aber niemand will ihn. Wo der Nutzer zuletzt war,
    // weiss der Client noch nicht; das gehoert zu den Lesezustaenden.
    const ersteGilde = gilden[0];
    if (ersteGilde === undefined) return;
    const erster = ersterKanal(z.kanaele[ersteGilde.id] ?? []);
    if (erster === undefined) {
      z.oeffnen(ersteGilde.id, null);
      return;
    }
    await this.kanalOeffnen(ersteGilde.id, erster.id);
  }

  #ereignis(ereignis: Dispatch): void {
    const z = this.speicher.getState();
    switch (ereignis.event.case) {
      case "messageCreate":
      case "messageUpdate":
        z.nachrichtDazu(ausDraht(ereignis.event.value));
        return;
      case "guildCreate": {
        const g = ereignis.event.value;
        const id = alsSnowflake(g.id);
        z.gildeDazu({
          id,
          name: g.name,
          description: g.description,
          owner_id: alsSnowflake(g.ownerId),
          created_at_ms: entstanden(id),
          // Leerstring heisst auf dem Draht "keins" -- dieselbe Umrechnung
          // wie bei `guildUpdate`, hier als weggelassenes Feld statt als
          // `undefined`: `Guild.icon` gibt es oder gibt es nicht.
          ...(g.icon.length > 0 ? { icon: g.icon } : {}),
          ...(g.banner.length > 0 ? { banner: g.banner } : {}),
        });
        // Kanaele traegt das Ereignis nicht; sie kommen per REST nach.
        void this.rest
          .channels(id)
          .then((kanaele) => this.speicher.getState().setKanaele(id, kanaele))
          .catch(() => {
            /* beim naechsten READY noch einmal */
          });
        return;
      }
      case "guildUpdate": {
        const g = ereignis.event.value;
        z.gildeAendern(alsSnowflake(g.id), {
          name: g.name,
          description: g.description,
          icon: ohneLeerstring(g.icon),
          banner: ohneLeerstring(g.banner),
        });
        return;
      }
      case "channelCreate": {
        const k = ereignis.event.value;
        const id = alsSnowflake(k.id);
        z.kanalDazu({
          id,
          // 0 heisst auf dem Draht „kein Server": eine Snowflake ist nie 0,
          // weil sie immer einen Zeitanteil traegt. Hier wird daraus
          // `undefined`, und zwar genau einmal -- eine zweite Stelle waere
          // der Weg, auf dem die 0 als Server-ID weiterlaeuft.
          ...(k.guildId === 0n ? {} : { guild_id: alsSnowflake(k.guildId) }),
          kind: kanalart(k.kind),
          name: k.name,
          position: k.position,
          recipient_ids: k.recipientIds.map(alsSnowflake),
          created_at_ms: entstanden(id),
        });
        return;
      }
      default:
        // Typing, Presence, Reaktionen, Sprachzustaende: das Protokoll
        // kennt sie, der Server schickt sie noch nicht, und die
        // Oberflaeche zeigt sie noch nicht.
        return;
    }
  }
}

/**
 * Ein Dateischluessel vom Draht: Leerstring heisst "keins".
 *
 * Protobuf kennt kein fehlendes `string`, also traegt der Draht den
 * Leerstring. Als Leerstring in den Zustand uebernommen baute die
 * Oberflaeche daraus die Adresse `/api/v1/files/` und holte ein Bild, das
 * es nicht gibt -- im besten Fall ein kaputtes Symbol, im schlechteren eine
 * Anfrage je Neuzeichnen. Darum endet er hier.
 */
function ohneLeerstring(wert: string): string | undefined {
  return wert.length > 0 ? wert : undefined;
}

/**
 * Aus der Drahtform in die Form des Zustands.
 *
 * `guildId === 0n` heisst „kein Server" -- eine Snowflake ist nie 0. Das
 * Feld fehlt dann, statt als `"0"` dazustehen: eine ID, die wie eine
 * gueltige aussieht, waere der Weg, auf dem eine Nachricht unter einem
 * Server landet, den es nicht gibt.
 */
function ausDraht(m: DrahtNachricht): Message {
  const id = alsSnowflake(m.id);
  return {
    id,
    channel_id: alsSnowflake(m.channelId),
    ...(m.guildId === 0n ? {} : { guild_id: alsSnowflake(m.guildId) }),
    author_id: alsSnowflake(m.authorId),
    content: m.content,
    created_at_ms: entstanden(id),
    ...(m.nonce.length > 0 ? { nonce: m.nonce } : {}),
  };
}

/**
 * Die Kanalart aus der Drahtkodierung.
 *
 * Ausgeschrieben und nicht aus dem erzeugten Enum gelesen: die Namen in
 * JSON sind die der REST-API, und die Zahlen die von Protobuf. Ein
 * unbekannter Wert wird `"text"` -- eine neuere Fassung des Servers soll
 * keinen Kanal unsichtbar machen, nur weil der Client seine Art nicht
 * kennt.
 */
function kanalart(kind: number): string {
  switch (kind) {
    case 1:
      return "dm";
    case 2:
      return "voice";
    case 3:
      return "group_dm";
    case 4:
      return "category";
    default:
      return "text";
  }
}
