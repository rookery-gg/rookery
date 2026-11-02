// Der geteilte Kern der Clients.
//
// Web, Desktop und Mobile sollen sich in genau einem Punkt
// unterscheiden: wie sie zeichnen. Alles, was das Protokoll angeht --
// Anmeldung, Wiederaufnahme, Reihenfolge, Zustand -- liegt hier, weil
// ein Protokollfehler sonst dreimal gefunden und dreimal behoben wird.
//
// Noch nicht hier, bewusst: der Offline-Cache (IndexedDB bzw. SQLite),
// die clientseitige Rechteberechnung -- es gibt noch keine Rechte -- und
// die Ratelimit-Buckets, denn der Server verteilt noch keine Limits.

export { ApiError, ClientError, istApiFehler, istClientFehler } from "./fehler";
export type { Problem } from "./fehler";
export {
  BILD_ARTEN,
  direktbeschriftung,
  ersterKanal,
  istBetretbar,
  istOhneServer,
  kurzeId,
  MAX_BANNER_BYTES,
  MAX_ICON_BYTES,
  neueNonce,
  Rest,
} from "./rest";
export type {
  Channel,
  ChannelSettings,
  CreateChannel,
  CreateGroupDm,
  CreateGuild,
  Guild,
  GuildTemplate,
  LoginResponse,
  Message,
  Page,
  Relationship,
  RelationshipState,
  RestOptions,
  Snowflake,
  TemplateCategory,
  User,
} from "./rest";
export { closeCode, Gateway } from "./gateway";
export type { GatewayOptions, GatewayStatus } from "./gateway";
export { alsBigint, alsSnowflake, entstanden, ROOKERY_EPOCH_MS } from "./ids";
export { erzeugeSpeicher, jungerAls, offenerKanal } from "./speicher";
export type { GildeAenderung, Speicher, SpeicherZustand } from "./speicher";
export { ohneAblage, Sitzung } from "./sitzung";
export type { Ablage, SitzungOptions } from "./sitzung";
