//! A document with scripts lives in one sandboxed renderer for as long as
//! its tab shows it. The browser process sends events (clicks, timers,
//! scrolling, network responses) and receives frames and effects.

use super::{MAX_REPLY, Renderer};
use crate::{
    javascript::{Config, DocumentScripts, Effects, NetResponse, RequestKind},
    subresources::{self, RenderInput},
};
use apollo_engine::layout::{
    Page,
    assets::{Assets, Bitmap, ResourceKind},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    io::{self, Read, Write},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    rc::Rc,
    sync::{Arc, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Loading runs every script of the page; later tasks are short.
const OPEN_TIMEOUT: Duration = Duration::from_secs(12);
const TASK_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Serialize, Deserialize)]
enum Request<T> {
    Open {
        input: T,
        width: i32,
        height: i32,
        config: Config,
    },
    Update {
        width: i32,
        height: i32,
        update: Update,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Update {
    Layout,
    /// A click at page coordinates.
    Click {
        x: i32,
        y: i32,
    },
    /// A click on a script button of a local page, by id.
    ClickId(String),
    /// A click on an element by DOM handle (e.g. keyboard activation of a submit button).
    ClickHandle(u32),
    /// Text or password input on a form control of a scripted page.
    Input {
        handle: u32,
        value: String,
        change: bool,
        enter: bool,
    },
    Timer,
    Scroll(i32),
    Network(Vec<NetResponse>),
    /// WebSocket events from the browser process.
    Sockets(Vec<crate::javascript::SocketEvent>),
}

#[derive(Default, Serialize, Deserialize)]
struct Reply {
    /// `None` when the document did not change since the last frame.
    page: Option<Page>,
    /// The page's images are those of the previous frame.
    reuse_images: bool,
    effects: Effects,
    /// The link a click reached, when no listener prevented it.
    follow: Option<String>,
    failed: bool,
    timer_ms: Option<u32>,
}

/// One answer from the document's renderer.
#[derive(Default)]
pub struct Frame {
    pub page: Option<Page>,
    pub effects: Effects,
    pub follow: Option<String>,
    pub failed: bool,
    /// When the next script timer is due.
    pub timer_ms: Option<u32>,
}

pub struct LiveRenderer {
    requests: Option<mpsc::Sender<Draw>>,
    supervisor: Option<JoinHandle<()>>,
}

struct Draw {
    width: i32,
    height: i32,
    update: Update,
    reply: mpsc::SyncSender<Result<Frame, String>>,
}

struct PipeWorker {
    child: Child,
    input: ChildStdin,
    output: ChildStdout,
    /// Images of the last frame, for replies that reuse them.
    images: Vec<Bitmap>,
}

impl Renderer {
    pub fn open_javascript(
        &self,
        input: Arc<RenderInput>,
        config: Config,
        width: i32,
        height: i32,
    ) -> Result<(LiveRenderer, Frame), String> {
        let mut command = self.live_command();
        command.args(["--live-worker", "1"]);
        let (requests, draws) = mpsc::channel::<Draw>();
        let (initial_reply, initial) = mpsc::sync_channel(1);
        // Linux ties Bubblewrap's parent-death signal to the spawning thread.
        // Keep that thread alive for this document, across all UI tasks.
        let supervisor = thread::spawn(move || {
            let mut worker = match PipeWorker::spawn(command) {
                Ok(worker) => worker,
                Err(error) => {
                    let _ = initial_reply.send(Err(error));
                    return;
                }
            };
            let frame = worker.exchange(
                Request::Open {
                    input: &input,
                    width,
                    height,
                    config,
                },
                OPEN_TIMEOUT,
            );
            drop(input);
            let failed = frame.is_err();
            if initial_reply.send(frame).is_err() || failed {
                return;
            }
            while let Ok(draw) = draws.recv() {
                let frame = worker.exchange(
                    Request::Update {
                        width: draw.width,
                        height: draw.height,
                        update: draw.update,
                    },
                    TASK_TIMEOUT,
                );
                let failed = frame.is_err();
                if draw.reply.send(frame).is_err() || failed {
                    break;
                }
            }
        });
        let handle = LiveRenderer {
            requests: Some(requests),
            supervisor: Some(supervisor),
        };
        let frame = initial
            .recv()
            .map_err(|_| "O renderizador JavaScript encerrou.")??;
        Ok((handle, frame))
    }
}

impl LiveRenderer {
    pub fn draw(&self, width: i32, height: i32, update: Update) -> Result<Frame, String> {
        let (reply, response) = mpsc::sync_channel(1);
        self.requests
            .as_ref()
            .expect("live renderer handle")
            .send(Draw {
                width,
                height,
                update,
                reply,
            })
            .map_err(|_| "O renderizador JavaScript encerrou.")?;
        response
            .recv()
            .map_err(|_| "O renderizador JavaScript encerrou.")?
    }
}

impl Drop for LiveRenderer {
    fn drop(&mut self) {
        self.requests.take();
        if let Some(supervisor) = self.supervisor.take() {
            let _ = supervisor.join();
        }
    }
}

impl PipeWorker {
    fn spawn(mut command: Command) -> Result<Self, String> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| error.to_string())?;
        Ok(Self {
            input: child.stdin.take().expect("piped stdin"),
            output: child.stdout.take().expect("piped stdout"),
            child,
            images: Vec::new(),
        })
    }

