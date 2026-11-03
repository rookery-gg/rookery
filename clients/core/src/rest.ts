// Der REST-Client fuer `/api/v1`.
//
// Zwei Festlegungen, die man spaeter nur teuer zurueckdreht:
//
// IDs sind Zeichenketten. Der Server schreibt Snowflakes als String in
// JSON, weil 64 Bit nicht verlustfrei in eine JavaScript-Zahl passen --
// ab 2^53 wuerde `number` stillschweigend runden, und eine Nachricht
// landete im falschen Kanal. Auf dem Gateway kommen dieselben IDs als
// `bigint` an; umgerechnet wird genau an einer Stelle, siehe `gateway`.
//
// Der Basispfad ist in der Vorgabe relativ (`/api/v1`). Damit laeuft der
// Client ohne CORS: im Entwicklungsbetrieb legt Vite einen Proxy davor,
// im Betrieb steht der Webserver vor beidem. Eine absolute Adresse geht
// auch -- dann braucht der Server aber CORS-Koepfe, die er heute nicht
// schickt.

import { ApiError, ClientError, type Problem } from "./fehler";

/** Eine Snowflake, wie sie in JSON steht: dezimal, als Zeichenkette. */
export type Snowflake = string;

/** Ein Nutzer. `email` nur beim eigenen Konto. */
export interface User {
  id: Snowflake;
  username: string;
  display_name: string;
  created_at_ms: number;
  email?: string;
}

/** Eine Gilde. Was der Nutzer liest, heisst Server; im Protokoll `guild`. */
export interface Guild {
  id: Snowflake;
  name: string;
  /** Beschreibung. Der Server liefert sie immer, leer ist leer. */
  description: string;
  owner_id: Snowflake;
  created_at_ms: number;
  /**
   * Der Dateischluessel des Serverlogos, fehlend wenn keines gesetzt ist.
   *
   * Ein Schluessel und keine fertige Adresse -- die baut
   * {@link Rest.dateiUrl}. Der Server schickt das Feld bewusst nicht als
   * Leerstring: ein fehlendes Bild ist etwas anderes als ein Bild mit
   * leerem Namen, und `icon === undefined` ist die Frage, die die
   * Oberflaeche wirklich stellt.
   */
  icon?: string;
  /** Der Dateischluessel des Serverbanners. Wie {@link Guild.icon}. */
  banner?: string;
}

/**
 * Ein Kanal.
 *
 * `kind` ist `"text"` oder `"category"` bei einem Kanal in einem Server und
 * `"dm"` oder `"group_dm"` bei einem Kanal ohne Server. Eine Kategorie ist
 * ein Kanal, der nur andere gruppiert: in ihr steht nichts, und in sie
 * schreibt niemand. `"voice"` kennt das Protokoll auch, aber der Server legt
 * keinen an, solange es keine Sprachuebertragung gibt.
 *
 * `guild_id` **fehlt**, wenn der Kanal keinen Server hat -- der Server
 * laesst das Feld dann weg und schickt nicht `"0"`. Eine ID, die wie eine
 * gueltige aussieht, waere in TypeScript genau der Weg, auf dem ein Kanal
 * unter dem Schluessel `"0"` in einer Kanalliste landet; ein fehlendes Feld
 * zwingt zur Fallunterscheidung.
 *
 * `recipient_ids` sind die Teilnehmer eines Kanals ohne Server. Bei einem
 * Server-Kanal ist die Liste leer: er hat keine eigenen Teilnehmer, er hat
 * die Mitglieder seines Servers.
 */
export interface Channel {
  id: Snowflake;
  guild_id?: Snowflake;
  kind: string;
  name: string;
  position: number;
  created_at_ms: number;
  recipient_ids: Snowflake[];
}

/**
 * Ob in diesen Kanal hineingegangen werden kann.
 *
 * Eine Kategorie kann es nicht. Sie steht in derselben flachen Liste wie
 * die Kanaele -- der Server liefert eine Liste, nach `position` sortiert --,
 * und wer sie oeffnet, bekommt eine leere Nachrichtenliste und einen
 * Kanalkopf, der nichts tut. Seit es Vorlagen mit Kategorien gibt, ist das
 * der Normalfall und nicht der Sonderfall, und darum steht die Frage hier
 * und nicht dreimal in der Oberflaeche.
 */
export function istBetretbar(kanal: Channel): boolean {
  return kanal.kind !== "category";
}

/**
 * Der erste Kanal, in den man hineingehen kann -- oder `undefined`.
 *
 * Nicht einfach `liste[0]`: an Position 0 kann eine Kategorie stehen. Die
 * Vorlagen setzen `allgemein` davor, aber wer ihn loescht, haette sonst
 * beim naechsten Laden eine Kategorie offen. Und `undefined` ist ein
 * gueltiges Ergebnis: die Vorlage `leer` legt ausdruecklich keinen Kanal an.
 */
export function ersterKanal(liste: readonly Channel[]): Channel | undefined {
  return liste.find(istBetretbar);
}

