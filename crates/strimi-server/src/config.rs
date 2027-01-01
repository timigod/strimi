use std::{collections::HashMap, env, fs, net::SocketAddr, path::PathBuf};

use url::Url;

use crate::util::{decode_key, upstream_id};

#[derive(Clone)]
pub struct Config {
    pub bind: SocketAddr,
    pub data_dir: PathBuf,
    /// Serves the web app from here in place of the copy inside the program.
    pub web_dir: Option<PathBuf>,
    pub upstream: Option<UpstreamConfig>,
    /// Shared with the reverse proxy. Without it the gate refuses everybody.
    pub gate_secret: Option<String>,
    /// Shared with the plugin on the media server that tells what TVs play.
    /// Without it nobody is listened to.
    pub playback_secret: Option<String>,
    /// The address people use. HTTPS here makes the session cookie `Secure`.
    pub public_url: Option<Url>,
    /// Lets anybody open a guest session. For local demos only.
    pub demo: bool,
    /// Refuses people who are nobody on the media server, in place of showing
    /// them the shared user's library.
    pub require_viewer_binding: bool,
    /// Lets a private admin page in as the owner. Without it only the owner's
    /// own session gets in there.
    pub admin_secret: Option<String>,
    /// The keys alerts are signed with. Left out, Strimi makes a pair and keeps it.
    pub vapid: Option<VapidConfig>,
    /// Who a push service can write to about the alerts it is sent.
    pub vapid_subject: Option<String>,
    /// Sends every alert to this server in place of its push service. For tests.
    pub push_relay: Option<Url>,
    pub services: Services,
    /// Native acquisition is enabled when this is set by JSON configuration.
    pub acquire: Option<strimi_acquire::AcquireConfig>,
}

/// Something that must not be shown, even when all of the settings are.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret<T = String>(pub T);

impl<T> std::fmt::Debug for Secret<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("(secret)")
    }
}

/// Another program Strimi may ask, and the key it wants.
#[derive(Clone, Debug)]
pub struct ServiceConfig {
    pub base: Url,
    pub key: Secret,
}

/// Everything beyond the media server. Strimi works without any of it, and only
/// offers what is set up.
#[derive(Clone, Debug)]
pub struct Services {
    /// The host name TVs connect to, when it is not the public one.
    pub tv_host: Option<String>,
    pub tmdb_key: Option<Secret>,
    /// Asks TMDB for the catalog even when the program that takes requests
    /// knows it too.
    pub prefer_tmdb: bool,
    /// Takes requests, and knows the catalog.
    pub requests: Option<ServiceConfig>,
    /// Fetches films.
    pub movies: Option<ServiceConfig>,
    /// Fetches shows.
    pub shows: Option<ServiceConfig>,
    pub ratings_bridge: Option<Url>,
    pub reviews_bridge: Option<Url>,
    pub diary_bridge: Option<Url>,
    /// Sent to all three bridges, and to nobody else.
    pub bridge_secret: Option<Secret>,
    pub mdblist_key: Option<Secret>,
    /// Seals the app passwords. Left out, Strimi makes one and keeps it.
    pub credential_key: Option<Secret<[u8; 32]>>,
    /// How many titles somebody can ask for before they start watching one.
    pub unwatched_limit: u32,
    /// Writes per minute from one address to each group of routes. Zero is no limit.
    pub rate_limit: u32,
    /// Where the catalog and its pictures come from.
    pub pictures_url: Url,
    pub tmdb_url: Url,
    /// Where the scores are. Only tests change this.
    pub mdblist_url: Url,
}

impl Default for Services {
    fn default() -> Self {
        let known = |url: &str| Url::parse(url).expect("a fixed address is a good one");
        Self {
            tv_host: None,
            tmdb_key: None,
            prefer_tmdb: false,
            requests: None,
            movies: None,
            shows: None,
            ratings_bridge: None,
            reviews_bridge: None,
            diary_bridge: None,
            bridge_secret: None,
            mdblist_key: None,
            credential_key: None,
            unwatched_limit: 5,
            rate_limit: 240,
            tmdb_url: known("https://api.themoviedb.org/3/"),
            pictures_url: known("https://image.tmdb.org/t/p/"),
            mdblist_url: known("https://api.mdblist.com/"),
        }
    }
}

