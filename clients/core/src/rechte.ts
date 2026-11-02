// Die Rechte, ihre Bits und ihre deutschen Namen.
//
// Die Bitwerte kommen aus dem erzeugten Schema (`rookery.v1.Permission`)
// und nicht aus einer zweiten Liste: zwei Listen laufen auseinander, und
// ein Rechte-Schalter, der das falsche Bit setzt, faellt niemandem auf --
// er verbietet oder erlaubt dann etwas anderes als das, was auf ihm steht.
// Was hier dazukommt, ist genau das, was im Schema nicht stehen kann: ein
// Beschriftungstext und die Gruppe, in der der Schalter sitzt.
//
// Gerechnet wird mit `bigint`. Die Mengen sind in JSON Dezimalstrings --
// dieselbe Regel wie bei den Snowflakes und aus demselben Grund: `number`
// rundet ab 2^53 still, und ein Recht, das dabei verschwindet, merkt
// niemand. `ids.ts` ist das Vorbild; fuer Rechtemengen steht die
// Umrechnung zwischen Draht (`bigint`) und Zustand (Zeichenkette) hier und
// nirgends sonst.
//
// Was hier **nicht** steht, ist die Auswertung: welche Rechte jemand in
// einem Kanal hat, rechnet der Server. Siehe den Kopf von `index.ts`.

import { Permission } from "@rookery/proto";

/** In welchem Kasten der Oberflaeche ein Schalter sitzt. */
export type Rechtegruppe = "server" | "mitglieder" | "nachrichten" | "sprache";

/** Ein Recht: ein Bit, sein JSON-Name, seine Beschriftung, seine Gruppe. */
export interface Recht {
  /** Der Bitwert aus `rookery.v1.Permission`. */
  bit: bigint;
  /** Der Name, den der Server in `names` schreibt. Teil der oeffentlichen API. */
  name: string;
  /** Was auf dem Schalter steht. */
  label: string;
  gruppe: Rechtegruppe;
}

/**
 * Alle bekannten Rechte, in Bitreihenfolge.
 *
 * Die Reihenfolge ist die des Schemas und nicht die der Gruppen: so steht
 * eine neue Zeile hier an derselben Stelle wie dort, und ein fehlendes
 * Recht faellt beim Vergleich der beiden Listen auf.
 */
export const RECHTE: readonly Recht[] = [
  {
    bit: BigInt(Permission.MANAGE_GUILD),
    name: "manage_guild",
    label: "Server verwalten",
    gruppe: "server",
  },
  {
    bit: BigInt(Permission.MANAGE_ROLES),
    name: "manage_roles",
    label: "Rollen verwalten",
    gruppe: "server",
  },
  {
    bit: BigInt(Permission.MANAGE_CHANNELS),
    name: "manage_channels",
    label: "Kanaele verwalten",
    gruppe: "server",
  },
  {
    bit: BigInt(Permission.KICK_MEMBERS),
    name: "kick_members",
    label: "Mitglieder kicken",
    gruppe: "mitglieder",
  },
  {
    bit: BigInt(Permission.BAN_MEMBERS),
    name: "ban_members",
    label: "Mitglieder bannen",
    gruppe: "mitglieder",
  },
  {
    bit: BigInt(Permission.VIEW_CHANNEL),
    name: "view_channel",
    label: "Kanal ansehen",
    gruppe: "nachrichten",
  },
  {
    bit: BigInt(Permission.SEND_MESSAGES),
    name: "send_messages",
    label: "Nachrichten senden",
    gruppe: "nachrichten",
  },
  {
    bit: BigInt(Permission.MANAGE_MESSAGES),
    name: "manage_messages",
    label: "Nachrichten anderer loeschen",
    gruppe: "nachrichten",
  },
  {
    bit: BigInt(Permission.ATTACH_FILES),
    name: "attach_files",
    label: "Anhaenge senden",
    gruppe: "nachrichten",
  },
  {
    bit: BigInt(Permission.EMBED_LINKS),
    name: "embed_links",
    label: "Links einbetten",
    gruppe: "nachrichten",
  },
  {
    bit: BigInt(Permission.ADD_REACTIONS),
    name: "add_reactions",
    label: "Reaktionen hinzufuegen",
    gruppe: "nachrichten",
  },
  // Die sechs Sprachrechte sind definiert und werden von niemandem
  // geprueft: es gibt keine Sprachuebertragung. Sie stehen hier, damit
  // ihre Bitnummern festliegen und nicht spaeter zwischen die gewachsene
  // Liste gequetscht werden muessen. Das Recht ist da, die Uebertragung
  // nicht -- und darum sagt die Gruppenbeschriftung das auch, statt
  // sechs Schalter so aussehen zu lassen wie die, die wirken.
  {
    bit: BigInt(Permission.SPEAK),
    name: "speak",
    label: "Sprechen",
    gruppe: "sprache",
  },
  {
    bit: BigInt(Permission.VIDEO),
    name: "video",
    label: "Video",
    gruppe: "sprache",
  },
  {
    bit: BigInt(Permission.SCREENSHARE),
    name: "screenshare",
    label: "Bildschirm teilen",
    gruppe: "sprache",
  },
  {
    bit: BigInt(Permission.MOVE_MEMBERS),
    name: "move_members",
    label: "Nutzer verschieben",
    gruppe: "sprache",
  },
  {
    bit: BigInt(Permission.MUTE_MEMBERS),
    name: "mute_members",
    label: "Nutzer stummschalten",
    gruppe: "sprache",
  },
  {
    bit: BigInt(Permission.PRIORITY_SPEAKER),
    name: "priority_speaker",
    label: "Prioritaetssprecher",
    gruppe: "sprache",
  },
  {
    bit: BigInt(Permission.ADMINISTRATOR),
    name: "administrator",
    label: "Administrator",
    gruppe: "server",
  },
];