/**
 * Ob dieser Kanal keinen Server hat -- also eine Direktnachricht ist.
 *
 * Gefragt wird nach `guild_id` und nicht nach `kind`: die ID entscheidet,
 * wohin der Kanal im Zustand gehoert, und `kind` sagt nur, wie er aussieht.
 * Ein Server-Kanal mit `kind === "dm"` kann es nicht geben, aber ein
 * Client, der sich auf `kind` verlaesst, waere von einer neuen Kanalart
 * sofort betroffen.
 */
export function istOhneServer(kanal: Channel): boolean {
  return kanal.guild_id === undefined;
}

/**
 * Die Beschriftung eines Kanals ohne Server.
 *
 * Ein 1:1-Kanal hat keinen Namen -- der Server speichert keinen, weil er
 * fuer beide Seiten derselbe waere und beide den jeweils anderen sehen.
 * Eine Gruppe darf einen haben; hat sie keinen, entsteht die Beschriftung
 * aus ihren Teilnehmern.
 *
 * `namen` loest eine ID auf und gibt `undefined`, solange der Nutzer noch
 * nicht geladen ist. Dann steht die gekuerzte ID da und kein erfundener
 * Name: eine falsche Beschriftung in einer Liste von Gespraechen ist
 * schlimmer als eine sichtbar unfertige.
 */
export function direktbeschriftung(
  kanal: Channel,
  ich: Snowflake,
  namen: (id: Snowflake) => string | undefined,
): string {
  if (kanal.name.length > 0) return kanal.name;
  const andere = kanal.recipient_ids.filter((id) => id !== ich);
  if (andere.length === 0) return "Nur du";
  return andere.map((id) => namen(id) ?? kurzeId(id)).join(", ");
}

/**
 * Eine ID in Kurzform, fuer den Fall, dass noch kein Name da ist.
 *
 * Die letzten vier Stellen, weil die vorderen die Zeit tragen und
 * innerhalb einer Sitzung bei allen gleich anfangen -- vorn gekuerzt saehen
 * zwei verschiedene Nutzer gleich aus.
 */
export function kurzeId(id: Snowflake): string {
  return `#${id.slice(-4)}`;
}

/** Eine Nachricht. `guild_id` fehlt, wenn ihr Kanal keinen Server hat. */
export interface Message {
  id: Snowflake;
  channel_id: Snowflake;
  guild_id?: Snowflake;
  author_id: Snowflake;
  content: string;
  created_at_ms: number;
  nonce?: string;
  /**
   * Die erwaehnten Nutzer, in der Reihenfolge ihres ersten Vorkommens.
   *
   * Der Server liest sie aus dem Text und schickt sie mit. Der Client
   * sucht sie **nicht** selbst: er muesste dieselbe Regel ein zweites Mal
   * umsetzen, und eine Erwaehnung, die nur eine der beiden Seiten findet,
   * ist ein Zaehler, der nicht stimmt.
   *
   * Immer da, leer ist leer -- das Feld ist keine Zusage auf eine
   * Erwaehnung, sondern die Antwort auf die Frage "wer ist gemeint".
   */
  mentions: Snowflake[];
  /** Ob die Nachricht angepinnt ist. */
  pinned: boolean;
}

/**
 * Eine Beziehung zwischen zwei Nutzern, aus der Sicht von `user_id`.
 *
 * Eine Beziehung sind serverseitig **zwei** Zeilen, eine je Richtung. Was
 * hier ankommt, ist immer die Sicht des Angemeldeten: `user_id` ist er
 * selbst, `other_id` der andere. Darum ist `pending_outgoing` bei ihm und
 * `pending_incoming` beim anderen -- dieselbe Anfrage, zwei Blickwinkel.
 */
export interface Relationship {
  user_id: Snowflake;
  other_id: Snowflake;
  state: RelationshipState;
  created_at_ms: number;
}

/**
 * Der Zustand einer Beziehung.
 *
 * Eine Vereinigung von Zeichenketten und kein `string`: die vier Werte
 * stehen im Server fest, und ein Reiter, der auf einen fuenften trifft,
 * soll beim Uebersetzen auffallen und nicht beim Zeichnen. Einen
 * unbekannten Wert vom Server gibt es nicht ohne neue Fassung beider
 * Seiten -- dann gehoert er hier dazu.
 */
export type RelationshipState =
  | "pending_outgoing"
  | "pending_incoming"
  | "friend"
  | "blocked";

/** Was `createGroupDm` ausser den Teilnehmern mitbringt. */
export interface CreateGroupDm {
  /** Leer heisst: der Client beschriftet die Gruppe aus ihren Teilnehmern. */
  name?: string;
}

/**
 * Meine Einstellungen zu **einem** Kanal.
 *
 * Nur `muted`, und das ist der ganze Stand: Benachrichtigungsstufen,
 * Unterdruecken von `@everyone` und eigene Toene gibt es nicht, weil es
 * nichts gibt, was sie unterdruecken koennten -- der Server kennt keine
 * Push-Nachrichten und keine Ungelesen-Zaehler.
 */
