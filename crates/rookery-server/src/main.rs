//! Startet REST-API und Gateway.
//!
//! Mit `ROOKERY_DATABASE_URL` liegt der Zustand in PostgreSQL, und dann
//! sehen zwei Prozesse, auch auf zwei Maschinen, dieselben Nutzer,
//! Sitzungen, Gilden, Kanaele und Nachrichten.
//!
//! Mit `ROOKERY_NATS_URL` muessen die beiden Haelften auch nicht mehr
//! zusammen starten: die Ereignisse laufen dann ueber NATS, und ein
//! Gateway-Prozess hoert, was eine REST-API auf einer anderen Maschine
//! schreibt. Ohne den Wert liegt die Verteilung im Arbeitsspeicher dieses
//! Prozesses — ein Gateway allein koennte sich anmelden und Kanaele lesen,
//! bekaeme aber kein `DISPATCH`.
//!
//! `ROOKERY_FILE_URL_SECRET` ist der einzige Wert, ohne den dieser Prozess
//! **nicht startet**. Er signiert die Adressen privater Dateien, und ohne
//! ihn gibt es keine kleinere Fassung, die noch funktioniert — nur eine, in
//! der sich Dateien hochladen und nie wieder lesen lassen. Die Begruendung
//! steht bei der Stelle, die abbricht.
//!
//! Drei Werte, drei unabhaengige Entscheidungen, und sie haben nichts
//! miteinander zu tun: in PostgreSQL liegt, was dauerhaft ist
//! (`ROOKERY_DATABASE_URL`), in Redis, was Sekunden ueberbrueckt
//! (`ROOKERY_REDIS_URL`), und ueber NATS laeuft, was gerade passiert
//! (`ROOKERY_NATS_URL`). Fehlt einer, laeuft der Teil im Arbeitsspeicher:
//! brauchbar zum Ausprobieren, beim Neustart weg, und ein zweiter Prozess
//! hat seinen eigenen.

#![forbid(unsafe_code)]

use std::future::IntoFuture as _;
use std::process::ExitCode;
use std::sync::Arc;

use futures_util::future::FutureExt as _;

use rookery_auth::password::Passwords;
use rookery_auth::store::{MemorySessionStore, MemoryUserStore, SessionStore, UserStore};
use rookery_auth::{Auth, SystemClock};
use rookery_bus::{EventBus, LocalBus, NatsBus, Publisher};
use rookery_chat::store::{
    MemoryBanStore, MemoryChannelStore, MemoryGuildStore, MemoryInviteStore, MemoryMessageStore,
    MemoryOverwriteStore, MemoryRelationshipStore, MemoryRoleStore,
};
use rookery_chat::{Chat, Stores};
use rookery_core::{telemetry, Config};
use rookery_files::store::{FileStore, MemoryFileStore};
use rookery_files::Files;
use rookery_gateway::{MemoryResumeBuffer, ResumeBuffer};
use rookery_store::PgStore;
use sqlx::postgres::PgPoolOptions;

#[tokio::main]
async fn main() -> ExitCode {
    let cfg = match Config::from_env() {
        Ok(cfg) => cfg,
        Err(e) => {
            // Noch kein Tracing: die Konfiguration sagt erst, wohin.
            eprintln!("Konfiguration unbrauchbar: {e}");
            return ExitCode::FAILURE;
        }
    };
    telemetry::init(&cfg.log_filter, cfg.log_json);

    if cfg.node_id_is_default() {
        tracing::warn!(
            "ROOKERY_NODE_ID ist nicht gesetzt, es gilt 0. Mit mehr als einem \
             Prozess erzeugen zwei Knoten dieselben IDs."
        );
    }

    match run(cfg).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(fehler = %e, "Start gescheitert");
            ExitCode::FAILURE
        }
    }
}