    fn exchange(
        &mut self,
        request: Request<&RenderInput>,
        timeout: Duration,
    ) -> Result<Frame, String> {
        let result = thread::scope(|scope| -> Result<Reply, String> {
            let writer = scope
                .spawn(|| write_frame(&mut self.input, &request, subresources::MAX_WIRE as usize));
            let reader = scope.spawn(|| read_frame::<Reply>(&mut self.output, MAX_REPLY));
            let deadline = Instant::now() + timeout;
            while !(writer.is_finished() && reader.is_finished()) {
                if Instant::now() >= deadline {
                    let _ = self.child.kill();
                    return Err("O renderizador JavaScript excedeu o prazo.".into());
                }
                thread::sleep(Duration::from_millis(2));
            }
            writer
                .join()
                .map_err(|_| "Falha no envio IPC.")?
                .map_err(|error| error.to_string())?;
            reader
                .join()
                .map_err(|_| "Falha na leitura IPC.")?
                .map_err(|error| error.to_string())?
                .ok_or_else(|| "O renderizador JavaScript encerrou.".to_owned())
        });
        let result = result.and_then(|mut reply| {
            if let Some(page) = &mut reply.page {
                if reply.reuse_images {
                    page.images = self.images.clone();
                } else {
                    self.images = page.images.clone();
                }
                if !page.validate() {
                    return Err("Resposta inválida do renderizador JavaScript.".into());
                }
            }
            if !reply.effects.valid() {
                return Err("Efeitos inválidos do renderizador JavaScript.".into());
            }
            Ok(Frame {
                page: reply.page,
                effects: reply.effects,
                follow: reply.follow.filter(|href| href.len() <= 8192),
                failed: reply.failed,
                timer_ms: reply
                    .timer_ms
                    .filter(|delay| *delay <= apollo_engine::layout::MAX_SCRIPT_TIMER_DELAY_MS),
            })
        });
        if result.is_err() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        result
    }
}

impl Drop for PipeWorker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read_frame<T: DeserializeOwned>(reader: &mut impl Read, limit: usize) -> io::Result<Option<T>> {
    let mut size = [0; 4];
    if reader.read(&mut size[..1])? == 0 {
        return Ok(None);
    }
    reader.read_exact(&mut size[1..])?;
    let length = u32::from_be_bytes(size) as usize;
    if length == 0 || length > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Mensagem IPC acima do limite.",
        ));
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(io::Error::other)
}

fn write_frame<T: Serialize>(writer: &mut impl Write, value: &T, limit: usize) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Mensagem IPC acima do limite.",
        ));
    }
    writer.write_all(&(bytes.len() as u32).to_be_bytes())?;
    writer.write_all(&bytes)?;
    writer.flush()
}

/// Stores canvas bitmaps under `canvas:<handle>`, within the page image
/// limits. Returns whether any changed.
fn canvas_bitmaps(bitmaps: Vec<(u32, Bitmap)>, assets: &mut Assets) -> bool {
    use apollo_engine::layout::assets::{MAX_PAGE_IMAGE_BYTES, MAX_PAGE_IMAGES};
    let mut changed = false;
    for (handle, bitmap) in bitmaps {
        let key = format!("canvas:{handle}");
        let existing = assets.image_keys.get(&key).copied();
        let total: usize = assets
            .images
            .iter()
            .map(|image| image.rgba.len())
            .sum::<usize>()
            - existing.map_or(0, |index| assets.images[index].rgba.len());
        if total + bitmap.rgba.len() > MAX_PAGE_IMAGE_BYTES {
            continue;
        }
        match existing {
            Some(index) => assets.images[index] = bitmap,
            None if assets.images.len() < MAX_PAGE_IMAGES => {
                assets.image_keys.insert(key, assets.images.len());
                assets.images.push(bitmap);
            }
            None => continue,
        }
        changed = true;
    }
    changed
}

