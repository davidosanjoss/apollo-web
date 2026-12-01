mod blocklist;
mod shield;
pub mod sockets;

use crate::cache::Cache;
use crate::javascript::{NetRequest, NetResponse, RequestKind, StorageWrite};
use apollo_engine::MAX_INPUT_BYTES;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
pub(crate) use blocklist::Blocklist;
use reqwest::{
    Url,
    blocking::Client,
    cookie::{CookieStore, Jar},
    header::{
        AGE, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, HeaderMap, LOCATION, SET_COOKIE,
        VARY,
    },
    redirect::Policy,
};
pub(crate) use shield::{Blocked, Shield, clean_url, update as update_filters};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    io::Read,
    sync::{Arc, Mutex, RwLock},
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(4);
/// Public navigations may cross login domains through several redirects.
const PUBLIC_NAV_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_REDIRECTS: usize = 4;
const MAX_PUBLIC_REDIRECTS: usize = 10;

/// Body and metadata for a POST navigation (form submission).
#[derive(Clone, Debug)]
pub struct Post {
    pub body: String,
    pub content_type: String,
    pub origin: Option<String>,
}
/// `fetch` and `XMLHttpRequest` from scripts.
const SCRIPT_REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_SCRIPT_RESPONSE: usize = 4 * 1024 * 1024;
/// `localStorage` per origin and cookies set by scripts per site.
const MAX_SITE_BYTES: usize = 5 * 1024 * 1024;
const MAX_SITE_COOKIES: usize = 180;
const MAX_SITES: usize = 512;
const SCRIPT_MIMES: &[&str] = &[
    "text/javascript",
    "application/javascript",
    "application/x-javascript",
    "text/ecmascript",
    "application/ecmascript",
];

/// What scripts of one origin keep in a workspace: cookies written through
/// `document.cookie` and `localStorage`. Both live in memory until the
/// browser closes or the workspace's cookies are cleared. Cookies set by
/// scripts are also added to the workspace's first-party cookie jar so
/// same-origin and first-party requests carry them, while HTTP cookies are
/// never exposed back to scripts.
#[derive(Default)]
struct SiteData {
    cookies: BTreeMap<String, String>,
    storage: BTreeMap<String, String>,
}

impl SiteData {
    fn bytes(&self) -> usize {
        self.storage
            .iter()
            .chain(&self.cookies)
            .map(|(key, value)| key.len() + value.len())
            .sum()
    }
}

/// Validates a cookie written through `document.cookie` before storing it
/// in the first-party jar: strips `HttpOnly`, rejects control characters,
/// and restricts `Domain` to the page's host or a first-party parent domain.
fn sanitize_script_cookie(raw: &str, url: &Url) -> Option<String> {
    if raw.len() > 4096 || raw.chars().any(char::is_control) {
        return None;
    }
    let mut parts = raw.split(';');
    let pair = parts.next()?.trim();
    if pair.is_empty() {
        return None;
    }
    let mut clean = vec![pair.to_owned()];
    for attribute in parts {
        let trimmed = attribute.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (key, value) = trimmed.split_once('=').unwrap_or((trimmed, ""));
        let key = key.trim().to_ascii_lowercase();
        if key == "httponly" {
            continue;
        }
        if key == "domain" {
            let domain = value.trim().trim_start_matches('.').to_ascii_lowercase();
            let host = url.host_str()?.to_ascii_lowercase();
            if domain.is_empty() || (host != domain && !host.ends_with(&format!(".{domain}"))) {
                return None;
            }
            if let Ok(candidate) = Url::parse(&format!("https://{domain}/"))
                && shield::third_party(&candidate, url)
            {
                return None;
            }
        }
        clean.push(trimmed.to_owned());
    }
    Some(clean.join("; "))
}

/// Request headers scripts may not set, as in browsers, plus cookies.
fn forbidden_header(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("proxy-")
        || name.starts_with("sec-")
        || matches!(
            name.as_str(),
            "accept-charset"
                | "accept-encoding"
                | "access-control-request-headers"
                | "access-control-request-method"
                | "connection"
                | "content-length"
                | "cookie"
                | "cookie2"
                | "date"
                | "dnt"
                | "expect"
                | "host"
                | "keep-alive"
                | "origin"
                | "referer"
                | "te"
                | "trailer"
                | "transfer-encoding"
                | "upgrade"
                | "user-agent"
                | "via"
        )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Loopback,
    Public,
}

impl Mode {
    pub fn parse(self, address: &str) -> Result<Url, String> {
        if address.len() > 8192 {
            return Err("Endereço acima do limite de 8192 bytes.".into());
        }
        let mut url = Url::parse(address).map_err(|error| error.to_string())?;
        if !url.username().is_empty() || url.password().is_some() {
            return Err("Endereços com credenciais não são permitidos.".into());
        }
        let allowed = match self {
            Self::Loopback => {
                matches!(url.scheme(), "http" | "https")
                    && url
                        .host_str()
                        .and_then(|host| {
                            host.trim_matches(['[', ']'])
                                .parse::<std::net::IpAddr>()
                                .ok()
                        })
                        .is_some_and(|ip| ip.is_loopback())
            }
            Self::Public => {
                url.scheme() == "https"
                    && url.port_or_known_default() == Some(443)
                    && url.domain().is_some_and(public_name)
            }
        };
        if !allowed {
            return Err(match self {
                Self::Loopback => "Use um IP de loopback neste modo. Para abrir sites públicos, inicie com window-web.",
                Self::Public => "Use HTTPS em um domínio público na porta 443.",
            }
            .into());
        }
        url.set_fragment(None);
        Ok(url)
    }

    pub fn resolve_link(self, base: &Url, target: &str) -> Result<Url, String> {
        if self == Self::Loopback {
            return self.resolve(base, target);
        }
        let joined = base.join(target).map_err(|error| error.to_string())?;
        let url = self.parse(joined.as_str())?;
        if base.host_str() != Some("www.bing.com")
            || base.path() != "/search"
            || url.origin() != base.origin()
            || url.path() != "/ck/a"
        {
            return Ok(url);
        }

        // Bing embeds the destination in clicked search results. Treat it like
        // a direct link, through the same URL and DNS checks as other links.
        let invalid = || "O resultado do Bing não contém um endereço válido.".to_owned();
        let encoded = url
            .query_pairs()
            .find_map(|(name, value)| (name == "u").then_some(value))
            .ok_or_else(invalid)?;
        let encoded = encoded.strip_prefix("a1").ok_or_else(invalid)?;
        let decoded = URL_SAFE_NO_PAD
            .decode(encoded.trim_end_matches('='))
            .map_err(|_| invalid())?;
        let address = std::str::from_utf8(&decoded).map_err(|_| invalid())?;
        self.parse(address)
    }

    /// Resolves a stylesheet, image or script reference. The loopback test mode
    /// keeps every request on the document origin. The public mode accepts any
    /// public HTTPS origin, which the shield and the cookie policy then filter.
    pub fn subresource(self, base: &Url, target: &str) -> Result<Url, String> {
        match self {
            Self::Loopback => self.resolve(base, target),
            Self::Public => self.parse(
                base.join(target)
                    .map_err(|error| error.to_string())?
                    .as_str(),
            ),
        }
    }

