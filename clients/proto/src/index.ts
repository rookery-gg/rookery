// Die Drahttypen aus demselben Schema, aus dem der Server seine baut.
// Erzeugt wird mit `pnpm proto:gen`; der Inhalt von `gen/` ist
// eingecheckt, damit ein `pnpm install` ohne buf auskommt -- und die CI
// prueft, dass er zum Schema passt.
//
// Die vier Dateien ueberschneiden sich in keinem Namen, darum geht ein
// flaches Weiterexportieren. `Error` aus common_pb ist der Fehler des
// Protokolls, nicht der von JavaScript; wer beide braucht, importiert
// ihn unter anderem Namen.
export * from "./gen/rookery/v1/common_pb";
export * from "./gen/rookery/v1/guild_pb";
export * from "./gen/rookery/v1/message_pb";
export * from "./gen/rookery/v1/gateway_pb";
