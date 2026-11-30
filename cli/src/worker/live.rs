use super::{MAX_REPLY, Renderer, TIMEOUT};
use crate::{
    javascript::DocumentScripts,
    subresources::{self, RenderInput},
};
use apollo_engine::layout::Page;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    io::{self, Read, Write},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Arc, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Serialize, Deserialize)]
enum Request<T> {
    Open { input: T, width: i32 },
    Draw { width: i32 },
    Click { id: String, width: i32 },
    Timer { width: i32 },
}

pub enum Update {
    Layout,
    Click(String),
    Timer,
}

pub struct LiveRenderer {
    requests: Option<mpsc::Sender<Draw>>,
    supervisor: Option<JoinHandle<()>>,
}

struct Draw {
    width: i32,
    update: Update,
    reply: mpsc::SyncSender<Result<Page, String>>,
}

struct PipeWorker {
    child: Child,
    input: ChildStdin,
    output: ChildStdout,
}

impl Renderer {
    pub fn open_javascript(
        &self,
        input: Arc<RenderInput>,
        width: i32,
    ) -> Result<(LiveRenderer, Page), String> {
        let mut command = self.command();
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
            let page = worker.exchange(Request::Open {
                input: &input,
                width,
            });
            drop(input);
            let failed = page.is_err();
            if initial_reply.send(page).is_err() || failed {
                return;
            }
            while let Ok(draw) = draws.recv() {
                let request = match draw.update {
                    Update::Click(id) => Request::Click {
                        id,
                        width: draw.width,
                    },
                    Update::Layout => Request::Draw { width: draw.width },
                    Update::Timer => Request::Timer { width: draw.width },
                };
                let page = worker.exchange(request);
                let failed = page.is_err();
                if draw.reply.send(page).is_err() || failed {
                    break;
                }
            }
        });
        let handle = LiveRenderer {
            requests: Some(requests),
            supervisor: Some(supervisor),
        };
        let page = initial
            .recv()
            .map_err(|_| "O renderizador JavaScript encerrou.")??;
        Ok((handle, page))
    }
}

impl LiveRenderer {
    pub fn draw(&self, width: i32, update: Update) -> Result<Page, String> {
        let (reply, response) = mpsc::sync_channel(1);
        self.requests
            .as_ref()
            .expect("live renderer handle")
            .send(Draw {
                width,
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
        })
    }

    fn exchange(&mut self, request: Request<&RenderInput>) -> Result<Page, String> {
        let result = thread::scope(|scope| -> Result<Page, String> {
            let writer = scope
                .spawn(|| write_frame(&mut self.input, &request, subresources::MAX_WIRE as usize));
            let reader = scope.spawn(|| read_frame::<Page>(&mut self.output, MAX_REPLY));
            let deadline = Instant::now() + TIMEOUT;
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
            let page = reader
                .join()
                .map_err(|_| "Falha na leitura IPC.")?
                .map_err(|error| error.to_string())?
                .ok_or("O renderizador JavaScript encerrou.")?;
            if !page.validate() {
                return Err("Resposta inválida do renderizador JavaScript.".into());
            }
            Ok(page)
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

pub fn run() -> Result<(), String> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let read = |input: &mut io::StdinLock<'_>| {
        read_frame::<Request<RenderInput>>(input, subresources::MAX_WIRE as usize)
            .map_err(|error| error.to_string())
    };
    let Some(Request::Open {
        input: document,
        mut width,
    }) = read(&mut input)?
    else {
        return Err("Sessão JavaScript sem documento inicial.".into());
    };
    let mut nodes = apollo_engine::parse(&document.html).map_err(|error| error.to_string())?;
    let mut scripts = DocumentScripts::start(
        &mut nodes,
        document.script_base.as_deref(),
        &document.fetched,
    )
    .ok();
    let mut assets = subresources::decode(document.fetched, document.hidden, &nodes);
    loop {
        assets.scripting = scripts.is_some();
        let mut page =
            super::super::desktop::render_worker(&nodes, assets.clone(), width.clamp(1, 8192))?;
        page.javascript_failed = scripts.is_none();
        page.javascript_bytes = scripts.as_ref().map_or(0, DocumentScripts::heap_bytes);
        page.javascript_timer_ms = scripts.as_ref().and_then(DocumentScripts::timer_delay_ms);
        write_frame(&mut output, &page, MAX_REPLY).map_err(|error| error.to_string())?;
        match read(&mut input)? {
            Some(Request::Draw { width: next }) => width = next,
            Some(Request::Click { id, width: next }) => {
                width = next;
                if let Some(runtime) = &scripts
                    && runtime.click(&mut nodes, &id).is_err()
                {
                    // Runtime state may be partially changed even though the DOM wasn't committed.
                    scripts = None;
                }
            }
            Some(Request::Timer { width: next }) => {
                width = next;
                if let Some(runtime) = &scripts
                    && runtime.run_timer(&mut nodes).is_err()
                {
                    scripts = None;
                }
            }
            Some(Request::Open { .. }) => return Err("A sessão já está aberta.".into()),
            None => return Ok(()),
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
