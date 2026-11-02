//! Startet REST-API und Gateway.
//!
//! Mit `ROOKERY_DATABASE_URL` liegt der Zustand in PostgreSQL, und dann
//! sehen zwei Prozesse, auch auf zwei Maschinen, dieselben Nutzer,
//! Sitzungen, Gilden, Kanaele und Nachrichten.
//!
//! Zusammen starten muessen die beiden Haelften trotzdem noch, und zwar aus
//! genau einem Grund: die Ereignisverteilung zwischen Schreibpfad und
//! offenen WebSockets liegt im Arbeitsspeicher dieses Prozesses. Ein
//! Gateway-Prozess ohne die API daneben koennte sich anmelden und Kanaele
//! lesen, bekaeme aber kein `DISPATCH`. Das aufzuloesen ist Sache von NATS,
//! siehe `rookery_chat::events`.
//!
//! Ohne `ROOKERY_DATABASE_URL` laeuft alles im Arbeitsspeicher. Das ist zum
//! Ausprobieren gedacht: beim Neustart ist der Zustand weg, und ein zweiter
//! Prozess hat seinen eigenen. `ROOKERY_REDIS_URL` entscheidet dasselbe fuer
//! den Resume-Puffer, und zwar unabhaengig davon — die beiden Ablagen haben
//! nichts miteinander zu tun: in PostgreSQL liegt, was dauerhaft ist, in
//! Redis, was Sekunden ueberbrueckt.

#![forbid(unsafe_code)]

use std::future::IntoFuture as _;
use std::process::ExitCode;
use std::sync::Arc;

use futures_util::future::FutureExt as _;

use rookery_auth::password::Passwords;
use rookery_auth::store::{MemorySessionStore, MemoryUserStore, SessionStore, UserStore};
use rookery_auth::{Auth, SystemClock};
use rookery_chat::store::{
    ChannelStore, GuildStore, MemoryChannelStore, MemoryGuildStore, MemoryMessageStore,
    MessageStore,
};
use rookery_chat::{Chat, LocalEvents};
use rookery_core::{telemetry, Config};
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
            Arc::new(store.guilds()),
            Arc::new(store.channels()),
            Arc::new(store.messages()),
        )
        .await
    } else {
        tracing::warn!(
            "ROOKERY_DATABASE_URL ist nicht gesetzt. Der Zustand liegt im \
             Arbeitsspeicher und ist beim Neustart weg; ein zweiter Prozess \
             hat seinen eigenen."
        );
        serve(
            cfg,
            Arc::new(MemoryUserStore::new()),
            Arc::new(MemorySessionStore::new()),
            Arc::new(MemoryGuildStore::new()),
            Arc::new(MemoryChannelStore::new()),
            Arc::new(MemoryMessageStore::new()),
        )
        .await
    }
}

/// Baut die Router um einen Speicher und bedient sie, bis ein Signal kommt.
async fn serve<U, S>(
    cfg: Config,
    users: U,
    sessions: S,
    guilds: Arc<dyn GuildStore>,
    channels: Arc<dyn ChannelStore>,
    messages: Arc<dyn MessageStore>,
) -> Result<(), Box<dyn std::error::Error>>
where
    U: UserStore,
    S: SessionStore,
{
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

    let auth = Arc::new(Auth::new(
        users,
        sessions,
        SystemClock,
        Passwords::new(),
        cfg.node_id,
        cfg.session_ttl,
    )?);

    // Die Ereignisverteilung ist der Faden zwischen den beiden Haelften: die
    // REST-API legt hinein, das Gateway liest heraus. Sie reicht genau so
    // weit wie dieser Prozess — und damit ist sie der eine Grund, warum API
    // und Gateway heute noch zusammen starten muessen, obwohl der Zustand in
    // PostgreSQL liegt. Mit NATS an dieser Stelle fallen beide auseinander.
    let events = LocalEvents::new();
    // Ein Generator, zwei Dienste: zwei Generatoren mit derselben Knoten-ID
    // erzeugen in derselben Millisekunde dieselben IDs.
    let chat = Arc::new(Chat::new(
        Arc::clone(&guilds),
        channels,
        messages,
        auth.ids_shared(),
        events.clone(),
    ));

    let api = rookery_api::router(rookery_api::AppState::new(
        Arc::clone(&auth),
        Arc::clone(&chat),
    ));
    let gateway = rookery_gateway::router(rookery_gateway::GatewayState::new(
        auth,
        guilds,
        events,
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
