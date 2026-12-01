//! QuickJS-NG sessions for one document, inside the sandboxed renderer.
//!
//! Scripts reach the page only through the natives below, which edit the
//! Rust DOM (`document.rs`) and queue effects: network requests, navigations,
//! cookies and storage writes. The browser process carries those out, with
//! the shield and its own rules, and answers with new events.

mod canvas;
mod document;
mod scripts;
use document::Document;
mod timers;

use apollo_engine::{Node, layout::Rect};
use rquickjs::{
    CatchResultExt, Context, Ctx, Function, IntoJs, Object, Persistent, Runtime, Value,
    context::EvalOptions,
};
use serde::{Deserialize, Serialize};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::Rc,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use timers::Timers;

const ADAPTER: &str = include_str!("javascript/dom.js");
/// Time for one script while the page loads, and for all of them.
const SCRIPT_DEADLINE: Duration = Duration::from_secs(3);
const LOAD_DEADLINE: Duration = Duration::from_secs(12);
/// Time for one event: a click, timers, a response, scrolling.
const EVENT_DEADLINE: Duration = Duration::from_secs(2);
pub const HEAP_LIMIT: usize = 192 * 1024 * 1024;
/// Synchronous layouts a script may cause per task by reading geometry.
const LAYOUTS_PER_TASK: u32 = 24;
const MAX_REQUESTS: u32 = 2048;
const MAX_PENDING: usize = 128;
const MAX_REQUEST_BODY: usize = 1024 * 1024;
const MAX_ERRORS: usize = 64;
/// Property that tags a rejected promise with its entry in `rejections`.
const REJECTION_KEY: &str = "\u{0}apolloRejection";
const MAX_COOKIE_WRITES: usize = 256;
const MAX_STORAGE_WRITES: usize = 4096;
pub const USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0 Apollo/0.1";

/// What the browser process tells a new session.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Config {
    pub width: i32,
    pub height: i32,
    /// Cookies scripts set earlier on this site, as `name=value; ...`.
    pub cookies: String,
    /// `localStorage` of this origin.
    pub storage: BTreeMap<String, String>,
    /// Development aid: an expression evaluated after each task, its value
    /// reported with the script errors. Set from `APOLLO_JS_PROBE`.
    #[serde(default)]
    pub probe: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RequestKind {
    Fetch,
    Script,
    Image,
    Css,
}

/// A request a script made, carried out by the browser process.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NetRequest {
    #[serde(default)]
    pub id: u32,
    pub kind: RequestKind,
    pub url: String,
    /// The attribute value the page used, for images and stylesheets.
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default = "get")]
    pub method: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub body: Option<String>,
}

fn get() -> String {
    "GET".into()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct NetResponse {
    pub id: u32,
    pub status: u16,
    pub status_text: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    #[serde(with = "apollo_engine::layout::assets::base64_bytes")]
    pub body: Vec<u8>,
    pub error: Option<String>,
    /// A cross-origin response the server allowed scripts to read.
    pub cors: bool,
}

/// What a page asks of its WebSockets, carried out by the browser process.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SocketCommand {
    Open {
        id: u32,
        url: String,
        protocols: Vec<String>,
    },
    Text {
        id: u32,
        data: String,
    },
    Binary {
        id: u32,
        #[serde(with = "apollo_engine::layout::assets::base64_bytes")]
        data: Vec<u8>,
    },
    Close {
        id: u32,
        code: u16,
        reason: String,
    },
}

impl SocketCommand {
    fn valid(&self) -> bool {
        match self {
            Self::Open { url, protocols, .. } => {
                url.len() <= 8192
                    && protocols.len() <= 16
                    && protocols.iter().all(|protocol| protocol.len() <= 128)
            }
            Self::Text { data, .. } => data.len() <= MAX_SOCKET_MESSAGE,
            Self::Binary { data, .. } => data.len() <= MAX_SOCKET_MESSAGE,
            Self::Close { reason, .. } => reason.len() <= 123,
        }
    }
}

/// What happened on a WebSocket, delivered to the page.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SocketEvent {
    Open {
        id: u32,
        protocol: String,
    },
    Text {
        id: u32,
        data: String,
    },
    Binary {
        id: u32,
        #[serde(with = "apollo_engine::layout::assets::base64_bytes")]
        data: Vec<u8>,
    },
    Error {
        id: u32,
        message: String,
    },
    Close {
        id: u32,
        code: u16,
        reason: String,
        clean: bool,
    },
}

