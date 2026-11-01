# Rookery

Selbst gehostete Community-Plattform: Text-, Sprach- und Videokanäle,
Dateiuploads, hochauflösende Streams, Clients für Web, macOS, Windows, Linux,
Android und iOS — plus eine Bridge zu Discord.

Dies ist das Monorepo für Server und Web-Client. Desktop, Mobile, Bridge,
Infrastruktur und Dokumentation liegen in eigenen Repositories der
[Organisation](https://github.com/rookery-gg).

## Stand

Phase 0 — Fundament. Das Abnahmekriterium ist erreicht: **ein Nutzer kann
sich registrieren, anmelden und einen WebSocket aufbauen, der `READY`
liefert.** Der Weg ist in
`crates/rookery-gateway/tests/handshake.rs` als Test festgehalten.

| Teil | Zustand |
| --- | --- |
| Cargo-Workspace, Toolchain, CI | steht |
| `proto/` — Gateway-, Nachrichten- und Basisschema | steht, Rust und TypeScript werden erzeugt |
| `rookery-id` — Snowflake-IDs | fertig, mit Tests |
| `rookery-proto` — erzeugte Drahttypen | fertig |
| `rookery-core` — Konfiguration, Fehlerformat, Tracing | fertig |
| `rookery-auth` — Registrierung, Anmeldung, Sitzungen | fertig |
| `rookery-api` — `/api/v1/auth/*`, `/api/v1/users/@me` | steht, ohne Gilden und Nachrichten |
| `rookery-gateway` — `HELLO`, `IDENTIFY`, `READY`, Herzschlag | steht, ohne Resume und Dispatch |
| `rookery-store` — Nutzer und Sitzungen in PostgreSQL | fertig, Tests gegen echtes Postgres |
| `rookery-server` — Binary für beides | steht |
| Scylla, Redis, NATS | noch nicht angebunden |
| Passkeys, E-Mail-Bestätigung, Ratelimits | noch nicht gebaut |
| Web-Client | noch nicht angelegt |

Mit `ROOKERY_DATABASE_URL` liegen Nutzer und Sitzungen in PostgreSQL, und
damit sind API und Gateway unabhängig: zwei Prozesse, auch auf zwei
Maschinen, sehen denselben Zustand. Dass sie noch zusammen starten, ist ab
hier nur Bequemlichkeit. Ohne die Variable läuft alles im Arbeitsspeicher —
zum Ausprobieren brauchbar, beim Neustart weg.

Redis ist absichtlich noch nicht angebunden. Es hat im Plan drei Aufgaben —
Resume-Puffer des Gateways, Ratelimits als Token-Bucket, Rechte-Cache —, und
alle drei sind eigene Funktionen und nicht Speicher für diesen Schritt.

## Aufbau

```
rookery/
├── Cargo.toml              Workspace über crates/*
├── rust-toolchain.toml     stable, mit rustfmt und clippy
├── buf.yaml, buf.gen.yaml  Protobuf-Linting und Codegenerierung
├── proto/rookery/v1/       Schema: die Quelle der Wahrheit für die Draht-API
│   ├── common.proto        Fehler, Paginierung
│   ├── message.proto       Nachrichten, Anhänge, Reaktionen
│   └── gateway.proto       Opcodes, Frames, Dispatch-Ereignisse
├── crates/
│   ├── rookery-id/         Snowflake-Generator
│   ├── rookery-proto/      aus proto/ erzeugte Typen, src/gen/ eingecheckt
│   ├── rookery-core/       Konfiguration, Fehlerformat, Tracing
│   ├── rookery-auth/       Passwörter, Token, Sitzungen, Speicher-Interfaces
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