export interface ChannelSettings {
  channel_id: Snowflake;
  muted: boolean;
}

/** Was eine Anmeldung zurueckgibt. */
export interface LoginResponse {
  token: string;
  user: User;
}

/** Ein Fenster in eine Liste. `before`/`after` sind IDs, keine Nummern. */
export interface Page {
  before?: Snowflake;
  after?: Snowflake;
  limit?: number;
}

/** Eine Kategorie einer Vorlage samt der Kanaele, die darin entstehen. */
export interface TemplateCategory {
  name: string;
  channels: string[];
}

/**
 * Eine Vorlage fuer die Erstbelegung eines Servers mit Kanaelen.
 *
 * `name` gehoert ins Feld `template` von {@link Rest.createGuild}, `title`
 * ist der deutsche Titel fuer die Auswahl. Die Titel kommen damit vom
 * Server; eine Liste im Client waere eine zweite Quelle, die irgendwann
 * neben der ersten herlaeuft.
 */
export interface GuildTemplate {
  name: string;
  title: string;
  /** Kanaele, die in keiner Kategorie stehen. Sie entstehen zuerst. */
  channels: string[];
  categories: TemplateCategory[];
}

/**
 * Was ein neuer Server ausser dem Namen mitbringt.
 *
 * Ein Objekt als zweiter Parameter und keine weiteren Stellen: `name` ist
 * das eine Pflichtfeld und bleibt vorn, alles andere ist freiwillig. Zwei
 * zusaetzliche Stellen haetten jeden bestehenden Aufruf zu
 * `createGuild(name, "", undefined)` gemacht -- und am Aufrufort waere
 * nicht zu lesen, was der leere String bedeutet.
 */
export interface CreateGuild {
  description?: string;
  /** Der technische Name einer {@link GuildTemplate}. */
  template?: string;
}

/** Felder, die ein neuer Kanal mitbringt. */
export interface CreateChannel {
  name: string;
  kind?: string;
  position?: number;
}

/**
 * Die Bildarten, die der Server annimmt -- als Wert fuer das Attribut
 * `accept` einer Dateiauswahl.
 *
 * `accept` ist ein Vorschlag an den Dateidialog und keine Pruefung: der
 * Nutzer kann die Einschraenkung im Dialog abwaehlen, und per Drag-and-drop
 * kommt sowieso jede Datei herein. Verbindlich entscheidet der Server, und
 * zwar an den magischen Bytes und nicht an Endung oder `Content-Type`.
 *
 * Kein SVG, und das ist der Grund dafuer, dass hier eine Liste steht und
 * nicht `image/*`: ein SVG ist ein Dokument, das Skripte ausfuehren darf,
 * und unter unserer Adresse ausgeliefert waere es ein Weg zu XSS.
 */
export const BILD_ARTEN = "image/png,image/jpeg,image/webp,image/gif";

/** Die Grenze fuer ein Serverlogo, gleich der des Servers. */
export const MAX_ICON_BYTES = 2 * 1024 * 1024;

/** Die Grenze fuer ein Serverbanner, gleich der des Servers. */
export const MAX_BANNER_BYTES = 8 * 1024 * 1024;

// Rollen und Rechte.
//
// `permissions`, `allow` und `deny` sind Dezimalstrings und keine Zahlen --
// dieselbe Regel wie bei den Snowflakes und aus demselben Grund: ein
// Bitfeld, das waechst, verliert als `number` ab 2^53 still Bits, und ein
// Recht, das dabei verschwindet, faellt niemandem auf. Gerechnet wird mit
// `bigint`, siehe `rechte`.

/** Eine Rolle. `color` ist `0xRRGGBB`; 0 heisst keine Farbe, nicht Schwarz. */
export interface Role {
  id: Snowflake;
  guild_id: Snowflake;
  name: string;
  color: number;
  position: number;
  permissions: string;
  created_at_ms: number;
}

/** Was ein Kanal gegenueber der Serverebene zusaetzlich erlaubt oder verbietet. */
export interface Overwrite {
  channel_id: Snowflake;
  kind: "role" | "member";
  target_id: Snowflake;
  allow: string;
  deny: string;
}

/**
 * Ein Mitglied samt seinen Rollen.
 *
 * `role_ids` traegt `@everyone` **nicht**: jedes Mitglied hat sie, und eine
 * Liste, die sie manchmal fuehrt, waere genau die Mehrdeutigkeit, die das
 * Weglassen vermeidet.
 */
export interface Member {
  guild_id: Snowflake;
  user_id: Snowflake;
  joined_at_ms: number;
  role_ids: Snowflake[];
}

/**
 * Die eigenen Rechte auf Serverebene, gerechnet vom Server.
 *
 * `names` ist dieselbe Menge in Worten. Der Client nutzt trotzdem die Bits:
 * `names` ist fuer Protokolle und Fehlermeldungen da, nicht als zweite
 * Quelle fuer dieselbe Wahrheit.
 */