    /// Resolves a redirect or form navigation target. Loopback stays on one
    /// origin; the public Web may follow HTTPS redirects across public domains.
    pub fn redirect(self, base: &Url, target: &str) -> Result<Url, String> {
        match self {
            Self::Loopback => self.resolve(base, target),
            Self::Public => self.parse(
                base.join(target)
                    .map_err(|error| error.to_string())?
                    .as_str(),
            ),
        }
    }

    pub fn resolve(self, base: &Url, target: &str) -> Result<Url, String> {
        let next = base.join(target).map_err(|error| error.to_string())?;
        let next = self.parse(next.as_str())?;
        if next.origin() != base.origin() {
            return Err("Esta navegação exige a mesma origem.".into());
        }
        Ok(next)
    }
}

fn public_name(host: &str) -> bool {
    let host = host.trim_end_matches('.');
    host.split_once('.')
        .is_some_and(|(label, _)| !label.is_empty())
        && ![
            ".localhost",
            ".local",
            ".internal",
            ".home.arpa",
            ".test",
            ".invalid",
            ".onion",
        ]
        .iter()
        .any(|suffix| host.ends_with(suffix))
}

struct PublicDns;

impl reqwest::dns::Resolve for PublicDns {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            if !public_name(name.as_str()) {
                return Err(std::io::Error::other("Domínio local bloqueado.").into());
            }
            // A trailing dot prevents the system resolver from applying search suffixes.
            let domain = format!("{}.", name.as_str().trim_end_matches('.'));
            let addresses = tokio::net::lookup_host((domain, 443)).await?;
            let accepted: Vec<_> = addresses
                .filter(|address| public_ip(address.ip()))
                .collect();
            if accepted.is_empty() {
                return Err(
                    std::io::Error::other("Domínio sem endereço público permitido.").into(),
                );
            }
            let result: reqwest::dns::Addrs = Box::new(accepted.into_iter());
            Ok(result)
        })
    }
}

fn public_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(ip) => !matches!(
            ip.octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
        ),
        std::net::IpAddr::V6(ip) => {
            let [first, second, ..] = ip.segments();
            (0x2000..=0x3fff).contains(&first)
                && !matches!(
                    (first, second),
                    (0x2001, 0..=0x01ff | 0x0db8) | (0x2002 | 0x3fff, _)
                )
        }
    }
}

fn attachment(headers: &HeaderMap) -> bool {
    headers.get_all(CONTENT_DISPOSITION).iter().any(|value| {
        value
            .to_str()
            .ok()
            .and_then(|value| value.split(';').next())
            .is_none_or(|value| !value.trim().eq_ignore_ascii_case("inline"))
    })
}

#[derive(Clone)]
struct Connection {
    client: Client,
    /// Requests to third parties never read or store cookies.
    anonymous: Client,
    cookies: Arc<Jar>,
}

impl Connection {
    fn new(mode: Mode) -> Result<Self, String> {
        let cookies = Arc::new(Jar::default());
        let builder = || {
            let builder = Client::builder()
                .no_proxy()
                .redirect(Policy::none())
                .user_agent(crate::javascript::USER_AGENT)
                .connect_timeout(TIMEOUT);
            if mode == Mode::Public {
                builder.dns_resolver(Arc::new(PublicDns))
            } else {
                builder
            }
        };
        let client = builder()
            .cookie_provider(cookies.clone())
            .build()
            .map_err(|error| error.to_string())?;
        let anonymous = builder().build().map_err(|error| error.to_string())?;
        Ok(Self {
            client,
            anonymous,
            cookies,
        })
    }
}

pub struct Session {
    mode: Mode,
    blocklist: Arc<Blocklist>,
    shield: Option<Arc<Shield>>,
    connection: RwLock<Connection>,
    cache: Option<Cache>,
    quota: Mutex<u64>,
    navigation: Mutex<()>,
    memory: Mutex<MemoryCache>,
    sites: Mutex<HashMap<String, SiteData>>,
}

