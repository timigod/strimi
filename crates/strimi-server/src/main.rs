use std::{
    env,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    process::ExitCode,
    sync::Arc,
    time::Duration,
};

use strimi_server::{
    app::{App, router},
    auth::create_sign_in_code,
    config::{self, Config},
    db::Db,
    migrate_v1,
    signing::rotate_key,
    upstream::Upstream,
    util::{decode_key, upstream_id},
    worker,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    signal::unix::{SignalKind, signal},
    time::timeout,
};

const HELP: &str = "\
strimi-server [serve] [options]        Run the server
strimi-server sign-in-code NAME        Print a one-time sign-in code
    [--upstream-user ID]               for this user of the media server
strimi-server rotate-key [--drop-old]  Sign streams with a new key
strimi-server migrate-v1 --source FILE Bring people over from the first Strimi
    [--dry-run]                        only say what that would do
strimi-server acquire status           Show requests, transfers and disk space
strimi-server retention [--dry-run | --execute]
                                       Plan or run library cleanup
strimi-server probe [--json]           Check configured services with reads only
strimi-server healthcheck              Ask a running server whether it is well

Options (or the environment):
  --bind ADDRESS            STRIMI_BIND, 127.0.0.1:8640
  --data-dir DIR            STRIMI_DATA_DIR, ./data
  --web-dir DIR             STRIMI_WEB_DIR, the web app inside this program
  --public-url URL          STRIMI_PUBLIC_URL
  --media-upstream-url URL  STRIMI_MEDIA_UPSTREAM_URL
  --demo                    STRIMI_DEMO=1, lets anybody in as a guest

Environment only:
  STRIMI_MEDIA_UPSTREAM_USER_ID    whose library people see who are not linked
  STRIMI_REQUIRE_VIEWER_BINDING=1  refuses people who are not linked

Environment only, each also as NAME_FILE:
  STRIMI_MEDIA_UPSTREAM_TOKEN, STRIMI_GATE_SECRET
  STRIMI_PLAYBACK_SECRET           for the plugin that tells what TVs play
  STRIMI_ADMIN_SECRET              for a private admin page, never a browser
  STRIMI_VAPID_PUBLIC_KEY, STRIMI_VAPID_PRIVATE_KEY, STRIMI_VAPID_SUBJECT
                                   for alerts, made and kept when left out
  STRIMI_CREDENTIAL_KEY            32 bytes that seal app sign-ins, made and
                                   kept when left out
  STRIMI_V1_CREDENTIAL_KEY         opens the old reviews for migrate-v1

More than the library, all optional:
  STRIMI_ACQUIRE_CONFIG            path to native acquisition settings
  STRIMI_ACQUIRE_CONFIG_JSON       the same settings as JSON instead
  STRIMI_TV_HOST                   the name TVs connect to, if it is another one
  STRIMI_REQUESTS_URL, STRIMI_REQUESTS_API_KEY
                                   takes requests and knows other titles
  STRIMI_RADARR_URL, STRIMI_RADARR_API_KEY, STRIMI_SONARR_URL,
  STRIMI_SONARR_API_KEY            say how far a download is
  STRIMI_TMDB_API_KEY              other titles and reviews, without requests
  STRIMI_CATALOG_PREFER_TMDB=1     asks TMDB for other titles, with requests too
  STRIMI_MDBLIST_API_KEY           scores
  STRIMI_RATINGS_BRIDGE_URL, STRIMI_REVIEWS_BRIDGE_URL,
  STRIMI_DIARY_SYNC_BRIDGE_URL, STRIMI_BRIDGE_SECRET
                                   services of your own for the same
  STRIMI_UNWATCHED_REQUEST_LIMIT   titles somebody may have waiting, 5
  STRIMI_RATE_LIMIT                writes a minute from one address, 240 or
                                   0 for no limit