async fn run(cfg: Config) -> Result<(), Box<dyn std::error::Error>> {
    // Der Speicher entscheidet sich hier und nur hier. Alles dahinter kennt
    // nur die Interfaces aus rookery-auth.
    if let Some(url) = cfg.database_url.clone() {
        let pool = PgPoolOptions::new()
            .max_connections(cfg.database_max_connections)
            .connect(&url)
            .await?;
        rookery_store::migrate(&pool).await?;
        let store = PgStore::new(pool);
        tracing::info!("Zustand liegt in PostgreSQL");
        serve(
            cfg,
            store.users(),
            store.sessions(),
            Stores {
                guilds: Arc::new(store.guilds()),
                channels: Arc::new(store.channels()),
                messages: Arc::new(store.messages()),
                roles: Arc::new(store.roles()),
                overwrites: Arc::new(store.overwrites()),
                relationships: Arc::new(store.relationships()),
                bans: Arc::new(store.bans()),
                invites: Arc::new(store.invites()),
            },
            Arc::new(store.files()),
        )
        .await
    } else {
        tracing::warn!(
            "ROOKERY_DATABASE_URL ist nicht gesetzt. Der Zustand liegt im \
             Arbeitsspeicher und ist beim Neustart weg; ein zweiter Prozess \
             hat seinen eigenen."
        );
        // Dieselbe Warnung noch einmal eigens fuer die Dateien: dass die
        // Bilder beim Neustart weg sind, merkt man anders als bei
        // Nachrichten erst, wenn ein `<img>` leer bleibt — und ein zweiter
        // Prozess liefert 404 fuer ein Bild, das der erste angenommen hat.
        tracing::warn!(
            "Hochgeladene Dateien liegen im Arbeitsspeicher. Beim Neustart \
             sind die Bilder weg, und ein zweiter Prozess hat seine eigenen."
        );
        serve(
            cfg,
            Arc::new(MemoryUserStore::new()),
            Arc::new(MemorySessionStore::new()),
            Stores {
                guilds: Arc::new(MemoryGuildStore::new()),
                channels: Arc::new(MemoryChannelStore::new()),
                messages: Arc::new(MemoryMessageStore::new()),
                roles: Arc::new(MemoryRoleStore::new()),
                overwrites: Arc::new(MemoryOverwriteStore::new()),
                relationships: Arc::new(MemoryRelationshipStore::new()),
                bans: Arc::new(MemoryBanStore::new()),
                invites: Arc::new(MemoryInviteStore::new()),
            },
            Arc::new(MemoryFileStore::new()),
        )
        .await
    }
}

