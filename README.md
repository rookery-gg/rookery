# Rookery

Selbst gehostete Community-Plattform: Text-, Sprach- und Videokanäle,
Dateiuploads, hochauflösende Streams, Clients für Web, macOS, Windows, Linux,
Android und iOS — plus eine Bridge zu Discord.

Dies ist das Monorepo für Server und Web-Client. Desktop, Mobile, Bridge,
Infrastruktur und Dokumentation liegen in eigenen Repositories der
[Organisation](https://github.com/rookery-gg).

## Stand

Phase 1 — Text-Chat, erste Scheibe. Das Abnahmekriterium ist erreicht:
**zwei angemeldete Clients unterhalten sich über das Gateway.** Der Weg ist
in `crates/rookery-gateway/tests/dispatch.rs` als Test festgehalten;
`crates/rookery-store/tests/pg.rs` belegt dasselbe gegen echtes PostgreSQL.

| Teil | Zustand |
| --- | --- |
| Cargo-Workspace, Toolchain, CI | steht |
| `proto/` — Basis, Nachrichten, Gilden, Gateway | steht, Rust und TypeScript werden erzeugt |
| `rookery-id` — Snowflake-IDs | fertig, mit Tests |
| `rookery-proto` — erzeugte Drahttypen | fertig |
| `rookery-core` — Konfiguration, Fehlerformat, Tracing | fertig |
| `rookery-auth` — Registrierung, Anmeldung, Sitzungen | fertig |
| `rookery-chat` — Gilden, Kanäle, Nachrichten | steht, ohne Rollen und Rechte |
| `rookery-api` — `/api/v1/auth/*`, `/users/@me`, Gilden, Kanäle, Nachrichten | steht |
| `rookery-gateway` — `HELLO`, `IDENTIFY`, `READY`, Herzschlag, `DISPATCH` | steht auf einem Knoten, ohne Resume |
| `rookery-store` — alles davon in PostgreSQL | fertig, Tests gegen echtes Postgres |
| `rookery-server` — Binary für beides | steht |
| Rollen, Rechte, Einladungen, Moderation | noch nicht gebaut |
| Bearbeiten, Löschen, Antworten, Reaktionen, Anhänge | noch nicht gebaut |
| Direktnachrichten, Ungelesen-Zähler, Suche | noch nicht gebaut |
| Scylla, Redis, NATS | noch nicht angebunden |
| Passkeys, E-Mail-Bestätigung, Ratelimits | noch nicht gebaut |
| Web-Client | noch nicht angelegt |

Mit `ROOKERY_DATABASE_URL` liegt der ganze Zustand in PostgreSQL, und zwei
Prozesse — auch auf zwei Maschinen — sehen dieselben Nutzer, Sitzungen,
Gilden, Kanäle und Nachrichten. Ohne die Variable läuft alles im
Arbeitsspeicher: zum Ausprobieren brauchbar, beim Neustart weg.

**Zusammen starten müssen API und Gateway trotzdem noch**, und zwar aus genau
einem Grund: die Verteilung der Ereignisse vom Schreibpfad zu den offenen
WebSockets liegt im Arbeitsspeicher des Prozesses
(`crates/rookery-chat/src/events.rs`). Ein Gateway-Prozess ohne die API
daneben könnte sich anmelden und Kanäle lesen, bekäme aber kein `DISPATCH`.
Dorthin gehört NATS, mit den Subjects aus der Protokollbeschreibung — ein
Gateway-Knoten abonniert ein Subject einmal und verteilt lokal, statt es je
Verbindung zu tun.

Redis ist absichtlich noch nicht angebunden. Es hat im Plan drei Aufgaben —
Resume-Puffer des Gateways, Ratelimits als Token-Bucket, Rechte-Cache —, und
alle drei sind eigene Funktionen und nicht Speicher für diesen Schritt.

Nachrichten liegen in PostgreSQL und nicht in ScyllaDB. Das ist Abkürzung 3
der Roadmap und keine Nachlässigkeit: unter rund 50 Millionen Nachrichten
gewinnt Scylla nichts und kostet drei Maschinen plus Betriebswissen. Der
Umstieg läuft über `rookery_chat::store::MessageStore` und einen Backfill —
dafür steht das Interface von Tag eins.

Was es noch nicht gibt, zeigt sich am Beitreten: wer die ID einer Gilde kennt,
kommt hinein. Einladungen, Sperren und Verifizierungsstufen stehen in
derselben Roadmap-Zeile wie die Rechte, und ein halbes Einladungssystem wäre
schlechter als keines. Solange es keine Rollen gibt, ist Mitgliedschaft die
einzige Prüfung: wer in einer Gilde ist, darf dort alles.

## Aufbau

```
rookery/
├── Cargo.toml              Workspace über crates/*
├── rust-toolchain.toml     stable, mit rustfmt und clippy
├── buf.yaml, buf.gen.yaml  Protobuf-Linting und Codegenerierung
├── proto/rookery/v1/       Schema: die Quelle der Wahrheit für die Draht-API
│   ├── common.proto        Fehler, Paginierung
│   ├── guild.proto         Gilden, Mitgliedschaften, Kanäle
│   ├── message.proto       Nachrichten, Anhänge, Reaktionen
│   └── gateway.proto       Opcodes, Frames, Dispatch-Ereignisse
├── crates/
│   ├── rookery-id/         Snowflake-Generator
│   ├── rookery-proto/      aus proto/ erzeugte Typen, src/gen/ eingecheckt
│   ├── rookery-core/       Konfiguration, Fehlerformat, Tracing
│   ├── rookery-auth/       Passwörter, Token, Sitzungen, Speicher-Interfaces
│   ├── rookery-chat/       Gilden, Kanäle, Nachrichten, Ereignisverteilung
│   ├── rookery-store/      PostgreSQL dahinter, mit Migrationen
│   ├── rookery-api/        REST-Router
│   ├── rookery-gateway/    WebSocket-Router und Protokollautomat
│   └── rookery-server/     Binary, startet beide Router
├── clients/                (geplant) Web-Client und geteilter client-core
└── deploy/                 lokaler Entwicklungsstack
```

Der erzeugte Rust-Code unter `crates/rookery-proto/src/gen/` ist eingecheckt.
Das kostet Platz im Diff, nimmt dem Build aber jede Abhängigkeit von `protoc`
und von Netzzugang; dass die Fassung zum Schema passt, prüft die CI, indem sie
neu erzeugt und auf Unterschiede sieht.

Das Protobuf-Schema ist die Quelle der Wahrheit: Server und Clients erzeugen
ihre Typen daraus, damit eine Protokolländerung beide Seiten in einem Commit
trifft.

## Entwicklung

Vorausgesetzt werden Rust (stable, über `rustup`), `buf` für das Schema und
Docker für den Entwicklungsstack.

```bash
cargo test --workspace --all-features
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo fmt --all
buf lint && buf format --diff --exit-code
buf generate          # schreibt crates/rookery-proto/src/gen und gen/ts
docker compose -f deploy/docker-compose.dev.yml up -d
```

Starten, ohne Datenbank:

```bash
ROOKERY_NODE_ID=1 cargo run -p rookery-server
```

Starten mit PostgreSQL — die Migrationen laufen beim Start selbst:

```bash
docker compose -f deploy/docker-compose.dev.yml up -d postgres
ROOKERY_NODE_ID=1 \
ROOKERY_DATABASE_URL=postgres://rookery:rookery@localhost:5432/rookery \
  cargo run -p rookery-server
```

Die Tests von `rookery-store` brauchen eine Datenbank und lassen sich ohne
eine aus. Mit einer laufen sie wirklich, jeder in seinem eigenen Schema:

```bash
ROOKERY_TEST_DATABASE_URL=postgres://rookery:rookery@localhost:5432/rookery \
  cargo test -p rookery-store
```

Die Routen unter `/api/v1`:

```text
POST   /auth/register                 Registrieren
POST   /auth/login                    Anmelden, gibt rky_<id>.<secret>
POST   /auth/logout                   Diese Sitzung beenden
GET    /users/@me                     Eigene Auskunft
GET    /users/@me/guilds              Eigene Gilden
POST   /guilds                        Gilde anlegen; der Aufrufer wird Besitzer
GET    /guilds/{id}                   Eine Gilde, wenn man Mitglied ist
POST   /guilds/{id}/members/@me       Beitreten, idempotent
GET    /guilds/{id}/channels          Kanäle, nach position und dann nach ID
POST   /guilds/{id}/channels          Kanal anlegen
GET    /channels/{id}/messages        Seite, neueste zuerst; before, after, limit
POST   /channels/{id}/messages        Schreiben; nonce macht den Aufruf wiederholbar
```

Geschrieben wird über REST, nicht über den WebSocket — das hält das Gateway
reiner Downstream und den Schreibpfad an einer Stelle. Wer nicht Mitglied
ist, bekommt `404` und nicht `403`: ein `403` auf eine Gilde, die es gibt,
verrät, dass es sie gibt.

Die REST-API lauscht dann auf `:8080`, das Gateway auf `:8081`. Alle Schalter
tragen das Präfix `ROOKERY_`; die Liste mit Standardwerten und Grenzen steht in
`crates/rookery-core/src/config.rs`. Ohne `ROOKERY_NODE_ID` gilt 0, und der
Server warnt davor: zwei Prozesse mit derselben Knoten-ID erzeugen in
derselben Millisekunde dieselben IDs.

Der Entwicklungsstack bringt ScyllaDB, PostgreSQL, Redis, NATS, MinIO,
Meilisearch, LiveKit und coturn mit. Er ist nicht für den Produktivbetrieb
gedacht: ein einzelner Scylla-Knoten, keine TLS-Terminierung, Secrets im
Klartext.

## IDs

Jedes Objekt trägt eine Snowflake: 42 Bit Millisekunden seit dem
1. Januar 2026, 10 Bit Knoten, 12 Bit Sequenz. Das macht IDs zeitlich
sortierbar, verrät den Erstellzeitpunkt ohne zusätzliche Spalte und liefert
über `Snowflake::bucket` direkt die ScyllaDB-Partition.

Die Knoten-ID muss aus der Umgebung kommen — Nomad-Index, StatefulSet-Ordinal
oder ein Redis-Lease. Zwei Prozesse mit derselben Knoten-ID erzeugen in
derselben Millisekunde doppelte IDs.

In JSON sind IDs **Dezimalstrings**, nie Zahlen: ab 2^53 verlieren
JSON-Zahlen an Genauigkeit, und eine Snowflake überschreitet das wenige Monate
nach der Epoche.

## Lizenz

[AGPL-3.0-or-later](LICENSE). Für eine Plattform, die andere selbst hosten
sollen, ist das die übliche Wahl: wer eine veränderte Rookery-Instanz betreibt,
muss den veränderten Quelltext den Nutzern dieser Instanz zugänglich machen —
genau das unterscheidet die AGPL von der GPL.

Die Lizenz überträgt Urheberrechte, keine Markenrechte. Name und Logo sind
nicht Teil der Gewährung: ein Fork darf den Code verwenden und verändern, aber
nicht als Rookery auftreten. Die Markendateien und ihre Regeln liegen in
[rookery-gg/.github](https://github.com/rookery-gg/.github/tree/main/brand).

Wer später eine gehostete Variante ohne diese Quelltextpflicht anbieten will,
muss vor dem ersten externen Beitrag umstellen — danach müsste jede beitragende
Person einzeln zustimmen.