impl Session {
    #[cfg(test)]
    pub fn new(cache: Option<Cache>, quota: u64, memory: u64) -> Result<Self, String> {
        Self::with_mode(cache, quota, memory, Mode::Loopback, Arc::default())
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn with_mode(
        cache: Option<Cache>,
        quota: u64,
        memory: u64,
        mode: Mode,
        blocklist: Arc<Blocklist>,
    ) -> Result<Self, String> {
        let session = Self {
            mode,
            blocklist,
            shield: None,
            connection: RwLock::new(Connection::new(mode)?),
            cache,
            quota: Mutex::new(quota),
            navigation: Mutex::new(()),
            memory: Mutex::new(MemoryCache {
                quota: memory,
                entries: VecDeque::new(),
            }),
            sites: Mutex::new(HashMap::new()),
        };
        session.set_quota(quota)?;
        Ok(session)
    }

    /// Enables ad and tracker blocking for subresources of this session.
    pub fn with_shield(mut self, shield: Arc<Shield>) -> Self {
        self.shield = Some(shield);
        self
    }

    /// Returns the shield category that blocks this subresource, if any.
    pub fn blocked(
        &self,
        origin: &Url,
        url: &Url,
        kind: apollo_engine::layout::assets::ResourceKind,
    ) -> Option<shield::Category> {
        self.shield.as_ref()?.check(url, origin, kind)
    }

    /// Checks a WebSocket address from `origin` like a script request: the
    /// same URL rules as `fetch` (public HTTPS origins on port 443, or the
    /// page origin in loopback mode), the user's blocklist, the shield, and
    /// DNS answers limited to public addresses. Returns the `ws`/`wss` URL
    /// and the addresses to connect to.
    pub fn websocket_target(
        &self,
        origin: &Url,
        address: &str,
        protect: bool,
        blocked: &mut Blocked,
    ) -> Result<(Url, Vec<std::net::SocketAddr>), String> {
        let joined = origin.join(address).map_err(|error| error.to_string())?;
        let secure = match joined.scheme() {
            "wss" | "https" => true,
            "ws" | "http" => false,
            _ => return Err("WebSocket exige ws: ou wss:.".into()),
        };
        let mut http = joined.clone();
        http.set_scheme(if secure { "https" } else { "http" })
            .map_err(|()| "Endereço WebSocket inválido.".to_owned())?;
        let http = self.mode.subresource(origin, http.as_str())?;
        self.blocklist.check(&http)?;
        if protect
            && let Some(category) = self
                .shield
                .as_ref()
                .and_then(|shield| shield.check_type(&http, origin, "websocket"))
        {
            blocked.add(category);
            return Err("Bloqueado pelo escudo.".into());
        }
        let host = http.host_str().ok_or("Endereço sem host.")?.to_owned();
        let port = http.port_or_known_default().ok_or("Endereço sem porta.")?;
        let addresses: Vec<std::net::SocketAddr> = match self.mode {
            Mode::Loopback => {
                let ip = host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .map_err(|_| "Use um IP de loopback.".to_owned())?;
                vec![std::net::SocketAddr::new(ip, port)]
            }
            Mode::Public => {
                use std::net::ToSocketAddrs;
                if !public_name(&host) {
                    return Err("Domínio local bloqueado.".into());
                }
                // A trailing dot keeps the resolver from applying search suffixes.
                (format!("{}.", host.trim_end_matches('.')), port)
                    .to_socket_addrs()
                    .map_err(|error| error.to_string())?
                    .filter(|address| public_ip(address.ip()))
                    .take(8)
                    .collect()
            }
        };
        if addresses.is_empty() {
            return Err("Domínio sem endereço público permitido.".into());
        }
        let mut url = http;
        url.set_scheme(if secure { "wss" } else { "ws" })
            .map_err(|()| "Endereço WebSocket inválido.".to_owned())?;
        Ok((url, addresses))
    }

    /// Element-hiding selectors for a page, from the shield's cosmetic rules.
    pub fn hidden_selectors(&self, url: &Url, classes: &[String], ids: &[String]) -> Vec<String> {
        self.shield
            .as_ref()
            .map_or_else(Vec::new, |shield| shield.hidden(url, classes, ids))
    }

    pub fn clear_cookies(&self) -> Result<(), String> {
        if let Ok(mut sites) = self.sites.lock() {
            sites.clear();
        }
        let replacement = Connection::new(self.mode)?;
        let mut current = self.connection.write().map_err(|error| error.to_string())?;
        *current = replacement;
        Ok(())
    }

    pub fn set_quota(&self, quota: u64) -> Result<u64, String> {
        let mut current = self.quota.lock().map_err(|error| error.to_string())?;
        *current = quota;
        self.cache
            .as_ref()
            .map_or(Ok(0), |cache| cache.set_quota(quota))
            .map_err(|error| error.to_string())
    }

    pub fn set_memory_quota(&self, quota: u64) {
        if let Ok(mut cache) = self.memory.lock() {
            cache.quota = quota;
            cache.trim(quota);
        }
    }

    pub fn clear_memory(&self) -> u64 {
        self.memory.lock().map_or(0, |mut cache| {
            let bytes = cache.bytes();
            cache.entries = VecDeque::new();
            bytes
        })
    }

    pub fn memory_bytes(&self) -> u64 {
        self.memory.lock().map_or(0, |cache| cache.bytes())
    }

    pub fn disk_bytes(&self) -> Result<u64, String> {
        let quota = self.quota.lock().map_err(|error| error.to_string())?;
        self.cache
            .as_ref()
            .map_or(Ok(0), |cache| cache.trim(*quota))
            .map_err(|error| error.to_string())
    }

    pub fn resource(
        &self,
        origin: &Url,
        mut url: Url,
        kind: apollo_engine::layout::assets::ResourceKind,
        deadline: Instant,
        limit: usize,
        protect: bool,
    ) -> Result<Vec<u8>, String> {
        use apollo_engine::layout::assets::ResourceKind;
        let connection = self
            .connection
            .read()
            .map_err(|error| error.to_string())?
            .clone();
        let mimes: &[&str] = match kind {
            ResourceKind::Css => &["text/css"],
            ResourceKind::Image => &["image/png", "image/jpeg", "image/jpg", "image/svg+xml"],
            ResourceKind::Script => SCRIPT_MIMES,
        };
        for _ in 0..=MAX_REDIRECTS {
            url = self.mode.subresource(origin, url.as_str())?;
            self.blocklist.check(&url)?;
            if protect && self.blocked(origin, &url, kind).is_some() {
                return Err("Bloqueado pelo escudo.".into());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            // First-party requests share the cookie jar with navigations, so they
            // take the navigation lock like `fetch`. Third-party requests run
            // without cookies and in parallel.
            let (client, _navigation) = if shield::third_party(&url, origin) {
                (&connection.anonymous, None)
            } else {
                let guard = self.navigation.lock().map_err(|error| error.to_string())?;
                (&connection.client, Some(guard))
            };
            let response = client
                .get(url.clone())
                .timeout(remaining)
                .send()
                .map_err(|error| error.without_url().to_string())?;
            if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                if kind == ResourceKind::Script {
                    return Err("Scripts externos exigem a URL final, sem redirecionamento.".into());
                }
                let location = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .ok_or("Location inválido.")?;
                url = self.mode.subresource(&url, location)?;
                continue;
            }
            if attachment(response.headers()) {
                return Err("Downloads estão indisponíveis.".into());
            }
            let accepted = response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.split(';').next())
                .is_some_and(|value| {
                    mimes
                        .iter()
                        .any(|mime| value.trim().eq_ignore_ascii_case(mime))
                });
            if response.status().as_u16() != 200
                || !accepted
                || response
                    .content_length()
                    .is_some_and(|length| length > limit as u64)
            {
                return Err("Subrecurso recusado.".into());
            }
            let mut body = Vec::new();
            response
                .take(limit as u64 + 1)
                .read_to_end(&mut body)
                .map_err(|error| error.to_string())?;
            if body.len() > limit {
                return Err("Subrecurso acima do limite.".into());
            }
            return Ok(body);
        }
        Err("Subrecurso expirado ou com redirecionamentos demais.".into())
    }

    /// Cookies and `localStorage` that scripts of `url` kept in this workspace.
    pub fn script_data(&self, url: &Url) -> (String, BTreeMap<String, String>) {
        let key = url.origin().ascii_serialization();
        let Ok(sites) = self.sites.lock() else {
            return Default::default();
        };
        sites.get(&key).map_or_else(Default::default, |site| {
            let cookies = site
                .cookies
                .iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect::<Vec<_>>()
                .join("; ");
            (cookies, site.storage.clone())
        })
    }

    /// Stores what scripts of `url` wrote, within the per-site budget, and
    /// syncs script-set cookies into the workspace's first-party cookie jar.
    pub fn store_script_data(&self, url: &Url, cookies: &[String], storage: &[StorageWrite]) {
        if cookies.is_empty() && storage.is_empty() {
            return;
        }
        let jar = (!cookies.is_empty())
            .then(|| {
                self.connection
                    .read()
                    .ok()
                    .map(|connection| connection.cookies.clone())
            })
            .flatten();
        let key = url.origin().ascii_serialization();
        let Ok(mut sites) = self.sites.lock() else {
            return;
        };
        if !sites.contains_key(&key) && sites.len() >= MAX_SITES {
            return;
        }
        let site = sites.entry(key).or_default();
        for cookie in cookies {
            let Some(sanitized) = sanitize_script_cookie(cookie, url) else {
                continue;
            };
            let mut parts = sanitized.split(';');
            let pair = parts.next().unwrap_or_default();
            let (name, value) = pair.split_once('=').unwrap_or(("", pair));
            let (name, value) = (name.trim().to_owned(), value.trim().to_owned());
            let expired = parts.any(|attribute| {
                let (key, value) = attribute.split_once('=').unwrap_or((attribute, ""));
                let key = key.trim();
                (key.eq_ignore_ascii_case("max-age")
                    && value.trim().parse::<i64>().is_ok_and(|age| age <= 0))
                    || (key.eq_ignore_ascii_case("expires") && value.trim().contains("1970"))
            });
            if expired {
                site.cookies.remove(&name);
                if let Some(jar) = &jar {
                    jar.add_cookie_str(&sanitized, url);
                }
            } else if site.cookies.len() < MAX_SITE_COOKIES || site.cookies.contains_key(&name) {
                site.cookies.insert(name, value);
                if let Some(jar) = &jar {
                    jar.add_cookie_str(&sanitized, url);
                }
            }
        }
        for write in storage {
            match write {
                StorageWrite::Set(key, value) => {
                    let old = site.storage.insert(key.clone(), value.clone());
                    if site.bytes() > MAX_SITE_BYTES {
                        match old {
                            Some(old) => site.storage.insert(key.clone(), old),
                            None => site.storage.remove(key),
                        };
                    }
                }
                StorageWrite::Remove(key) => {
                    site.storage.remove(key);
                }
                StorageWrite::Clear => site.storage.clear(),
            }
        }
    }