Acquisition settings
  Set STRIMI_ACQUIRE_CONFIG to a JSON file path or STRIMI_ACQUIRE_CONFIG_JSON
  to the JSON itself. Use only one. The required roots object looks like this
  {\"roots\":{\"movies_dir\":\"/media/movies\",\"tv_dir\":\"/media/tv\",\"staging_dir\":\"/media/staging\"}}
  Use separate absolute folders on the same filesystem.

  Optional sections and the fields each needs
    feeds[]   id, name, protocol (newznab or torznab), url. api_key is optional.
    sabnzbd   url, api_key, complete_dir
    debrid    provider (torbox), url (HTTPS), api_key, download_dir
  Keep download folders separate from the library. Subtitles and retention
  have defaults. Run strimi-server acquire status to check the setup.";

type Failure = Box<dyn std::error::Error>;
const HEALTH_TIMEOUT: Duration = Duration::from_secs(4);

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
        "probe" => {
            args.retain(|arg| arg != "--json");
            let result = match Config::load(&args) {
                Ok(config) => strimi_server::acquire::probe(config).await,
                Err(_) => {
                    eprintln!("probe failed: configuration: invalid_config");
                    serde_json::json!({"ok":false,"checks":[{"name":"configuration","ok":false,"reason":"invalid_config"}]})
                }
            };
            println!("{result}");
            if result["ok"] == true {
                Ok(())
            } else {
                Err("service probe failed".into())
            }
        }
        "serve" => serve(Config::load(&args)?).await,
        "acquire" | "retention" => {
            let execute = if command == "acquire" {
                if args.first().map(String::as_str) != Some("status") {
                    return Err("use acquire status".into());
                }
                args.remove(0);
                None
            } else {
                let run = args
                    .iter()
                    .position(|v| v == "--execute" || v == "--dry-run")
                    .map(|i| args.remove(i));
                Some(run.as_deref() == Some("--execute"))
            };
            let result = strimi_server::acquire::cli(Config::load(&args)?, execute).await?;
            println!("{result}");
            Ok(())
        }
        "sign-in-code" => {
            if args.first().is_none_or(|name| name.starts_with("--")) {
                return Err("say who the code is for: strimi-server sign-in-code NAME".into());
            }
            let name = args.remove(0);
            let user = take_option(&mut args, "--upstream-user")?
                .map(|text| upstream_id(&text).ok_or("--upstream-user is not a user id"))
                .transpose()?;
            let config = Config::load(&args)?;
            if let (Some(user), Some(upstream)) = (&user, config.upstream) {
                Upstream::new(upstream)?.require_user(user).await?;
            }
            let db = Db::open(&config.data_dir)?;
            let code = db
                .write(move |db| create_sign_in_code(db, &name, user.as_deref()))
                .await?;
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
        "migrate-v1" => {
            let source = take_option(&mut args, "--source")?
                .ok_or("say where the old database is: --source FILE")?;
            let count = args.len();
            args.retain(|arg| arg != "--dry-run");
            let dry_run = args.len() != count;
            let config = Config::load(&args)?;
            let (data_dir, login_key) = (config.data_dir, config.services.credential_key);
            let review_key = config::secret("STRIMI_V1_CREDENTIAL_KEY")?
                .map(|key| decode_key(&key).ok_or("STRIMI_V1_CREDENTIAL_KEY is not a key"))
                .transpose()?;
            let summary =
                migrate_v1::run(source.as_ref(), &data_dir, dry_run, review_key, login_key).await?;
            println!("{}", serde_json::to_string_pretty(&summary)?);
            Ok(())
        }
        "healthcheck" => {
            let bind = Config::load(&args)?.bind;
            timeout(HEALTH_TIMEOUT, healthcheck(bind)).await??;
            Ok(())
        }
        other => Err(format!("unknown command {other}\n\n{HELP}").into()),
    }
}

/// Takes `--name VALUE` or `--name=VALUE` out of the arguments.
fn take_option(args: &mut Vec<String>, name: &str) -> Result<Option<String>, Failure> {
    let given = |arg: &String| arg.split('=').next() == Some(name);
    let Some(at) = args.iter().position(given) else {
        return Ok(None);
    };
    let arg = args.remove(at);
    if let Some((_, value)) = arg.split_once('=') {
        return Ok(Some(value.to_owned()));
    }
    if at == args.len() {
        return Err(format!("{name} needs a value").into());
    }
    Ok(Some(args.remove(at)))
}

async fn serve(config: Config) -> Result<(), Failure> {
    let bind = config.bind;
    let app = App::new(config)?;
    let listener = TcpListener::bind(bind).await?;
    println!("Strimi is listening on http://{}", listener.local_addr()?);
    let worker = tokio::spawn(worker::run(Arc::clone(&app)));
    axum::serve(
        listener,
        router(app).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(stop_signal())
    .await?;
    worker.abort();
    Ok(())
}

/// Plain HTTP over this machine's own loopback. An HTTP client would first
/// load certificates, which a minimal image may not have.
async fn healthcheck(bind: SocketAddr) -> Result<(), Failure> {
    let ip = match bind.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => Ipv4Addr::LOCALHOST.into(),
        IpAddr::V6(ip) if ip.is_unspecified() => Ipv6Addr::LOCALHOST.into(),
        ip => ip,
    };
    let mut stream = TcpStream::connect((ip, bind.port())).await?;
    let request = "GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    stream.write_all(request.as_bytes()).await?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await?;
    if !answer.starts_with("HTTP/1.1 200 ") {
        let status = answer.lines().next().unwrap_or("nothing");
        return Err(format!("the server answered {status}").into());
    }
    Ok(())
}

async fn stop_signal() {
    let mut terminate = signal(SignalKind::terminate()).expect("signals are available");
    tokio::select! {
        _ = terminate.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}
