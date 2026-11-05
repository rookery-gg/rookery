// Was Rest, Gateway und Speicher zusammenhaelt.
//
// Jeder Client braucht dieselben fuenf Ablaeufe -- anmelden, Bestand
// laden, Kanal oeffnen, senden, abmelden -- und in jedem waere es
// derselbe Code. Hier steht er einmal. Die Oberflaeche ruft Methoden und
// liest den Speicher; sie kennt weder Opcodes noch Endpunkte.
//
// Die Ablage ist eingehaengt und nicht festgelegt: im Web ist es
// `localStorage`, in Electron und React Native etwas anderes. Deshalb
// steht hier kein `window`.

import { Gateway, type GatewayStatus } from "./gateway";
import { alsSnowflake, entstanden } from "./ids";
import { alsText } from "./rechte";
import {
  ersterKanal,
  Rest,
  type Attachment,
  type Channel,
  type CreateGuild,
  type Member,
  type Message,
  type Overwrite,
  type ChannelPosition,
  type PatchRole,
  type PutOverwrite,
  type RelationshipState,
  type Role,
  type RolePosition,
  type Snowflake,
} from "./rest";
import { erzeugeSpeicher, type Speicher } from "./speicher";
import {
  OverwriteKind,
  type Attachment as DrahtAnhang,
  type Channel as DrahtKanal,
  type Dispatch,
  type GuildMember as DrahtMitglied,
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
    // Beides zusammen, weil beides zum Oeffnen gehoert: die Nachrichten und
    // die eigenen Rechte **in diesem Kanal**. Die auf Serverebene liegen
    // schon vor, aber ihnen fehlen die Ueberschreibungen -- und genau die
    // entscheiden, ob das Eingabefeld bedienbar ist. Bei einem Kanal ohne
    // Server gibt es keine Serverebene; der Server antwortet dort mit der
    // festen Menge, die ein Teilnehmer hat.
    const [neueste, rechte] = await Promise.all([
      this.rest.messages(channelId, { limit: 50 }),
      this.rest.myChannelPermissions(channelId),
    ]);
    const nachher = this.speicher.getState();
    nachher.setNachrichten(channelId, [...neueste].reverse());
    nachher.setKanalRechte(channelId, rechte.permissions);
    // Die Namen der Schreibenden gleich mit: ohne sie steht in jeder
    // fremden Zeile eine gekuerzte ID.
    await this.#leuteLaden(neueste.map((m) => m.author_id));
  }

  /**
   * Schickt eine Nachricht in den offenen Kanal, mit oder ohne Anhaenge.
   *
   * Die Antwort wird eingetragen, obwohl dasselbe gleich als `DISPATCH`
   * kommt. Das ist kein Versehen: ist das Gateway gerade getrennt,
   * waere die eigene Nachricht sonst nicht zu sehen. Entdoppelt wird
   * ueber die ID im Speicher.
   *
   * `dateien` ist hier ein optionaler Parameter, obwohl `Rest` zwei
   * getrennte Methoden hat. Der Unterschied dort ist die **Form der
   * Anfrage** -- JSON gegen `multipart` --, und die soll am Aufrufort
   * sichtbar sein. Hier ist der Unterschied keiner mehr: eine Oberflaeche
   * hat ein Eingabefeld, an dem Dateien haengen koennen oder nicht, und
   * zwei Methoden zu haben hiesse, jede Aufrufstelle um ein `if` zu
   * erweitern, das nur die Form der Anfrage betrifft. Die Weiche steht
   * darum hier und nur hier.
   */
  async senden(text: string, dateien: readonly File[] = []): Promise<void> {
    const kanal = this.speicher.getState().offen.kanal;
    if (kanal === null) throw new Error("kein Kanal offen");
    const nachricht =
      dateien.length > 0
        ? await this.rest.sendMessageWithFiles(kanal, text, dateien)
        : await this.rest.sendMessage(kanal, text);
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
    this.speicher.getState().kanalSetzen(kanal);
    await this.kanalOeffnen(guildId, kanal.id);
  }

  /** Legt eine Kategorie an. Sie gruppiert nur, man geht nicht hinein. */
  async kategorieAnlegen(guildId: Snowflake, name: string): Promise<void> {
    const kanal = await this.rest.createChannel(guildId, {
      name,
      kind: "category",
    });
    this.speicher.getState().kanalSetzen(kanal);
  }

  /**
   * Schiebt einen Kanal um einen Platz **innerhalb seiner Kategorie**.
   *
   * Getauscht wird mit dem Nachbarn in derselben Kategorie, und beide
   * Stellen gehen in einem Zug hinaus -- dieselbe Form wie
   * `rolleVerschieben` und aus demselben Grund: einzeln verschoben gaebe
   * es einen Zwischenzustand, in dem zwei Kanaele dieselbe Stelle
   * beanspruchen.
   *
   * „Innerhalb seiner Kategorie" ist die Entscheidung dieser Methode und
   * nicht die der Route: der Server nimmt jede Anordnung. Hier soll ein
   * Klick auf „höher" aber nicht einen Kanal aus seiner Kategorie
   * schieben, weil ueber ihm zufaellig die naechste Ueberschrift steht --
   * das waere eine Bewegung, die der Nutzer nicht verlangt hat. Eine
   * Kategorie tauscht mit der naechsten Kategorie, wieder aus demselben
   * Grund.
   *
   * Hinein und hinaus geht es ueber {@link Sitzung.kanalInKategorie}.
   */
  async kanalVerschieben(
    guildId: Snowflake,
    channelId: Snowflake,
    richtung: "hoch" | "runter",
  ): Promise<void> {
    const alle = this.speicher.getState().kanaele[guildId] ?? [];
    const selbst = alle.find((k) => k.id === channelId);
    if (selbst === undefined) return;

    // Die Geschwister sind die mit derselben Kategorie; bei einer
    // Kategorie sind es die anderen Kategorien. Ein Textkanal ohne
    // Kategorie und eine Kategorie haben beide `parent_id === undefined`
    // und sind trotzdem keine Nachbarn -- eine Ueberschrift tauscht mit
    // einer Ueberschrift.
    const istKategorie = selbst.kind === "category";
    const geschwister = alle.filter(
      (k) =>
        k.parent_id === selbst.parent_id &&
        (k.kind === "category") === istKategorie,
    );
    const stelle = geschwister.findIndex((k) => k.id === channelId);
    const nachbar = geschwister[richtung === "hoch" ? stelle - 1 : stelle + 1];
    if (nachbar === undefined) return;

    let positionen: ChannelPosition[] = [
      { id: selbst.id, position: nachbar.position, parent_id: selbst.parent_id },
      { id: nachbar.id, position: selbst.position, parent_id: nachbar.parent_id },
    ];
    if (nachbar.position === selbst.position) {
      // Gleichstand: ein Tausch bewegt nichts, und der Server lehnte
      // zwei gleiche Stellen in derselben Kategorie ohnehin ab. Dann wird
      // nur der eigene Kanal um eins versetzt; das loest den Gleichstand
      // in die gewuenschte Richtung auf. Gleichstaende gibt es wirklich:
      // ein neu angelegter Kanal kommt auf Stelle 0.
      //
      // Dabei wird **nicht** bei 0 abgefangen, anders als bei den Rollen:
      // dort ist 0 die Stelle von `@everyone`, hier ist 0 eine Stelle wie
      // jede andere. Eine negative sortiert einfach davor, und sie
      // abzufangen hiesse, dass ein Klick auf „höher" ganz oben nichts
      // tut, obwohl darueber noch ein Kanal steht.
      positionen = [
        {
          id: selbst.id,
          position: selbst.position + (richtung === "hoch" ? -1 : 1),
          parent_id: selbst.parent_id,
        },
      ];
    }
    const aktuell = await this.rest.reorderChannels(guildId, positionen);
    this.#kanaeleSetzen(guildId, aktuell);
  }

  /**
   * Zieht einen Kanal in eine Kategorie oder aus allen heraus.
   *
   * Dieselbe Route wie das Verschieben, und das ist der Punkt: in eine
   * Kategorie ziehen aendert die Stellen seiner neuen Nachbarn mit. Er
   * landet **hinter** dem letzten dort -- „an den Anfang" waere eine
   * zweite Entscheidung, die niemand getroffen hat, und sie liesse sich
   * mit „höher" nachholen.
   */
  async kanalInKategorie(
    guildId: Snowflake,
    channelId: Snowflake,
    parentId: Snowflake | undefined,
  ): Promise<void> {
    const alle = this.speicher.getState().kanaele[guildId] ?? [];
    const selbst = alle.find((k) => k.id === channelId);
    // Eine Kategorie steht nicht in einer Kategorie -- der Server lehnt es
    // ab, und ein Aufruf, der dort ins 400 laeuft, ist ein Fehler im
    // Aufrufer und keine Eingabe des Nutzers.
    if (selbst === undefined || selbst.kind === "category") return;
    if (selbst.parent_id === parentId) return;

    const dort = alle.filter((k) => k.parent_id === parentId && k.kind !== "category");
    const hinten = dort.reduce((max, k) => Math.max(max, k.position), -1);
    const aktuell = await this.rest.reorderChannels(guildId, [
      { id: channelId, position: hinten + 1, parent_id: parentId },
    ]);
    this.#kanaeleSetzen(guildId, aktuell);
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
   * Laedt die Mitgliederliste eines Servers **samt den Namen dazu**.
   *
   * Eigener Weg neben [`Sitzung.rollenLaden`], obwohl der die Liste auch
   * holt und inzwischen auch die Namen: `rollenLaden` holt zusaetzlich
   * Rollen und die eigenen Rechte, die beim Oeffnen eines Servers schon
   * dastehen -- drei Abfragen fuer eine Spalte, die eine braucht.
   *
   * Die Namen gehoeren **hierher** und nicht in die Oberflaeche: ohne sie
   * steht in jeder Zeile eine gekuerzte ID, und wer sie dort nachlaedt,
   * baut die zweite Stelle, die `leute` fuellt. Scheitert eine einzelne
   * Abfrage, bleibt genau diese Zeile bei ihrer gekuerzten ID -- erfunden
   * wird kein Name.
   */
  async mitgliederLaden(guildId: Snowflake): Promise<void> {
    const leute = await this.rest.members(guildId);
    this.speicher.getState().setMitglieder(guildId, leute);
    await this.#leuteLaden(leute.map((m) => m.user_id));
  }

  /**
   * Holt Namen zu IDen nach, die eine Liste zeigen will.
   *
   * Die oeffentliche Tuer zu `#leuteLaden`, und sie ist noetig, weil es
   * Listen gibt, die **keine** Mitgliedschaften sind: in der Sperrliste
   * steht, wer gerade nicht im Server ist, und neben jeder Einladung der,
   * der sie angelegt hat. Fuer beide holt sonst niemand einen Namen, und
   * die Alternative waere eine Oberflaeche, die `rest.user` selbst ruft --
   * die zweite Stelle, die `leute` fuellt, mit eigener Entdoppelung.
   */
  async namenLaden(ids: readonly Snowflake[]): Promise<void> {
    await this.#leuteLaden(ids);
  }

  /**
   * Laedt, was die Rollenverwaltung braucht.
   *
   * Die Mitgliederliste kommt nur hier und in
   * [`Sitzung.mitgliederLaden`] und nicht im Grundbestand: sie ist bei
   * grossen Servern lang, und wer keine Liste von Leuten aufschlaegt,
   * braucht sie nicht.
   *
   * Die Namen kommen mit, aus demselben Grund wie dort: die
   * Rollenverwaltung zeigt Menschen, und eine gekuerzte ID neben einer
   * Rollenzuweisung war nie eine Entscheidung, sondern die Folge einer
   * Behauptung, es gaebe keinen Endpunkt dafuer. Es gibt ihn
   * (`GET /users/{id}`, hinter `#leuteLaden`). Der Lauf steht **nach**
   * den drei Abfragen oben und nicht in `Promise.all`: scheitert er,
   * stehen Rollen und Rechte trotzdem da, und die Liste bleibt bei ihren
   * gekuerzten IDen.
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
    await this.#leuteLaden(leute.map((m) => m.user_id));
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
          // Die Regeln kommen **als Leerstring** mit, wenn es keine gibt,
          // und werden nicht wie Logo und Banner weggelassen: ein leerer
          // Text ist bei ihnen eine gueltige Form und heisst genau "keine
          // Regeln". Die Begruendung steht an `Guild.rules`.
          rules: g.rules,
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
        const id = alsSnowflake(g.id);
        const neuerInhaber = alsSnowflake(g.ownerId);
        // Vor dem Eintragen lesen -- danach steht der neue Wert da, und
        // der Vergleich darunter fiele immer gleich aus.
        const alterInhaber = z.gilden[id]?.owner_id;
        z.gildeAendern(id, {
          name: g.name,
          description: g.description,
          icon: ohneLeerstring(g.icon),
          banner: ohneLeerstring(g.banner),
          // `owner_id` und `rules` reisen in diesem Ereignis und haben
          // kein eigenes im Dispatch-Oneof; die Begruendung steht am
          // Schema. Gerechnet wird daraus nichts: ob ich der Inhaber bin,
          // liest die Oberflaeche an `gilde.owner_id`, und was ich darf,
          // steht in `rechte[guildId]` -- vom Server gerechnet.
          owner_id: neuerInhaber,
          rules: g.rules,
        });
        // Eine Eigentumsuebergabe aendert die wirksamen Rechte **beider**
        // Seiten: der Inhaber darf alles, und wer es nicht mehr ist, darf
        // nur noch, was seine Rollen sagen. Ein Ereignis je Mitgliedschaft
        // gibt es dafuer nicht, denn die Uebergabe steht an der Gilde --
        // also fragt der Client nach.
        //
        // Nur wenn sie ihn betrifft, und nur bei einer wirklichen
        // Uebergabe: eine Umbenennung aendert an Rechten nichts, und eine
        // Abfrage je `guildUpdate` waere zwei REST-Wege fuer jedes
        // hochgeladene Logo.
        if (
          alterInhaber !== undefined &&
          alterInhaber !== neuerInhaber &&
          (alterInhaber === z.nutzer?.id || neuerInhaber === z.nutzer?.id)
        ) {
          this.#nachfragen(this.#rechteNeu(id));
        }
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
      case "memberAdd":
      case "memberUpdate": {
        const m = ereignis.event.value;
        const gilde = alsSnowflake(m.guildId);
        const wer = alsSnowflake(m.userId);
        // Ein Weg fuer beide Ereignisse, weil beide dieselbe Zeile tragen
        // und `mitgliedDazu` anlegt oder ersetzt. Dass sie sich darunter
        // unterscheiden, sind zwei Zeilen und nicht zwei Zweige.
        //
        // Das Ereignis traegt die Mitgliedschaft, aber **keine Rollen**:
        // die haben ihr eigenes `memberRolesUpdate` (Feld 33), weil sie
        // eine vollstaendige Liste tragen und nicht eine Mitgliedschaft.
        // Darum bleiben die Rollen stehen, die dieser Client schon hat --
        // sie aus dem Ereignis zu nehmen hiesse, sie auf die leere Liste
        // zu setzen, und ein Timeout nahm dem Getroffenen dann in der
        // Anzeige auch noch seine Rollen. Bei einem **neuen** Mitglied ist
        // die leere Liste richtig: wer gerade beitritt, hat nur
        // `@everyone`, und die steht in dieser Liste nie.
        const rollen =
          z.mitglieder[gilde]?.find((e) => e.user_id === wer)?.role_ids ?? [];
        z.mitgliedDazu(gilde, mitgliedAusDraht(m, rollen));
        if (ereignis.event.case === "memberAdd") {
          // Damit die Mitgliederliste einen Namen zeigt und keine
          // gekuerzte ID. Scheitert es, bleibt die gekuerzte ID stehen --
          // `#leuteLaden` erfindet keinen Namen, und ein erfundener waere
          // schlimmer als eine sichtbar unfertige Zeile.
          void this.#leuteLaden([wer]);
          return;
        }
        // Betrifft mich ein `memberUpdate`, muessen die eigenen Rechte
        // neu geholt werden. Heute ist dieses Ereignis genau der Timeout,
        // und ein Timeout entzieht das Schreiben -- ohne diesen Nachzug
        // zeigte der Client weiter einen Schreibkasten, den der Server
        // mit 403 ablehnt. Gerechnet wird dabei nichts: der Zeitstempel in
        // `timeout_until_ms` sagt, bis wann, und was daraus an Rechten
        // folgt, sagt `permissions/@me`.
        if (wer === z.nutzer?.id) this.#nachfragen(this.#rechteNeu(gilde));
        return;
      }
      case "memberRemove": {
        const e = ereignis.event.value;
        const gilde = alsSnowflake(e.guildId);
        const wer = alsSnowflake(e.userId);
        if (wer === z.nutzer?.id) {
          // Bin ich es selbst -- verlassen, gekickt oder gesperrt --, dann
          // geht der ganze Server weg, nicht nur meine Zeile in seiner
          // Mitgliederliste. Dass das Ereignis nicht sagt, welches der
          // drei es war, ist Absicht: der Empfaenger tut in allen drei
          // Faellen dasselbe, und beim Ban waere der Name selbst eine
          // Auskunft an alle Mitglieder.
          //
          // Den Wechsel auf die Direktnachrichten macht `gildeWeg` mit --
          // es setzt `offen` zurueck, wenn dieser Server offen war, und
          // `gilde === null` heisst in diesem Zustand genau das. Hier
          // steht es darum nicht noch ein zweites Mal; beide Aufrufstellen
          // brauchen es gleich.
          z.gildeWeg(gilde);
          return;
        }
        z.mitgliedWeg(gilde, wer);
        // Sein Name bleibt in `leute` stehen. Er liesse sich hier nicht
        // sicher wegraeumen: derselbe Nutzer kann in einem anderen Server
        // sein, in dem ich auch bin, oder mein Freund sein, oder Autor
        // einer Nachricht, die noch im Verlauf steht -- und wer das
        // zaehlen will, braucht einen Zaehler je Nutzer. Also bleibt er,
        // und das ist die benannte Luecke: der Vorrat waechst um Namen,
        // die niemand mehr braucht.
        return;
      }
      case "guildDelete":
        // Dass dieser Fall bis zur Serververwaltung **gar nicht**
        // behandelt war, ist eine vorhandene Luecke und kein Teil dieses
        // Schritts: ein geloeschter Server blieb in der Leiste stehen, bis
        // jemand neu lud, und ein Klick darauf lief in ein 404. Er wird
        // hier mit demselben Setter geschlossen, den `memberRemove` fuer
        // mich selbst braucht -- zwei Wege fuer "dieser Server ist fuer
        // mich weg" waeren zwei Listen von Ablagen, und eine davon
        // verliert irgendwann einen Eintrag.
        z.gildeWeg(alsSnowflake(ereignis.event.value.id));
        return;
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
        z.kanalSetzen(kanalAusDraht(ereignis.event.value));
        return;
      case "channelUpdate": {
        // Dass dieser Fall bis zum Umsortieren **gar nicht** behandelt war,
        // ist eine vorhandene Luecke und wird hier geschlossen, weil ohne
        // sie eine Umsortierung in jedem anderen Fenster unsichtbar bliebe
        // -- auch im eigenen zweiten.
        //
        // `ChannelUpdate` traegt nicht `recipient_ids`: es gibt sie bei
        // einem Server-Kanal nicht, und nur ein Server-Kanal kommt hier an
        // (ein Kanal ohne Server hat sein eigenes `dmChannelUpdate`). Die
        // vorhandene Liste bleibt darum nicht stehen, sondern ist leer --
        // genau wie der Server sie liefert.
        const c = ereignis.event.value;
        const id = alsSnowflake(c.id);
        z.kanalSetzen({
          id,
          // Wie in `kanalAusDraht`: 0 heisst auf dem Draht „nichts". Hier
          // trifft es beide IDs -- `guild_id` 0 kann es in diesem Ereignis
          // nicht geben, `parent_id` 0 heisst „in keiner Kategorie".
          ...(c.guildId === 0n ? {} : { guild_id: alsSnowflake(c.guildId) }),
          ...(c.parentId === 0n ? {} : { parent_id: alsSnowflake(c.parentId) }),
          kind: kanalart(c.kind),
          name: c.name,
          position: c.position,
          recipient_ids: [],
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

/**
 * Eine Mitgliedschaft aus der Drahtform.
 *
 * Die Rollen kommen **nicht** von dort, sondern vom Aufrufer: das Ereignis
 * traegt sie nicht, und die Begruendung dafuer steht am Aufrufort.
 *
 * `timeoutUntilMs === 0n` heisst auf dem Draht "kein Timeout" -- eine 0 ist
 * dort eindeutig, weil ein Timeout in der Vergangenheit nie gesetzt wird.
 * Im Zustand fehlt das Feld dann, statt als `0` dazustehen: eine 0 in
 * `timeout_until_ms` saehe wie ein Zeitstempel aus (1970), und jede
 * Lesestelle muesste sie erst wieder zu "keiner" zurueckrechnen. Dieselbe
 * Umrechnung wie bei `guild_id === 0n` in `kanalAusDraht`, nur mit einem
 * Zeitpunkt statt einer ID -- und sie steht hier und nirgends sonst.
 */
function mitgliedAusDraht(m: DrahtMitglied, rollen: readonly Snowflake[]): Member {
  return {
    guild_id: alsSnowflake(m.guildId),
    user_id: alsSnowflake(m.userId),
    joined_at_ms: Number(m.joinedAtMs),
    role_ids: [...rollen],
    ...(m.timeoutUntilMs === 0n
      ? {}
      : { timeout_until_ms: Number(m.timeoutUntilMs) }),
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
    attachments: m.attachments.map(anhangAusDraht),
  };
}

/**
 * Ein Anhang aus der Drahtform.
 *
 * `size` wird von `bigint` zu `number`, und das ist hier sicher: die
 * Grenze liegt bei 25 MiB, also weit unter den 2^53, ab denen eine
 * JavaScript-Zahl still rundet. Die Regel „IDs sind Zeichenketten" gilt
 * fuer IDs, weil die bis 2^64 gehen -- `id` geht darum durch
 * `alsSnowflake`.
 *
 * `url` wird **nicht** gelesen, obwohl das Feld auf dem Draht steht: der
 * Server laesst es leer, weil eine Adresse kurzlebig signiert ist und im
 * Resume-Puffer altern wuerde. Die Oberflaeche holt sie ueber
 * `Rest.attachmentUrl`, wenn sie das Bild zeigen will. Dasselbe fuer
 * `width`, `height`, `durationMs`, `blurhash` und `waveform`: alle 0 bzw.
 * leer, weil es im Annahmepfad keinen Dekoder gibt. Sie hier zu uebernehmen
 * hiesse, eine 0 in den Zustand zu schreiben, auf die irgendwann ein
 * Layout baut.
 */
function anhangAusDraht(a: DrahtAnhang): Attachment {
  return {
    id: alsSnowflake(a.id),
    file_key: a.fileKey,
    filename: a.filename,
    content_type: a.contentType,
    size: Number(a.size),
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
    // Dieselbe Umrechnung fuer `parent_id`, und sie ist noetig, seit die
    // Oberflaeche nach Kategorien gruppiert: eine 0 landete sonst als
    // Elternkanal "0" im Zustand, und die Gruppierung legte jeden Kanal
    // ohne Kategorie unter eine Ueberschrift, die es nicht gibt.
    ...(k.parentId === 0n ? {} : { parent_id: alsSnowflake(k.parentId) }),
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