impl Services {
    fn load() -> Result<Self, String> {
        let known = Self::default();
        let services = Self {
            tv_host: plain("STRIMI_TV_HOST").map(host).transpose()?,
            tmdb_key: secret("STRIMI_TMDB_API_KEY")?.map(Secret),
            prefer_tmdb: env::var("STRIMI_CATALOG_PREFER_TMDB").is_ok_and(|value| value == "1"),
            requests: service("STRIMI_REQUESTS")?,
            movies: service("STRIMI_RADARR")?,
            shows: service("STRIMI_SONARR")?,
            ratings_bridge: address("STRIMI_RATINGS_BRIDGE_URL")?,
            reviews_bridge: address("STRIMI_REVIEWS_BRIDGE_URL")?,
            diary_bridge: address("STRIMI_DIARY_SYNC_BRIDGE_URL")?,
            bridge_secret: secret("STRIMI_BRIDGE_SECRET")?.map(Secret),
            mdblist_key: secret("STRIMI_MDBLIST_API_KEY")?.map(Secret),
            credential_key: secret("STRIMI_CREDENTIAL_KEY")?
                .map(|key| {
                    let key = decode_key(&key)
                        .ok_or("STRIMI_CREDENTIAL_KEY must be 32 bytes in hex or base64")?;
                    Ok::<_, String>(Secret(key))
                })
                .transpose()?,
            unwatched_limit: number("STRIMI_UNWATCHED_REQUEST_LIMIT", 1..=1000)?.unwrap_or(5),
            rate_limit: number("STRIMI_RATE_LIMIT", 0..=1_000_000)?.unwrap_or(240),
            tmdb_url: address("STRIMI_TMDB_URL")?.unwrap_or(known.tmdb_url),
            pictures_url: address("STRIMI_PICTURES_URL")?.unwrap_or(known.pictures_url),
            ..Self::default()
        };
        let bridges = [
            &services.ratings_bridge,
            &services.reviews_bridge,
            &services.diary_bridge,
        ];
        if services.bridge_secret.is_none() && bridges.iter().any(|bridge| bridge.is_some()) {
            return Err("STRIMI_BRIDGE_SECRET is not set, and a bridge needs it".into());
        }
        Ok(services)
    }
}

/// A P-256 key pair in base64url: the open point, and the secret number.
#[derive(Clone)]
pub struct VapidConfig {
    pub public_key: String,
    pub private_key: String,
}

impl std::fmt::Debug for VapidConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VapidConfig")
            .field("public_key", &self.public_key)
            .finish_non_exhaustive()
    }
}

#[derive(Clone)]
pub struct UpstreamConfig {
    pub base: Url,
    pub token: String,
    /// Whose library people see who are not linked to a user of their own.
    pub user_id: Option<String>,
}

impl std::fmt::Debug for UpstreamConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpstreamConfig")
            .field("base", &self.base.as_str())
            .finish_non_exhaustive()
    }
}

const OPTIONS: &[(&str, &str)] = &[
    ("bind", "STRIMI_BIND"),
    ("data-dir", "STRIMI_DATA_DIR"),
    ("web-dir", "STRIMI_WEB_DIR"),
    ("public-url", "STRIMI_PUBLIC_URL"),
    ("media-upstream-url", "STRIMI_MEDIA_UPSTREAM_URL"),
];

impl Config {
    /// Reads flags first, then the environment. Secrets are environment only,
    /// because other people on the machine can read a command line.
    pub fn load(args: &[String]) -> Result<Self, String> {
        let mut values = HashMap::new();
        let mut demo = env::var("STRIMI_DEMO").is_ok_and(|value| value == "1");
        for (flag, variable) in OPTIONS {
            if let Ok(value) = env::var(variable) {
                values.insert(*flag, value);
            }
        }
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let name = arg
                .strip_prefix("--")
                .ok_or_else(|| format!("unexpected argument {arg}"))?;
            if name == "demo" {
                demo = true;
                continue;
            }
            let (name, inline) = match name.split_once('=') {
                Some((name, value)) => (name, Some(value.to_owned())),
                None => (name, None),
            };
            let (flag, _) = OPTIONS
                .iter()
                .find(|(flag, _)| *flag == name)
                .ok_or_else(|| format!("unknown option --{name}"))?;
            let value = inline
                .or_else(|| args.next().cloned())
                .ok_or_else(|| format!("--{name} needs a value"))?;
            values.insert(flag, value);
        }

