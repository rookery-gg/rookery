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
Kodierung hängt. Bezeichner im Code sind gemischt und das ist Absicht: die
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

Einladungen, Moderation (Kick, Ban, Timeout), Bearbeiten und Löschen von
Nachrichten, Reaktionen, Anhänge an Nachrichten, Direktnachrichten, Suche,
Ungelesen-Zähler, Passkeys, E-Mail-Bestätigung, Ratelimits, Sprache und Video.
Wer eines dieser Themen anfasst, prüft zuerst
`rookery-docs/docs/09-roadmap.md` — die Reihenfolge dort ist begründet.

Rollen und Rechte **gibt es**. Gerechnet wird an genau einer Stelle:
`effective` in `crates/rookery-chat/src/permissions.rs`, Reihenfolge
Eigentümer → `@everyone` → Rollen → Kanal-Überschreibung je Rolle →
Kanal-Überschreibung je Nutzer, mit erlaubt/verboten/nicht gesetzt als
drei Zuständen. Wer eine neue Handlung baut, baut die Prüfung mit und
schreibt sie in `verlangt`, nicht daneben; wer eine zweite Auswertung
anlegt — im Client, im Gateway, irgendwo —, baut die Lücke ein, die
dieses Rechtesystem gerade geschlossen hat. Geprüft werden heute
`manage_guild`, `manage_channels`, `manage_roles`, `view_channel` und
`send_messages`; die übrigen Rechte sind definiert, aber es gibt noch
keine Handlung, die sie bewacht. Einen Rechte-Cache gibt es nicht, die Sprachrechte haben
keine Übertragung. `rookery-docs/docs/10-featureliste.md` Abschnitt 3
sagt es im Einzelnen.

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