    /// Carries out a request a script of `origin` made: a script, image or
    /// stylesheet through the same rules as the page's own, or a `fetch`.
    /// Blocked requests are counted in `blocked`.
    pub fn script_request(
        &self,
        origin: &Url,
        request: &NetRequest,
        protect: bool,
        blocked: &mut Blocked,
    ) -> NetResponse {
        use apollo_engine::layout::assets::ResourceKind;
        let result = (|| {
            let url = self.mode.subresource(origin, &request.url)?;
            let kind = match request.kind {
                RequestKind::Script => ResourceKind::Script,
                RequestKind::Image => ResourceKind::Image,
                RequestKind::Css => ResourceKind::Css,
                RequestKind::Fetch => {
                    if protect
                        && let Some(category) = self
                            .shield
                            .as_ref()
                            .and_then(|shield| shield.check_type(&url, origin, "xmlhttprequest"))
                    {
                        blocked.add(category);
                        return Err("Bloqueado pelo escudo.".to_owned());
                    }
                    return self.script_fetch(origin, url, request);
                }
            };
            if protect && let Some(category) = self.blocked(origin, &url, kind) {
                blocked.add(category);
                return Err("Bloqueado pelo escudo.".to_owned());
            }
            let limit = match kind {
                ResourceKind::Script => crate::subresources::MAX_SCRIPT,
                _ => 512 * 1024,
            };
            let deadline = Instant::now() + TIMEOUT;
            let body = self.resource(origin, url.clone(), kind, deadline, limit, protect)?;
            Ok(NetResponse {
                id: request.id,
                status: 200,
                status_text: "OK".into(),
                url: url.to_string(),
                body,
                ..NetResponse::default()
            })
        })();
        result.unwrap_or_else(|error| NetResponse {
            id: request.id,
            error: Some(error),
            ..NetResponse::default()
        })
    }