        let mut take = |flag: &str| values.remove(flag).filter(|value| !value.is_empty());
        let bind = take("bind").unwrap_or_else(|| "127.0.0.1:8640".into());
        let public_url = take("public-url")
            .map(|value| parse_url("public-url", &value))
            .transpose()?;
        let upstream = take("media-upstream-url")
            .map(|value| {
                let mut base = parse_url("media-upstream-url", &value)?;
                if !base.path().ends_with('/') {
                    base.set_path(&format!("{}/", base.path()));
                }
                base.set_query(None);
                base.set_fragment(None);
                Ok::<_, String>(UpstreamConfig {
                    base,
                    token: secret("STRIMI_MEDIA_UPSTREAM_TOKEN")?
                        .ok_or("STRIMI_MEDIA_UPSTREAM_TOKEN is not set")?,
                    user_id: env::var("STRIMI_MEDIA_UPSTREAM_USER_ID")
                        .ok()
                        .filter(|value| !value.is_empty())
                        .map(|id| {
                            upstream_id(&id).ok_or("STRIMI_MEDIA_UPSTREAM_USER_ID is not a user id")
                        })
                        .transpose()?,
                })
            })
            .transpose()?;
        Ok(Self {
            bind: bind
                .parse()
                .map_err(|_| format!("--bind {bind} is not an address and port"))?,
            data_dir: take("data-dir").unwrap_or_else(|| "data".into()).into(),
            web_dir: take("web-dir").map(PathBuf::from),
            upstream,
            gate_secret: secret("STRIMI_GATE_SECRET")?,
            playback_secret: secret("STRIMI_PLAYBACK_SECRET")?,
            public_url,
            demo,
            require_viewer_binding: env::var("STRIMI_REQUIRE_VIEWER_BINDING")
                .is_ok_and(|value| value == "1"),
            admin_secret: secret("STRIMI_ADMIN_SECRET")?,
            vapid: match (
                secret("STRIMI_VAPID_PUBLIC_KEY")?,
                secret("STRIMI_VAPID_PRIVATE_KEY")?,
            ) {
                (Some(public_key), Some(private_key)) => Some(VapidConfig {
                    public_key,
                    private_key,
                }),
                (None, None) => None,
                _ => return Err("set both STRIMI_VAPID keys or neither".into()),
            },
            vapid_subject: secret("STRIMI_VAPID_SUBJECT")?
                .map(|subject| {
                    let fits = subject.starts_with("mailto:") || subject.starts_with("https://");
                    fits.then_some(subject)
                        .ok_or("STRIMI_VAPID_SUBJECT must be a mailto: or https: address")
                })
                .transpose()?,
            push_relay: None,
            services: Services::load()?,
            acquire: load_acquire()?,
        })
    }
}

fn load_acquire() -> Result<Option<strimi_acquire::AcquireConfig>, String> {
    let (source, text) = match (
        env::var_os("STRIMI_ACQUIRE_CONFIG"),
        env::var_os("STRIMI_ACQUIRE_CONFIG_JSON"),
    ) {
        (Some(_), Some(_)) => {
            return Err(
                "Set only one of STRIMI_ACQUIRE_CONFIG and STRIMI_ACQUIRE_CONFIG_JSON".into(),
            );
        }
        (Some(path), None) => (
            "STRIMI_ACQUIRE_CONFIG",
            fs::read_to_string(path).map_err(|error| format!("STRIMI_ACQUIRE_CONFIG: {error}"))?,
        ),
        (None, Some(text)) => (
            "STRIMI_ACQUIRE_CONFIG_JSON",
            text.into_string()
                .map_err(|_| "STRIMI_ACQUIRE_CONFIG_JSON needs UTF-8")?,
        ),
        _ => return Ok(None),
    };
    strimi_acquire::AcquireConfig::from_json(&text)
        .map(Some)
        .map_err(|error| format!("Invalid {source} {error}. See strimi-server acquire --help."))
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("bind", &self.bind)
            .field("data_dir", &self.data_dir)
            .field("acquire", &self.acquire.is_some())
            .finish_non_exhaustive()
    }
}