/// Baut die Router um einen Speicher und bedient sie, bis ein Signal kommt.
async fn serve<U, S>(
    cfg: Config,
    users: U,
    sessions: S,
    speicher: Stores,
    // Der Dateispeicher bleibt daneben: er gehoert dem Datei-Dienst und
    // nicht dem Chat, und ein Buendel, das beides traegt, waere eine
    // Zusammengehoerigkeit, die es nicht gibt.
    files: Arc<dyn FileStore>,
) -> Result<(), Box<dyn std::error::Error>>
where
    U: UserStore,
    S: SessionStore,
{
    // Die sechs Speicher gehen an **einen** Aufrufer, den Chat-Dienst, und
    // darum als Buendel durch bis zu ihm. Was das Gateway davon braucht,
    // bekommt es nicht hier, sondern als lesende Haelfte vom Dienst selbst
    // — siehe unten.

    // Der Resume-Puffer entscheidet sich hier, wie der Speicher, und aus
    // demselben Grund: alles dahinter kennt nur das Trait.
    let resume: Arc<dyn ResumeBuffer> = match cfg.redis_url.as_deref() {
        Some(url) => {
            let puffer = rookery_cache::RedisResumeBuffer::connect(
                url,
                cfg.resume_window,
                cfg.resume_buffer,
            )
            .await?;
            tracing::info!(rahmen = cfg.resume_buffer, "Resume-Puffer liegt in Redis");
            Arc::new(puffer)
        }
        None => {
            tracing::warn!(
                "ROOKERY_REDIS_URL ist nicht gesetzt. Der Resume-Puffer liegt im \
                 Arbeitsspeicher; ein RESUME gelingt dann nur gegen diesen Prozess."
            );
            Arc::new(MemoryResumeBuffer::new(
                cfg.resume_window,
                cfg.resume_buffer,
            ))
        }
    };

    // Und die Ereignisverteilung, wieder nach demselben Muster. Dass hier
    // drei Entscheidungen nebeneinander stehen und jede fuer sich faellt,
    // ist Absicht: wer NATS hat, aber kein Redis, soll genau das bekommen
    // und nicht eine Meinung dazu.
    let bus: Arc<dyn EventBus> = match cfg.nats_url.as_deref() {
        Some(url) => {
            let bus = NatsBus::connect(url).await?;
            tracing::info!("Ereignisse laufen ueber NATS");
            Arc::new(bus)
        }
        None => {
            tracing::warn!(
                "ROOKERY_NATS_URL ist nicht gesetzt. Die Ereignisverteilung \
                 reicht nur so weit wie dieser Prozess; API und Gateway \
                 muessen zusammen laufen."
            );
            Arc::new(LocalBus::new())
        }
    };

    let auth = Arc::new(Auth::new(
        users,
        sessions,
        SystemClock,
        Passwords::new(),
        cfg.node_id,
        cfg.session_ttl,
    )?);

    // Die beiden Enden des Busses: die REST-API legt hinein, das Gateway
    // liest heraus. Dass das derselbe Bus ist, ist in diesem Prozess
    // selbstverstaendlich und ab hier nicht mehr noetig — mit NATS koennten
    // die Haelften in zwei Prozessen stecken.
    //
    // Ein Generator, zwei Dienste: zwei Generatoren mit derselben Knoten-ID
    // erzeugen in derselben Millisekunde dieselben IDs.
    // Ein Dateidienst, zwei Benutzer: der Chat-Dienst legt Serverlogo und
    // -banner darueber ab, die REST-API liefert sie darueber aus. Ein
    // zweiter um denselben Speicher waere heute gleichwertig und beim ersten
    // Zwischenspeicher im Dienst nicht mehr.
    let dateien = Arc::new(Files::new(files));

    // Das Geheimnis fuer die Adressen privater Dateien. **Hier wird
    // abgebrochen und nicht gewarnt**, anders als bei Datenbank, Redis und
    // NATS, und der Unterschied hat einen Grund: dort bleibt ohne den Wert
    // eine kleinere, aber vollstaendige Anlage uebrig — alles im
    // Arbeitsspeicher, ein Prozess. Ohne dieses Geheimnis dagegen gibt es
    // keine Fassung, in der private Dateien funktionieren: sie liessen sich
    // hochladen und nie wieder lesen, und das faellt erst beim ersten
    // Anhang auf.
    //
    // Und erzeugt wird es nicht. Ein je Prozess gewuerfeltes Geheimnis
    // bricht „kein Zustand im Prozess, der auch zwischen Knoten gelten
    // muss": der erste Knoten gibt eine signierte Adresse heraus, der
    // Lastverteiler schickt den Abruf zum zweiten, und der kennt die
    // Signatur nicht. Das sieht nach „manchmal 404" aus und ist in der
    // Entwicklung mit einem Prozess unsichtbar.
    let file_signer = {
        let roh = cfg.file_url_secret.as_deref().ok_or_else(|| {
            "ROOKERY_FILE_URL_SECRET fehlt. Der Wert signiert die Adressen privater \
             Dateien, muss auf allen Knoten derselbe sein und laesst sich mit \
             `openssl rand -hex 32` erzeugen."
                .to_owned()
        })?;
        Arc::new(
            rookery_files::UrlSigner::new(roh.as_bytes())
                .map_err(|e| format!("ROOKERY_FILE_URL_SECRET: {e}"))?,
        )
    };

    let chat = Arc::new(Chat::new(
        speicher,
        auth.ids_shared(),
        Arc::new(Publisher::new(Arc::clone(&bus))),
        Arc::clone(&dateien),
    ));

    let api = rookery_api::router(rookery_api::AppState::new(
        Arc::clone(&auth),
        Arc::clone(&chat),
        dateien,
        file_signer,
    ));
    // Dieselbe lesende Haelfte, die der Dienst benutzt, und nicht der Dienst
    // selbst: das Gateway ist reiner Downstream und bekommt nichts, womit
    // man schreiben kann. Dass es *dieselbe* ist, ist der Punkt — sonst
    // filterte der WebSocket nach einer anderen Rechnung als die REST-API.
    let visibility = chat.visibility();
    let gateway = rookery_gateway::router(rookery_gateway::GatewayState::new(
        auth,
        visibility,
        bus,
        resume,
        cfg.heartbeat_interval,
        cfg.resume_window,
        hostname(),
    ));

    let api_listener = tokio::net::TcpListener::bind(cfg.api_bind).await?;
    let gw_listener = tokio::net::TcpListener::bind(cfg.gateway_bind).await?;
    tracing::info!(
        api = %api_listener.local_addr()?,
        gateway = %gw_listener.local_addr()?,
        node_id = cfg.node_id,
        dauerhaft = cfg.is_persistent(),
        "Rookery laeuft",
    );

    // Beide Haelften teilen ein Abbruchsignal: wer zuerst endet, beendet den
    // anderen. Sonst laeuft ein halber Server weiter, der aus Sicht des
    // Lastverteilers gesund ist.
    let halt = tokio_shutdown();
    let api_srv = axum::serve(api_listener, api).with_graceful_shutdown(halt.clone());
    let gw_srv = axum::serve(gw_listener, gateway).with_graceful_shutdown(halt);

    tokio::try_join!(api_srv.into_future(), gw_srv.into_future())?;
    tracing::info!("beendet");
    Ok(())
}

/// Wartet auf Strg-C oder SIGTERM.
fn tokio_shutdown() -> impl std::future::Future<Output = ()> + Clone {
    async {
        let ctrl_c = async {
            let _ = tokio::signal::ctrl_c().await;
        };

        #[cfg(unix)]
        let term = async {
            // SIGTERM ist, was ein Orchestrator schickt; ohne das Abfangen
            // bricht jedes Deployment laufende Anfragen ab.
            match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                Ok(mut s) => {
                    s.recv().await;
                }
                Err(e) => tracing::error!(fehler = %e, "SIGTERM nicht abfangbar"),
            }
        };
        #[cfg(not(unix))]
        let term = std::future::pending::<()>();

        tokio::select! {
            () = ctrl_c => tracing::info!("Strg-C, fahre herunter"),
            () = term => tracing::info!("SIGTERM, fahre herunter"),
        }
    }
    .shared()
}

/// Name dieses Knotens fuer `HELLO` und die Protokolle.
fn hostname() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("ROOKERY_NODE_NAME"))
        .unwrap_or_else(|_| "rookery".to_owned())
}