/// Largest WebSocket message either way.
pub const MAX_SOCKET_MESSAGE: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StorageWrite {
    Set(String, String),
    Remove(String),
    Clear,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormSubmission {
    pub url: String,
    pub body: String,
    pub content_type: String,
}

/// What scripts asked of the browser process since the last task.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Effects {
    pub requests: Vec<NetRequest>,
    pub navigate: Option<String>,
    /// A POST form submission from a script or submit button.
    #[serde(default)]
    pub submit: Option<FormSubmission>,
    /// A text field the page focused, which the browser opens for typing.
    #[serde(default)]
    pub focus: Option<u32>,
    /// `pushState`, `replaceState` and hash changes: the address shown.
    pub url: Option<String>,
    pub history: Option<i32>,
    pub scroll: Option<i32>,
    pub cookies: Vec<String>,
    pub storage: Vec<StorageWrite>,
    pub errors: Vec<String>,
    #[serde(default)]
    pub sockets: Vec<SocketCommand>,
}

impl Effects {
    /// Bounds a reply from the renderer, which the browser does not trust.
    pub fn valid(&self) -> bool {
        let url = |value: &str| value.len() <= 8192;
        self.sockets.len() <= 4096
            && self.sockets.iter().all(SocketCommand::valid)
            && self.requests.len() <= MAX_PENDING
            && self.requests.iter().all(|request| {
                url(&request.url)
                    && request.key.as_deref().is_none_or(url)
                    && request.headers.len() <= 64
                    && request
                        .body
                        .as_ref()
                        .is_none_or(|body| body.len() <= MAX_REQUEST_BODY)
            })
            && self.navigate.as_deref().is_none_or(url)
            && self.submit.as_ref().is_none_or(|submission| {
                url(&submission.url)
                    && submission.body.len() <= MAX_REQUEST_BODY
                    && submission.content_type.len() <= 256
            })
            && self.url.as_deref().is_none_or(url)
            && self.cookies.len() <= MAX_COOKIE_WRITES
            && self.cookies.iter().all(|cookie| cookie.len() <= 4096)
            && self.storage.len() <= MAX_STORAGE_WRITES
            && self.errors.len() <= MAX_ERRORS + 1
    }
}

/// Lays out the given tree and returns element boxes and the page height.
pub type LayoutHook = Box<dyn FnMut(&[Node]) -> (Vec<(usize, Rect, bool)>, i32)>;

struct Requests {
    issued: u32,
    pending: usize,
}

struct Shared {
    document: RefCell<Document>,
    timers: RefCell<Timers>,
    effects: RefCell<Effects>,
    requests: RefCell<Requests>,
    layout: RefCell<Option<LayoutHook>>,
    layouts_left: Cell<u32>,
    page_height: Cell<i32>,
    started: Instant,
    /// Rejections with no handler yet, by the id tagged on the promise. A
    /// handler attached later in the same task removes the entry; what is
    /// left when the task's jobs finish is reported, as browsers do.
    rejections: RefCell<std::collections::HashMap<u32, String>>,
    next_rejection: Cell<u32>,
    canvases: RefCell<canvas::Surfaces>,
}

impl Shared {
    /// Lays out the current tree when a script reads geometry after a change.
    fn refresh_geometry(&self) {
        if !self.document.borrow().geometry_stale() || self.layouts_left.get() == 0 {
            return;
        }
        let Ok(mut hook) = self.layout.try_borrow_mut() else {
            return;
        };
        let Some(hook) = hook.as_mut() else { return };
        self.layouts_left.set(self.layouts_left.get() - 1);
        let nodes = self.document.borrow_mut().snapshot();
        let (boxes, height) = hook(&nodes);
        self.document.borrow_mut().set_geometry(&nodes, &boxes);
        self.page_height.set(height);
    }

    fn effect(&self, kind: &str, value: String) {
        let mut effects = self.effects.borrow_mut();
        match kind {
            "error" if effects.errors.len() < MAX_ERRORS => effects.errors.push(value),
            "navigate" if value.len() <= 8192 => {
                effects.submit = None;
                effects.navigate = Some(value);
            }
            "submit" => {
                if let Ok(submission) = serde_json::from_str::<FormSubmission>(&value)
                    && submission.url.len() <= 8192
                    && submission.body.len() <= MAX_REQUEST_BODY
                    && submission.content_type.len() <= 256
                {
                    effects.navigate = None;
                    effects.submit = Some(submission);
                }
            }
            "url" if value.len() <= 8192 => effects.url = Some(value),
            "history" => {
                effects.history = value.parse().ok().filter(|delta: &i32| delta.abs() <= 64)
            }
            "focus" => effects.focus = value.parse().ok(),
            "scroll" => {
                effects.scroll = value
                    .parse()
                    .ok()
                    .filter(|y: &i32| (0..=1 << 26).contains(y))
            }
            "cookie" if effects.cookies.len() < MAX_COOKIE_WRITES && value.len() <= 4096 => {
                effects.cookies.push(value);
            }
            "socket" if effects.sockets.len() < 4096 => {
                if let Ok(command) = serde_json::from_str::<SocketCommand>(&value)
                    && command.valid()
                {
                    effects.sockets.push(command);
                }
            }
            "storage" if effects.storage.len() < MAX_STORAGE_WRITES => {
                let write = match serde_json::from_str::<Option<(String, Option<String>)>>(&value) {
                    Ok(None) => StorageWrite::Clear,
                    Ok(Some((key, Some(value)))) => StorageWrite::Set(key, value),
                    Ok(Some((key, None))) => StorageWrite::Remove(key),
                    Err(_) => return,
                };
                effects.storage.push(write);
            }
            _ => {}
        }
    }