fn plain(name: &str) -> Option<String> {
    let value = env::var(name).ok()?.trim().to_owned();
    (!value.is_empty()).then_some(value)
}

/// `tv.example.com`, with a port if it needs one. People type this on a remote,
/// so it is never a whole address.
fn host(name: String) -> Result<String, String> {
    let whole = Url::parse(&format!("https://{name}/"));
    whole
        .ok()
        .filter(|url| url.path() == "/" && url.username().is_empty() && url.query().is_none())
        .filter(|_| !name.contains(['/', '?', '#', '@']))
        .map(|_| name.to_ascii_lowercase())
        .ok_or_else(|| "STRIMI_TV_HOST must be a host name such as tv.example.com".into())
}

fn number(name: &str, fits: std::ops::RangeInclusive<u32>) -> Result<Option<u32>, String> {
    plain(name)
        .map(|value| {
            let number = value.parse().ok().filter(|number| fits.contains(number));
            number.ok_or_else(|| format!("{name} must be {} to {}", fits.start(), fits.end()))
        })
        .transpose()
}

/// An address that more paths can be joined to.
fn address(name: &str) -> Result<Option<Url>, String> {
    plain(name)
        .map(|value| {
            let mut url = parse_url("url", &value)
                .map_err(|_| format!("{name} must be an http or https address"))?;
            if !url.path().ends_with('/') {
                url.set_path(&format!("{}/", url.path()));
            }
            url.set_query(None);
            url.set_fragment(None);
            Ok(url)
        })
        .transpose()
}

fn service(name: &str) -> Result<Option<ServiceConfig>, String> {
    let (url, key) = (format!("{name}_URL"), format!("{name}_API_KEY"));
    match (address(&url)?, secret(&key)?) {
        (Some(base), Some(key)) => Ok(Some(ServiceConfig {
            base,
            key: Secret(key),
        })),
        (None, None) => Ok(None),
        _ => Err(format!("set both {url} and {key} or neither")),
    }
}

fn parse_url(flag: &str, value: &str) -> Result<Url, String> {
    Url::parse(value)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
        .ok_or_else(|| format!("--{flag} must be an http or https address"))
}

/// Reads `NAME`, or the file named by `NAME_FILE` for container secrets.
pub fn secret(name: &str) -> Result<Option<String>, String> {
    let value = match env::var(format!("{name}_FILE")) {
        Ok(path) if !path.is_empty() => {
            fs::read_to_string(&path).map_err(|error| format!("{name}_FILE: {error}"))?
        }
        _ => env::var(name).unwrap_or_default(),
    };
    let value = value.trim();
    if value.chars().any(|c| !c.is_ascii_graphic() || c == '"') {
        return Err(format!("{name} has characters that a header cannot carry"));
    }
    Ok((!value.is_empty()).then(|| value.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tv_host_is_only_a_name() {
        for (text, expected) in [
            ("S7.example.com", Some("s7.example.com")),
            ("tv.example.com:8443", Some("tv.example.com:8443")),
            ("https://tv.example.com", None),
            ("tv.example.com/path", None),
            ("user@tv.example.com", None),
            ("two words", None),
        ] {
            assert_eq!(host(text.into()).ok().as_deref(), expected, "{text}");
        }
    }

    #[test]
    fn settings_can_be_printed_without_their_secrets() {
        let services = Services {
            bridge_secret: Some(Secret("hush".into())),
            credential_key: Some(Secret([7; 32])),
            movies: Some(ServiceConfig {
                base: Url::parse("http://films/").unwrap(),
                key: Secret("hush".into()),
            }),
            ..Services::default()
        };
        let shown = format!("{services:?}");
        assert!(
            !shown.contains("hush") && !shown.contains("7, 7"),
            "{shown}"
        );
    }
}