/// Layout only needs image sizes, not their pixels.
fn geometry_assets(assets: &Assets) -> Assets {
    Assets {
        images: assets
            .images
            .iter()
            .map(|bitmap| Bitmap {
                width: bitmap.width,
                height: bitmap.height,
                rgba: Vec::new(),
            })
            .collect(),
        image_keys: assets.image_keys.clone(),
        css_images: assets.css_images.clone(),
        css_tried: Default::default(),
        styles: assets.styles.clone(),
        hidden: assets.hidden.clone(),
        scripting: true,
        viewport_height: assets.viewport_height,
    }
}

/// The renderer side: owns the document, its scripts and its assets.
pub fn run() -> Result<(), String> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let read = |input: &mut io::StdinLock<'_>| {
        read_frame::<Request<RenderInput>>(input, subresources::MAX_WIRE as usize)
            .map_err(|error| error.to_string())
    };
    let Some(Request::Open {
        input: document,
        width,
        height,
        config,
    }) = read(&mut input)?
    else {
        return Err("Sessão JavaScript sem documento inicial.".into());
    };
    let width = Rc::new(Cell::new(width.clamp(1, 8192)));
    let mut height = height.clamp(1, 8192);
    let fonts = Rc::new(RefCell::new(super::super::desktop::WorkerFonts::new()?));
    let mut nodes = apollo_engine::parse(&document.html).map_err(|error| error.to_string())?;
    let resources: Vec<_> = document
        .fetched
        .iter()
        .filter(|item| item.resource.kind != ResourceKind::Script)
        .map(|item| subresources::Fetched {
            resource: item.resource.clone(),
            body: item.body.clone(),
        })
        .collect();
    let mut decoded = subresources::decode(resources, document.hidden.clone(), &nodes);
    decoded.scripting = true;
    decoded.viewport_height = height;
    let assets = Rc::new(RefCell::new(decoded));
    let hook = {
        let (fonts, assets, width) = (fonts.clone(), assets.clone(), width.clone());
        Box::new(move |nodes: &[apollo_engine::Node]| {
            let geometry = geometry_assets(&assets.borrow());
            fonts
                .try_borrow_mut()
                .ok()
                .and_then(|mut fonts| fonts.layout(nodes, geometry, width.get()).ok())
                .map_or_else(Default::default, |page| (page.boxes, page.height))
        })
    };
    let mut scripts = DocumentScripts::start(
        &mut nodes,
        document.script_base.as_deref(),
        &document.fetched,
        &Config {
            width: width.get(),
            height,
            ..config
        },
        Some(hook),
    );
    let mut startup_error = scripts.as_ref().err().cloned();
    drop(document);
    let mut requested: HashMap<u32, (RequestKind, String)> = HashMap::new();
    let mut sent_images = usize::MAX;
    let mut dirty = true;
    let mut follow = None;
    loop {
        let mut page = None;
        // Canvases drawn by the last task replace their bitmaps.
        if let Ok(session) = &scripts
            && canvas_bitmaps(session.take_canvases(), &mut assets.borrow_mut())
        {
            dirty = true;
            sent_images = usize::MAX;
        }
        if dirty {
            // Scripts may have added styles with inline icons.
            subresources::css_images(&mut assets.borrow_mut(), &nodes);
            for _ in 0..3 {
                let rendered =
                    fonts
                        .borrow_mut()
                        .layout(&nodes, assets.borrow().clone(), width.get())?;
                let mut changed = false;
                if let Ok(session) = &scripts {
                    session.set_geometry(&nodes, &rendered.boxes, rendered.height);
                    match session.observe(&mut nodes) {
                        Ok(value) => changed = value,
                        Err(error) => scripts = Err(error),
                    }
                }
                page = Some(rendered);
                if !changed {
                    break;
                }
            }
            dirty = false;
        }
        let mut effects = match &scripts {
            Ok(session) => session.take_effects(),
            Err(_) => Effects::default(),
        };
        if let Some(error) = startup_error.take() {
            effects.errors.push(error);
        }
        for request in &effects.requests {
            requested.insert(
                request.id,
                (request.kind, request.key.clone().unwrap_or_default()),
            );
        }
        let failed = scripts.is_err();
        let mut reuse_images = false;
        if let Some(page) = &mut page {
            page.javascript_failed = failed;
            page.javascript_bytes = scripts.as_ref().map_or(0, DocumentScripts::heap_bytes);
            page.javascript_timer_ms = scripts
                .as_ref()
                .ok()
                .and_then(DocumentScripts::timer_delay_ms);
            let count = assets.borrow().images.len();
            if count == sent_images {
                page.images.clear();
                reuse_images = true;
            } else {
                sent_images = count;
            }
        }
        let reply = Reply {
            page,
            reuse_images,
            effects,
            follow: follow.take(),
            failed,
            timer_ms: scripts
                .as_ref()
                .ok()
                .and_then(DocumentScripts::timer_delay_ms),
        };
        write_frame(&mut output, &reply, MAX_REPLY).map_err(|error| error.to_string())?;
        let Some(request) = read(&mut input)? else {
            return Ok(());
        };
        let Request::Update {
            width: next_width,
            height: next_height,
            update,
        } = request
        else {
            return Err("A sessão já está aberta.".into());
        };
        let next_width = next_width.clamp(1, 8192);
        let next_height = next_height.clamp(1, 8192);
        if matches!(update, Update::Layout) {
            dirty = true;
        }
        if next_width != width.get() || next_height != height {
            width.set(next_width);
            height = next_height;
            assets.borrow_mut().viewport_height = height;
            dirty = true;
            if let Ok(session) = &scripts
                && let Err(error) = session.resize(&mut nodes, next_width, next_height)
            {
                scripts = Err(error);
            }
        }
        let Ok(session) = &scripts else {
            continue;
        };
        let result = match update {
            Update::Layout => Ok(false),
            Update::Click { x, y } => session.click(&mut nodes, x, y).map(|(changed, href)| {
                follow = href;
                changed
            }),
            Update::ClickId(id) => session.click_id(&mut nodes, &id),
            Update::ClickHandle(handle) => {
                session
                    .click_handle(&mut nodes, handle)
                    .map(|(changed, href)| {
                        follow = href;
                        changed
                    })
            }
            Update::Input {
                handle,
                value,
                change,
                enter,
            } => session.input(&mut nodes, handle, &value, change, enter),
            Update::Timer => session.run_timers(&mut nodes),
            Update::Sockets(events) => session.socket_events(&mut nodes, &events),
            Update::Scroll(y) => session.scroll(&mut nodes, y),
            Update::Network(mut responses) => {
                for response in &mut responses {
                    let Some((kind, key)) = requested.remove(&response.id) else {
                        response.error = Some("Resposta inesperada.".into());
                        continue;
                    };
                    let kind = match kind {
                        RequestKind::Image => ResourceKind::Image,
                        RequestKind::Css => ResourceKind::Css,
                        RequestKind::Script | RequestKind::Fetch => continue,
                    };
                    if response.error.is_none() {
                        let body = std::mem::take(&mut response.body);
                        if subresources::add(&mut assets.borrow_mut(), kind, key, body) {
                            dirty = true;
                        } else {
                            response.error = Some("Recurso recusado.".into());
                        }
                    }
                }
                session.respond(&mut nodes, &responses)
            }
        };
        match result {
            Ok(changed) => dirty |= changed,
            Err(error) => {
                scripts = Err(error);
                dirty = true;
            }
        }
        // Scrolling and responses move elements into view without a new layout.
        if !dirty && let Ok(session) = &scripts {
            match session.observe(&mut nodes) {
                Ok(changed) => dirty = changed,
                Err(error) => {
                    scripts = Err(error);
                    dirty = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framed_ipc_rejects_oversize_and_truncated_messages() {
        assert!(read_frame::<Page>(&mut &[0, 0, 0, 8][..], 4).is_err());
        assert!(read_frame::<Page>(&mut &[0, 0, 0, 2, b'{'][..], 4).is_err());
        assert!(read_frame::<Page>(&mut &[][..], 4).unwrap().is_none());
    }
}