/** Die Gruppen in der Reihenfolge, in der sie angezeigt werden. */
export const GRUPPEN: readonly Rechtegruppe[] = [
  "server",
  "mitglieder",
  "nachrichten",
  "sprache",
];

/**
 * Was ueber einer Gruppe von Schaltern steht.
 *
 * Die Sprachgruppe traegt ihre Einschraenkung im Titel: Rechte, die der
 * Server nicht prueft, duerfen nicht aussehen wie welche, die er prueft.
 */
export const GRUPPEN_TEXT: Record<Rechtegruppe, string> = {
  server: "Server",
  mitglieder: "Mitglieder",
  nachrichten: "Kanaele und Nachrichten",
  sprache: "Sprache (Rechte vorhanden, Uebertragung nicht gebaut)",
};

/** Die leere Menge, so wie sie in JSON steht. */
export const KEINE_RECHTE = "0";

/** Aus der Form des Zustands (Dezimalstring) in die zum Rechnen. */
export function alsMenge(text: string): bigint {
  // Ein leeres Feld ist keine Menge, aber auch kein Grund zu werfen: ein
  // Server, der `permissions` weglaesst, meint „nichts".
  return text.length === 0 ? 0n : BigInt(text);
}

/** Zurueck in die Form, die in JSON und im Zustand steht. */
export function alsText(menge: bigint): string {
  return menge.toString();
}

/** Ob die Menge dieses Bit traegt. */
export function hat(menge: string, bit: bigint): boolean {
  return (alsMenge(menge) & bit) === bit;
}

/** Dieselbe Menge mit diesem Bit an oder aus. */
export function setze(menge: string, bit: bigint, an: boolean): string {
  const vorher = alsMenge(menge);
  return alsText(an ? vorher | bit : vorher & ~bit);
}

/**
 * Das Recht zu einem Bit, oder `undefined`.
 *
 * Unbekannte Bits gibt es: eine neuere Fassung des Servers kennt Rechte,
 * die dieser Client nicht kennt. Die Oberflaeche zeigt sie darum nicht an
 * -- ein Schalter ohne Beschriftung waere schlimmer als keiner -- und
 * laesst sie beim Schreiben unberuehrt, weil `setze` nur das eine Bit
 * anfasst.
 */
export function rechtZuBit(bit: bigint): Recht | undefined {
  return RECHTE.find((r) => r.bit === bit);
}
