// Der Server antwortet im Fehlerfall nach RFC 9457 (`problem+json`).
// Das Feld, an dem sich eine Oberflaeche entscheiden darf, ist `code` --
// eine Zahl, die bleibt. `title` und `detail` sind fuer Menschen und
// duerfen sich jederzeit aendern.

/** Was der Server bei einem Fehler schickt. */
export interface Problem {
  type: string;
  title: string;
  status: number;
  detail?: string;
  code: number;
}

/** Ein Fehler, den der Server ausdruecklich so gemeint hat. */
export class ApiError extends Error {
  readonly status: number;
  readonly code: number;
  readonly title: string;

  constructor(problem: Problem) {
    super(problem.detail ?? problem.title);
    this.name = "ApiError";
    this.status = problem.status;
    this.code = problem.code;
    this.title = problem.title;
  }
}

/** Ob ein unbekannter Wurf von oben kommt und nicht aus dem Netz. */
export function istApiFehler(e: unknown): e is ApiError {
  return e instanceof ApiError;
}

/**
 * Ein Fehler, den der Client selbst erkannt hat, bevor etwas hinausging.
 *
 * Getrennt von `ApiError` und nicht als `ApiError` mit erfundenem Status:
 * es hat kein Server geantwortet, also gibt es keinen `status` und keinen
 * `code`, an dem sich etwas entscheiden liesse -- beides zu erfinden waere
 * eine Zusage ueber eine Antwort, die es nicht gab.
 *
 * Gemeinsam haben die beiden genau eine Eigenschaft, und auf die kommt es
 * an: `message` ist ein deutscher Satz fuer Menschen. Darum darf die
 * Oberflaeche ihn zeigen, waehrend sie den Text eines beliebigen Wurfs --
 * eines `TypeError` aus `fetch` etwa -- besser nicht zeigt.
 */
export class ClientError extends Error {
  constructor(nachricht: string) {
    super(nachricht);
    this.name = "ClientError";
  }
}

/** Ob ein unbekannter Wurf aus einer Pruefung im Client kommt. */
export function istClientFehler(e: unknown): e is ClientError {
  return e instanceof ClientError;
}
