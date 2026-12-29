use std::{collections::HashMap, env, fs, net::SocketAddr, path::PathBuf};

use url::Url;

use crate::util::upstream_id;

#[derive(Clone, Debug)]
pub struct Config {
    pub bind: SocketAddr,
    pub data_dir: PathBuf,
    /// Serves the web app from here in place of the copy inside the program.
    pub web_dir: Option<PathBuf>,
    pub upstream: Option<UpstreamConfig>,
    /// Shared with the reverse proxy. Without it the gate refuses everybody.
    pub gate_secret: Option<String>,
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
        })
    }
}

fn parse_url(flag: &str, value: &str) -> Result<Url, String> {
    Url::parse(value)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
        .ok_or_else(|| format!("--{flag} must be an http or https address"))
}

/// Reads `NAME`, or the file named by `NAME_FILE` for container secrets.
fn secret(name: &str) -> Result<Option<String>, String> {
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
