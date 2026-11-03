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
import { alsText } from "./rechte";
import {
  ersterKanal,
  Rest,
  type Channel,
  type CreateGuild,
  type Message,
  type Overwrite,
  type PatchRole,
  type PutOverwrite,
  type Role,
  type RolePosition,
  type Snowflake,
} from "./rest";
import { erzeugeSpeicher, type Speicher } from "./speicher";
import {
  OverwriteKind,
  type Dispatch,
  type Message as DrahtNachricht,
  type PermissionOverwrite as DrahtUeberschreibung,
  type Role as DrahtRolle,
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
    // Beides zusammen, weil beides zum Oeffnen gehoert: die Nachrichten und
    // die eigenen Rechte **in diesem Kanal**. Die auf Serverebene liegen
    // schon vor, aber ihnen fehlen die Ueberschreibungen -- und genau die
    // entscheiden, ob das Eingabefeld bedienbar ist.
    const [neueste, rechte] = await Promise.all([
      this.rest.messages(channelId, { limit: 50 }),
      this.rest.myChannelPermissions(channelId),
    ]);
    const nachher = this.speicher.getState();
    nachher.setNachrichten(channelId, [...neueste].reverse());
    nachher.setKanalRechte(channelId, rechte.permissions);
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
    // es aber nicht mit, und ohne Kanal ist ein Server nicht benutzbar.
    // Die Rollen und die eigenen Rechte ebenso: der Inhaber darf alles,
    // aber das weiss die Oberflaeche erst, wenn der Server es gesagt hat.
    const kanaele = await this.#serverBestand(gilde.id);
    // Der erste *betretbare* Kanal: seit den Vorlagen steht an Position 0
    // meist eine Kategorie, und die oeffnet nichts.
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

  // --- Rollen und Rechte ---------------------------------------------------
  //
  // Geschrieben wird ueber REST, nie ueber das Gateway. Jede dieser
  // Methoden traegt ausserdem die Antwort gleich in den Speicher ein,
  // obwohl dasselbe als `DISPATCH` wiederkommt: ist das Gateway gerade
  // getrennt, saehe die Oberflaeche ihre eigene Aenderung sonst nicht.

  /**
   * Laedt, was die Rollenverwaltung braucht.
   *
   * Die Mitgliederliste kommt nur hier und nicht im Grundbestand: sie ist
   * bei grossen Servern lang, und die Hauptansicht braucht sie nicht --
   * sie zeigt ohne Endpunkt fuer fremde Anzeigenamen ohnehin nur IDs.
   */
  async rollenLaden(guildId: Snowflake): Promise<void> {
    const [rollen, leute, meine] = await Promise.all([
      this.rest.roles(guildId),
      this.rest.members(guildId),
      this.rest.myPermissions(guildId),
    ]);
    const z = this.speicher.getState();
    z.setRollen(guildId, rollen);
    z.setMitglieder(guildId, leute);
    z.setRechte(guildId, meine.permissions);
  }

  /** Legt eine Rolle an. Rechte und Farbe setzt man danach. */
  async rolleAnlegen(guildId: Snowflake, name: string): Promise<Role> {
    const rolle = await this.rest.createRole(guildId, { name });
    this.speicher.getState().rolleDazu(rolle);
    return rolle;
  }

  async rolleAendern(
    guildId: Snowflake,
    roleId: Snowflake,
    patch: PatchRole,
  ): Promise<Role> {
    const rolle = await this.rest.patchRole(guildId, roleId, patch);
    this.speicher.getState().rolleDazu(rolle);
    if (this.#betrifftMich(guildId, roleId)) await this.#rechteNeu(guildId);
    return rolle;
  }

  async rolleLoeschen(guildId: Snowflake, roleId: Snowflake): Promise<void> {
    const betrifftMich = this.#betrifftMich(guildId, roleId);
    await this.rest.deleteRole(guildId, roleId);
    const z = this.speicher.getState();
    z.rolleWeg(guildId, roleId);
    if (z.sichtRolle?.rolle === roleId) z.setSichtRolle(null);
    if (betrifftMich) await this.#rechteNeu(guildId);
  }

  /**
   * Schiebt eine Rolle um einen Platz.
   *
   * Getauscht wird mit dem Nachbarn, und beide Positionen gehen in einem
   * Zug hinaus: einzeln verschoben gaebe es einen Zwischenzustand, in dem
   * zwei Rollen dieselbe Position haben -- und genau die Position
   * entscheidet, wer wen anfassen darf.
   */
  async rolleVerschieben(
    guildId: Snowflake,
    roleId: Snowflake,
    richtung: "hoch" | "runter",
  ): Promise<void> {
    const liste = this.speicher.getState().rollen[guildId] ?? [];
    const stelle = liste.findIndex((r) => r.id === roleId);
    const selbst = liste[stelle];
    if (selbst === undefined) return;
    // @everyone sitzt definitionsgemaess auf 0 -- weder sie selbst wird
    // verschoben noch etwas unter sie.
    if (selbst.id === guildId) return;
    const nachbar = liste[richtung === "hoch" ? stelle + 1 : stelle - 1];
    if (nachbar === undefined || nachbar.id === guildId) return;

    let positionen: RolePosition[] = [
      { id: selbst.id, position: nachbar.position },
      { id: nachbar.id, position: selbst.position },
    ];
    if (nachbar.position === selbst.position) {
      // Gleichstand: ein Tausch bewegt nichts. Dann wird nur die eigene
      // Rolle um eins versetzt; das loest den Gleichstand in die
      // gewuenschte Richtung auf. Unter 1 geht es nicht, 0 ist @everyone.
      const ziel = Math.max(1, selbst.position + (richtung === "hoch" ? 1 : -1));
      positionen = [{ id: selbst.id, position: ziel }];
    }
    const aktuell = await this.rest.reorderRoles(guildId, positionen);
    this.speicher.getState().setRollen(guildId, aktuell);
    if (this.#betrifftMich(guildId, roleId)) await this.#rechteNeu(guildId);
  }

  async rolleZuweisen(
    guildId: Snowflake,
    userId: Snowflake,
    roleId: Snowflake,
  ): Promise<void> {
    const mitglied = await this.rest.addMemberRole(guildId, userId, roleId);
    this.speicher.getState().setMemberRollen(guildId, userId, mitglied.role_ids);
    if (userId === this.speicher.getState().nutzer?.id) {
      await this.#rechteNeu(guildId);
    }
  }

  async rolleWegnehmen(
    guildId: Snowflake,
    userId: Snowflake,
    roleId: Snowflake,
  ): Promise<void> {
    const mitglied = await this.rest.removeMemberRole(guildId, userId, roleId);
    this.speicher.getState().setMemberRollen(guildId, userId, mitglied.role_ids);
    if (userId === this.speicher.getState().nutzer?.id) {
      await this.#rechteNeu(guildId);
    }
  }

  /** Laedt die Ueberschreibungen eines Kanals. */
  async ueberschreibungenLaden(channelId: Snowflake): Promise<Overwrite[]> {
    const liste = await this.rest.channelOverwrites(channelId);
    this.speicher.getState().setUeberschreibungen(channelId, liste);
    return liste;
  }

  async ueberschreibungSetzen(
    channelId: Snowflake,
    targetId: Snowflake,
    body: PutOverwrite,
  ): Promise<void> {
    await this.rest.putOverwrite(channelId, targetId, body);
    // Die ganze Liste statt des einen Eintrags: der Speicher fuehrt
    // Ueberschreibungen je Kanal vollstaendig oder gar nicht, und eine
    // halb gepflegte Liste waere schlimmer als eine zweite Abfrage.
    await this.ueberschreibungenLaden(channelId);
  }

  async ueberschreibungLoeschen(
    channelId: Snowflake,
    targetId: Snowflake,
    kind: "role" | "member",
  ): Promise<void> {
    await this.rest.deleteOverwrite(channelId, targetId, kind);
    await this.ueberschreibungenLaden(channelId);
  }

  /**
   * Holt „Als Rolle anzeigen" und merkt die Vorschau.
   *
   * Gerechnet wird auf dem Server, damit die Vorschau die Wahrheit zeigt
   * und nicht die Meinung des Clients. Die eigenen Rechte in `rechte`
   * bleiben unberuehrt: eine Vorschau, die einen Schreibpfad
   * beeinflusst, waere eine Erlaubnis und keine Vorschau.
   */
  async rollensichtHolen(guildId: Snowflake, roleId: Snowflake): Promise<void> {
    const ansicht = await this.rest.roleView(guildId, roleId);
    this.speicher
      .getState()
      .setSichtRolle({ gilde: guildId, rolle: roleId, ansicht });
  }

  /** Beendet die Vorschau. Geaendert hat sie nie etwas. */
  rollensichtVerlassen(): void {
    this.speicher.getState().setSichtRolle(null);
  }

  /**
   * Ob eine Aenderung an dieser Rolle die eigenen Rechte beruehrt.
   *
   * Weiss der Client seine eigenen Rollen nicht, gilt die Aenderung als
   * betreffend: eine Abfrage zu viel ist billiger als Rechte, die nicht
   * stimmen.
   */
  #betrifftMich(guildId: Snowflake, roleId: Snowflake): boolean {
    // @everyone traegt jedes Mitglied, auch wenn sie in keiner
    // Zuweisungsliste steht.
    if (roleId === guildId) return true;
    const z = this.speicher.getState();
    const ich = z.nutzer;
    if (ich === null) return false;
    const mein = z.mitglieder[guildId]?.find((m) => m.user_id === ich.id);
    if (mein === undefined) return true;
    return mein.role_ids.includes(roleId);
  }

  /**
   * Holt die eigenen Rechte und die Kanalliste neu.
   *
   * Der Server rechnet keine Diffs je Nutzer: ein `ROLE_UPDATE` sagt, was
   * an der Rolle jetzt steht, nicht, was das fuer jedes einzelne Mitglied
   * bedeutet -- das waere auf grossen Servern ein Ereignissturm. Also
   * fragt der Client nach, statt zu raten; das ist die ehrlichere
   * Variante, und eine selbst gerechnete Antwort waere die, auf die sich
   * niemand verlassen darf.
   *
   * Die Kanaele kommen mit, weil der Server auf `VIEW_CHANNEL` filtert:
   * wer das Recht verliert, bekommt den Kanal nicht mehr geliefert, und
   * eine Liste, die ihn weiter zeigte, fuehrte in ein 404.
   */
  async #rechteNeu(guildId: Snowflake): Promise<void> {
    const [meine, kanaele] = await Promise.all([
      this.rest.myPermissions(guildId),
      this.rest.channels(guildId),
    ]);
    const z = this.speicher.getState();
    z.setRechte(guildId, meine.permissions);
    this.#kanaeleSetzen(guildId, kanaele);

    // Und die Rechte im offenen Kanal, denn die Serverebene kennt seine
    // Ueberschreibungen nicht. Nur fuer den offenen: fuer alle waere es eine
    // Anfrage je Kanal fuer eine Auskunft, die niemand liest, solange der
    // Kanal zu ist -- gefragt wird beim Oeffnen.
    const offen = z.offen;
    if (offen.gilde !== guildId || offen.kanal === null) return;
    // Steht der Kanal nach dem Filter nicht mehr in der Liste, ist er weg,
    // und eine Frage nach seinen Rechten liefe in ein 404.
    if (!kanaele.some((k) => k.id === offen.kanal)) return;
    const imKanal = await this.rest.myChannelPermissions(offen.kanal);
    this.speicher.getState().setKanalRechte(offen.kanal, imKanal.permissions);
  }

  /**
   * Eine Nachfrage, die aus einem Ereignis heraus laeuft.
   *
   * `#ereignis` ist synchron -- es darf die Pumpe des Gateways nicht
   * anhalten. Scheitert die Nachfrage, bleibt der alte Stand stehen und
   * das naechste `READY` holt den ganzen Bestand ohnehin neu. Ein
   * geworfener Fehler hier wuerde dagegen das naechste Ereignis
   * verschlucken.
   */
  #nachfragen(lauf: Promise<void>): void {
    void lauf.catch(() => {
      /* beim naechsten READY noch einmal */
    });
  }

  /** Kanaele, Rollen und eigene Rechte eines Servers in einem Zug. */
  async #serverBestand(guildId: Snowflake): Promise<Channel[]> {
    const [kanaele, rollen, meine] = await Promise.all([
      this.rest.channels(guildId),
      this.rest.roles(guildId),
      this.rest.myPermissions(guildId),
    ]);
    const z = this.speicher.getState();
    z.setKanaele(guildId, kanaele);
    z.setRollen(guildId, rollen);
    z.setRechte(guildId, meine.permissions);
    return kanaele;
  }

  /** Nur die Kanalliste -- das reicht, wenn sich Ueberschreibungen aendern. */
  async #kanaeleNeu(guildId: Snowflake): Promise<void> {
    this.#kanaeleSetzen(guildId, await this.rest.channels(guildId));
  }

  #kanaeleSetzen(guildId: Snowflake, kanaele: Channel[]): void {
    const z = this.speicher.getState();
    z.setKanaele(guildId, kanaele);
    const offen = z.offen;
    if (offen.gilde !== guildId || offen.kanal === null) return;
    if (kanaele.some((k) => k.id === offen.kanal)) return;
    // Der offene Kanal ist aus der Liste verschwunden -- entweder
    // geloescht oder nicht mehr sichtbar. Ihn offen zu lassen zeigte
    // einen Verlauf, den man nicht mehr lesen darf.
    const erster = ersterKanal(kanaele);
    if (erster === undefined) {
      z.oeffnen(guildId, null);
      return;
    }
    void this.kanalOeffnen(guildId, erster.id).catch(() => {
      this.speicher.getState().oeffnen(guildId, null);
    });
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
    //
    // Die Rollen und die eigenen Rechte kommen im selben Zug. Nicht aus
    // Vorsorge: ohne die Rechte weiss die Oberflaeche nicht, welche
    // Knoepfe sie zeigen darf, und ein Knopf, den der Server danach mit
    // 403 ablehnt, ist ein Versprechen ohne Deckung. Die Rollen braucht
    // sie schon fuer die Farben und Namen in den Rollen-Chips.
    const listen = await Promise.all(
      gilden.map(async (g) => {
        const [kanaele, rollen, meine] = await Promise.all([
          this.rest.channels(g.id),
          this.rest.roles(g.id),
          this.rest.myPermissions(g.id),
        ]);
        return [g.id, kanaele, rollen, meine] as const;
      }),
    );
    const z = this.speicher.getState();
    for (const [id, kanaele, rollen, meine] of listen) {
      z.setKanaele(id, kanaele);
      z.setRollen(id, rollen);
      z.setRechte(id, meine.permissions);
    }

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
    // Gelesen wird aus `listen` und nicht aus `z.kanaele`: `z` ist die
    // Momentaufnahme von vor den Settern, und der Speicher tauscht bei
    // jedem Setzen das Zustandsobjekt aus.
    const erster = ersterKanal(listen[0]?.[1] ?? []);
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
        // Kanaele, Rollen und die eigenen Rechte traegt das Ereignis
        // nicht; sie kommen per REST nach.
        void this.#serverBestand(id).catch(() => {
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
          guild_id: alsSnowflake(k.guildId),
          kind: k.kind === 2 ? "voice" : k.kind === 4 ? "category" : "text",
          name: k.name,
          position: k.position,
          created_at_ms: entstanden(id),
        });
        return;
      }
      case "roleCreate": {
        z.rolleDazu(rolleAusDraht(ereignis.event.value));
        // Eine frisch angelegte Rolle traegt noch niemand, also aendert
        // sie an den eigenen Rechten nichts. Nachzufragen waere eine
        // Abfrage ohne Anlass.
        return;
      }
      case "roleUpdate": {
        const rolle = rolleAusDraht(ereignis.event.value);
        z.rolleDazu(rolle);
        if (this.#betrifftMich(rolle.guild_id, rolle.id)) {
          this.#nachfragen(this.#rechteNeu(rolle.guild_id));
        }
        return;
      }
      case "roleDelete": {
        const gilde = alsSnowflake(ereignis.event.value.guildId);
        const rolle = alsSnowflake(ereignis.event.value.id);
        // Vor dem Entfernen fragen: danach steht die Rolle in keiner
        // Zuweisungsliste mehr, und die Antwort waere immer „nein".
        const betrifftMich = this.#betrifftMich(gilde, rolle);
        z.rolleWeg(gilde, rolle);
        const jetzt = this.speicher.getState();
        // Die Vorschau galt einer Rolle, die es nicht mehr gibt.
        if (jetzt.sichtRolle?.rolle === rolle) jetzt.setSichtRolle(null);
        if (betrifftMich) this.#nachfragen(this.#rechteNeu(gilde));
        return;
      }
      case "memberRolesUpdate": {
        const m = ereignis.event.value;
        const gilde = alsSnowflake(m.guildId);
        const wer = alsSnowflake(m.userId);
        // Die ganze Liste und kein „dazu/weg": ein Client, der ein
        // Ereignis verpasst, haette sonst einen Zustand, den kein
        // weiteres Ereignis heilt.
        z.setMemberRollen(gilde, wer, m.roleIds.map(alsSnowflake));
        if (wer === z.nutzer?.id) this.#nachfragen(this.#rechteNeu(gilde));
        return;
      }
      case "channelOverwritesUpdate": {
        const c = ereignis.event.value;
        z.setUeberschreibungen(
          alsSnowflake(c.channelId),
          c.overwrites.map(ueberschreibungAusDraht),
        );
        // Eine Kanal-Ueberschreibung aendert die Rechte auf Serverebene
        // nicht -- die stehen in `permissions/@me` und bleiben, wie sie
        // sind. Sie aendert aber, welche Kanaele der Server noch
        // liefert, weil er auf `VIEW_CHANNEL` filtert. Darum nur die
        // Kanaele.
        this.#nachfragen(this.#kanaeleNeu(alsSnowflake(c.guildId)));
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

/** Eine Rolle aus der Drahtform. `permissions` wird zur Zeichenkette. */
function rolleAusDraht(r: DrahtRolle): Role {
  const id = alsSnowflake(r.id);
  return {
    id,
    guild_id: alsSnowflake(r.guildId),
    name: r.name,
    color: r.color,
    position: r.position,
    permissions: alsText(r.permissions),
    created_at_ms: entstanden(id),
  };
}

/** Eine Ueberschreibung aus der Drahtform. */
function ueberschreibungAusDraht(o: DrahtUeberschreibung): Overwrite {
  return {
    channel_id: alsSnowflake(o.channelId),
    // Die Umrechnung steht ausgeschrieben da, obwohl der Draht und die
    // Datenbank dieselben Zahlen benutzen: der Zustand traegt die Namen
    // aus dem JSON der REST-API, und eine Stelle, die zwei Formen
    // ineinander ueberfuehrt, soll das sichtbar tun.
    //
    // `UNSPECIFIED` kommt nicht vor; kaeme es, waere „role" die Lesart,
    // die in der Rollenliste auffaellt -- ein weggelassener Eintrag
    // wuerde dagegen eine Liste verkuerzen, die vollstaendig sein soll.
    kind: o.kind === OverwriteKind.MEMBER ? "member" : "role",
    target_id: alsSnowflake(o.targetId),
    allow: alsText(o.allow),
    deny: alsText(o.deny),
  };
}

/** Aus der Drahtform in die Form des Zustands. */
function ausDraht(m: DrahtNachricht): Message {
  const id = alsSnowflake(m.id);
  return {
    id,
    channel_id: alsSnowflake(m.channelId),
    guild_id: alsSnowflake(m.guildId),
    author_id: alsSnowflake(m.authorId),
    content: m.content,
    created_at_ms: entstanden(id),
    ...(m.nonce.length > 0 ? { nonce: m.nonce } : {}),
  };
}