    /// `fetch` and `XMLHttpRequest`. Requests to another origin never carry
    /// cookies, and their responses reach the script only when the server
    /// allows it with CORS. Same-origin requests share the page's cookies.
    fn script_fetch(
        &self,
        origin: &Url,
        mut url: Url,
        request: &NetRequest,
    ) -> Result<NetResponse, String> {
        use reqwest::header::{HeaderName, HeaderValue, ORIGIN};
        let page_origin = origin.origin();
        let method = reqwest::Method::from_bytes(request.method.as_bytes())
            .map_err(|_| "Método inválido.".to_owned())?;
        let start = Instant::now();
        let connection = self
            .connection
            .read()
            .map_err(|error| error.to_string())?
            .clone();
        for _ in 0..=MAX_REDIRECTS {
            self.blocklist.check(&url)?;
            let cross = url.origin() != page_origin;
            if cross && !matches!(method.as_str(), "GET" | "HEAD" | "POST") {
                return Err("Método não permitido para outra origem.".into());
            }
            let remaining = SCRIPT_REQUEST_TIMEOUT.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                return Err("Tempo esgotado.".into());
            }
            let client = if cross {
                &connection.anonymous
            } else {
                &connection.client
            };
            let mut builder = client
                .request(method.clone(), url.clone())
                .timeout(remaining);
            for (name, value) in &request.headers {
                if forbidden_header(name) {
                    continue;
                }
                if let (Ok(name), Ok(value)) = (
                    HeaderName::from_bytes(name.as_bytes()),
                    HeaderValue::from_str(value),
                ) {
                    builder = builder.header(name, value);
                }
            }
            if cross || method != reqwest::Method::GET {
                builder = builder.header(ORIGIN, page_origin.ascii_serialization());
            }
            if let Some(body) = &request.body {
                builder = builder.body(body.clone());
            }
            let _navigation = if cross {
                None
            } else {
                Some(self.navigation.lock().map_err(|error| error.to_string())?)
            };
            let response = builder
                .send()
                .map_err(|error| error.without_url().to_string())?;
            let status = response.status().as_u16();
            if matches!(status, 301 | 302 | 303 | 307 | 308)
                && matches!(method.as_str(), "GET" | "HEAD")
                && let Some(location) = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|value| value.to_str().ok())
            {
                url = self.mode.subresource(&url, location)?;
                continue;
            }
            if cross {
                let allowed = response
                    .headers()
                    .get("access-control-allow-origin")
                    .and_then(|value| value.to_str().ok())
                    .is_some_and(|value| {
                        value.trim() == "*" || value.trim() == page_origin.ascii_serialization()
                    });
                if !allowed {
                    return Err("CORS: a origem não autorizou a leitura.".into());
                }
            }
            if response
                .content_length()
                .is_some_and(|length| length > MAX_SCRIPT_RESPONSE as u64)
            {
                return Err("Resposta acima do limite.".into());
            }
            let headers = response
                .headers()
                .iter()
                .filter(|(name, _)| *name != SET_COOKIE && name.as_str() != "set-cookie2")
                .take(64)
                .filter_map(|(name, value)| {
                    let value = value.to_str().ok()?;
                    (value.len() <= 8192).then(|| (name.as_str().to_owned(), value.to_owned()))
                })
                .collect();
            let status_text = response
                .status()
                .canonical_reason()
                .unwrap_or_default()
                .to_owned();
            let mut body = Vec::new();
            response
                .take(MAX_SCRIPT_RESPONSE as u64 + 1)
                .read_to_end(&mut body)
                .map_err(|error| error.to_string())?;
            if body.len() > MAX_SCRIPT_RESPONSE {
                return Err("Resposta acima do limite.".into());
            }
            return Ok(NetResponse {
                id: request.id,
                status,
                status_text,
                url: url.to_string(),
                headers,
                body,
                error: None,
                cors: cross,
            });
        }
        Err("Redirecionamentos demais.".into())
    }

    #[cfg(test)]
    pub fn fetch(&self, url: Url, refresh: bool) -> Result<(Url, String), String> {
        self.fetch_with_post(url, None, refresh)
    }

    pub fn fetch_with_post(
        &self,
        url: Url,
        mut post: Option<Post>,
        refresh: bool,
    ) -> Result<(Url, String), String> {
        use reqwest::header::{HeaderValue, ORIGIN};
        // Check the cookie jar and issue requests as one operation. A concurrent tab
        // must not turn an anonymous cacheable request into a credentialed request.
        let _navigation = self.navigation.lock().map_err(|error| error.to_string())?;
        let connection = self
            .connection
            .read()
            .map_err(|error| error.to_string())?
            .clone();
        let mut url = self.mode.parse(url.as_str())?;
        if self.shield.is_some() {
            clean_url(&mut url);
        }
        let timeout = match self.mode {
            Mode::Loopback => TIMEOUT,
            Mode::Public => PUBLIC_NAV_TIMEOUT,
        };
        let max_redirects = match self.mode {
            Mode::Loopback => MAX_REDIRECTS,
            Mode::Public => MAX_PUBLIC_REDIRECTS,
        };
        let start = Instant::now();
        for redirect_count in 0..=max_redirects {
            self.blocklist.check(&url)?;
            let remaining = timeout.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                return Err("O tempo de navegação expirou.".into());
            }
            let anonymous = post.is_none()
                && url.query().is_none()
                && connection.cookies.cookies(&url).is_none();
            if !refresh
                && anonymous
                && let Ok(mut memory) = self.memory.lock()
                && let Some(html) = memory.get(url.as_str())
            {
                return Ok((url, html));
            }
            if !refresh
                && anonymous
                && let Some(cache) = &self.cache
                && let Ok(quota) = self.quota.lock()
                && let Ok(Some(html)) = cache.get(url.as_str(), *quota)
            {
                return Ok((url, html));
            }
            if anonymous {
                if let Ok(mut memory) = self.memory.lock() {
                    memory.remove(url.as_str());
                }
                if let Some(cache) = &self.cache
                    && let Ok(quota) = self.quota.lock()
                    && *quota > 0
                {
                    let _ = cache.remove(url.as_str());
                }
            }
            let request = if let Some(submission) = &post {
                let content_type =
                    HeaderValue::from_str(&submission.content_type).unwrap_or_else(|_| {
                        HeaderValue::from_static("application/x-www-form-urlencoded")
                    });
                let mut builder = connection
                    .client
                    .post(url.clone())
                    .header(CONTENT_TYPE, content_type)
                    .body(submission.body.clone());
                if let Some(origin) = &submission.origin
                    && let Ok(value) = HeaderValue::from_str(origin)
                {
                    builder = builder.header(ORIGIN, value);
                }
                builder
            } else {
                connection.client.get(url.clone())
            };
            let response = request
                .timeout(remaining)
                .send()
                .map_err(|error| error.without_url().to_string())?;
            let status = response.status().as_u16();
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                if redirect_count == max_redirects {
                    return Err("Limite de redirecionamentos atingido.".into());
                }
                let location = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|header| header.to_str().ok())
                    .ok_or("Redirecionamento sem Location válido.")?;
                let next = self.mode.redirect(&url, location)?;
                if matches!(status, 301..=303) {
                    post = None;
                } else if let Some(submission) = &mut post
                    && next.origin() != url.origin()
                {
                    submission.origin = Some("null".into());
                }
                url = next;
                continue;
            }
            if !response.status().is_success() {
                return Err(format!(
                    "O servidor respondeu com HTTP {}.",
                    response.status().as_u16()
                ));
            }
            if attachment(response.headers()) {
                return Err("Downloads estão indisponíveis.".into());
            }
            let is_html = response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.split(';').next())
                .is_some_and(|value| value.trim().eq_ignore_ascii_case("text/html"));
            if !is_html {
                return Err("O servidor deve retornar text/html em UTF-8.".into());
            }
            if response
                .content_length()
                .is_some_and(|length| length > MAX_INPUT_BYTES as u64)
            {
                return Err(apollo_engine::Error::InputTooLarge.to_string());
            }
            let max_age = (anonymous && response.status().as_u16() == 200)
                .then(|| cache_age(response.headers()))
                .flatten();
            let mut bytes = Vec::new();
            response
                .take(MAX_INPUT_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| "Falha ao ler a resposta HTTP no tempo permitido.".to_owned())?;
            if bytes.len() > MAX_INPUT_BYTES {
                return Err(apollo_engine::Error::InputTooLarge.to_string());
            }
            let html = String::from_utf8(bytes).map_err(|_| "A resposta não é UTF-8.")?;
            if let Some(age) = max_age
                && let Ok(mut memory) = self.memory.lock()
            {
                memory.put(url.as_str(), &html, age);
            }
            if let Some(age) = max_age
                && let Some(cache) = &self.cache
                && let Ok(quota) = self.quota.lock()
            {
                let _ = cache.put(url.as_str(), &html, age, *quota);
            }
            return Ok((url, html));
        }
        unreachable!("redirect limit handled above")
    }
}

struct MemoryEntry {
    key: String,
    html: String,
    expires: u64,
}

impl MemoryEntry {
    fn bytes(&self) -> u64 {
        (self.key.capacity() + self.html.capacity() + std::mem::size_of::<Self>()) as u64
    }
}

struct MemoryCache {
    quota: u64,
    entries: VecDeque<MemoryEntry>,
}

impl MemoryCache {
    fn bytes(&self) -> u64 {
        self.entries.iter().map(MemoryEntry::bytes).sum()
    }

    fn remove(&mut self, key: &str) {
        self.entries.retain(|entry| entry.key != key);
    }

    fn get(&mut self, key: &str) -> Option<String> {
        self.entries
            .retain(|entry| entry.expires > crate::cache::now());
        self.entries
            .iter()
            .find(|entry| entry.key == key)
            .map(|entry| entry.html.clone())
    }

    fn put(&mut self, key: &str, html: &str, max_age: u64) {
        if self.quota == 0 {
            return;
        }
        let entry = MemoryEntry {
            key: key.into(),
            html: html.into(),
            expires: crate::cache::now().saturating_add(max_age),
        };
        let size = entry.bytes();
        if size > self.quota {
            return;
        }
        self.trim(self.quota - size);
        self.entries.push_back(entry);
    }

    fn trim(&mut self, limit: u64) {
        let mut bytes = self.bytes();
        while bytes > limit {
            bytes -= self.entries.pop_front().expect("accounted entry").bytes();
        }
        if self.entries.is_empty() {
            self.entries = VecDeque::new();
        }
    }
}

fn cache_age(headers: &HeaderMap) -> Option<u64> {
    if headers.contains_key(SET_COOKIE) || headers.contains_key(VARY) {
        return None;
    }
    let mut public = false;
    let mut age = None;
    for value in headers.get_all(CACHE_CONTROL) {
        for directive in value.to_str().ok()?.split(',') {
            let (name, value) = directive
                .trim()
                .split_once('=')
                .unwrap_or((directive.trim(), ""));
            match name.trim().to_ascii_lowercase().as_str() {
                "public" => public = true,
                "private" | "no-store" | "no-cache" => return None,
                "max-age" if age.is_none() => {
                    age = Some(value.trim().trim_matches('"').parse::<u64>().ok()?)
                }
                "max-age" => return None,
                _ => {}
            }
        }
    }
    let elapsed = match headers.get(AGE) {
        Some(value) => value.to_str().ok()?.parse::<u64>().ok()?,
        None => 0,
    };
    let age = age?.saturating_sub(elapsed).min(3600);
    (public && age > 0).then_some(age)
}

