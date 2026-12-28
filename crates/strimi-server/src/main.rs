use std::{env, process::ExitCode, sync::Arc};

use strimi_server::{
    app::{App, router},
    auth::create_sign_in_code,
    config::Config,
    db::Db,
    signing::rotate_key,
    worker,
};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
};

const HELP: &str = "\
strimi-server [serve] [options]        Run the server
strimi-server sign-in-code NAME        Print a one-time sign-in code
strimi-server rotate-key [--drop-old]  Sign streams with a new key
strimi-server healthcheck              Ask a running server whether it is well

Options (or the environment):
  --bind ADDRESS            STRIMI_BIND, 127.0.0.1:8640
  --data-dir DIR            STRIMI_DATA_DIR, ./data
  --web-dir DIR             STRIMI_WEB_DIR, the web app inside this program
  --public-url URL          STRIMI_PUBLIC_URL
  --media-upstream-url URL  STRIMI_MEDIA_UPSTREAM_URL
  --demo                    STRIMI_DEMO=1, lets anybody in as a guest

Environment only, each also as NAME_FILE:
  STRIMI_MEDIA_UPSTREAM_TOKEN, STRIMI_GATE_SECRET";

type Failure = Box<dyn std::error::Error>;

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("strimi-server: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Failure> {
    let mut args: Vec<String> = env::args().skip(1).collect();
    let command = match args.first() {
        Some(first) if !first.starts_with("--") => args.remove(0),
        _ => "serve".into(),
    };
    if args.iter().any(|arg| arg == "--help") || command == "help" {
        println!("{HELP}");
        return Ok(());
    }
    match command.as_str() {
        "serve" => serve(Config::load(&args)?).await,
        "sign-in-code" => {
            if args.first().is_none_or(|name| name.starts_with("--")) {
                return Err("say who the code is for: strimi-server sign-in-code NAME".into());
            }
            let name = args.remove(0);
            let db = Db::open(&Config::load(&args)?.data_dir)?;
            let code = db.write(move |db| create_sign_in_code(db, &name)).await?;
            println!("{code}");
            Ok(())
        }
        "rotate-key" => {
            let count = args.len();
            args.retain(|arg| arg != "--drop-old");
            let drop_old = args.len() != count;
            let db = Db::open(&Config::load(&args)?.data_dir)?;
            let key = db.write(move |db| rotate_key(db, drop_old)).await?;
            println!("Signing with key {}", key.kid);
            Ok(())
        }
        "healthcheck" => {
            let port = Config::load(&args)?.bind.port();
            let url = format!("http://127.0.0.1:{port}/healthz");
            reqwest::get(url).await?.error_for_status()?;
            Ok(())
        }
        other => Err(format!("unknown command {other}\n\n{HELP}").into()),
    }
}

async fn serve(config: Config) -> Result<(), Failure> {
    let bind = config.bind;
    let app = App::new(config)?;
    let listener = TcpListener::bind(bind).await?;
    println!("Strimi is listening on http://{}", listener.local_addr()?);
    let worker = tokio::spawn(worker::run(Arc::clone(&app)));
    axum::serve(listener, router(app))
        .with_graceful_shutdown(stop_signal())
        .await?;
    worker.abort();
    Ok(())
}

async fn stop_signal() {
    let mut terminate = signal(SignalKind::terminate()).expect("signals are available");
    tokio::select! {
        _ = terminate.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}
