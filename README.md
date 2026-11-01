# Rookery

Selbst gehostete Community-Plattform: Text-, Sprach- und Videokanäle,
Dateiuploads, hochauflösende Streams, Clients für Web, macOS, Windows, Linux,
Android und iOS — plus eine Bridge zu Discord.

Dies ist das Monorepo für Server und Web-Client. Desktop, Mobile, Bridge,
Infrastruktur und Dokumentation liegen in eigenen Repositories der
[Organisation](https://github.com/rookery-gg).

## Stand

Phase 0 — Fundament. Was hier steht, ist Gerüst und ein fertiger Baustein:

| Teil | Zustand |
| --- | --- |
| Cargo-Workspace, Toolchain, CI | steht |
| `proto/` — Gateway-, Nachrichten- und Basisschema | steht, noch keine Codegenerierung |
| `crates/rookery-id` — Snowflake-IDs | fertig, mit Tests |
| `api`, `gateway`, `data-service` | noch nicht angelegt |
| Web-Client | noch nicht angelegt |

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
│   └── rookery-id/         Snowflake-Generator
├── clients/                (geplant) Web-Client und geteilter client-core
└── deploy/                 lokaler Entwicklungsstack
```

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
buf lint
docker compose -f deploy/docker-compose.dev.yml up -d
```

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