#[cfg(test)]
fn fetch(url: Url) -> Result<(Url, String), String> {
    Session::new(None, 0, 0)?.fetch(url, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::{Ipv4Addr, TcpListener},
        sync::Arc,
        thread,
    };

    fn local_server(responses: Vec<(&'static str, Vec<u8>)>) -> (Url, thread::JoinHandle<()>) {
        scripted_server(
            responses
                .into_iter()
                .map(|(path, reply)| (path, None, reply))
                .collect(),
        )
    }

    fn scripted_server(
        responses: Vec<(&'static str, Option<&'static str>, Vec<u8>)>,
    ) -> (Url, thread::JoinHandle<()>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = Mode::Loopback
            .parse(&format!("http://{}/", listener.local_addr().unwrap()))
            .unwrap();
        let server = thread::spawn(move || {
            // Subresources arrive in parallel, so each request is matched by
            // path. Repeated paths are answered in the listed order.
            let mut responses = responses;
            while !responses.is_empty() {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(TIMEOUT)).unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let position = responses
                    .iter()
                    .position(|(path, ..)| line == format!("GET {path} HTTP/1.1\r\n"))
                    .unwrap_or_else(|| panic!("unexpected request: {line:?}"));
                let (_, expected_cookie, reply) = responses.remove(position);
                let mut cookie = String::new();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("cookie")
                    {
                        cookie = value.trim().into();
                    }
                }
                if let Some(expected) = expected_cookie {
                    // The order of cookies in the header carries no meaning.
                    let sorted = |value: &str| {
                        let mut parts: Vec<String> = value.split("; ").map(str::to_owned).collect();
                        parts.sort();
                        parts
                    };
                    assert_eq!(sorted(&cookie), sorted(expected));
                }
                stream.write_all(&reply).ok();
            }
        });
        (address, server)
    }

    fn html_response(headers: &str, html: &str) -> Vec<u8> {
        format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{html}", html.len()).into_bytes()
    }

    #[test]
    fn external_scripts_require_javascript_mime_and_disallow_redirects() {
        use apollo_engine::layout::assets::ResourceKind;
        let reply = |mime: &str, script: &str| {
            format!("HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{script}", script.len()).into_bytes()
        };
        let (base, server) = local_server(vec![
            ("/redirect.js", b"HTTP/1.1 302 Found\r\nLocation: /blocked.js\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()),
            ("/bad.js", reply("text/plain", "noop")),
            ("/small.js", reply("text/javascript", "longer")),
            ("/ok.js", reply("application/javascript; charset=utf-8", "accepted")),
        ]);
        let session = Session::new(None, 0, 0).unwrap();
        let fetch = |path: &str, limit| {
            session.resource(
                &base,
                base.join(path).unwrap(),
                ResourceKind::Script,
                Instant::now() + TIMEOUT,
                limit,
                true,
            )
        };
        assert!(fetch("redirect.js", 64).is_err());
        assert!(fetch("bad.js", 64).is_err());
        assert!(fetch("small.js", 4).is_err());
        assert_eq!(fetch("ok.js", 64).unwrap(), b"accepted");
        server.join().unwrap();
    }

    #[test]
    fn clicked_bing_result_resolves_directly_without_loosening_redirect_policy() {
        let mode = Mode::Public;
        let bing = mode.parse("https://www.bing.com/search?q=rust").unwrap();
        let result = |destination| {
            format!(
                "/ck/a?metadata=ignored&u=a1{}",
                URL_SAFE_NO_PAD.encode(destination)
            )
        };
        let link = result("https://rust-lang.org/");
        assert_eq!(
            mode.resolve_link(&bing, &link).unwrap().as_str(),
            "https://rust-lang.org/"
        );
        assert_eq!(
            mode.resolve(&bing, &link).unwrap().host_str(),
            Some("www.bing.com")
        );
        assert!(mode.resolve(&bing, "https://rust-lang.org/").is_err());

        for forbidden in [
            "http://example.com/",
            "https://127.0.0.1/",
            "https://private.local/",
            "https://user@example.com/",
            "file:///etc/hosts",
        ] {
            assert!(
                mode.resolve_link(&bing, &result(forbidden)).is_err(),
                "{forbidden}"
            );
        }
        assert!(mode.resolve_link(&bing, "/ck/a?u=a1__").is_err());

        let outside = mode.parse("https://example.com/search").unwrap();
        assert_eq!(
            mode.resolve_link(&outside, &link).unwrap().host_str(),
            Some("example.com")
        );
    }

    #[test]
    fn public_mode_enforces_https_domain_and_filters_nonpublic_dns_addresses() {
        let public = Mode::Public;
        let url = public.parse("https://example.com/").unwrap();
        for url in [
            "http://example.com/",
            "https://example.com:444/",
            "https://127.0.0.1/",
            "https://[::1]/",
            "https://example.local/",
            "https://alice@example.com/",
            "file:///etc/hosts",
        ] {
            assert!(public.parse(url).is_err(), "{url}");
        }
        assert!(public.resolve(&url, "//example.net/path").is_err());
        assert_eq!(
            public
                .resolve_link(&url, "//example.net/path")
                .unwrap()
                .domain(),
            Some("example.net")
        );
        assert!(public.resolve_link(&url, "file:///etc/hosts").is_err());
        for ip in [
            "0.0.0.0",
            "100.64.1.2",
            "127.0.0.1",
            "10.0.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "198.18.0.1",
            "224.0.0.1",
            "::1",
            "::ffff:8.8.8.8",
            "fd00::1",
            "fe80::1",
            "2001:db8::1",
            "2002:7f00:1::1",
        ] {
            assert!(!public_ip(ip.parse().unwrap()), "{ip}");
        }
        assert!(public_ip("1.1.1.1".parse().unwrap()));
        assert!(public_ip("2606:4700::1111".parse().unwrap()));
    }

    #[test]
    fn refuses_attachment_and_skips_invalid_subresources_without_losing_valid_css() {
        use apollo_engine::layout::assets::{Resource, ResourceKind};
        let response = |mime, body: &str| {
            format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()
        ).into_bytes()
        };
        let (url, server) = local_server(vec![
            (
                "/",
                html_response(
                    "Content-Disposition: attachment; filename=a.html\r\n",
                    "download",
                ),
            ),
            ("/wrong", response("text/html", "not css")),
            ("/style", response("text/css", "p { color: red }")),
        ]);
        let session = Session::new(None, 0, 0).unwrap();
        assert!(
            session
                .fetch(url.clone(), false)
                .unwrap_err()
                .contains("Downloads")
        );
        let references = ["/wrong", "http://127.0.0.2/elsewhere", "/style"].map(|href| Resource {
            kind: ResourceKind::Css,
            href: href.into(),
        });
        let (fetched, _) = crate::subresources::fetch(&session, &url, references.into(), true);
        assert_eq!(fetched.len(), 1);
        assert_eq!(fetched[0].resource.href, "/style");
        server.join().unwrap();
    }

    #[test]
    fn cookies_are_shared_inside_one_session_and_isolated_between_sessions() {
        let response = |headers| html_response(headers, "<p>ok</p>");
        let (url, server) = scripted_server(vec![
            (
                "/",
                Some(""),
                response("Set-Cookie: account=pessoal; Path=/\r\n"),
            ),
            (
                "/",
                Some(""),
                response("Set-Cookie: account=trabalho; Path=/\r\n"),
            ),
            (
                "/",
                Some("account=pessoal"),
                response("Cache-Control: public, max-age=120\r\n"),
            ),
            ("/", Some("account=trabalho"), response("")),
            ("/", Some(""), response("")),
        ]);
        let root = tempfile::tempdir().unwrap();
        let first = Session::new(Some(Cache::new(root.path().join("first"))), 4096, 4096).unwrap();
        let second =
            Session::new(Some(Cache::new(root.path().join("second"))), 4096, 4096).unwrap();
        for session in [&first, &second, &first, &second] {
            session.fetch(url.clone(), false).unwrap();
        }
        first.clear_cookies().unwrap();
        first.fetch(url, false).unwrap();
        assert_eq!(first.disk_bytes().unwrap(), 0);
        assert_eq!(first.memory_bytes(), 0);
        server.join().unwrap();
    }

    #[test]
    fn blocklist_is_checked_before_cache_and_on_redirects_and_subresources() {
        use apollo_engine::layout::assets::ResourceKind;
        let redirect = |path| {
            format!("HTTP/1.1 302 Found\r\nLocation: {path}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .into_bytes()
        };
        let (url, server) = local_server(vec![
            (
                "/track/pixel",
                html_response("Cache-Control: public, max-age=120\r\n", "cached"),
            ),
            ("/redirect", redirect("/track/pixel")),
            ("/style", redirect("/track/style.css")),
            ("/tracker", html_response("", "allowed")),
        ]);
        let root = tempfile::tempdir().unwrap();
        let cache = || Cache::new(root.path().join("cache"));
        let tracked = url.join("/track/pixel").unwrap();
        let initial = Session::new(Some(cache()), 4096, 0).unwrap();
        assert_eq!(initial.fetch(tracked.clone(), false).unwrap().1, "cached");
        assert!(initial.disk_bytes().unwrap() > 0);
        let policy = Arc::new(Blocklist::parse("127.0.0.1/track").unwrap());
        let session = Session::with_mode(Some(cache()), 4096, 0, Mode::Loopback, policy).unwrap();
        let blocked = "Requisição bloqueada pela lista local (127.0.0.1).";
        assert_eq!(session.fetch(tracked.clone(), false).unwrap_err(), blocked);
        assert_eq!(
            session
                .fetch(url.join("/redirect").unwrap(), false)
                .unwrap_err(),
            blocked
        );
        let css = |target| {
            session.resource(
                &url,
                target,
                ResourceKind::Css,
                Instant::now() + TIMEOUT,
                1024,
                true,
            )
        };
        assert_eq!(css(tracked).unwrap_err(), blocked);
        assert_eq!(css(url.join("/style").unwrap()).unwrap_err(), blocked);
        assert_eq!(
            session
                .fetch(url.join("/tracker").unwrap(), false)
                .unwrap()
                .1,
            "allowed"
        );
        server.join().unwrap();
    }

    #[test]
    fn caches_public_documents_per_workspace_and_invalidates_on_refresh() {
        let public = "Cache-Control: public, max-age=120\r\n";
        let (url, server) = local_server(vec![
            ("/", html_response(public, "first")),
            ("/", html_response(public, "other workspace")),
            (
                "/",
                html_response("Cache-Control: no-store\r\n", "new first"),
            ),
            ("/", html_response("", "after invalidation")),
        ]);
        let root = tempfile::tempdir().unwrap();
        let first = Session::new(Some(Cache::new(root.path().join("first"))), 4096, 4096).unwrap();
        let second = Session::new(Some(Cache::new(root.path().join("second"))), 4096, 0).unwrap();
        assert_eq!(first.fetch(url.clone(), false).unwrap().1, "first");
        assert!(first.memory_bytes() > 0);
        assert!(first.disk_bytes().unwrap() > 0);
        assert_eq!(first.fetch(url.clone(), false).unwrap().1, "first");
        first.set_memory_quota(0);
        assert_eq!(first.memory_bytes(), 0);
        assert_eq!(first.fetch(url.clone(), false).unwrap().1, "first");
        assert_eq!(
            second.fetch(url.clone(), false).unwrap().1,
            "other workspace"
        );
        assert_eq!(first.fetch(url.clone(), true).unwrap().1, "new first");
        assert_eq!(first.disk_bytes().unwrap(), 0);
        assert_eq!(first.fetch(url, false).unwrap().1, "after invalidation");
        assert!(second.disk_bytes().unwrap() > 0);
        assert_eq!(second.set_quota(0).unwrap(), 0);
        server.join().unwrap();
    }

    #[test]
    fn fetches_html_after_a_same_origin_redirect() {
        let (url, server) = local_server(vec![
            ("/", b"HTTP/1.1 302 Found\r\nLocation: /page\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_vec()),
            ("/page", b"HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=UTF-8\r\nContent-Length: 9\r\nConnection: close\r\n\r\n<p>ok</p>".to_vec()),
        ]);
        let (url, html) = fetch(url).unwrap();
        server.join().unwrap();
        assert_eq!(url.path(), "/page");
        assert_eq!(html, "<p>ok</p>");
    }

    #[test]
    fn blocks_links_and_redirects_between_origins() {
        let (url, server) = local_server(vec![("/", b"HTTP/1.1 302 Found\r\nLocation: file:///etc/hosts\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_vec())]);
        assert!(Mode::Loopback.resolve(&url, "http://127.0.0.2/").is_err());
        assert!(Mode::Loopback.redirect(&url, "http://127.0.0.2/").is_err());
        assert!(Mode::Loopback.resolve(&url, "https://127.0.0.1/").is_err());
        assert!(
            Mode::Loopback
                .resolve(&url, "http://user@127.0.0.1/")
                .is_err()
        );
        assert!(Mode::Loopback.parse("http://192.0.2.1/").is_err());
        assert!(fetch(url).is_err());
        server.join().unwrap();
    }

    #[test]
    fn public_mode_allows_cross_domain_redirects_while_enforcing_https_policy() {
        let mode = Mode::Public;
        let start = mode.parse("https://login.live.com/oauth20").unwrap();
        let next = mode
            .redirect(&start, "https://login.microsoftonline.com/consumers/login")
            .unwrap();
        assert_eq!(next.host_str(), Some("login.microsoftonline.com"));
        assert_eq!(next.path(), "/consumers/login");
        for forbidden in [
            "http://login.microsoftonline.com/",
            "https://login.microsoftonline.com:444/",
            "https://127.0.0.1/",
            "https://internal.local/",
            "https://user@example.com/",
            "file:///etc/hosts",
        ] {
            assert!(mode.redirect(&start, forbidden).is_err(), "{forbidden}");
        }
    }

    #[test]
    fn post_navigation_sends_body_and_converts_redirect_to_get() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = Mode::Loopback
            .parse(&format!("http://{}/", listener.local_addr().unwrap()))
            .unwrap();
        let server = thread::spawn(move || {
            // First request: POST /login -> 302 /done with Set-Cookie
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(TIMEOUT)).unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line, "POST /login HTTP/1.1\r\n");
            let mut length = 0usize;
            let mut content_type = String::new();
            let mut origin = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':') {
                    if name.eq_ignore_ascii_case("content-length") {
                        length = value.trim().parse().unwrap();
                    } else if name.eq_ignore_ascii_case("content-type") {
                        content_type = value.trim().into();
                    } else if name.eq_ignore_ascii_case("origin") {
                        origin = value.trim().into();
                    }
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            assert_eq!(content_type, "application/x-www-form-urlencoded");
            assert!(origin.starts_with("http://127.0.0.1:"));
            assert_eq!(body, b"user=alice&pass=secret");
            stream
                .write_all(
                    b"HTTP/1.1 302 Found\r\nLocation: /done\r\nSet-Cookie: sid=ok; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .unwrap();

            // Second request: redirected GET /done carrying the session cookie
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(TIMEOUT)).unwrap();
            let mut reader = BufReader::new(&mut stream);
            line.clear();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line, "GET /done HTTP/1.1\r\n");
            let mut cookie = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("cookie")
                {
                    cookie = value.trim().into();
                }
            }
            assert_eq!(cookie, "sid=ok");
            stream
                .write_all(&html_response("", "<p>signed in</p>"))
                .unwrap();
        });
        let session = Session::new(None, 0, 0).unwrap();
        let (final_url, html) = session
            .fetch_with_post(
                address.join("/login").unwrap(),
                Some(Post {
                    body: "user=alice&pass=secret".into(),
                    content_type: "application/x-www-form-urlencoded".into(),
                    origin: Some(address.origin().ascii_serialization()),
                }),
                false,
            )
            .unwrap();
        server.join().unwrap();
        assert_eq!(final_url.path(), "/done");
        assert_eq!(html, "<p>signed in</p>");
    }

    #[test]
    fn script_cookies_are_sent_first_party_and_cleared_without_exposing_http_cookies() {
        let (url, server) = scripted_server(vec![
            (
                "/step1",
                Some(""),
                html_response("Set-Cookie: server_only=secret; Path=/\r\n", "<p>1</p>"),
            ),
            (
                "/step2",
                Some("server_only=secret; csrf=js_tok"),
                html_response("", "<p>2</p>"),
            ),
            (
                "/step3",
                Some("server_only=secret"),
                html_response("", "<p>3</p>"),
            ),
            ("/step4", Some(""), html_response("", "<p>4</p>")),
        ]);
        let session = Session::new(None, 0, 0).unwrap();
        session.fetch(url.join("/step1").unwrap(), false).unwrap();
        // HTTP cookies stay hidden from scripts.
        assert_eq!(session.script_data(&url).0, "");
        // Script sets a cookie -> sent on same-origin requests.
        session.store_script_data(&url, &["csrf=js_tok; Path=/".into()], &[]);
        assert_eq!(session.script_data(&url).0, "csrf=js_tok");
        session.fetch(url.join("/step2").unwrap(), false).unwrap();
        // Script expires its cookie -> removed from both script data and jar.
        session.store_script_data(&url, &["csrf=; Path=/; Max-Age=0".into()], &[]);
        assert_eq!(session.script_data(&url).0, "");
        session.fetch(url.join("/step3").unwrap(), false).unwrap();
        // F11 / clear_cookies wipes both HTTP and script cookies.
        session.clear_cookies().unwrap();
        session.fetch(url.join("/step4").unwrap(), false).unwrap();
        server.join().unwrap();

        // Cross-site domain attributes are rejected by sanitize_script_cookie.
        let live = Url::parse("https://login.live.com/oauth").unwrap();
        assert!(sanitize_script_cookie("a=1; Domain=.live.com; Path=/", &live).is_some());
        assert!(sanitize_script_cookie("a=1; Domain=evil.com; Path=/", &live).is_none());
        assert!(sanitize_script_cookie("a=1; Domain=.com; Path=/", &live).is_none());
        assert_eq!(
            sanitize_script_cookie("a=1; HttpOnly; Path=/", &live).as_deref(),
            Some("a=1; Path=/")
        );
    }

    #[test]
    fn bounds_streaming_responses_without_content_length() {
        let mut response =
            b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n".to_vec();
        response.resize(response.len() + MAX_INPUT_BYTES + 1, b'a');
        let (url, server) = local_server(vec![("/", response)]);
        assert_eq!(
            fetch(url).unwrap_err(),
            apollo_engine::Error::InputTooLarge.to_string()
        );
        server.join().unwrap();
    }

    #[test]
    fn refuses_an_untrusted_tls_certificate() {
        use rustls::{ServerConfig, ServerConnection, pki_types::PrivatePkcs8KeyDer};

        let rcgen::CertifiedKey { cert, signing_key } =
            rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).unwrap();
        let config = ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.der().clone()],
                PrivatePkcs8KeyDer::from(signing_key.serialize_der()).into(),
            )
            .unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = Mode::Loopback
            .parse(&format!("https://{}/", listener.local_addr().unwrap()))
            .unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(TIMEOUT)).unwrap();
            let mut session = ServerConnection::new(Arc::new(config)).unwrap();
            while session.is_handshaking() {
                if let Err(error) = session.complete_io(&mut stream) {
                    return error.to_string();
                }
            }
            panic!("certificate should have been rejected");
        });
        assert!(fetch(address).is_err());
        assert!(server.join().unwrap().contains("UnknownCA"));
    }
}