export interface MyPermissions {
  guild_id: Snowflake;
  permissions: string;
  names: string[];
}

/**
 * Die eigenen Rechte in **einem** Kanal, gerechnet vom Server.
 *
 * Etwas anderes als `MyPermissions`: dort fehlen die
 * Kanal-Ueberschreibungen, und genau die entscheiden, ob man in diesem
 * Kanal schreiben darf. Die Oberflaeche braucht beides -- die Serverebene
 * fuer alles, was einem Server gilt (Rollen verwalten, Kanaele anlegen),
 * und diese hier fuer alles, was einem Kanal gilt.
 *
 * Eine leere Menge heisst "sieht diesen Kanal nicht" und ist kein Fehler:
 * die Route ist die Auskunft und nicht die Pruefung.
 */
export interface ChannelPermissions {
  channel_id: Snowflake;
  permissions: string;
  names: string[];
}

/**
 * Das Ergebnis von „Als Rolle anzeigen".
 *
 * Gerechnet hat das der Server. Der Client zeigt es und rechnet nichts
 * nach -- zwei Auswertungen laufen auseinander, und die des Clients waere
 * die, auf die sich niemand verlassen darf.
 */
export interface RoleView {
  role_id: Snowflake;
  permissions: string;
  channels: { channel_id: Snowflake; permissions: string }[];
}

/** Felder, die eine neue Rolle mitbringt. Alles ausser `name` ist freiwillig. */
export interface CreateRole {
  name: string;
  color?: number;
  permissions?: string;
  position?: number;
}

/** Was an einer Rolle geaendert werden soll. Nicht genannt heisst unveraendert. */
export interface PatchRole {
  name?: string;
  color?: number;
  permissions?: string;
  position?: number;
}

/** Ein Eintrag der Umsortierung. */
export interface RolePosition {
  id: Snowflake;
  position: number;
}

/** Was eine gesetzte Ueberschreibung mitbringt. */
export interface PutOverwrite {
  kind: "role" | "member";
  allow?: string;
  deny?: string;
}

/** Wie der Client gebaut wird. */
export interface RestOptions {
  /** Basis der API. Vorgabe `/api/v1`, also gleiche Herkunft. */
  basis?: string;
  /** Token aus einer frueheren Anmeldung. */
  token?: string | null;
  /** Fuer Tests: etwas anderes als das globale `fetch`. */
  fetch?: typeof globalThis.fetch;
}

export class Rest {
  #basis: string;
  #token: string | null;
  #fetch: typeof globalThis.fetch;

  constructor(optionen: RestOptions = {}) {
    this.#basis = (optionen.basis ?? "/api/v1").replace(/\/+$/, "");
    this.#token = optionen.token ?? null;
    this.#fetch = optionen.fetch ?? globalThis.fetch.bind(globalThis);
  }

  /** Das Token, mit dem gerade gearbeitet wird. */
  get token(): string | null {
    return this.#token;
  }

  set token(wert: string | null) {
    this.#token = wert;
  }

  async register(body: {
    username: string;
    display_name: string;
    email: string;
    password: string;
  }): Promise<User> {
    return this.#ruf("POST", "/auth/register", body);
  }

