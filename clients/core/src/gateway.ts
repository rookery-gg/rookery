// Die Gateway-Verbindung: ein WebSocket, binaer, Protobuf.
//
// Der Ablauf steht in der Protokollbeschreibung: `HELLO` vom Server,
// dann `IDENTIFY` oder `RESUME` vom Client, dann `READY`, danach
// Herzschlaege. Hier liegt die Entscheidung, welches von beiden -- und
// die ist der eigentliche Grund, dass es diese Klasse gibt.
//
// Eine Sitzung ist nicht derselbe Gegenstand wie ein Socket. Stirbt der
// Socket, lebt die Sitzung ein Fenster lang weiter, und ein `RESUME`
// holt die verpassten Rahmen nach. Darum merkt sich diese Klasse
// `sessionId` und die letzte `seq` und wirft sie nur weg, wenn der
// Server sagt, dass sie nichts mehr wert sind.
//
// Was die Oberflaeche wissen muss und sonst nirgends steht: ob sie nach
// einem `READY` ihren Bestand neu laden muss. Nach einem gelungenen
// `RESUME` nicht -- es ist nichts verloren gegangen. Nach einem frischen
// `IDENTIFY` doch, denn zwischen dem Abbruch und jetzt liegt eine
// Luecke, die kein Zaehler mehr schliesst. Das traegt `frisch` im
// Zustand `bereit`.

import { create, fromBinary, toBinary } from "@bufbuild/protobuf";
import {
  type Dispatch,
  type Frame,
  FrameSchema,
  Opcode,
  type Ready,
} from "@rookery/proto";

/** Die Schliessgruende des Servers. Gleiche Zahlen wie in `protocol.rs`. */
export const closeCode = {
  UNKNOWN_ERROR: 4000,
  UNKNOWN_OPCODE: 4001,
  DECODE_ERROR: 4002,
  NOT_AUTHENTICATED: 4003,
  AUTHENTICATION_FAILED: 4004,
  ALREADY_AUTHENTICATED: 4005,
  SESSION_TIMED_OUT: 4009,
  INVALID_VERSION: 4010,
  SESSION_LAGGED: 4011,
  SESSION_SUPERSEDED: 4012,
  EVENTS_UNAVAILABLE: 4013,
} as const;

/** Woran die Oberflaeche ist. */
export type GatewayStatus =
  | { art: "getrennt" }
  | { art: "verbindet" }
  /** `frisch`: die Sitzung ist neu, der Bestand muss per REST nachgeladen werden. */
  | { art: "bereit"; sessionId: string; node: string; frisch: boolean }
  | { art: "wartet"; sekunden: number }
  | { art: "aufgegeben"; code: number; grund: string };

export interface GatewayOptions {
  /** `ws://`/`wss://`, oder relativ wie `/gateway` (dann wird die Herkunft ergaenzt). */
  url: string;
  token: string;
  onDispatch: (ereignis: Dispatch) => void;
  onReady?: (ready: Ready, frisch: boolean) => void;
  onStatus?: (status: GatewayStatus) => void;
  clientName?: string;
  clientVersion?: string;
  os?: string;
}

/** Hoechste Wartezeit zwischen zwei Versuchen. */
const WARTEN_MAX_MS = 30_000;

/**
 * Gruende, bei denen ein weiterer Versuch nichts aendert.
 *
 * Alles andere ist voruebergehend und wird wiederholt. Dass diese Liste
 * kurz ist, ist Absicht: wer bei Unklarheit aufgibt, zeigt dem Nutzer
 * eine kaputte App, wo ein Netzwechsel war.
 */
const ENDGUELTIG: ReadonlySet<number> = new Set([
  closeCode.NOT_AUTHENTICATED,
  closeCode.AUTHENTICATION_FAILED,
  closeCode.ALREADY_AUTHENTICATED,
  closeCode.INVALID_VERSION,
  closeCode.SESSION_SUPERSEDED,
]);

/** Gruende, nach denen die Sitzung weg ist, ein neues `IDENTIFY` aber geht. */
const SITZUNG_VERLOREN: ReadonlySet<number> = new Set([
  closeCode.SESSION_LAGGED,
  closeCode.SESSION_TIMED_OUT,
  closeCode.EVENTS_UNAVAILABLE,
]);

