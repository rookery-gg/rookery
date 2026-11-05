// Der geteilte Kern der Clients.
//
// Web, Desktop und Mobile sollen sich in genau einem Punkt
// unterscheiden: wie sie zeichnen. Alles, was das Protokoll angeht --
// Anmeldung, Wiederaufnahme, Reihenfolge, Zustand -- liegt hier, weil
// ein Protokollfehler sonst dreimal gefunden und dreimal behoben wird.
//
// Rechte gibt es jetzt, und dies ist die Stelle, an der gesagt gehoert,
// was der Kern mit ihnen tut und was nicht. Er **liest** die Rechte, die
// der Server gerechnet hat -- `permissions/@me` je Server, `allow`/`deny`
// je Kanal, die Vorschau aus „Als Rolle anzeigen" -- und rechnet sie
// nicht nach. `rechte.ts` kennt darum die Bits und ihre Namen, aber keine
// Auswertung: kein `@everyone` plus Rollen, keine Ueberschreibungen,
// keine Inhaber-Umgehung. Das ist Absicht und nicht ein fehlendes Stueck.
// Zwei Auswertungen laufen auseinander, sobald eine Regel sich aendert,
// und die des Clients waere die, auf die sich niemand verlassen darf: sie
// entscheidet nichts, sie faerbt nur Knoepfe. Was sie zu viel erlaubte,
// lehnte der Server ohnehin ab; was sie zu wenig erlaubte, waere eine
// Sperre, die niemand erklaeren kann. Der Client fragt darum nach, statt
// zu raten, und 05-clients.md sieht die clientseitige Berechnung „fuer
// UI-Zustaende" vor -- diese Stelle ist die begruendete Abweichung
// davon.
//
// Noch nicht hier, bewusst: der Offline-Cache (IndexedDB bzw. SQLite)
// und die Ratelimit-Buckets, denn der Server verteilt noch keine
// Limits.

export { ApiError, ClientError, istApiFehler, istClientFehler } from "./fehler";
export type { Problem } from "./fehler";
export {
  BILD_ARTEN,
  direktbeschriftung,
  ersterKanal,
  istBetretbar,
  istOhneServer,
  kurzeId,
  MAX_ATTACHMENT_BYTES,
  MAX_ATTACHMENTS,
  MAX_ATTACHMENTS_BYTES,
  MAX_BANNER_BYTES,
  MAX_ICON_BYTES,
  neueNonce,
  Rest,
} from "./rest";
export type {
  Attachment,
  Ban,
  Channel,
  ChannelPermissions,
  ChannelPosition,
  ChannelSettings,
  CreateChannel,
  CreateGroupDm,
  CreateGuild,
  CreateInvite,
  CreateRole,
  Guild,
  GuildTemplate,
  Invite,
  // `InviteGuild` ist der Typ von `InvitePreview.guild` und steht darum
  // hier: ohne ihn kann eine Oberflaeche die Vorschau zeigen, aber keine
  // Funktion schreiben, die den Serverauszug daraus annimmt.
  InviteGuild,
  InvitePreview,
  LoginResponse,
  Member,
  Message,
  MyPermissions,
  Overwrite,
  Page,
  PatchRole,
  PutOverwrite,
  Relationship,
  RelationshipState,
  RestOptions,
  Role,
  RolePosition,
  RoleView,
  Snowflake,
  TemplateCategory,
  User,
} from "./rest";
export { closeCode, Gateway } from "./gateway";
export type { GatewayOptions, GatewayStatus } from "./gateway";
export { alsBigint, alsSnowflake, entstanden, ROOKERY_EPOCH_MS } from "./ids";
export {
  alsMenge,
  alsText,
  GRUPPEN,
  GRUPPEN_TEXT,
  hat,
  KEINE_RECHTE,
  RECHTE,
  rechtZuBit,
  setze,
} from "./rechte";
export type { Recht, Rechtegruppe } from "./rechte";
export { erzeugeSpeicher, jungerAls, offenerKanal } from "./speicher";
export type { GildeAenderung, Speicher, SpeicherZustand } from "./speicher";
export { ohneAblage, Sitzung } from "./sitzung";
export type { Ablage, SitzungOptions } from "./sitzung";
