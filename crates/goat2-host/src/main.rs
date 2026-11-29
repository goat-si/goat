//! `goat2-host`: started by GOAT 2's Electron main (lane G), or `goat2-host serve` as this
//! machine's service. See README.md.

use std::io::Read;

use goat2_host::config::Command;
use goat2_host::server::{ALREADY_RUNNING_EXIT, StartError};

fn main() {
    let (cfg, wait) = match Command::from_env_and_args(std::env::args().skip(1)) {
        Ok(Command::Run { cfg, wait }) => (cfg, wait),
        Ok(Command::Version) => {
            println!(
                "{}",
                serde_json::json!({ "version": goat2_host::server::version() })
            );
            return;
        }
        Ok(Command::Status { data_dir }) => {
            let status = goat2_host::server::status(&data_dir);
            println!("{status}");
            std::process::exit(if status["running"] == true { 0 } else { 1 });
        }
        Ok(Command::Stop { data_dir }) => match goat2_host::server::request_stop(&data_dir) {
            Ok(report) => {
                println!("{report}");
                return;
            }
            Err(err) => {
                eprintln!("goat2-host stop: {err}");
                std::process::exit(1);
            }
        },
        Err(err) => {
            eprintln!("goat2-host: {err}");
            std::process::exit(2);
        }
    };
    #[cfg(unix)]
    // SAFETY: setpgid(0, 0) puts this process in its own group so the shell can stop the whole
    // host tree with one signal; no memory is touched.
    unsafe {
        libc::setpgid(0, 0);
    }
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        // host.log and the service log are files: colour only on a terminal.
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("GOAT2_LOG")
                .unwrap_or_else(|_| "info".into()),
        )
        .init();
    let exit_on_stdin_close = cfg.exit_on_stdin_close;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    runtime.block_on(async move {
        let mut waiting = false;
        let running = loop {
            match goat2_host::server::start(cfg.clone()).await {
                Ok(running) => break running,
                Err(err @ StartError::AlreadyRunning { .. }) if wait => {
                    // A service waits for the app-owned host to leave (no restart loop).
                    if !waiting {
                        eprintln!("goat2-host: {err}; waiting for it to stop");
                        waiting = true;
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                }
                Err(err @ StartError::AlreadyRunning { .. }) => {
                    // One server per machine: the caller attaches to the running one.
                    eprintln!("goat2-host: {err}");
                    std::process::exit(ALREADY_RUNNING_EXIT);
                }
                Err(err) => {
                    eprintln!("goat2-host: {err}");
                    std::process::exit(1);
                }
            }
        };
        println!(
            "{}",
            serde_json::to_string(&running.ready).expect("ready line")
        );
        let (stop_tx, mut stop_rx) = tokio::sync::mpsc::unbounded_channel::<&'static str>();
        if exit_on_stdin_close {
            let tx = stop_tx.clone();
            let lifecycle = running.lifecycle.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 256];
                let mut stdin = std::io::stdin();
                while matches!(stdin.read(&mut buf), Ok(n) if n > 0) {}
                // The app went: an owned stop, decided under the lifecycle lock, so a detach that
                // won first keeps the host running and a detach after this is refused.
                if lifecycle.stop_if_owned().is_ok() {
                    let _ = tx.send("stdin closed");
                }
            });
        }
        {
            let tx = stop_tx.clone();
            let lifecycle = running.lifecycle.clone();
            tokio::spawn(async move {
                lifecycle.stopped().await;
                let _ = tx.send("stop requested");
            });
        }
        {
            let tx = stop_tx.clone();
            let lifecycle = running.lifecycle.clone();
            tokio::spawn(async move {
                let _ = tokio::signal::ctrl_c().await;
                // An explicit stop: marked under the lifecycle lock first, so a detach after this
                // point is refused (409) instead of answering 200 for a host that is ending.
                lifecycle.request_stop();
                let _ = tx.send("interrupt");
            });
        }
        #[cfg(unix)]
        {
            let tx = stop_tx.clone();
            let lifecycle = running.lifecycle.clone();
            tokio::spawn(async move {
                if let Ok(mut term) =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                {
                    term.recv().await;
                    lifecycle.request_stop();
                    let _ = tx.send("terminate");
                }
            });
        }
        let why = stop_rx.recv().await.unwrap_or("stopped");
        tracing::info!(why, "shutting down");
        running.shutdown().await;
    });
}