export class Gateway {
  #optionen: GatewayOptions;
  #socket: WebSocket | null = null;
  #sitzung: { id: string; seq: bigint } | null = null;
  #herzschlag: ReturnType<typeof setInterval> | null = null;
  #wartet: ReturnType<typeof setTimeout> | null = null;
  #ackOffen = false;
  #versuche = 0;
  #geschlossen = false;
  /** Ob der naechste Griff ein `RESUME` ist. Nur fuer `onReady.frisch`. */
  #fortsetzen = false;
  /** Name des Knotens aus `HELLO`, fuer Support und Anzeige. */
  #knoten = "";

  constructor(optionen: GatewayOptions) {
    this.#optionen = optionen;
  }

  /** Verbindet und bleibt verbunden, bis `close()` gerufen wird. */
  open(): void {
    this.#geschlossen = false;
    this.#verbinden();
  }

  /**
   * Beendet endgueltig.
   *
   * Nicht dasselbe wie ein Abbruch: hier wird auch die Sitzung
   * weggeworfen, denn ein Nutzer, der sich abmeldet, will nicht beim
   * naechsten Laden in derselben Sitzung weiterlesen.
   */
  close(): void {
    this.#geschlossen = true;
    this.#sitzung = null;
    this.#herzschlagAus();
    if (this.#wartet !== null) clearTimeout(this.#wartet);
    this.#wartet = null;
    this.#socket?.close(1000, "vom Client beendet");
    this.#socket = null;
    this.#melden({ art: "getrennt" });
  }

  /** Die laufende Sitzung, falls eine steht. */
  get sessionId(): string | null {
    return this.#sitzung?.id ?? null;
  }

  #verbinden(): void {
    this.#melden({ art: "verbindet" });
    const socket = new WebSocket(this.#adresse());
    socket.binaryType = "arraybuffer";
    this.#socket = socket;

    socket.onmessage = (e: MessageEvent<unknown>) => {
      if (!(e.data instanceof ArrayBuffer)) return;
      this.#rahmen(new Uint8Array(e.data));
    };
    socket.onclose = (e: CloseEvent) => this.#zu(e.code, e.reason);
    socket.onerror = () => {
      // Ein `error` kommt immer mit einem `close` danach. Hier nichts
      // zu tun heisst: der Wiederanlauf laeuft an genau einer Stelle.
    };
  }

  #adresse(): string {
    const basis = this.#optionen.url;
    const absolut = /^wss?:\/\//.test(basis)
      ? basis
      : new URL(basis, globalThis.location?.href ?? "http://localhost")
          .href.replace(/^http/, "ws");
    const u = new URL(absolut);
    u.searchParams.set("v", "1");
    u.searchParams.set("encoding", "proto");
    // Das Token steht im `IDENTIFY` und nicht in der Adresse: Adressen
    // landen in Protokollen, Proxys und der Browser-Historie.
    return u.href;
  }

  #rahmen(bytes: Uint8Array): void {
    const frame = fromBinary(FrameSchema, bytes);

