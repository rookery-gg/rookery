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
import {
  ersterKanal,
  Rest,
  type CreateGuild,
  type Channel,
  type Message,
  type RelationshipState,
  type Snowflake,
} from "./rest";
import { erzeugeSpeicher, type Speicher } from "./speicher";
import type {
  Channel as DrahtKanal,
  Dispatch,
  Message as DrahtNachricht,
} from "@rookery/proto";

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
      const z = this.speicher.getState();
      z.setNutzer(nutzer);
      // Sich selbst gleich in den Namensvorrat: die Nachrichtenliste
      // fragt nach dem Namen zu einer Autoren-ID und unterscheidet nicht,
      // ob es die eigene ist. Ohne das stuende unter den eigenen
      // Nachrichten die eigene gekuerzte ID.
      z.leuteDazu([nutzer]);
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
    const z = this.speicher.getState();
    z.setNutzer(antwort.user);
    z.leuteDazu([antwort.user]);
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

  /**
   * Laedt die Nachrichten eines Kanals und merkt ihn als offen.
   *
   * `guildId` ist `null` bei einem Kanal ohne Server. Kein eigener
   * `direktOeffnen`-Weg daneben: der Kanal wird gleich geoeffnet, der
   * Verlauf gleich geholt, und der einzige Unterschied ist, was in
   * `offen.gilde` steht. Zwei Methoden waeren zwei Stellen, an denen
   * `setNachrichten` vergessen werden kann.
   */
  async kanalOeffnen(guildId: Snowflake | null, channelId: Snowflake): Promise<void> {
    const z = this.speicher.getState();
    z.oeffnen(guildId, channelId);
    // Der Server liefert neueste zuerst; angezeigt wird aelteste zuerst.
    const neueste = await this.rest.messages(channelId, { limit: 50 });
    this.speicher.getState().setNachrichten(channelId, [...neueste].reverse());
    // Die Namen der Schreibenden gleich mit: ohne sie steht in jeder
    // fremden Zeile eine gekuerzte ID.
    await this.#leuteLaden(neueste.map((m) => m.author_id));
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

  // ── Freundschaften ─────────────────────────────────────────────────────

  /**
   * Fragt einen **exakten** Benutzernamen als Freund an.
   *
   * Es gibt keine Suche, die hierher fuehrt, und das ist der Grund, warum
   * diese Methode einen Namen nimmt: eine Namenssuche machte jeden Nutzer
   * auffindbar. Wer den Namen nicht genau kennt, soll niemanden finden --
   * und ein unbekannter Name antwortet genauso wie ein Block.
   */
  async freundAnfragen(username: string): Promise<void> {
    const beziehung = await this.rest.requestRelationship(username);
    this.speicher.getState().beziehungDazu(beziehung);
    await this.#leuteLaden([beziehung.other_id]);
  }

  /** Nimmt eine Anfrage an. */
  async freundAnnehmen(userId: Snowflake): Promise<void> {
    const beziehung = await this.rest.acceptRelationship(userId);
    this.speicher.getState().beziehungDazu(beziehung);
  }

  /**
   * Loescht eine Beziehung: ablehnen, zurueckziehen, entfreunden.
   *
   * Ein Weg fuer drei Woerter, weil es ein Vorgang ist -- danach gibt es
   * die Beziehung nicht mehr. Welches Wort die Oberflaeche daraufschreibt,
   * entscheidet sie am Zustand.
   */
  async beziehungLoeschen(userId: Snowflake): Promise<void> {
    await this.rest.removeRelationship(userId);
    this.speicher.getState().beziehungWeg(userId);
  }

  /** Blockiert einen Nutzer. Beendet dabei alles, was zwischen beiden war. */
  async blockieren(userId: Snowflake): Promise<void> {
    const beziehung = await this.rest.blockUser(userId);
    this.speicher.getState().beziehungDazu(beziehung);
  }

  /** Hebt einen eigenen Block auf. Eine alte Freundschaft kommt nicht zurueck. */
  async entblocken(userId: Snowflake): Promise<void> {
    await this.rest.unblockUser(userId);
    this.speicher.getState().beziehungWeg(userId);
  }

  // ── Direktnachrichten ──────────────────────────────────────────────────

  /**
   * Oeffnet das Gespraech mit einem anderen und zeigt es an.
   *
   * Der Aufruf ist auf dem Server idempotent, also wird hier **nicht**
   * vorher in der eigenen Liste nachgesehen: ein Client, der das tut, legt
   * beim ersten Mal nach einem Neustart doch einen zweiten Kanal an, wenn
   * seine Liste noch nicht da ist. Der Server weiss es besser.
   */
  async direktOeffnen(userId: Snowflake): Promise<void> {
    const kanal = await this.rest.openDm(userId);
    this.speicher.getState().dmKanalDazu(kanal);
    await this.#leuteLaden(kanal.recipient_ids);
    await this.kanalOeffnen(null, kanal.id);
  }

  /**
   * Legt eine Gruppe an und oeffnet sie.
   *
   * `andere` sind die anderen Teilnehmer. Mit genau einem entsteht keine
   * Gruppe, sondern das 1:1-Gespraech -- das entscheidet der Server, und
   * dieser Client rechnet es nicht nach.
   */
  async gruppeAnlegen(andere: readonly Snowflake[], name = ""): Promise<void> {
    const kanal = await this.rest.createGroupDm(andere, { name });
    this.speicher.getState().dmKanalDazu(kanal);
    await this.#leuteLaden(kanal.recipient_ids);
    await this.kanalOeffnen(null, kanal.id);
  }

  /** Nimmt einen eigenen Freund in eine Gruppe auf. */
  async gruppeErweitern(channelId: Snowflake, userId: Snowflake): Promise<void> {
    const kanal = await this.rest.addDmRecipient(channelId, userId);
    this.speicher.getState().dmKanalDazu(kanal);
    await this.#leuteLaden(kanal.recipient_ids);
  }

  /**
   * Verlaesst einen Kanal ohne Server.
   *
   * Danach ist nichts offen, wenn es dieser Kanal war: ihn offen zu lassen
   * hiesse, einen Verlauf zu zeigen, in den man nicht mehr schreiben kann,
   * und das erste `send_message` darin antwortete mit 404.
   */
  async direktVerlassen(channelId: Snowflake): Promise<void> {
    await this.rest.leaveDmChannel(channelId);
    const z = this.speicher.getState();
    z.dmKanalWeg(channelId);
    if (z.offen.kanal === channelId) z.oeffnen(z.offen.gilde, null);
  }

  // ── Pins und Stummschalten ─────────────────────────────────────────────

  /** Holt die Pinnwand eines Kanals. */
  async pinsLaden(channelId: Snowflake): Promise<void> {
    const gepinnt = await this.rest.pins(channelId);
    this.speicher.getState().setPins(channelId, gepinnt);
    await this.#leuteLaden(gepinnt.map((m) => m.author_id));
  }

  /**
   * Pinnt eine Nachricht an oder loest den Pin.
   *
   * Ein Weg fuer beide Richtungen, weil der Zustand einer ist. Die Antwort
   * wird eingetragen, obwohl das Ereignis gleich dasselbe bringt -- bei
   * getrenntem Gateway saehe man vom eigenen Klick sonst nichts.
   */
  async pinSetzen(channelId: Snowflake, messageId: Snowflake, pinned: boolean): Promise<void> {
    if (pinned) {
      const nachricht = await this.rest.pinMessage(channelId, messageId);
      const z = this.speicher.getState();
      z.nachrichtDazu(nachricht);
      z.pinSetzen(channelId, messageId, true);
      return;
    }
    await this.rest.unpinMessage(channelId, messageId);
    this.speicher.getState().pinSetzen(channelId, messageId, false);
  }

  /**
   * Schaltet einen Kanal fuer mich stumm oder wieder laut.
   *
   * **Was das heute bewirkt:** der Client stellt den Kanal leiser dar. Der
   * Server speichert die Zeile und sonst nichts -- es gibt keine
   * Push-Nachrichten und keine Ungelesen-Zaehler, die er unterdruecken
   * koennte. Die Einstellung ist damit echt, ihre Wirkung ist klein, und
   * beides gehoert hier hingeschrieben.
   */
  async stummSetzen(channelId: Snowflake, muted: boolean): Promise<void> {
    const einstellungen = await this.rest.setChannelMuted(channelId, muted);
    this.speicher.getState().stummSetzen(channelId, einstellungen.muted);
  }

  /**
   * Holt Nutzer nach, deren Namen noch fehlen.
   *
   * Nur die unbekannten, und je ID genau einmal: die Liste kommt aus einem
   * Verlauf, in dem derselbe Autor hundertmal vorkommt. Ein Fehlschlag ist
   * keiner, der den Aufrufer angeht -- ein geloeschter Nutzer antwortet mit
   * 404, und dann bleibt die gekuerzte ID stehen.
   */
  async #leuteLaden(ids: readonly Snowflake[]): Promise<void> {
    const bekannt = this.speicher.getState().leute;
    const offen = [...new Set(ids)].filter((id) => bekannt[id] === undefined);
    if (offen.length === 0) return;
    const geholt = await Promise.all(
      offen.map(async (id) => {
        try {
          return await this.rest.user(id);
        } catch {
          return null;
        }
      }),
    );
    const da = geholt.filter((n): n is NonNullable<typeof n> => n !== null);
    if (da.length > 0) this.speicher.getState().leuteDazu(da);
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

    // Beziehungen, Gespraeche und die stummen Kanaele: drei Wege, die
    // nichts voneinander wissen, also nebeneinander. Faellt einer aus,
    // faellt die ganze Anmeldung aus -- das ist gewollt: eine Oberflaeche,
    // die Freunde zeigt, aber keine Gespraeche, oder Gespraeche ohne die
    // Namen dazu, waere schwerer zu verstehen als ein Fehlschlag.
    const [beziehungen, direkt, stumm] = await Promise.all([
      this.rest.relationships(),
      this.rest.dmChannels(),
      this.rest.mutedChannels(),
    ]);
    z.setBeziehungen(beziehungen);
    z.setDmKanaele(direkt);
    z.setStumm(stumm);
    // Die Namen zu allem, was danach in einer Liste steht: Freunde,
    // Anfragen, Blocks und die Teilnehmer jedes Gespraechs.
    await this.#leuteLaden([
      ...beziehungen.map((b) => b.other_id),
      ...direkt.flatMap((k) => k.recipient_ids),
    ]);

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
      case "dmChannelCreate":
      case "dmChannelUpdate": {
        // Beide Ereignisse tragen den ganzen Kanal, und beide landen in
        // derselben Ablage: `dmKanalDazu` legt an oder ersetzt. Ein
        // getrennter Weg je Ereignis waere zweimal dieselbe Umrechnung --
        // und ein `DM_CHANNEL_UPDATE` auf einen Kanal, den dieser Client
        // noch nicht hat (ein neuer Teilnehmer bekommt genau das), muesste
        // dort trotzdem anlegen.
        const kanal = kanalAusDraht(ereignis.event.value);
        z.dmKanalDazu(kanal);
        void this.#leuteLaden(kanal.recipient_ids);
        return;
      }
      case "relationshipUpdate": {
        const b = ereignis.event.value;
        const andere = alsSnowflake(b.otherId);
        z.beziehungDazu({
          user_id: alsSnowflake(b.userId),
          other_id: andere,
          state: beziehungszustand(b.state),
          created_at_ms: Number(b.createdAtMs),
        });
        void this.#leuteLaden([andere]);
        return;
      }
      case "relationshipDelete":
        z.beziehungWeg(alsSnowflake(ereignis.event.value.otherId));
        return;
      case "messagePinUpdate": {
        const p = ereignis.event.value;
        z.pinSetzen(alsSnowflake(p.channelId), alsSnowflake(p.messageId), p.pinned);
        return;
      }
      case "channelSettingsUpdate": {
        // Kommt auch von diesem Client selbst zurueck, und das ist der
        // Zweck: dieselbe Einstellung gilt in jedem Fenster derselben
        // Anmeldung, nicht nur in dem, in dem geklickt wurde.
        const e = ereignis.event.value;
        z.stummSetzen(alsSnowflake(e.channelId), e.muted);
        return;
      }
      case "channelCreate":
        z.kanalDazu(kanalAusDraht(ereignis.event.value));
        return;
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
    mentions: m.mentions.map(alsSnowflake),
    // `flags` ist ein Bitfeld, und `pinned` ist sein erstes Bit. Hier wird
    // daraus das Feld, das die Oberflaeche wirklich abfragt -- ein Bitfeld
    // im Zustand waere die Einladung, es an jeder Abfragestelle neu zu
    // zerlegen, und ein `& 1`, das irgendwo `& 2` heissen muesste.
    pinned: (m.flags & FLAG_ANGEPINNT) !== 0,
  };
}