#[cfg(test)]
mod websocket_tests {
    use super::*;

    #[test]
    fn websocket_targets_follow_the_fetch_rules() {
        let mut blocked = Blocked::default();
        let loopback = Session::new(None, 0, 0).unwrap();
        let page = Url::parse("http://127.0.0.1:8000/page").unwrap();
        let (url, addresses) = loopback
            .websocket_target(&page, "/live", false, &mut blocked)
            .unwrap();
        assert_eq!(url.as_str(), "ws://127.0.0.1:8000/live");
        assert_eq!(addresses, ["127.0.0.1:8000".parse().unwrap()]);
        for refused in [
            "ws://127.0.0.1:9000/",
            "ftp://127.0.0.1:8000/",
            "ws://192.168.0.1:8000/",
        ] {
            assert!(
                loopback
                    .websocket_target(&page, refused, false, &mut blocked)
                    .is_err(),
                "{refused}"
            );
        }

        let public = Session::with_mode(None, 0, 0, Mode::Public, Arc::default()).unwrap();
        let page = Url::parse("https://example.com/").unwrap();
        for refused in [
            "ws://example.com/",
            "wss://example.com:8443/",
            "wss://printer.local/",
            "wss://localhost/",
            "wss://10.0.0.1/",
        ] {
            assert!(
                public
                    .websocket_target(&page, refused, false, &mut blocked)
                    .is_err(),
                "{refused}"
            );
        }
    }
}