    switch (frame.op) {
      case Opcode.HELLO: {
        if (frame.payload.case !== "hello") return;
        this.#knoten = frame.payload.value.node;
        this.#herzschlagAn(frame.payload.value.heartbeatIntervalMs);
        this.#anmelden();
        return;
      }
      case Opcode.DISPATCH: {
        // Die Nummer zaehlt auch dann weiter, wenn die Oberflaeche das
        // Ereignis nicht kennt -- sonst verlangt das naechste `RESUME`
        // eine Stelle, die es nie gab.
        if (this.#sitzung !== null) this.#sitzung.seq = frame.seq;
        if (frame.payload.case === "ready") {
          const ready = frame.payload.value;
          const frisch = !this.#fortsetzen;
          this.#sitzung = { id: ready.sessionId, seq: frame.seq };
          this.#versuche = 0;
          this.#optionen.onReady?.(ready, frisch);
          this.#melden({
            art: "bereit",
            sessionId: ready.sessionId,
            node: this.#knoten,
            frisch,
          });
          return;
        }
        if (frame.payload.case === "dispatch") {
          this.#optionen.onDispatch(frame.payload.value);
        }
        return;
      }
      case Opcode.HEARTBEAT_ACK: {
        this.#ackOffen = false;
        return;
      }
      case Opcode.INVALID_SESSION: {
        const wiederholbar =
          frame.payload.case === "invalidSession"
            ? frame.payload.value.resumable
            : false;
        // Nicht wiederholbar heisst: diese Sitzung gibt es nicht mehr.
        // Dann hilft nur ein frisches `IDENTIFY` -- und die Oberflaeche
        // erfaehrt ueber `frisch`, dass sie neu laden muss.
        if (!wiederholbar) this.#sitzung = null;
        this.#anmelden();
        return;
      }
      case Opcode.RECONNECT: {
        // Der Server bittet um einen Wechsel. Die Sitzung bleibt, damit
        // das `RESUME` auf dem neuen Knoten greift.
        this.#socket?.close(1000, "Server bittet um Wiederverbindung");
        return;
      }
      default:
        return;
    }
  }

  #anmelden(): void {
    const sitzung = this.#sitzung;
    this.#fortsetzen = sitzung !== null;

    if (sitzung !== null) {
      this.#senden(
        create(FrameSchema, {
          op: Opcode.RESUME,
          payload: {
            case: "resume",
            value: {
              token: this.#optionen.token,
              sessionId: sitzung.id,
              seq: sitzung.seq,
            },
          },
        }),
      );
      return;
    }

    this.#senden(
      create(FrameSchema, {
        op: Opcode.IDENTIFY,
        payload: {
          case: "identify",
          value: {
            token: this.#optionen.token,
            // Alle Klassen. Sobald es Presence und Typing gibt, waehlt
            // die Oberflaeche hier aus, was sie wirklich anzeigt.
            intents: 0xffff_ffffn,
            clientName: this.#optionen.clientName ?? "rookery-web",
            clientVersion: this.#optionen.clientVersion ?? "0.1.0",
            os: this.#optionen.os ?? "web",
            compressionDict: 0,
          },
        },
      }),
    );
  }

  #senden(frame: Frame): void {
    if (this.#socket?.readyState !== WebSocket.OPEN) return;
    this.#socket.send(toBinary(FrameSchema, frame));
  }

  #herzschlagAn(abstandMs: number): void {
    this.#herzschlagAus();
    this.#ackOffen = false;
    // Der Server nennt den Abstand; ein eigener waere entweder zu
    // schnell (Verkehr ohne Nutzen) oder zu langsam (4009).
    this.#herzschlag = setInterval(() => {
      if (this.#ackOffen) {
        // Die letzte Quittung fehlt noch. Dann ist die Leitung tot,
        // auch wenn der Socket es noch nicht gemerkt hat.
        this.#socket?.close(closeCode.UNKNOWN_ERROR, "keine Quittung");
        return;
      }
      this.#ackOffen = true;
      this.#senden(
        create(FrameSchema, {
          op: Opcode.HEARTBEAT,
          payload: {
            case: "heartbeat",
            value: { seq: this.#sitzung?.seq ?? 0n },
          },
        }),
      );
    }, abstandMs);
  }

  #herzschlagAus(): void {
    if (this.#herzschlag !== null) clearInterval(this.#herzschlag);
    this.#herzschlag = null;
  }

  #zu(code: number, grund: string): void {
    this.#herzschlagAus();
    this.#socket = null;
    if (this.#geschlossen) return;

    if (ENDGUELTIG.has(code)) {
      this.#sitzung = null;
      this.#geschlossen = true;
      this.#melden({ art: "aufgegeben", code, grund });
      return;
    }
    if (SITZUNG_VERLOREN.has(code)) this.#sitzung = null;

    this.#versuche += 1;
    const wartenMs = Math.min(WARTEN_MAX_MS, 2 ** (this.#versuche - 1) * 1000);
    // Streuung, damit nach einem Serverneustart nicht alle Clients
    // gleichzeitig wiederkommen.
    const mitStreuung = wartenMs * (0.5 + Math.random() * 0.5);
    this.#melden({ art: "wartet", sekunden: Math.round(mitStreuung / 100) / 10 });
    this.#wartet = setTimeout(() => {
      this.#wartet = null;
      if (!this.#geschlossen) this.#verbinden();
    }, mitStreuung);
  }

  #melden(status: GatewayStatus): void {
    this.#optionen.onStatus?.(status);
  }
}