/**
 * `MESSAGE_FLAG_PINNED` aus `rookery.v1.MessageFlag`.
 *
 * Ausgeschrieben und nicht aus dem erzeugten Enum gelesen, aus demselben
 * Grund wie bei `kanalart`: die Zahl steht im Protokoll fest, und ein
 * `import` des Enums zoege das ganze erzeugte Modul in jeden Client, der
 * nur dieses eine Bit braucht.
 */
const FLAG_ANGEPINNT = 1;

/**
 * Ein Kanal aus der Drahtform.
 *
 * Eine Stelle fuer `channelCreate`, `dmChannelCreate` und
 * `dmChannelUpdate`: alle drei tragen dieselbe Nachricht, und die
 * Umrechnung der 0 in ein fehlendes Feld darf es genau einmal geben.
 *
 * 0 heisst auf dem Draht „kein Server" -- eine Snowflake ist nie 0, weil
 * sie immer einen Zeitanteil traegt. Eine zweite Stelle waere der Weg, auf
 * dem die 0 als Server-ID weiterlaeuft.
 */
function kanalAusDraht(k: DrahtKanal): Channel {
  const id = alsSnowflake(k.id);
  return {
    id,
    ...(k.guildId === 0n ? {} : { guild_id: alsSnowflake(k.guildId) }),
    kind: kanalart(k.kind),
    name: k.name,
    position: k.position,
    recipient_ids: k.recipientIds.map(alsSnowflake),
    created_at_ms: entstanden(id),
  };
}

/**
 * Der Beziehungszustand aus der Drahtkodierung.
 *
 * Ausgeschrieben wie `kanalart`, und mit demselben Vorbehalt -- nur ohne
 * Rueckfall auf einen Standardwert: es gibt keinen Zustand, der "irgendwas
 * davon" heisst. Ein unbekannter Wert kann nur aus einem neueren Server
 * kommen, und ihn als `blocked` oder `friend` zu raten waere eine Zeile in
 * der Freundesliste, die etwas Falsches behauptet. `unspecified` darf nicht
 * vorkommen; kommt es doch, ist es eine ausstehende Anfrage von der
 * anderen Seite, also der Fall, in dem der Nutzer selbst entscheidet.
 */
function beziehungszustand(state: number): RelationshipState {
  switch (state) {
    case 1:
      return "pending_outgoing";
    case 3:
      return "friend";
    case 4:
      return "blocked";
    default:
      return "pending_incoming";
  }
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
