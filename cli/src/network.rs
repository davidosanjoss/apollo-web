use crate::cache::Cache;
use apollo_engine::MAX_INPUT_BYTES;
use reqwest::{
    Url,
    blocking::Client,
    cookie::{CookieStore, Jar},
    header::{AGE, CACHE_CONTROL, CONTENT_TYPE, HeaderMap, LOCATION, SET_COOKIE, VARY},
    redirect::Policy,
};
use std::{
    collections::VecDeque,
    io::Read,
    sync::{Arc, Mutex, RwLock},
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(4);
const MAX_REDIRECTS: usize = 4;

pub fn parse(address: &str) -> Result<Url, String> {
    if address.len() > 8192 {
        return Err("Endereço acima do limite de 8192 bytes.".into());
    }
    let mut url = Url::parse(address).map_err(|error| error.to_string())?;
    let loopback = url
        .host_str()
        .and_then(|host| {
            host.trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .ok()
        })
        .is_some_and(|ip| ip.is_loopback());
    if !loopback
        || !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Use HTTP ou HTTPS com um endereço IP de loopback, sem credenciais.".into());
    }
    url.set_fragment(None);
    Ok(url)
}

pub fn resolve(base: &Url, target: &str) -> Result<Url, String> {
    let next = base.join(target).map_err(|error| error.to_string())?;
    let next = parse(next.as_str())?;
    if next.origin() != base.origin() {
        return Err(
            "A navegação de teste só permite links e redirecionamentos da mesma origem.".into(),
        );
    }
    Ok(next)
}

#[derive(Clone)]
struct Connection {
    client: Client,
    cookies: Arc<Jar>,
}

impl Connection {
    fn new() -> Result<Self, String> {
        let cookies = Arc::new(Jar::default());
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .connect_timeout(TIMEOUT)
            .cookie_provider(cookies.clone())
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Self { client, cookies })
    }
}

pub struct Session {
    connection: RwLock<Connection>,
    cache: Option<Cache>,
    quota: Mutex<u64>,
    navigation: Mutex<()>,
    memory: Mutex<MemoryCache>,
}

impl Session {
    pub fn new(cache: Option<Cache>, quota: u64, memory: u64) -> Result<Self, String> {
        let session = Self {
            connection: RwLock::new(Connection::new()?),
            cache,
            quota: Mutex::new(quota),
            navigation: Mutex::new(()),
            memory: Mutex::new(MemoryCache {
                quota: memory,
                entries: VecDeque::new(),
            }),
        };
        session.set_quota(quota)?;
        Ok(session)
    }

    pub fn clear_cookies(&self) -> Result<(), String> {
        let replacement = Connection::new()?;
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

    pub fn fetch(&self, url: Url, refresh: bool) -> Result<(Url, String), String> {
        // Check the cookie jar and issue requests as one operation. A concurrent tab
        // must not turn an anonymous cacheable request into a credentialed request.
        let _navigation = self.navigation.lock().map_err(|error| error.to_string())?;
        let connection = self
            .connection
            .read()
            .map_err(|error| error.to_string())?
            .clone();
        let mut url = parse(url.as_str())?;
        let start = Instant::now();
        for redirect_count in 0..=MAX_REDIRECTS {
            let remaining = TIMEOUT.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                return Err("O tempo de navegação expirou.".into());
            }
            let anonymous = connection.cookies.cookies(&url).is_none();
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
            let response = connection
                .client
                .get(url.clone())
                .timeout(remaining)
                .send()
                .map_err(|error| error.without_url().to_string())?;
            if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                if redirect_count == MAX_REDIRECTS {
                    return Err("Limite de redirecionamentos atingido.".into());
                }
                let location = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|header| header.to_str().ok())
                    .ok_or("Redirecionamento sem Location válido.")?;
                url = resolve(&url, location)?;
                continue;
            }
            if !response.status().is_success() {
                return Err(format!(
                    "O servidor respondeu com HTTP {}.",
                    response.status().as_u16()
                ));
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
        let address = parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let server = thread::spawn(move || {
            for (expected, expected_cookie, reply) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(TIMEOUT)).unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert_eq!(line, format!("GET {expected} HTTP/1.1\r\n"));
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
                    assert_eq!(cookie, expected);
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
        assert!(resolve(&url, "http://127.0.0.2/").is_err());
        assert!(resolve(&url, "https://127.0.0.1/").is_err());
        assert!(resolve(&url, "http://user@127.0.0.1/").is_err());
        assert!(parse("http://192.0.2.1/").is_err());
        assert!(fetch(url).unwrap_err().contains("loopback"));
        server.join().unwrap();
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
        let address = parse(&format!("https://{}/", listener.local_addr().unwrap())).unwrap();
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
