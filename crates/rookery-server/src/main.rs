//! Startet REST-API und Gateway.
//!
//! Beides in einem Prozess, und das ist in dieser Stufe keine Bequemlichkeit,
//! sondern notwendig: der Speicher liegt im Arbeitsspeicher, also muessen
//! beide Haelften denselben benutzen. Ein Gateway in einem eigenen Prozess
//! koennte kein Token pruefen, das die API ausgegeben hat.
//!
//! Mit Postgres und Redis faellt dieser Grund weg, und dann trennen sich die
//! beiden — der Zuschnitt in zwei Kisten mit je eigenem Router ist schon so,
//! dass dafuer nur diese Datei aufgeteilt werden muss.

#![forbid(unsafe_code)]

use std::future::IntoFuture as _;
use std::process::ExitCode;
use std::sync::Arc;

use futures_util::future::FutureExt as _;

use rookery_auth::password::Passwords;
use rookery_auth::store::{MemorySessionStore, MemoryUserStore};
use rookery_auth::{Auth, SystemClock};
use rookery_core::{telemetry, Config};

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
    let auth = Arc::new(Auth::new(
        Arc::new(MemoryUserStore::new()),
        Arc::new(MemorySessionStore::new()),
        SystemClock,
        Passwords::new(),
        cfg.node_id,
        cfg.session_ttl,
    )?);

    let api = rookery_api::router(rookery_api::AppState::new(Arc::clone(&auth)));
    let gateway = rookery_gateway::router(rookery_gateway::GatewayState::new(
        auth,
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
