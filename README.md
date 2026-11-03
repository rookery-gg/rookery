# Rookery

Selbst gehostete Community-Plattform: Text-, Sprach- und Videokanäle,
Dateiuploads, hochauflösende Streams, Clients für Web, macOS, Windows, Linux,
Android und iOS — plus eine Bridge zu Discord.

Dies ist das Monorepo für Server und Web-Client. Desktop, Mobile, Bridge,
Infrastruktur und Dokumentation liegen in eigenen Repositories der
[Organisation](https://github.com/rookery-gg).

## Stand

Phase 1 — Text-Chat, erste Scheibe. Das Abnahmekriterium ist erreicht:
**zwei angemeldete Clients unterhalten sich über das Gateway** — inzwischen
auch im Browser und nicht nur im Test. Der Weg ist in
`crates/rookery-gateway/tests/dispatch.rs` festgehalten,
`crates/rookery-store/tests/pg.rs` belegt dasselbe gegen echtes PostgreSQL,
und `clients/web` zeigt es.

Was dem Kriterium der Roadmap noch fehlt — zwanzig Leute, einen Tag lang,
nichts geht verloren — sind nicht die Grundlagen, sondern die Fläche: Rollen
und Rechte, Bearbeiten und Löschen, Anhänge, Suche, und eine
Nachrichtenliste, die mehr als die letzten fünfzig trägt.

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
| `rookery-gateway` — `HELLO`, `IDENTIFY`, `READY`, Herzschlag, `DISPATCH` | steht, mit Resume über Knoten hinweg |
| `rookery-bus` — Ereignisse über NATS zwischen Knoten | fertig, Tests gegen echtes NATS |
| `rookery-store` — alles davon in PostgreSQL | fertig, Tests gegen echtes Postgres |
| `rookery-server` — Binary für beides | steht |
| Rollen, Rechte, Einladungen, Moderation | noch nicht gebaut |
| Bearbeiten, Löschen, Antworten, Reaktionen, Anhänge | noch nicht gebaut |
| Direktnachrichten, Ungelesen-Zähler, Suche | noch nicht gebaut |
| Redis — Resume-Puffer | angebunden, Tests gegen echtes Redis |
| NATS — Ereignisverteilung | angebunden, Tests gegen echtes NATS |
| Scylla | noch nicht angebunden, siehe Abkürzung 3 |
| Passkeys, E-Mail-Bestätigung, Ratelimits | noch nicht gebaut |
| `clients/core` — geteilter Kern: REST, Gateway, Zustand | steht |
| `clients/web` — Anmeldung, Gilden, Kanäle, Nachrichten | erste Scheibe, läuft |
| Virtualisierte Nachrichtenliste, Markdown, Mitgliederliste | noch nicht gebaut |

Mit `ROOKERY_DATABASE_URL` liegt der ganze Zustand in PostgreSQL, und zwei
Prozesse — auch auf zwei Maschinen — sehen dieselben Nutzer, Sitzungen,
Gilden, Kanäle und Nachrichten. Ohne die Variable läuft alles im
Arbeitsspeicher: zum Ausprobieren brauchbar, beim Neustart weg.

**API und Gateway müssen nicht mehr zusammen starten.** Mit
`ROOKERY_NATS_URL` laufen die Ereignisse über NATS, und ein Gateway-Prozess
ohne die API daneben bekommt seine `DISPATCH`-Rahmen trotzdem: ein Knoten
abonniert `guild.<id>.>` einmal je Gilde und verteilt lokal, statt es je
Verbindung zu tun. Geprüft ist das nicht nur in `rookery-bus`, sondern auch
im Betrieb — schreiben auf dem einen Prozess, hören auf dem Gateway des
anderen.

Mit `ROOKERY_REDIS_URL` liegt der Resume-Puffer in Redis, und damit gelingt
ein `RESUME` auch gegen einen anderen Knoten als den, der die Verbindung
verloren hat. Die beiden anderen Aufgaben, die Redis im Plan hat — Ratelimits
als Token-Bucket und ein Rechte-Cache —, sind eigene Funktionen und kommen
mit den Rechten.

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
│   ├── rookery-chat/       Gilden, Kanäle, Nachrichten, Ereignisse
│   ├── rookery-cache/      Redis: Resume-Puffer
│   ├── rookery-bus/        NATS: Ereignisse zwischen Knoten
│   ├── rookery-store/      PostgreSQL dahinter, mit Migrationen
│   ├── rookery-api/        REST-Router
│   ├── rookery-gateway/    WebSocket-Router und Protokollautomat
│   └── rookery-server/     Binary, startet beide Router
├── clients/
│   ├── proto/              aus proto/ erzeugte TS-Typen, src/gen/ eingecheckt
│   ├── core/               geteilter Kern: REST, Gateway, Zustand
│   └── web/                React 19 + Vite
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

Vorausgesetzt werden Rust (stable, über `rustup`), Node ≥ 22 mit `pnpm` für
die Clients, `buf` für das Schema und Docker für den Entwicklungsstack.

```bash
cargo test --workspace --all-features
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo fmt --all
buf lint && buf format --diff --exit-code
buf generate          # schreibt crates/rookery-proto/src/gen und clients/proto/src/gen
docker compose -f deploy/docker-compose.dev.yml up -d
```

Der Web-Client liegt in `clients/web` und spricht im Entwicklungsbetrieb über
einen Proxy mit Server und Gateway — so braucht der Server keine CORS-Köpfe,
und es sieht aus wie im Betrieb, wo ein Webserver vor beidem steht. Wohin der
Proxy zeigt, steht in `clients/web/.env.local` (Vorlage: `.env.example`).

```bash
pnpm install
pnpm dev              # http://localhost:5173
pnpm -r typecheck
pnpm build
```

`ROOKERY_FILE_URL_SECRET` ist der einzige Wert, ohne den der Server **nicht
startet**. Er signiert die Adressen privater Dateien, und ohne ihn gäbe es
keine kleinere Fassung, die noch funktioniert — nur eine, in der sich
Dateien hochladen und nie wieder lesen lassen. Erzeugt wird er nicht: ein je
Prozess gewürfeltes Geheimnis ließe zwei Knoten einander die Adressen nicht
glauben, und das sieht im Betrieb nach „manchmal 404" aus. Auf allen Knoten
derselbe Wert, erzeugt mit `openssl rand -hex 32`.

Also einmal erzeugen und dann behalten, nicht bei jedem Start neu:

```bash
# `.env` steht in .gitignore; das Geheimnis landet nicht im Repo.
[ -f .env ] || echo "ROOKERY_FILE_URL_SECRET=$(openssl rand -hex 32)" > .env
set -a; . ./.env; set +a
```

Das `[ -f .env ]` ist der Punkt: ein zweiter Lauf erzeugt nichts Neues. Ein
`ROOKERY_FILE_URL_SECRET=$(openssl rand -hex 32)` im Startbefehl selbst
würfelt dagegen bei jedem Aufruf — und dann sind nach einem Neustart alle
ausgegebenen Adressen wertlos, mit zwei Knoten schon ohne Neustart.

Starten, ohne Datenbank — das Geheimnis kommt aus der Umgebung:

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
DELETE /guilds/{id}/members/@me       Server verlassen
POST   /guilds/{id}/invites           Einladungslink anlegen
GET    /invites/{code}                Vorschau: wohin der Link führt
POST   /invites/{code}                Beitreten — der einzige Weg hinein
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

## Betrieb

Es läuft eine Installation auf Proxmox-Containern, einer je Dienst:

| Container | Name                    | Was darin läuft               |
| --------- | ----------------------- | ----------------------------- |
| 27083     | `rookery.crat.ch`       | nginx mit dem Web-Client      |
| 27084     | `api.rookery.crat.ch`   | `rookery-server` (8080, 8081) |
| 27085     | `db.rookery.crat.ch`    | PostgreSQL 17                 |
| 27086     | `cache.rookery.crat.ch` | Redis                         |
| 27087     | `bus.rookery.crat.ch`   | NATS                          |

Nach aussen zeigt nur `rookery.crat.ch`; davor steht ein Nginx Proxy
Manager mit dem Zertifikat. Die anderen vier bleiben im internen Netz —
PostgreSQL, Redis und NATS haben dort nichts verloren, und die API ist
über denselben Ursprung erreichbar.

Das ist kein Nebenaspekt, sondern die Bedingung: `rookery-server` schickt
keine CORS-Köpfe. Oberfläche, API und Gateway müssen deshalb unter
**einem** Ursprung liegen. Der nginx auf 27083 leitet `/api` und
`/gateway` nach 27084 weiter — genau so, wie es `clients/web/vite.config.ts`
im Entwicklungsbetrieb tut. Läuft beides auseinander, zeigt sich der
Fehler erst nach der Auslieferung.

Den Web-Client liefert `deploy/webclient.sh` aus. Gebaut wird lokal, der
Container braucht weder Node noch pnpm:

```bash
deploy/webclient.sh
CTID=27083 NODE=root@192.168.27.10 deploy/webclient.sh   # oder woanders hin
```

Der Lauf ist wiederholbar, tauscht das Verzeichnis erst nach dem
erfolgreichen Entpacken und prüft am Ende Oberfläche, SPA-Rückfall, API
und WebSocket vom Container aus. Die nginx-Konfiguration steht daneben in
`deploy/webclient.nginx.conf`.

Für `rookery-server` gibt es das noch nicht — der wird auf 27084 von Hand
gebaut und gestartet. Dass das in die CI gehört, ist bekannt und offen.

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