  async login(identifier: string, password: string): Promise<LoginResponse> {
    const antwort = await this.#ruf<LoginResponse>("POST", "/auth/login", {
      identifier,
      password,
    });
    // Wer sich anmeldet, will danach angemeldet sein. Das Token hier
    // selbst zu setzen erspart jedem Aufrufer dieselbe Zeile -- und die
    // Gelegenheit, sie zu vergessen.
    this.#token = antwort.token;
    return antwort;
  }

  /** Beendet die Sitzung serverseitig und vergisst das Token. */
  async logout(): Promise<void> {
    try {
      await this.#ruf<void>("POST", "/auth/logout");
    } finally {
      this.#token = null;
    }
  }

  async me(): Promise<User> {
    return this.#ruf("GET", "/users/@me");
  }

  async myGuilds(): Promise<Guild[]> {
    return this.#ruf("GET", "/users/@me/guilds");
  }

  async createGuild(name: string, optionen: CreateGuild = {}): Promise<Guild> {
    return this.#ruf("POST", "/guilds", { name, ...optionen });
  }

  async guild(id: Snowflake): Promise<Guild> {
    return this.#ruf("GET", `/guilds/${id}`);
  }

  /**
   * Die Vorlagen, die `createGuild` im Feld `template` annimmt.
   *
   * Angemeldet, aber ohne Gilde: die Liste steht im Programm des Servers
   * und kostet ihn keinen Datenbankweg.
   */
  async guildTemplates(): Promise<GuildTemplate[]> {
    return this.#ruf("GET", "/guild-templates");
  }

  /** Setzt das Serverlogo. Antwortet mit der geaenderten Gilde. */
  async setGuildIcon(id: Snowflake, datei: Blob): Promise<Guild> {
    pruefeGroesse(datei, MAX_ICON_BYTES, "Das Logo");
    return this.#rufRoh("PUT", `/guilds/${id}/icon`, datei);
  }

  /** Entfernt das Serverlogo. Antwortet mit der geaenderten Gilde. */
  async removeGuildIcon(id: Snowflake): Promise<Guild> {
    return this.#ruf("DELETE", `/guilds/${id}/icon`);
  }

  /** Setzt das Serverbanner. Wie {@link Rest.setGuildIcon}. */
  async setGuildBanner(id: Snowflake, datei: Blob): Promise<Guild> {
    pruefeGroesse(datei, MAX_BANNER_BYTES, "Das Banner");
    return this.#rufRoh("PUT", `/guilds/${id}/banner`, datei);
  }

  /** Entfernt das Serverbanner. Wie {@link Rest.removeGuildIcon}. */
  async removeGuildBanner(id: Snowflake): Promise<Guild> {
    return this.#ruf("DELETE", `/guilds/${id}/banner`);
  }

  /**
   * Die Adresse, unter der eine Datei liegt.
   *
   * Eine Methode und keine freie Funktion: sie benutzt dieselbe Basis wie
   * jeder andere Weg dieses Clients. Die Oberflaeche baut `/api/v1` nie
   * selbst zusammen -- sonst steht die Basis an zwei Stellen, und hinter
   * einem Pfadpraefix stimmt eine davon nicht mehr.
   *
   * Der Weg braucht keine Anmeldung, und die Antwort ist unbegrenzt
   * zwischenspeicherbar: der Schluessel ist der SHA-256 des Inhalts, eine
   * andere Datei hat also eine andere Adresse.
   */
  dateiUrl(key: string): string {
    // Heute ist der Schluessel Hex, `encodeURIComponent` aendert daran
    // nichts. Es steht da, damit eine andere Schluesselform spaeter nicht
    // aus dem Pfad ausbrechen kann.
    return `${this.#basis}/files/${encodeURIComponent(key)}`;
  }

  /**
   * Tritt bei. Solange es keine Einladungen gibt, genuegt die ID.
   *
   * Gibt seit den Rollen das Mitglied zurueck und nicht mehr nichts: in
   * `Member` stehen jetzt die `role_ids`, und wer gerade beigetreten ist,
   * braucht sie sofort -- sonst muesste der naechste Aufruf die ganze
   * Mitgliederliste holen, um die eigene Zeile daraus zu suchen.
   */
  async joinGuild(id: Snowflake): Promise<Member> {
    return this.#ruf("POST", `/guilds/${id}/members/@me`);
  }

  async channels(guildId: Snowflake): Promise<Channel[]> {
    return this.#ruf("GET", `/guilds/${guildId}/channels`);
  }

  async createChannel(guildId: Snowflake, body: CreateChannel): Promise<Channel> {
    return this.#ruf("POST", `/guilds/${guildId}/channels`, {
      position: 0,
      ...body,
    });
  }

  /**
   * Nachrichten eines Kanals, neueste zuerst.
   *
   * Die Oberflaeche dreht das; hier bleibt die Reihenfolge, die der
   * Server liefert, damit `before` ohne Umrechnen weiterblaettert.
   */
  async messages(channelId: Snowflake, fenster: Page = {}): Promise<Message[]> {
    const q = new URLSearchParams();
    if (fenster.before !== undefined) q.set("before", fenster.before);
    if (fenster.after !== undefined) q.set("after", fenster.after);
    if (fenster.limit !== undefined) q.set("limit", String(fenster.limit));
    const schwanz = q.size > 0 ? `?${q}` : "";
    return this.#ruf("GET", `/channels/${channelId}/messages${schwanz}`);
  }

  /**
   * Schickt eine Nachricht.
   *
   * Die `nonce` kommt in der Antwort und im `DISPATCH` zurueck. Damit
   * erkennt die Oberflaeche ihre eigene Nachricht wieder, wenn sie sie
   * schon optimistisch angezeigt hat -- ohne das waere jede selbst
   * gesendete Nachricht zweimal da.
   */
  async sendMessage(
    channelId: Snowflake,
    content: string,
    nonce: string = neueNonce(),
  ): Promise<Message> {
    return this.#ruf("POST", `/channels/${channelId}/messages`, {
      content,
      nonce,
    });
  }

  // --- Rollen, Rechte, Ueberschreibungen ---------------------------------

  /** Alle Rollen eines Servers, aufsteigend nach `position`. */
  async roles(guildId: Snowflake): Promise<Role[]> {
    return this.#ruf("GET", `/guilds/${guildId}/roles`);
  }

  async createRole(guildId: Snowflake, body: CreateRole): Promise<Role> {
    return this.#ruf("POST", `/guilds/${guildId}/roles`, body);
  }

  async patchRole(
    guildId: Snowflake,
    roleId: Snowflake,
    patch: PatchRole,
  ): Promise<Role> {
    return this.#ruf("PATCH", `/guilds/${guildId}/roles/${roleId}`, patch);
  }

  /**
   * Setzt die Positionen mehrerer Rollen in einem Zug.
   *
   * Einzeln verschieben waere eine Folge von Zustaenden, in denen zwei
   * Rollen dieselbe Position haben -- und in genau so einem Zustand
   * entscheidet die Hierarchie, wer wen anfassen darf.
   */
  async reorderRoles(
    guildId: Snowflake,
    positionen: RolePosition[],
  ): Promise<Role[]> {
    return this.#ruf("PATCH", `/guilds/${guildId}/roles`, positionen);
  }

  async deleteRole(guildId: Snowflake, roleId: Snowflake): Promise<void> {
    await this.#ruf<void>("DELETE", `/guilds/${guildId}/roles/${roleId}`);
  }

  /** „Als Rolle anzeigen": was diese Rolle duerfte, gerechnet vom Server. */
  async roleView(guildId: Snowflake, roleId: Snowflake): Promise<RoleView> {
    return this.#ruf("GET", `/guilds/${guildId}/roles/${roleId}/view`);
  }

  /** Die Mitglieder eines Servers samt ihren Rollen. */
  async members(guildId: Snowflake): Promise<Member[]> {
    return this.#ruf("GET", `/guilds/${guildId}/members`);
  }

  async addMemberRole(
    guildId: Snowflake,
    userId: Snowflake,
    roleId: Snowflake,
  ): Promise<Member> {
    return this.#ruf(
      "PUT",
      `/guilds/${guildId}/members/${userId}/roles/${roleId}`,
    );
  }

  async removeMemberRole(
    guildId: Snowflake,
    userId: Snowflake,
    roleId: Snowflake,
  ): Promise<Member> {
    return this.#ruf(
      "DELETE",
      `/guilds/${guildId}/members/${userId}/roles/${roleId}`,
    );
  }

  /** Die eigenen Rechte auf Serverebene. */
  async myPermissions(guildId: Snowflake): Promise<MyPermissions> {
    return this.#ruf("GET", `/guilds/${guildId}/permissions/@me`);
  }

  /** Die eigenen Rechte in einem Kanal, mit Ueberschreibungen gerechnet. */
  async myChannelPermissions(channelId: Snowflake): Promise<ChannelPermissions> {
    return this.#ruf("GET", `/channels/${channelId}/permissions/@me`);
  }

  async channelOverwrites(channelId: Snowflake): Promise<Overwrite[]> {
    return this.#ruf("GET", `/channels/${channelId}/permissions`);
  }

  async putOverwrite(
    channelId: Snowflake,
    targetId: Snowflake,
    body: PutOverwrite,
  ): Promise<Overwrite> {
    return this.#ruf(
      "PUT",
      `/channels/${channelId}/permissions/${targetId}`,
      body,
    );
  }

  /**
   * Nimmt eine Ueberschreibung weg.
   *
   * `kind` steht in der Abfrage und nicht im Pfad, weil ein `DELETE`
   * keinen Koerper hat, auf den sich alle Zwischenstationen verlassen --
   * und ohne `kind` ist das Ziel nicht eindeutig: dieselbe ID kann eine
   * Rolle und ein Nutzer sein.
   */
  async deleteOverwrite(
    channelId: Snowflake,
    targetId: Snowflake,
    kind: "role" | "member",
  ): Promise<void> {
    await this.#ruf<void>(
      "DELETE",
      `/channels/${channelId}/permissions/${targetId}?kind=${kind}`,
    );
  }

  /** Die oeffentliche Auskunft zu einem Nutzer. Ohne E-Mail-Adresse. */
  async user(id: Snowflake): Promise<User> {
    return this.#ruf("GET", `/users/${id}`);
  }

  // ── Freundschaften ─────────────────────────────────────────────────────

  /** Alle eigenen Beziehungen: Freunde, Anfragen, Blocks. */
  async relationships(): Promise<Relationship[]> {
    return this.#ruf("GET", "/users/@me/relationships");
  }

  /**
   * Stellt eine Freundschaftsanfrage an einen **exakten** Benutzernamen.
   *
   * Es gibt bewusst keine Suche und keine Vorschlaege -- weder hier noch im
   * Server. Eine Namenssuche machte jeden Nutzer auffindbar; wer den Namen
   * nicht genau kennt, soll niemanden finden. Darum nimmt diese Methode
   * einen Namen und kein Praefix, und darum gibt es kein `searchUsers`.
   *
   * Ein unbekannter Name und ein Block geben dieselbe Antwort: 404 mit
   * demselben Text. Die Oberflaeche darf daraus nichts anderes machen.
   */
  async requestRelationship(username: string): Promise<Relationship> {
    return this.#ruf("POST", "/users/@me/relationships", { username });
  }

  /** Nimmt eine Anfrage an. Idempotent. */
  async acceptRelationship(userId: Snowflake): Promise<Relationship> {
    return this.#ruf("PUT", `/users/@me/relationships/${userId}`);
  }

  /**
   * Loescht eine Beziehung: ablehnen, zurueckziehen, entfreunden.
   *
   * Alle drei sind derselbe Vorgang -- danach gibt es die Beziehung nicht
   * mehr. Einen **Block** hebt dies nicht auf, dafuer gibt es
   * {@link Rest.unblockUser}.
   */
  async removeRelationship(userId: Snowflake): Promise<void> {
    await this.#ruf<void>("DELETE", `/users/@me/relationships/${userId}`);
  }

  /** Blockiert einen Nutzer. Beendet dabei alles, was zwischen beiden war. */
  async blockUser(userId: Snowflake): Promise<Relationship> {
    return this.#ruf("PUT", `/users/@me/blocks/${userId}`);
  }

  /** Hebt einen eigenen Block auf. Eine alte Freundschaft kehrt nicht zurueck. */
  async unblockUser(userId: Snowflake): Promise<void> {
    await this.#ruf<void>("DELETE", `/users/@me/blocks/${userId}`);
  }

  // ── Direktnachrichten ──────────────────────────────────────────────────

  /** Meine Kanaele ohne Server, aeltester zuerst. */
  async dmChannels(): Promise<Channel[]> {
    return this.#ruf("GET", "/users/@me/channels");
  }

  /**
   * Oeffnet den 1:1-Kanal mit einem anderen, oder legt ihn an.
   *
   * Idempotent: zwischen zwei Nutzern gibt es genau einen solchen Kanal,
   * und ein zweiter Aufruf gibt denselben zurueck -- samt Verlauf. Darum
   * darf die Oberflaeche das bei jedem Klick auf "Nachricht" rufen, ohne
   * vorher in ihrer Liste nachzusehen.
   */
  async openDm(recipientId: Snowflake): Promise<Channel> {
    return this.#ruf("POST", "/users/@me/channels", {
      recipient_id: recipientId,
    });
  }

  /**
   * Legt einen Gruppenkanal an.
   *
   * `recipientIds` sind die **anderen**; der Anfragende kommt dazu. Mit
   * genau einem anderen entsteht kein Gruppenkanal, sondern der 1:1-Kanal
   * -- das entscheidet der Server, und es ist dieselbe Route.
   */
  async createGroupDm(
    recipientIds: readonly Snowflake[],
    optionen: CreateGroupDm = {},
  ): Promise<Channel> {
    return this.#ruf("POST", "/users/@me/channels", {
      recipient_ids: [...recipientIds],
      name: optionen.name ?? "",
    });
  }

  /** Nimmt einen eigenen Freund in einen Gruppenkanal auf. Idempotent. */
  async addDmRecipient(channelId: Snowflake, userId: Snowflake): Promise<Channel> {
    return this.#ruf("PUT", `/channels/${channelId}/recipients/${userId}`);
  }

  /**
   * Verlaesst einen Kanal ohne Server.
   *
   * Der Weg, auf dem ein solcher Kanal weggeht -- `DELETE /channels/{id}`
   * lehnt ihn mit 400 ab und nennt genau diesen Pfad. Ein Kanal ohne
   * Teilnehmer wird dabei vom Server geloescht.
   */
  async leaveDmChannel(channelId: Snowflake): Promise<void> {
    await this.#ruf<void>("DELETE", `/channels/${channelId}/recipients/@me`);
  }

  // ── Pins und Stummschalten ─────────────────────────────────────────────

  /** Die angepinnten Nachrichten eines Kanals, neueste zuerst. */
  async pins(channelId: Snowflake): Promise<Message[]> {
    return this.#ruf("GET", `/channels/${channelId}/pins`);
  }

  /** Pinnt eine Nachricht an. Antwortet mit ihr. Idempotent. */
  async pinMessage(channelId: Snowflake, messageId: Snowflake): Promise<Message> {
    return this.#ruf("PUT", `/channels/${channelId}/pins/${messageId}`);
  }

  /** Loest einen Pin. Idempotent, und die Antwort ist leer. */
  async unpinMessage(channelId: Snowflake, messageId: Snowflake): Promise<void> {
    await this.#ruf<void>("DELETE", `/channels/${channelId}/pins/${messageId}`);
  }

  /** Schaltet einen Kanal fuer mich stumm oder wieder laut. */
  async setChannelMuted(channelId: Snowflake, muted: boolean): Promise<ChannelSettings> {
    return this.#ruf("PUT", `/channels/${channelId}/settings`, { muted });
  }

  /**
   * Meine stummen Kanaele, je als Dezimalstring.
   *
   * Eine Liste von IDs und keine von {@link ChannelSettings}: gespeichert
   * sind nur die stummen, `muted` waere also ueberall `true`.
   */
  async mutedChannels(): Promise<Snowflake[]> {
    return this.#ruf("GET", "/users/@me/channel-settings");
  }

  /** Der uebliche Weg: der Rumpf geht als JSON hinaus. */
  async #ruf<T>(verb: string, weg: string, body?: unknown): Promise<T> {
    return this.#schicken<T>(
      verb,
      weg,
      body === undefined
        ? undefined
        : { daten: JSON.stringify(body), typ: "application/json" },
    );
  }

  /**
   * Der Weg fuer Dateien: der Rumpf geht unveraendert hinaus.
   *
   * Roh und nicht `multipart/form-data`: ein Hochladeweg traegt genau eine
   * Datei und kein Feld dazu, und `multipart` haette dafuer einen Rahmen
   * gebraucht, den beide Seiten erst zusammen- und wieder auseinandernehmen.
   *
   * Hier wird kein `content-type` gesetzt. Der Server ignoriert ihn und
   * erkennt die Art an den magischen Bytes -- was der Browser aus dem Blob
   * ableitet, ist also gleichgueltig und nie verbindlich.
   */
  async #rufRoh<T>(verb: string, weg: string, datei: Blob): Promise<T> {
    return this.#schicken<T>(verb, weg, { daten: datei });
  }

  /**
   * Der gemeinsame Teil beider Wege.
   *
   * Dass die Fehlerbehandlung hier und nur hier steht, ist der Grund fuer
   * diese Zerlegung: ein `problem+json` kommt an beiden Wegen gleich an,
   * und niemand kann an einem von beiden das `authorization` vergessen.
   */
  async #schicken<T>(
    verb: string,
    weg: string,
    rumpf?: { daten: BodyInit; typ?: string },
  ): Promise<T> {
    const kopf: Record<string, string> = {};
    if (this.#token !== null) kopf["authorization"] = `Bearer ${this.#token}`;
    if (rumpf?.typ !== undefined) kopf["content-type"] = rumpf.typ;

    const antwort = await this.#fetch(this.#basis + weg, {
      method: verb,
      headers: kopf,
      ...(rumpf !== undefined ? { body: rumpf.daten } : {}),
    });

    if (!antwort.ok) throw await alsFehler(antwort);
    // 204 und ein leerer Rumpf sind gueltige Antworten; `json()` waere
    // hier ein Syntaxfehler und kein Serverfehler.
    if (antwort.status === 204) return undefined as T;
    const text = await antwort.text();
    return (text.length === 0 ? undefined : JSON.parse(text)) as T;
  }
}

