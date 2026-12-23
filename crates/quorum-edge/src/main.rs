// SPDX-License-Identifier: AGPL-3.0-only
//! `quorum-edge`: serves the built web client.

use quorum_edge::{Config, Csp, app};
use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    let config = match Config::from_lookup(|key| std::env::var(key).ok()) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("quorum-edge: {error}");
            return ExitCode::from(2);
        }
    };
    let listener = match tokio::net::TcpListener::bind(config.listen).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("quorum-edge: cannot listen on {}: {}", config.listen, error.kind());
            return ExitCode::from(1);
        }
    };
    eprintln!("quorum-edge: serving {} on {}", config.web_root.display(), config.listen);
    let served = axum::serve(listener, app(&config.web_root, &Csp::default()))
        .with_graceful_shutdown(async {
            // Without a handler, wait forever and let the default signal action stop the process.
            if tokio::signal::ctrl_c().await.is_err() {
                std::future::pending::<()>().await;
            }
        })
        .await;
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("quorum-edge: {}", error.kind());
            ExitCode::from(1)
        }
    }
}
