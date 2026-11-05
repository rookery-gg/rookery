# Arbeiten an Rookery

Diese Datei ist der Kurzbefund für alle, die hier Code schreiben — Menschen
wie Agenten. Was *warum* so ist, steht im `README.md` und ausführlich in
[rookery-docs](https://github.com/rookery-gg/rookery-docs); hier steht nur,
woran man sich hält.

## Sprache

Alles auf Deutsch: Kommentare, Dokumentation, Commit-Nachrichten,
Fehlermeldungen des Servers, Oberflächentexte.

In Markdown stehen echte Umlaute. In Quelltext-Kommentaren wird
transliteriert — `ue`, `oe`, `ae`, `ss` — damit ein Diff nicht an der
Kodierung hängt. **Oberflächentexte und Fehlermeldungen tragen echte
Umlaute**, auch wenn sie als Zeichenkette im Quelltext stehen: `löschen`,
`übergeben`, `Größe`. Die Umschrift gehört in den Kommentar, nicht auf den
Knopf — dort ist sie ein Schreibfehler, den der Nutzer liest. Bezeichner
bleiben transliteriert (`laeuft`, `oeffnen`, `kuerzel`); sie werden getippt
und nicht gelesen. Bezeichner im Code sind gemischt und das ist Absicht: die
öffentliche Schnittstelle eines Moduls trägt die Begriffe des Protokolls
(`EventBus`, `publish`, `follow`, `Rest`, `Gateway`), das Innere deutsche
Namen (`folgen`, `pumpe`, `umlauf`, `speicher`). Wer eine neue öffentliche
Schnittstelle baut, bleibt bei den Protokollbegriffen.

## „Server" und `guild`

Was der Nutzer liest, heißt **Server**: Oberflächentexte, Fehlermeldungen,
Dokumentation. Im Schema, auf dem Draht und in den Bezeichnern heißt dasselbe
weiter `guild`.

Das ist kein Rest einer halben Umbenennung. Es gibt eine Kiste
`rookery-server` für den Serverprozess; ein `ServerStore::create_server`
*darin* wäre dauerhaft mit ihm verwechselbar. Discord trennt aus demselben
Grund — in der Oberfläche „Server", in der API `guild` —, und die Regel
unten, dass eine öffentliche Schnittstelle die Begriffe des Protokolls
trägt, deckt genau diesen Fall.

Kein neuer Code heißt `Gilde`. Kommentare, die es noch sagen, werden
mitgezogen, wenn die Datei sowieso angefasst wird.

## Kommentare

Ein Kommentar sagt, **warum** etwas so ist, nicht was dasteht. Besonders
wertvoll sind die, die eine Alternative nennen und begründen, warum sie
verworfen wurde — und die, die eine bewusste Lücke benennen, damit niemand
sie für ein Versehen hält. Beides gibt es im Bestand reichlich; schreib im
selben Ton weiter.

## Die Regel, die über allem steht

**Lieber eine sichtbare Lücke als ein Versprechen ohne Deckung.** Ein halbes
Rechtesystem ist schlechter als keines. Ein erfundener Anzeigename ist
schlechter als eine gekürzte ID. Ein Feld im Schema, das heute leer bliebe,
ist eine Zusage, die niemand einlöst. Wenn etwas nicht fertig wird: nicht
andeuten, sondern weglassen und im Kommentar sagen, woran es hängt.

## Aufbau

```
proto/rookery/v1/   Quelle der Wahrheit für die Draht-API
crates/             Server (Rust, Edition 2021, MSRV in Cargo.toml)
clients/proto/      aus proto/ erzeugte TS-Typen (eingecheckt)
clients/core/       geteilter Client-Kern, kennt kein React und kein window
clients/web/        React 19 + Vite
deploy/             lokaler Entwicklungsstack (docker compose)
```

Beide erzeugten Ausgaben von `buf generate` sind eingecheckt —
`crates/rookery-proto/src/gen` und `clients/proto/src/gen` —, damit ein Bau
ohne `buf` und ohne Netz auskommt. Nach jeder Schemaänderung `buf generate`
laufen lassen und das Ergebnis mitcommitten; die CI prüft es.

## Was gilt

- **IDs sind Snowflakes.** 42 Bit ms seit 2026-01-01, 10 Bit Knoten, 12 Bit
  Sequenz. In JSON **immer Dezimalstring**, nie Zahl — ab 2^53 rundet
  JavaScript still. Auf dem Draht `fixed64`, im TS-Zustand Zeichenkette;
  umgerechnet wird in `clients/core/src/ids.ts` und nirgends sonst.
- **Geschrieben wird über REST, nie über das Gateway.** Das Gateway ist
  reiner Downstream. Das hält den Schreibpfad an einer Stelle.
- **Fehler nach RFC 9457** (`problem+json`) mit einem numerischen `code`,
  an dem sich ein Client entscheiden darf. `title` und `detail` sind für
  Menschen und dürfen sich ändern.
- **Wer nicht Mitglied ist, bekommt 404, nicht 403.** Ein 403 auf eine
  Gilde, die es gibt, verrät, dass es sie gibt.
- **Kein Zustand im Prozess**, der auch zwischen Knoten gelten muss:
  PostgreSQL für das Verbindliche, Redis für den Resume-Puffer, NATS für
  die Ereignisverteilung.

## Prüfen

```bash
cargo fmt --all
RUSTFLAGS="-D warnings" cargo clippy --workspace --all-targets --all-features
cargo test --workspace --all-features
buf lint && buf format --diff --exit-code && buf generate
pnpm install && pnpm -r typecheck && pnpm build
```

Tests gegen echte Dienste laufen nur, wenn die Verbindung dasteht, und die
CI erzwingt sie über `ROOKERY_REQUIRE_*` — ein fehlendes Backend soll nicht
in einem grünen Lauf verschwinden:

```
ROOKERY_TEST_DATABASE_URL / ROOKERY_REQUIRE_DB
ROOKERY_TEST_REDIS_URL    / ROOKERY_REQUIRE_REDIS
ROOKERY_TEST_NATS_URL     / ROOKERY_REQUIRE_NATS
```

Ein Test, der ohne Backend grün wird, prüft nichts. Neue Speicher-Tests
gehören neben die vorhandenen in `crates/rookery-store/tests/pg.rs`,
`crates/rookery-cache/tests/redis.rs`, `crates/rookery-bus/tests/nats.rs` —
dort steht auch das Muster für Namensräume je Testlauf.

## Commits

Ein Commit, ein Gedanke. Betreff im Imperativ mit Bereich
(`feat(bus): …`, `fix(gateway): …`, `docs(clients): …`), danach eine
Leerzeile und Fließtext, der die Entscheidung begründet — nicht die Diff
nacherzählt. Deutsch. Keine Emoji.

## Was es noch nicht gibt

Bearbeiten und Löschen von Nachrichten, Reaktionen, Suche,
Ungelesen-Zähler, Anwesenheit, Passkeys, E-Mail-Bestätigung, Ratelimits,
Sprache und Video. Wer eines dieser Themen anfasst, prüft zuerst
`rookery-docs/docs/09-roadmap.md` — die Reihenfolge dort ist begründet.

## Serververwaltung

Es **gibt** sie: Eigentum übergeben, Serverregeln, Timeout, Kick, Sperren
mit Liste und Entsperren, Einladungen mit Vorschau, Einlösen und Widerruf.
Vier Sätze, damit niemand daneben etwas Zweites baut:

- **Hinein kommt man nur über eine Einladung.**
  `POST /api/v1/invites/{code}` ist die einzige Tür; der Beitritt über die
  Server-ID ist weggefallen. Innen bleibt `Chat::join_guild` der eine
  Flaschenhals, in dem Sperre und Regelannahme geprüft werden. Ein Weg
  hinein ist eine Grenze; zwei sind keine.
- **Ein Timeout ist ein Zeitstempel in der Mitgliedschaft**, kein
  Entfernen und Wiederanlegen, und er wird in `effective` gerechnet — also
  auf jedem Schreibpfad. Eine Prüfung nur in der Oberfläche ist keine.
  `Permissions::TIMEOUT_ENTZIEHT` enthält `KICK_MEMBERS` ausdrücklich
  nicht, sonst gäbe sich ein Stummgestellter selbst frei.
- **Ein Einladungscode ist keine Snowflake**, sondern kurz, zufällig und
  nicht erratbar; die Zufallsbytes kommen aus derselben Quelle wie das
  Argon2-Salz. Erzeugt wird er in `rookery_chat::model::invite_code` und
  nirgends sonst.
- **Kein Ereignis für Einladungen und Sperren.** Eine Einladung geht nur
  den an, der sie anlegt; ein Ban als eigenes Ereignis verriete allen
  Mitgliedern, wer wen ausgesperrt hat. Dass jemand weg ist, sagt
  `MemberRemove` — gleich für Austritt, Kick und Sperre.

Was dazu fehlt und nicht angedeutet wird: ein Audit-Log (`Ban::banned_by`
ist die einzige Stelle, an der eine Maßnahme ihren Urheber nennt), ein
Ban an der IP (es wird keine gespeichert), ein Online-Status in der
Mitgliederliste (es gibt kein Präsenzregister), ein Ereignis für das
Ablaufen eines Timeouts und eine erneute Annahme geänderter Regeln.

Die **Kanalliste wird umsortiert** über `PATCH /api/v1/guilds/{id}/channels`
— eine ganze Anordnung und nicht eine Folge von Einzeländerungen, genau wie
bei den Rollen und aus demselben Grund. Vier Sätze dazu:

- **Die Kategorie gehört zur Anordnung.** Ein Kanal in eine Kategorie zu
  ziehen ändert die Stellen seiner neuen Nachbarn mit; auf zwei Anfragen
  verteilt stünde dazwischen der Zustand, den diese Route vermeidet.
  `PATCH /channels/{id}` bleibt der Weg für **einen** Kanal und ist kein
  zweiter Weg zur Ordnung.
- **`parent_id` muss in jedem Eintrag dastehen** und darf `null` sein.
  „Fehlt" ist keine Aussage darüber, in welcher Kategorie ein Kanal steht —
  sonst zöge ein Client, der nur `position` schickt, seine Kanäle still aus
  ihren Kategorien.
- **`manage_channels` wird je Kanal verlangt**, nicht einmal auf
  Serverebene: sonst wäre die Sammelroute der Weg um eine Überschreibung
  herum, die das Recht in einem Kanal entzieht. Geprüft wird in `verlangt`,
  über `Chat::gildenkanal`.
- **Kein neues Ereignis.** Eine Umsortierung schickt je geändertem Kanal ein
  `channel_update` (Feld 12); es trägt `position` und `parent_id` schon.

Nicht zugesagt: dass danach keine zwei Kanäle desselben Servers dieselbe
Stelle haben — geprüft wird nur der Körper gegen sich selbst. Ein neu
angelegter Kanal kommt auf die Stelle, die der Aufrufer nennt, und die
Oberfläche nennt 0. Die Liste bricht davon nicht: sortiert wird nach Stelle
**und dann** nach ID. Ob eine Kategorie eingeklappt ist, hält der Webclient
in `localStorage` — es gibt dafür keinen Endpunkt und kein Feld, und der
Zustand geht darum nicht zwischen Geräten mit.

Rollen und Rechte **gibt es**. Gerechnet wird an genau einer Stelle:
`effective` in `crates/rookery-chat/src/permissions.rs`, Reihenfolge
Eigentümer → `@everyone` → Rollen → Kanal-Überschreibung je Rolle →
Kanal-Überschreibung je Nutzer, mit erlaubt/verboten/nicht gesetzt als
drei Zuständen. Wer eine neue Handlung baut, baut die Prüfung mit und
schreibt sie in `verlangt`, nicht daneben; wer eine zweite Auswertung
anlegt — im Client, im Gateway, irgendwo —, baut die Lücke ein, die
dieses Rechtesystem gerade geschlossen hat. Geprüft werden heute
`manage_guild`, `manage_channels`, `manage_roles`, `view_channel`,
`send_messages`, `kick_members` (Kick **und** Timeout) und `ban_members`;
die übrigen Rechte sind definiert, aber es gibt noch keine Handlung, die
sie bewacht. Ein Pin hängt heute nur an
`view_channel`; dass in einem Server `manage_messages` davorgehörte, ist
eine benannte Lücke und steht an `Chat::pin_message`. Einen Rechte-Cache
gibt es nicht, die Sprachrechte haben keine Übertragung.
`rookery-docs/docs/10-featureliste.md` Abschnitt 3 sagt es im Einzelnen.

## Freunde und Direktnachrichten

Es **gibt** sie, und mit ihnen ein Kanal **ohne** Server:
`Channel.guild_id` ist `Option<Snowflake>`. Wer `Channel` liest, muss den
Fall kennen; die Begründung steht an der Struktur und in
`proto/rookery/v1/guild.proto`. Drei Regeln, damit die Null nicht doch
noch als Server-ID weiterläuft:

- **Rust** sagt `Option`, der **Draht** sagt `0`, **JSON** lässt das Feld
  weg, **PostgreSQL** sagt `NULL`. Umgerechnet wird je Richtung an genau
  einer Stelle: `delivery::server` hinaus, `channel_from_row` und
  `message_from_row` herein.
- Der Zugang zu einem Kanal hängt an einer von zwei Fragen, nie an beiden:
  Server-Kanal → Mitgliedschaft im Server **und** die Rechnung aus Rollen
  und Überschreibungen, Kanal ohne Server → Teilnahme an diesem Kanal, und
  die Rechte sind dort die feste Menge `Permissions::OHNE_SERVER`. Beides
  steht in `Chat::kanalzugang`, und nirgends sonst.
- Verteilt wird ein Server-Kanal mit **einem** Umschlag an
  `guild.<id>.channel.<id>`, ein Kanal ohne Server mit **je einem** an
  `user.<id>`. Das Gateway bleibt davon unberührt: es folgt dem eigenen
  Nutzer ohnehin seit dem IDENTIFY.

Eine Freundschaft sind **zwei** Zeilen, eine je Richtung, jede mit der
Sicht ihres Besitzers. Eine Anfrage geht an einen **exakten**
Benutzernamen; es gibt keine Suche, und das ist eine Entscheidung — eine
Namenssuche macht jeden Nutzer auffindbar. Ein unbekannter Name und ein
Block antworten gleich.

Noch nicht da: Anwesenheit (der Reiter „Online" sagt das hin, statt alle
Freunde als online zu zeigen), Anrufe in Direktnachrichten (hängt an
Schritt 4), ein Gruppenbild, eine Auswahlliste zum Schreiben von
Erwähnungen (gelesen werden sie), und eine Stummschaltung, die mehr tut
als eine Zeile zu speichern — es gibt nichts, was sie unterdrücken
könnte.

## Datei-Uploads

Es **gibt** sie seit dem Serverlogo, und die Entscheidungen dahinter gelten
für jeden weiteren: `rookery-docs/docs/11-datei-uploads.md`. Kurz, damit
niemand daneben etwas Zweites baut:

- Alles läuft über `rookery_files::FileStore`. Die Bytes liegen heute in
  PostgreSQL; S3/Garage kommt als zweite Umsetzung hinter derselben Naht,
  wenn die Anhänge sie verlangen. **Nie** ein Verzeichnis auf der Platte
  eines Knotens — das bricht „kein Zustand im Prozess".
- Eine Datei heißt nach dem SHA-256 ihres Inhalts. Ein `FileKey` entsteht
  nur durch eine Prüfung, auch auf dem Weg aus der Datenbank.
- Geprüft wird an den **magischen Bytes**, nie an Endung oder
  `Content-Type`. PNG, JPEG, WebP, GIF — **kein SVG**, das ist ein
  Dokument mit Skript.
- Jede Hochlade-Route setzt ihre Größengrenze selbst, nicht die Ebene.
  Ausgeliefert wird mit `nosniff` und `Content-Security-Policy`, damit eine
  Lücke in der Prüfung nicht die Auslieferung mitreißt.
- Noch nicht da: Aufräumen unreferenzierter Bytes, Kontingent, Ratelimit,
  Virenprüfung, Thumbnails.

## Anhänge an Nachrichten

Es **gibt** sie, und sie sind der erste **private** Dateizweck. Was daran
anders ist als am Serverlogo, steht hier, damit niemand den Logo-Weg
kopiert:

- **Eine Anfrage, nicht zwei.** `POST /channels/{id}/messages` nimmt
  zusätzlich `multipart/form-data`; der JSON-Pfad bleibt unberührt und
  läuft durch keinen Parser. Erst hochladen und dann die Schlüssel nennen
  wäre ein zweiter Umlauf — und für jede abgebrochene Nachricht lägen
  Bytes ohne Verweis in `files`, die niemand aufräumt.
- **Ein Anhang wird nicht öffentlich ausgeliefert, er wird signiert.**
  `FilePurpose::Attachment` sagt `public_delivery() == false`, also gibt
  `GET /files/{key}` ohne `exp` und `sig` ein 404. Die Adresse stellt
  `GET /channels/{id}/attachments/{key}` aus, und **dort** steht die ganze
  Rechteprüfung (`Chat::attachment_access`) — eine signierte Adresse ist
  weitergebbar, die Auslieferungsroute prüft nur die Signatur.
- **Keine Adresse im Ereignis.** `rookery.v1.Attachment.url` bleibt leer,
  ebenso `width`, `height`, `duration_ms`, `blurhash`, `waveform`: eine
  Adresse wäre beim Lesen aus dem Resume-Puffer abgelaufen, und für die
  Maße gibt es im Annahmepfad keinen Dekoder. `delivery.rs` schreibt sie
  darum ausgeschrieben leer, statt sie dem `Default` zu überlassen.
- **Bewacht von `ATTACH_FILES`**, und nur, wenn die Anfrage überhaupt
  Anhänge trägt — sonst nähme ein `deny` auf `attach_files` jemandem das
  Schreiben. Geprüft wird in `verlangt`, nicht daneben.
- **Text darf leer sein, wenn ein Anhang dabei ist.** Die Prüfung steht in
  `Chat::send_message` und nicht in `normalize_content`.
- Grenzen: 25 MiB je Datei, 10 Anhänge je Nachricht, 50 MiB je Anfrage.
  Die 25 MiB sind nicht großzügig, sondern so klein, wie PostgreSQL es
  verlangt: es wird nicht gestreamt.
- Noch nicht da: Kontingent, Ratelimit, Aufräumen (`ON DELETE CASCADE`
  räumt `message_attachments`, die Zeile in `files` bleibt liegen), ein
  Sammelweg für mehrere Adressen auf einmal, Vorschaubilder und eine
  Bildbeschreibung.
