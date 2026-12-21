use clap::Parser;
use tokio::net::TcpListener;
use tracing::{error, info};
use tracing_subscriber::EnvFilter;
use voxloop_server::config::{Cli, Command, ServerConfig, resolve_data_dir};
use voxloop_server::download::download_models;
use voxloop_server::routes::build_router;
use voxloop_server::state::AppState;

#[tokio::main]
async fn main() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("voxloop_server=info,tower_http=info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let cli = Cli::parse();

    let exit_code = match cli.command {
        Some(Command::DownloadModels(args)) => {
            let data_dir = resolve_data_dir(args.data_dir);
            match download_models(&data_dir, args.models).await {
                Ok(()) => 0,
                Err(err) => {
                    error!(error = %err, "model download failed");
                    1
                }
            }
        }
        Some(Command::Serve(serve_args)) => run_server(serve_args).await,
        None => run_server(cli.serve).await,
    };

    if exit_code != 0 {
        std::process::exit(exit_code);
    }
}

async fn run_server(args: voxloop_server::config::ServeArgs) -> i32 {
    let config = ServerConfig::from_serve_args(args);
    let bind_addr = config.bind;
    info!(
        bind = %bind_addr,
        data_dir = %config.data_dir.display(),
        web_dir = ?config.web_dir,
        voice_previews_dir = ?config.voice_previews_dir,
        tts_provider = config.tts_provider.as_str(),
        stt_remote = config.stt_base_url.is_some(),
        stt_model = %config.stt_model,
        auth_enabled = config.token.is_some(),
        "starting voxloop-server"
    );

    let state = match AppState::from_config(config) {
        Ok(s) => s,
        Err(err) => {
            error!(error = %err, "failed to initialize server state");
            return 1;
        }
    };

    let router = build_router(state);
    let listener = match TcpListener::bind(bind_addr).await {
        Ok(l) => l,
        Err(err) => {
            error!(bind = %bind_addr, error = %err, "failed to bind TCP listener");
            return 1;
        }
    };

    info!(addr = %listener.local_addr().unwrap_or(bind_addr), "voxloop-server listening");

    if let Err(err) = axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await
    {
        error!(error = %err, "HTTP server exited with error");
        return 1;
    }

    0
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    info!("shutdown signal received");
}
