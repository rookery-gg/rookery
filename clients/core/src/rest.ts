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

import { ApiError, type Problem } from "./fehler";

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

/** Eine Gilde. Rollen und Rechte gibt es noch nicht. */
export interface Guild {
  id: Snowflake;
  name: string;
  owner_id: Snowflake;
  created_at_ms: number;
}

/** Ein Kanal. `kind` ist heute immer `"text"`. */
export interface Channel {
  id: Snowflake;
  guild_id: Snowflake;
  kind: string;
  name: string;
  position: number;
  created_at_ms: number;
}

/** Eine Nachricht. */
export interface Message {
  id: Snowflake;
  channel_id: Snowflake;
  guild_id: Snowflake;
  author_id: Snowflake;
  content: string;
  created_at_ms: number;
  nonce?: string;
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

/** Felder, die ein neuer Kanal mitbringt. */
export interface CreateChannel {
  name: string;
  kind?: string;
  position?: number;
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

  async createGuild(name: string): Promise<Guild> {
    return this.#ruf("POST", "/guilds", { name });
  }

  async guild(id: Snowflake): Promise<Guild> {
    return this.#ruf("GET", `/guilds/${id}`);
  }

  /** Tritt bei. Solange es keine Einladungen gibt, genuegt die ID. */
  async joinGuild(id: Snowflake): Promise<void> {
    await this.#ruf<unknown>("POST", `/guilds/${id}/members/@me`);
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

  async #ruf<T>(verb: string, weg: string, body?: unknown): Promise<T> {
    const kopf: Record<string, string> = {};
    if (this.#token !== null) kopf["authorization"] = `Bearer ${this.#token}`;
    if (body !== undefined) kopf["content-type"] = "application/json";

    const antwort = await this.#fetch(this.#basis + weg, {
      method: verb,
      headers: kopf,
      ...(body !== undefined ? { body: JSON.stringify(body) } : {}),
    });

    if (!antwort.ok) throw await alsFehler(antwort);
    // 204 und ein leerer Rumpf sind gueltige Antworten; `json()` waere
    // hier ein Syntaxfehler und kein Serverfehler.
    if (antwort.status === 204) return undefined as T;
    const text = await antwort.text();
    return (text.length === 0 ? undefined : JSON.parse(text)) as T;
  }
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
