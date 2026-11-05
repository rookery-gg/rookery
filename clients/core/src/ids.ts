// Snowflakes, und die eine Stelle, an der zwischen den beiden
// Darstellungen umgerechnet wird.
//
// REST liefert sie als Dezimalstring, das Gateway als `bigint` -- JSON
// kann 64 Bit nicht verlustfrei, Protobuf schon. Beides in derselben
// Ablage zu halten waere der sichere Weg zu Vergleichen, die manchmal
// stimmen. Darum ist die Zeichenkette die Form im Zustand, und hier
// steht die Umrechnung.

import type { Snowflake } from "./rest";

/** Millisekunden der Rookery-Epoche: 1. Januar 2026, 00:00 UTC. */
export const ROOKERY_EPOCH_MS = 1_767_225_600_000n;

/** 10 Bit Knoten plus 12 Bit Sequenz liegen unter dem Zeitstempel. */
const ZEIT_SCHIEBUNG = 22n;

/** Aus der `bigint`-Form des Gateways in die des Zustands. */
export function alsSnowflake(wert: bigint): Snowflake {
  return wert.toString();
}

/** Zurueck, fuer einen Rahmen, der ans Gateway geht. */
export function alsBigint(wert: Snowflake): bigint {
  return BigInt(wert);
}

/**
 * Vergleicht zwei IDs der Groesse nach, fuer `Array.prototype.sort`.
 *
 * Nicht `a < b` auf den Zeichenketten: die Dezimalform sortierte dort
 * `"10"` vor `"9"`, und zwei Snowflakes aus verschiedenen Epochen haben
 * verschiedene Laengen. Und nicht `Number(a) - Number(b)`: ab 2^53 rundet
 * das, und dann sind zwei verschiedene IDs gleich gross.
 *
 * Steht hier, weil es eine Rechnung mit IDs ist -- die gehoeren in diese
 * Datei und in keine andere.
 */
export function vergleicheIds(a: Snowflake, b: Snowflake): number {
  const links = BigInt(a);
  const rechts = BigInt(b);
  if (links === rechts) return 0;
  return links < rechts ? -1 : 1;
}

/**
 * Der Erstellzeitpunkt, der in der ID selbst steckt.
 *
 * Deshalb traegt eine Nachricht auf dem Draht kein eigenes Feld dafuer:
 * es waere dieselbe Zahl zweimal, und zwei Quellen fuer eine Wahrheit
 * sind eine zu viel.
 */
export function entstanden(id: Snowflake): number {
  return Number((BigInt(id) >> ZEIT_SCHIEBUNG) + ROOKERY_EPOCH_MS);
}