    fn request(&self, json: &str) -> u32 {
        let Ok(mut request) = serde_json::from_str::<NetRequest>(json) else {
            return 0;
        };
        let mut state = self.requests.borrow_mut();
        let method = request.method.to_ascii_uppercase();
        if state.issued >= MAX_REQUESTS
            || state.pending >= MAX_PENDING
            || request.url.len() > 8192
            || !matches!(
                method.as_str(),
                "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD"
            )
            || (request.kind != RequestKind::Fetch && method != "GET")
            || request.headers.len() > 64
            || request
                .headers
                .iter()
                .any(|(name, value)| name.len() > 256 || value.len() > 8192)
            || request
                .body
                .as_ref()
                .is_some_and(|body| body.len() > MAX_REQUEST_BODY)
            || request.key.as_ref().is_some_and(|key| key.len() > 8192)
        {
            return 0;
        }
        state.issued += 1;
        state.pending += 1;
        request.id = state.issued;
        request.method = method;
        self.effects.borrow_mut().requests.push(request);
        state.issued
    }
}

// Persistent handles must be dropped before the context and runtime.
pub struct DocumentScripts {
    dispatch: Persistent<Function<'static>>,
    context: Context,
    runtime: Runtime,
    deadline: Arc<Mutex<Instant>>,
    shared: Rc<Shared>,
    probe: Option<String>,
}

/// URL parts as `URL` exposes them, or `None` when the input does not parse.
fn url_parts(input: &str, base: Option<&str>) -> Option<Vec<String>> {
    use reqwest::Url;
    if input.len() > 8192 {
        return None;
    }
    let url = match base {
        Some(base) => Url::parse(base).ok()?.join(input).ok()?,
        None => Url::parse(input).ok()?,
    };
    let port = url.port().map(|port| port.to_string()).unwrap_or_default();
    let hostname = url.host_str().unwrap_or_default().to_owned();
    let host = if port.is_empty() {
        hostname.clone()
    } else {
        format!("{hostname}:{port}")
    };
    let origin = url.origin().ascii_serialization();
    Some(vec![
        url.to_string(),
        format!("{}:", url.scheme()),
        url.username().to_owned(),
        url.password().unwrap_or_default().to_owned(),
        host,
        hostname,
        port,
        url.path().to_owned(),
        url.query()
            .filter(|query| !query.is_empty())
            .map(|query| format!("?{query}"))
            .unwrap_or_default(),
        url.fragment()
            .filter(|fragment| !fragment.is_empty())
            .map(|fragment| format!("#{fragment}"))
            .unwrap_or_default(),
        if origin == "null" {
            "null".into()
        } else {
            origin
        },
    ])
}

/// `btoa`: Latin-1 text to base64. Characters past U+00FF are refused.
fn btoa(text: &str) -> Option<String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let bytes = text
        .chars()
        .map(|ch| u8::try_from(u32::from(ch)).ok())
        .collect::<Option<Vec<u8>>>()?;
    Some(STANDARD.encode(bytes))
}

/// `atob` with the forgiving base64 of the HTML standard: whitespace and
/// padding are optional; the result is Latin-1 text.
fn atob(text: &str) -> Option<String> {
    use base64::{
        Engine, alphabet,
        engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
    };
    let compact: String = text
        .chars()
        .filter(|ch| !matches!(ch, ' ' | '\t' | '\n' | '\x0c' | '\r'))
        .collect();
    if compact.len() % 4 == 1 {
        return None;
    }
    let forgiving = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    );
    let bytes = forgiving.decode(compact).ok()?;
    Some(bytes.into_iter().map(char::from).collect())
}

/// Bytes from the operating system for `crypto.getRandomValues`, as hex.
/// Pages use them for login nonces and PKCE verifiers, so `Math.random`
/// would not do.
fn random_hex(count: u32) -> rquickjs::Result<String> {
    let mut bytes = vec![0u8; count.min(65_536) as usize];
    getrandom::getrandom(&mut bytes).map_err(|_| rquickjs::Error::Unknown)?;
    Ok(hex_encode(&bytes))
}

/// `crypto.subtle.digest` for SHA-256, SHA-384 and SHA-512, over hex
/// input. SHA-1 is left out rather than hand-written.
fn digest_hex(algorithm: &str, hex: &str) -> Option<String> {
    use sha2::Digest;
    if hex.len() > 2 * 16 * 1024 * 1024 || !hex.len().is_multiple_of(2) {
        return None;
    }
    let bytes: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).ok())
        .collect::<Option<_>>()?;
    let output = match algorithm.to_ascii_uppercase().replace('_', "-").as_str() {
        "SHA-256" => sha2::Sha256::digest(&bytes).to_vec(),
        "SHA-384" => sha2::Sha384::digest(&bytes).to_vec(),
        "SHA-512" => sha2::Sha512::digest(&bytes).to_vec(),
        _ => return None,
    };
    Some(hex_encode(&output))
}

fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(
        String::with_capacity(bytes.len() * 2),
        |mut output, byte| {
            let _ = write!(output, "{byte:02x}");
            output
        },
    )
}

fn install_natives<'js>(ctx: &Ctx<'js>, shared: &Rc<Shared>) -> rquickjs::Result<Object<'js>> {
    let native = Object::new(ctx.clone())?;
    macro_rules! native {
        ($name:literal, |$shared:ident $(, $arg:ident : $ty:ty)*| $body:expr) => {{
            let $shared = shared.clone();
            native.set($name, Function::new(ctx.clone(), move |$($arg: $ty),*| $body)?)?;
        }};
    }
    native!("kind", |s, handle: u32| s.document.borrow().kind(handle));
    native!("name", |s, handle: u32| s.document.borrow().name(handle));
    native!("parent", |s, handle: u32| s
        .document
        .borrow()
        .parent(handle));
    native!("children", |s, handle: u32| s
        .document
        .borrow()
        .children(handle));
    native!("attr", |s, handle: u32, name: String| s
        .document
        .borrow()
        .attribute(handle, &name));
    native!("attrs", |s, handle: u32| s
        .document
        .borrow()
        .attributes(handle));
    native!("setAttr", |s, handle: u32, name: String, value: String| s
        .document
        .borrow_mut()
        .set_attribute(handle, &name, value));
    native!("removeAttr", |s, handle: u32, name: String| s
        .document
        .borrow_mut()
        .remove_attribute(handle, &name));
    native!("setValue", |s, handle: u32, value: String| s
        .document
        .borrow_mut()
        .set_value(handle, value));
    native!("clearValue", |s, handle: u32| s
        .document
        .borrow_mut()
        .clear_value(handle));
    native!("data", |s, handle: u32| s.document.borrow().data(handle));
    native!("setData", |s, handle: u32, value: String| s
        .document
        .borrow_mut()
        .set_data(handle, value));
    native!("text", |s, handle: u32| s
        .document
        .borrow()
        .text_content(handle));
    native!("setText", |s, handle: u32, value: String| s
        .document
        .borrow_mut()
        .set_text_content(handle, value));
    native!("create", |s, name: String| s
        .document
        .borrow_mut()
        .create_element(&name));
    native!("createText", |s, value: String| s
        .document
        .borrow_mut()
        .create_text(value));
    native!("insert", |s,
                       parent: u32,
                       child: u32,
                       before: Option<u32>| s
        .document
        .borrow_mut()
        .insert(parent, child, before));
    native!("remove", |s, child: u32| s
        .document
        .borrow_mut()
        .remove(child));
    native!("clone", |s, handle: u32, deep: bool| s
        .document
        .borrow_mut()
        .clone_node(handle, deep));
    native!("html", |s, handle: u32| s
        .document
        .borrow()
        .inner_html(handle));
    native!("outer", |s, handle: u32| s
        .document
        .borrow()
        .outer_html(handle));
    native!("setHtml", |s, handle: u32, html: String| s
        .document
        .borrow_mut()
        .set_inner_html(handle, &html));
    native!("fragment", |s, html: String| s
        .document
        .borrow_mut()
        .parse_fragment(&html));
    native!("byId", |s, id: String| s.document.borrow().by_id(&id));
    native!("select", |s, scope: u32, selector: String, first: bool| s
        .document
        .borrow()
        .select(scope, &selector, first));
    native!("matches", |s, handle: u32, selector: String| s
        .document
        .borrow()
        .matches(handle, &selector));
    native!("connected", |s, handle: u32| s
        .document
        .borrow()
        .connected(handle));
    native!("imageKey", |s, handle: u32| s
        .document
        .borrow()
        .image_key(handle));
    native!("rect", |s, handle: u32| {
        s.refresh_geometry();
        s.document
            .borrow()
            .rect(handle)
            .map(|rect| vec![rect.x, rect.y, rect.width, rect.height])
    });
    native!("hit", |s, x: i32, y: i32| {
        s.refresh_geometry();
        s.document.borrow().hit(x, y)
    });
    native!("pageHeight", |s| {
        s.refresh_geometry();
        s.page_height.get()
    });
    native!("url", |s, input: String, base: Option<String>| {
        let _ = &s;
        url_parts(&input, base.as_deref())
    });
    native!("now", |s| s.started.elapsed().as_secs_f64() * 1000.0);
    native!("random", |_s, count: u32| random_hex(count));
    native!("btoa", |_s, text: String| btoa(&text));
    native!("setSheet", |s, handle: u32, css: String| s
        .document
        .borrow_mut()
        .set_sheet(handle, css));
    native!("setAdopted", |s, css: String| s
        .document
        .borrow_mut()
        .set_adopted(css));
    native!("cssColor", |_s, value: String| {
        apollo_engine::layout::parse_color(&value).map(|(color, alpha)| {
            vec![
                f64::from(color.0),
                f64::from(color.1),
                f64::from(color.2),
                f64::from(alpha),
            ]
        })
    });
    native!("canvasSize", |s, handle: u32, width: u32, height: u32| {
        let resized = s.canvases.borrow_mut().resize(handle, width, height);
        if resized {
            s.document.borrow_mut().mark_canvas(handle);
        }
        resized
    });
    native!("canvasDraw", |s,
                           handle: u32,
                           mode: u32,
                           path: Vec<f64>,
                           style: Vec<f64>| s
        .canvases
        .borrow_mut()
        .draw(handle, mode, &path, &style));
    native!("canvasRead", |s,
                           handle: u32,
                           x: i32,
                           y: i32,
                           width: u32,
                           height: u32| s
        .canvases
        .borrow()
        .read(handle, x, y, width, height));
    native!("canvasWrite", |s,
                            handle: u32,
                            hex: String,
                            x: i32,
                            y: i32,
                            width: u32| s
        .canvases
        .borrow_mut()
        .write(handle, &hex, x, y, width));
    native!("canvasPng", |s, handle: u32| {
        use base64::{Engine, engine::general_purpose::STANDARD};
        s.canvases
            .borrow()
            .png(handle)
            .map(|bytes| STANDARD.encode(bytes))
    });
    native!("atob", |_s, text: String| atob(&text));
    native!("digest", |_s, algorithm: String, hex: String| digest_hex(
        &algorithm, &hex
    ));
    native!("effect", |s, kind: String, value: String| s
        .effect(&kind, value));
    native!("request", |s, json: String| s.request(&json));
    native!("schedule", |s, delay: u32| s
        .timers
        .borrow_mut()
        .schedule(delay, Instant::now()));
    native!("cancel", |s, id: u32| s.timers.borrow_mut().cancel(id));
    Ok(native)
}