/**
 * Prueft die Groesse, bevor etwas hinausgeht.
 *
 * Die Pruefung gibt es zweimal, und das ist Absicht. Der Server setzt die
 * Grenze als `DefaultBodyLimit` der Hochlade-Route -- die Ablehnung kommt
 * dann aber von axum und laeuft nicht durch unseren Fehlerweg: sie ist
 * **kein** `problem+json`, und die Oberflaeche saehe "HTTP 413" statt eines
 * Satzes. Dazu erspart die Pruefung hier den Upload, der ohnehin abgewiesen
 * wird; bei 8 MiB ueber eine Mobilverbindung ist das keine Kleinigkeit.
 *
 * Sie ersetzt die serverseitige nicht und soll es nicht: wer diesen Client
 * nicht benutzt, trifft dieselbe Grenze trotzdem.
 */
function pruefeGroesse(datei: Blob, grenze: number, was: string): void {
  if (datei.size <= grenze) return;
  throw new ClientError(
    `${was} darf hoechstens ${alsMiB(grenze)} gross sein, diese Datei hat ${alsMiB(datei.size)}.`,
  );
}

function alsMiB(bytes: number): string {
  const miB = bytes / (1024 * 1024);
  // Ganze Zahlen ohne Komma: "2 MiB" liest sich besser als "2,0 MiB".
  // Das Dezimalkomma wird gesetzt und nicht `toLocaleString` ueberlassen --
  // der Satz drumherum ist deutsch, egal wie der Browser eingestellt ist.
  return `${Number.isInteger(miB) ? miB : miB.toFixed(1).replace(".", ",")} MiB`;
}

/** Eine Nonce fuer das Wiedererkennen der eigenen Nachricht. */
export function neueNonce(): string {
  const c = globalThis.crypto;
  if (typeof c?.randomUUID === "function") return c.randomUUID();
  return `n${Date.now().toString(36)}${Math.random().toString(36).slice(2)}`;
}

async function alsFehler(antwort: Response): Promise<Error> {
  // Ein Fehler, der sich nicht lesen laesst, ist immer noch ein Fehler.
  // Darum wird hier nie geworfen, sondern immer etwas zurueckgegeben.
  try {
    const problem = (await antwort.json()) as Problem;
    if (typeof problem?.status === "number" && typeof problem.code === "number") {
      return new ApiError(problem);
    }
  } catch {
    /* kein problem+json; unten weiter */
  }
  return new ApiError({
    type: "urn:rookery:error:unknown",
    title: `HTTP ${antwort.status}`,
    status: antwort.status,
    code: 0,
  });
}
