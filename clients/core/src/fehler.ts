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