impl DocumentScripts {
    /// Starts a session: runs the page's scripts and fires the load events.
    /// Script errors are reported in the effects and do not stop the page;
    /// only an exhausted heap does.
    pub fn start(
        nodes: &mut Vec<Node>,
        base: Option<&str>,
        fetched: &[crate::subresources::Fetched],
        config: &Config,
        layout: Option<LayoutHook>,
    ) -> Result<Self, String> {
        let scripts = scripts::Scripts::collect(nodes, base, fetched)?;
        let shared = Rc::new(Shared {
            document: RefCell::new(Document::new(nodes)),
            timers: RefCell::new(Timers::default()),
            effects: RefCell::new(Effects::default()),
            requests: RefCell::new(Requests {
                issued: 0,
                pending: 0,
            }),
            layout: RefCell::new(layout),
            layouts_left: Cell::new(LAYOUTS_PER_TASK),
            page_height: Cell::new(0),
            started: Instant::now(),
            rejections: RefCell::default(),
            next_rejection: Cell::new(1),
            canvases: RefCell::default(),
        });
        let runtime = Runtime::new().map_err(|error| error.to_string())?;
        runtime.set_memory_limit(HEAP_LIMIT);
        runtime.set_max_stack_size(1024 * 1024);
        runtime.set_gc_threshold(16 * 1024 * 1024);
        scripts.install(&runtime, None);
        let context = Context::full(&runtime).map_err(|error| error.to_string())?;
        let tracker = Rc::downgrade(&shared);
        runtime.set_host_promise_rejection_tracker(Some(Box::new(
            move |_, promise: Value<'_>, reason: Value<'_>, handled| {
                let Some(shared) = tracker.upgrade() else {
                    return;
                };
                let Some(promise) = promise.as_object() else {
                    return;
                };
                if handled {
                    if let Ok(id) = promise.get::<_, u32>(REJECTION_KEY) {
                        shared.rejections.borrow_mut().remove(&id);
                    }
                    return;
                }
                let message = reason
                    .as_object()
                    .and_then(|object| object.get::<_, String>("message").ok())
                    .or_else(|| reason.as_string().and_then(|text| text.to_string().ok()))
                    .unwrap_or_else(|| "rejeição sem tratamento".into());
                let stack = reason
                    .as_object()
                    .and_then(|object| object.get::<_, String>("stack").ok())
                    .filter(|stack| !stack.is_empty());
                let message = match stack {
                    Some(stack) => format!(
                        "{message}\n{}",
                        stack.chars().take(1500).collect::<String>()
                    ),
                    None => message,
                };
                let mut rejections = shared.rejections.borrow_mut();
                if rejections.len() >= MAX_ERRORS {
                    return;
                }
                let id = shared.next_rejection.get();
                shared.next_rejection.set(id.wrapping_add(1).max(1));
                if promise.set(REJECTION_KEY, id).is_ok() {
                    rejections.insert(id, message);
                }
            },
        )));
        let deadline = Arc::new(Mutex::new(Instant::now() + SCRIPT_DEADLINE));
        let interrupt = deadline.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || {
            interrupt
                .lock()
                .is_ok_and(|deadline| Instant::now() >= *deadline)
        })));
        let url = base.unwrap_or("http://127.0.0.1/").to_owned();
        let images: Vec<&str> = fetched
            .iter()
            .filter(|item| item.resource.kind == apollo_engine::layout::assets::ResourceKind::Image)
            .map(|item| item.resource.href.as_str())
            .collect();
        let styles: Vec<&str> = fetched
            .iter()
            .filter(|item| item.resource.kind == apollo_engine::layout::assets::ResourceKind::Css)
            .map(|item| item.resource.href.as_str())
            .collect();
        let adapter_config = serde_json::json!({
            "url": url,
            "width": config.width,
            "height": config.height,
            "cookies": config.cookies,
            "storage": config.storage,
            "userAgent": USER_AGENT,
            "images": images,
            "styles": styles,
        })
        .to_string();
        let dispatch = context
            .with(|ctx| {
                (|| -> rquickjs::Result<_> {
                    let native = install_natives(&ctx, &shared)?;
                    let config: Value = ctx.json_parse(adapter_config)?;
                    let adapter: Function = ctx.eval(ADAPTER)?;
                    let dispatch: Function = adapter.call((native, config))?;
                    Ok(Persistent::save(&ctx, dispatch))
                })()
                .catch(&ctx)
                .map_err(|error| error.to_string())
            })
            .map_err(|error| format!("Adaptador JavaScript inválido: {error}"))?;
        let session = Self {
            dispatch,
            context,
            runtime,
            deadline,
            shared,
            probe: config.probe.clone(),
        };
        let load_end = Instant::now() + LOAD_DEADLINE;
        session.call("start", -1, 0, 0)?;
        let order = session.shared.document.borrow().order().to_vec();
        for script in &scripts.classic {
            if Instant::now() >= load_end {
                session.report(
                    "Carregamento de scripts excedeu o prazo; scripts restantes ignorados.",
                );
                break;
            }
            session.set_deadline(SCRIPT_DEADLINE);
            let handle = order
                .get(script.element)
                .map_or(-1, |&handle| handle as i64);
            session.call("current", handle, 0, 0)?;
            let result = session.context.with(|ctx| {
                let mut options = EvalOptions::default();
                options.strict = false;
                options.filename = Some(script.name.clone());
                ctx.eval_with_options::<(), _>(script.source.as_bytes(), options)
                    .catch(&ctx)
                    .map_err(|error| error.to_string())
            });
            if let Err(error) = result {
                session.report(&format!("{}: {error}", script.name));
            }
            session.drain_jobs();
            session.check_heap()?;
        }
        for module in &scripts.modules {
            use rquickjs::Module;
            session.set_deadline(SCRIPT_DEADLINE);
            let result = session.context.with(|ctx| {
                let promise = match module {
                    scripts::ModuleRoot::Inline(name, source) => {
                        Module::declare(ctx.clone(), name.as_str(), source.as_str()).and_then(
                            |module| {
                                scripts::set_import_meta(&module, name);
                                module.eval().map(|(_, promise)| promise)
                            },
                        )
                    }
                    scripts::ModuleRoot::External(name) => Module::import(&ctx, name.as_str()),
                };
                promise
                    .and_then(|promise| promise.finish::<Value<'_>>().map(|_| ()))
                    .catch(&ctx)
                    .map_err(|error| error.to_string())
            });
            if let Err(error) = result {
                session.report(&format!("Módulo JavaScript: {error}"));
            }
            session.drain_jobs();
            session.check_heap()?;
        }
        session.set_deadline(EVENT_DEADLINE);
        session.call("current", -1, 0, 0)?;
        session.call("ready", 0, 0, 0)?;
        session.drain_jobs();
        session.check_heap()?;
        session.run_probe();
        session.shared.document.borrow_mut().commit(nodes);
        Ok(session)
    }

    fn set_deadline(&self, duration: Duration) {
        if let Ok(mut deadline) = self.deadline.lock() {
            *deadline = Instant::now() + duration;
        }
        self.shared.layouts_left.set(LAYOUTS_PER_TASK);
    }

    fn report(&self, message: &str) {
        self.shared
            .effect("error", message.chars().take(2000).collect());
    }

    /// Calls the adapter's dispatcher. Exceptions inside listeners are
    /// reported by the adapter itself; one escaping here is reported too.
    fn call(
        &self,
        kind: &str,
        argument: impl for<'js> IntoJs<'js>,
        x: i32,
        y: i32,
    ) -> Result<String, String> {
        let result = self.context.with(|ctx| {
            let dispatch = self
                .dispatch
                .clone()
                .restore(&ctx)
                .map_err(|error| error.to_string())?;
            dispatch
                .call::<_, String>((kind, argument, x, y))
                .catch(&ctx)
                .map_err(|error| error.to_string())
        });
        match result {
            Ok(value) => Ok(value),
            Err(error) => {
                self.report(&format!("Evento {kind}: {error}"));
                self.check_heap()?;
                Ok(String::new())
            }
        }
    }

    /// Runs promise jobs. A failing job is an unhandled rejection: reported,
    /// and the queue goes on.
    fn drain_jobs(&self) {
        for _ in 0..100_000 {
            let done = self.context.with(|ctx| match ctx.drain_jobs() {
                Ok(()) => true,
                Err(error) => {
                    let message = error
                        .into_value(&ctx)
                        .ok()
                        .and_then(|value| value.into_object())
                        .and_then(|object| object.get::<_, String>("message").ok())
                        .unwrap_or_else(|| "rejeição sem tratamento".into());
                    self.report(&format!("Promise: {message}"));
                    false
                }
            });
            if done {
                break;
            }
        }
        let pending: Vec<String> = self
            .shared
            .rejections
            .borrow_mut()
            .drain()
            .map(|(_, message)| message)
            .collect();
        for message in pending {
            self.shared
                .effect("error", format!("Promise rejeitada: {message}"));
        }
    }

    fn run_probe(&self) {
        let Some(probe) = &self.probe else { return };
        let result = self.context.with(|ctx| {
            ctx.eval::<String, _>(format!("String({probe})"))
                .catch(&ctx)
                .map_err(|error| error.to_string())
        });
        let text = result.unwrap_or_else(|error| error);
        self.report(&format!("sonda: {text}"));
    }

    fn check_heap(&self) -> Result<(), String> {
        if self.heap_bytes() as usize > HEAP_LIMIT / 10 * 9 {
            Err("JavaScript esgotou a memória da página.".into())
        } else {
            Ok(())
        }
    }

    /// Runs one task and commits the DOM. Returns whether layout must run.
    fn task(
        &self,
        nodes: &mut Vec<Node>,
        run: impl FnOnce(&Self) -> Result<String, String>,
    ) -> Result<(bool, String), String> {
        self.set_deadline(EVENT_DEADLINE);
        let result = run(self)?;
        self.drain_jobs();
        self.check_heap()?;
        self.run_probe();
        let changed = self.shared.document.borrow_mut().commit(nodes);
        Ok((changed, result))
    }

    /// A click at page coordinates. Returns the link to follow, if the click
    /// reached one and no listener prevented it.
    pub fn click(
        &self,
        nodes: &mut Vec<Node>,
        x: i32,
        y: i32,
    ) -> Result<(bool, Option<String>), String> {
        let target = self.shared.document.borrow().hit(x, y);
        let Some(target) = target else {
            return Ok((false, None));
        };
        let (changed, href) = self.task(nodes, |session| session.call("click", target, x, y))?;
        Ok((changed, (!href.is_empty()).then_some(href)))
    }

    /// Clicks an element by id, as the script buttons of local pages do.
    pub fn click_id(&self, nodes: &mut Vec<Node>, id: &str) -> Result<bool, String> {
        let target = self.shared.document.borrow().by_id(id);
        let Some(target) = target else {
            return Err("Botão JavaScript indisponível.".into());
        };
        Ok(self
            .task(nodes, |session| session.call("click", target, 0, 0))?
            .0)
    }

    /// Clicks an element by handle, returning the link to follow if any.
    pub fn click_handle(
        &self,
        nodes: &mut Vec<Node>,
        handle: u32,
    ) -> Result<(bool, Option<String>), String> {
        if !self.shared.document.borrow().connected(handle) {
            return Ok((false, None));
        }
        let (changed, href) = self.task(nodes, |session| session.call("click", handle, 0, 0))?;
        Ok((changed, (!href.is_empty()).then_some(href)))
    }

    /// Updates a form control via its prototype value setter and dispatches
    /// `input`, `change`, and optionally `Enter` key / form submit events.
    pub fn input(
        &self,
        nodes: &mut Vec<Node>,
        handle: u32,
        value: &str,
        change: bool,
        enter: bool,
    ) -> Result<bool, String> {
        if !self.shared.document.borrow().connected(handle) {
            return Ok(false);
        }
        let payload = serde_json::json!({
            "handle": handle,
            "value": value,
            "change": change,
            "enter": enter,
        })
        .to_string();
        Ok(self
            .task(nodes, |session| session.call("input", payload, 0, 0))?
            .0)
    }

    pub fn timer_delay_ms(&self) -> Option<u32> {
        self.shared.timers.borrow().delay_ms(Instant::now())
    }

    pub fn run_timers(&self, nodes: &mut Vec<Node>) -> Result<bool, String> {
        self.run_due_timers(nodes, Instant::now())
    }

    fn run_due_timers(&self, nodes: &mut Vec<Node>, now: Instant) -> Result<bool, String> {
        let mut due = Vec::new();
        while due.len() < 64
            && let Some(id) = self.shared.timers.borrow_mut().take_due(now)
        {
            due.push(id);
        }
        if due.is_empty() {
            return Ok(false);
        }
        let json = serde_json::to_string(&due).unwrap_or_default();
        Ok(self
            .task(nodes, |session| session.call("timer", json, 0, 0))?
            .0)
    }

    pub fn scroll(&self, nodes: &mut Vec<Node>, y: i32) -> Result<bool, String> {
        self.shared.document.borrow_mut().set_scroll(y);
        Ok(self
            .task(nodes, |session| session.call("scroll", y, 0, 0))?
            .0)
    }

    pub fn resize(&self, nodes: &mut Vec<Node>, width: i32, height: i32) -> Result<bool, String> {
        Ok(self
            .task(nodes, |session| session.call("resize", width, height, 0))?
            .0)
    }

    /// Delivers responses. Image and stylesheet bodies stay in the renderer;
    /// scripts receive the others as text.
    /// Delivers WebSocket events to the page in one task.
    pub fn socket_events(
        &self,
        nodes: &mut Vec<Node>,
        events: &[SocketEvent],
    ) -> Result<bool, String> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        if events.is_empty() {
            return Ok(false);
        }
        let payload: Vec<_> = events
            .iter()
            .map(|event| match event {
                SocketEvent::Open { id, protocol } => serde_json::json!({ "id": id, "type": "open", "protocol": protocol }),
                SocketEvent::Text { id, data } => serde_json::json!({ "id": id, "type": "text", "data": data }),
                SocketEvent::Binary { id, data } => serde_json::json!({ "id": id, "type": "binary", "data": STANDARD.encode(data) }),
                SocketEvent::Error { id, message } => serde_json::json!({ "id": id, "type": "error", "message": message }),
                SocketEvent::Close { id, code, reason, clean } => serde_json::json!({ "id": id, "type": "close", "code": code, "reason": reason, "clean": clean }),
            })
            .collect();
        let json = serde_json::to_string(&payload).unwrap_or_default();
        Ok(self
            .task(nodes, |session| session.call("sockets", json, 0, 0))?
            .0)
    }

    pub fn respond(
        &self,
        nodes: &mut Vec<Node>,
        responses: &[NetResponse],
    ) -> Result<bool, String> {
        if responses.is_empty() {
            return Ok(false);
        }
        {
            let mut requests = self.shared.requests.borrow_mut();
            requests.pending = requests.pending.saturating_sub(responses.len());
        }
        let payload: Vec<_> = responses
            .iter()
            .map(|response| {
                serde_json::json!({
                    "id": response.id,
                    "status": response.status,
                    "statusText": response.status_text,
                    "url": response.url,
                    "headers": response.headers,
                    "body": response.error.is_none().then(|| String::from_utf8_lossy(&response.body)),
                    "error": response.error,
                    "cors": response.cors,
                })
            })
            .collect();
        let json = serde_json::to_string(&payload).unwrap_or_default();
        Ok(self
            .task(nodes, |session| session.call("response", json, 0, 0))?
            .0)
    }

    /// Runs intersection and resize observers against the latest geometry.
    pub fn observe(&self, nodes: &mut Vec<Node>) -> Result<bool, String> {
        Ok(self
            .task(nodes, |session| session.call("observe", 0, 0, 0))?
            .0)
    }

    /// Stores the boxes of a finished layout of `nodes`, the committed tree.
    pub fn set_geometry(&self, nodes: &[Node], boxes: &[(usize, Rect, bool)], height: i32) {
        self.shared.document.borrow_mut().set_geometry(nodes, boxes);
        self.shared.page_height.set(height);
    }

    /// Takes what scripts asked for since the last call.
    /// Bitmaps of the canvases drawn since the last call, by element handle.
    pub fn take_canvases(&self) -> Vec<(u32, apollo_engine::layout::assets::Bitmap)> {
        self.shared.canvases.borrow_mut().take_dirty()
    }

    pub fn take_effects(&self) -> Effects {
        std::mem::take(&mut *self.shared.effects.borrow_mut())
    }

    pub fn heap_bytes(&self) -> u64 {
        self.runtime.memory_usage().memory_used_size.max(0) as u64
    }
}

pub(crate) fn missing_modules(
    input: &crate::subresources::RenderInput,
) -> Result<Vec<String>, String> {
    let nodes = apollo_engine::parse(&input.html).map_err(|error| error.to_string())?;
    scripts::Scripts::collect(&nodes, input.script_base.as_deref(), &input.fetched)?.missing()
}

#[cfg(test)]
mod tests;
