//! The document renderer communicates over bounded stdin and stdout messages.
mod live;
pub use live::{Frame, LiveRenderer, Update, run as run_live};

use crate::desktop::FontPaths;
use crate::subresources::{self, Fetched, RenderInput};
use apollo_engine::{
    MAX_INPUT_BYTES,
    layout::{
        Page,
        assets::{self, MAX_RESOURCES, Resource},
    },
};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// Pages carry decoded images, up to 16 MiB of RGBA sent as base64.
const MAX_REPLY: usize = 32 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(3);
const PROTOCOL: [u8; 4] = *b"APL1";

#[derive(Clone)]
pub struct Renderer {
    executable: PathBuf,
    fonts: FontPaths,
}

impl Renderer {
    pub fn new(fonts: &FontPaths) -> Result<Self, String> {
        let canonical = |path: &Path| path.canonicalize().map_err(|error| error.to_string());
        Ok(Self {
            executable: std::env::current_exe().map_err(|error| error.to_string())?,
            fonts: FontPaths {
                sans: canonical(&fonts.sans)?,
                serif: fonts.serif.as_deref().map(canonical).transpose()?,
                mono: fonts.mono.as_deref().map(canonical).transpose()?,
            },
        })
    }

    pub fn probe(&self) -> Result<(), String> {
        self.render(&RenderInput::new("<p>Apollo</p>".into()), 160)
            .map(|_| ())
    }

    pub fn audit(&self) -> Result<(), String> {
        let input = RenderInput {
            html: "<img src='audit.png'>".into(),
            script_base: None,
            hidden: Vec::new(),
            fetched: vec![Fetched {
                resource: Resource {
                    kind: assets::ResourceKind::Image,
                    href: "audit.png".into(),
                },
                body: include_bytes!("../../fixtures/amostra.png").to_vec(),
            }],
        };
        let page = self.render(&input, 160)?;
        if page.images.len() != 1
            || !matches!(
                page.commands.first(),
                Some(apollo_engine::layout::Paint::Image { bitmap: 0, .. })
            )
        {
            return Err("O renderizador isolado não confirmou a pintura PNG.".into());
        }
        let mut marker = tempfile::NamedTempFile::new().map_err(|error| error.to_string())?;
        writeln!(marker, "sandbox audit marker").map_err(|error| error.to_string())?;
        let port =
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|error| error.to_string())?;
        let address = port.local_addr().map_err(|error| error.to_string())?;
        let mut command = self.command();
        command
            .env("APOLLO_SANDBOX_AUDIT", "host")
            .args(["--audit-worker", &address.to_string()]);
        let path = marker
            .path()
            .to_str()
            .ok_or("Caminho de teste precisa estar em UTF-8.")?;
        let reply = exchange(command, path.as_bytes())?;
        if reply != b"APOLLO-AUDIT-1" {
            return Err("A política de isolamento falhou no diagnóstico.".into());
        }
        Ok(())
    }

    pub fn audit_javascript(&self) -> Result<(), String> {
        use crate::javascript::Config;
        self.audit()?;
        let text = |page: &Option<Page>, expected: &str| {
            page.as_ref().is_some_and(|page| {
                page.commands.iter().any(|command| {
                    matches!(command, apollo_engine::layout::Paint::Text { value, .. } if value == expected)
                })
            })
        };
        let input = RenderInput::new(include_str!("../../fixtures/javascript-local.html").into());
        let renderer = self.clone();
        // Match the UI: the navigation task ends before its document receives clicks.
        let (worker, first) = thread::spawn(move || {
            renderer.open_javascript(std::sync::Arc::new(input), Config::default(), 500, 400)
        })
        .join()
        .map_err(|_| "Falha na tarefa de abertura JavaScript.")??;
        let click = worker.draw(500, 400, Update::ClickId("counter".into()))?;
        let resize = worker.draw(320, 400, Update::Layout)?;
        let next = worker.draw(320, 400, Update::ClickId("counter".into()))?;
        for (frame, expected) in [
            (&first, "Cliques-0"),
            (&click, "Cliques-1"),
            (&resize, "Cliques-1"),
            (&next, "Cliques-2"),
        ] {
            if frame.failed || !text(&frame.page, expected) {
                return Err(
                    "O renderizador isolado não confirmou estado JavaScript persistente.".into(),
                );
            }
        }
        let input = RenderInput::new(
            "<p id='test'>Espera</p><script>setTimeout(() => { document.getElementById('test').textContent = 'Tempo-ok'; }, 10);</script>".into(),
        );
        let (worker, first) =
            self.open_javascript(std::sync::Arc::new(input), Config::default(), 500, 400)?;
        let delay = first
            .page
            .as_ref()
            .and_then(|page| page.javascript_timer_ms)
            .ok_or("O timer não foi agendado.")?;
        thread::sleep(Duration::from_millis(u64::from(delay) + 5));
        let settled = worker.draw(500, 400, Update::Timer)?;
        if settled.failed
            || settled
                .page
                .as_ref()
                .is_none_or(|page| page.javascript_timer_ms.is_some())
            || !text(&settled.page, "Tempo-ok")
        {
            return Err("O renderizador isolado não confirmou o timer JavaScript.".into());
        }
        Ok(())
    }

    pub fn discover(&self, html: &str, scripting: bool) -> Result<assets::Discovery, String> {
        let mut command = self.command();
        command.args(["--discover-worker", if scripting { "1" } else { "0" }]);
        let response = exchange(command, html.as_bytes())?;
        let discovery: assets::Discovery =
            serde_json::from_slice(&response).map_err(|_| "Manifesto IPC inválido.")?;
        let names = |names: &[String]| {
            names.len() > assets::MAX_NAMES
                || names.iter().any(|name| name.len() > assets::MAX_NAME_BYTES)
        };
        if discovery.resources.len() > MAX_RESOURCES
            || discovery.resources.iter().any(|item| {
                item.href.len() > 8192 || !scripting && item.kind == assets::ResourceKind::Script
            })
            || names(&discovery.classes)
            || names(&discovery.ids)
        {
            return Err("Manifesto IPC acima dos limites.".into());
        }
        Ok(discovery)
    }

    pub fn missing_modules(&self, input: &RenderInput) -> Result<Vec<String>, String> {
        let mut command = self.command();
        command.args(["--module-worker", "1"]);
        let request = serde_json::to_vec(input).map_err(|error| error.to_string())?;
        if request.len() as u64 > subresources::MAX_WIRE {
            return Err("Pedido IPC acima do limite.".into());
        }
        let response = exchange(command, &request)?;
        let urls: Vec<String> =
            serde_json::from_slice(&response).map_err(|_| "Manifesto de módulos inválido.")?;
        if urls.len() > MAX_RESOURCES || urls.iter().any(|url| url.len() > 8192) {
            return Err("Manifesto de módulos acima do limite.".into());
        }
        Ok(urls)
    }

    pub fn render(&self, input: &RenderInput, width: i32) -> Result<Page, String> {
        let width = width.clamp(1, 8192).to_string();
        let mut command = self.command();
        command.args(["--render-worker", &width]);
        let request = serde_json::to_vec(input).map_err(|error| error.to_string())?;
        if request.len() as u64 > subresources::MAX_WIRE {
            return Err("Pedido IPC acima do limite.".into());
        }
        let bytes = exchange(command, &request)?;
        let data = bytes
            .strip_prefix(&PROTOCOL)
            .ok_or("Versão de IPC inválida.")?;
        let page: Page =
            serde_json::from_slice(data).map_err(|_| "Resposta inválida do renderizador.")?;
        if !page.validate() {
            return Err("Geometria inválida recebida do renderizador.".into());
        }
        Ok(page)
    }

    fn command(&self) -> Command {
        self.limited(512, 2)
    }

    /// A document with scripts keeps its renderer while the tab shows it, so
    /// its CPU limit covers the whole visit rather than one layout.
    fn live_command(&self) -> Command {
        self.limited(1024, 120)
    }

    fn limited(&self, memory_mib: u64, cpu_seconds: u32) -> Command {
        let mut command = Command::new("/usr/bin/prlimit");
        let memory = memory_mib * 1024 * 1024;
        command
            .env_clear()
            .arg(format!("--as={memory}:{memory}"))
            .arg(format!("--cpu={cpu_seconds}:{cpu_seconds}"))
            .args([
                "--core=0:0",
                "--",
                "/usr/bin/bwrap",
                "--unshare-all",
                "--unshare-user",
                "--disable-userns",
                "--die-with-parent",
                "--new-session",
                "--cap-drop",
                "ALL",
                "--clearenv",
                // Decoder threads share malloc arenas: each new arena reserves
                // 64 MB of address space, which counts against `--as`.
                "--setenv",
                "MALLOC_ARENA_MAX",
                "2",
                "--ro-bind",
                "/usr/lib",
                "/usr/lib",
                "--ro-bind-try",
                "/usr/lib64",
                "/usr/lib64",
                "--symlink",
                "usr/lib",
                "/lib",
                "--symlink",
                "usr/lib64",
                "/lib64",
                "--chdir",
                "/",
                "--ro-bind",
            ])
            .arg(&self.executable)
            .args(["/apollo", "--ro-bind"])
            .arg(&self.fonts.sans)
            .arg("/font.ttf");
        for (path, target) in [
            (&self.fonts.serif, "/serif.ttf"),
            (&self.fonts.mono, "/mono.ttf"),
        ] {
            if let Some(path) = path {
                command.arg("--ro-bind").arg(path).arg(target);
            }
        }
        command.args(["--remount-ro", "/", "--", "/apollo"]);
        command
    }
}

fn exchange(mut command: Command, data: &[u8]) -> Result<Vec<u8>, String> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("Falha ao iniciar o renderizador isolado: {error}"))?;
    let mut input = child.stdin.take().expect("piped stdin");
    let output = child.stdout.take().expect("piped stdout");
    thread::scope(|scope| {
        let writer = scope.spawn(move || input.write_all(data));
        let reader = scope.spawn(move || {
            let mut bytes = Vec::new();
            output
                .take((MAX_REPLY + 1) as u64)
                .read_to_end(&mut bytes)?;
            Ok::<_, io::Error>(bytes)
        });
        let deadline = Instant::now() + TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err("O renderizador isolado excedeu seu tempo ou falhou.");
                }
            }
        }?;
        let written = writer.join().map_err(|_| "Falha ao enviar o documento.")?;
        let bytes = reader
            .join()
            .map_err(|_| "Falha ao ler o renderizador.")?
            .map_err(|error| error.to_string())?;
        if !status.success() || written.is_err() || bytes.len() > MAX_REPLY {
            return Err("O renderizador isolado falhou ou excedeu seu limite de resposta.".into());
        }
        Ok(bytes)
    })
}

pub fn audit_child(address: &str) -> Result<(), String> {
    let address: SocketAddr = address
        .parse()
        .map_err(|_| "Endereço de diagnóstico inválido.")?;
    if !address.ip().is_loopback() {
        return Err("O teste de rede requer loopback.".into());
    }
    let mut marker = String::new();
    io::stdin()
        .take(4096)
        .read_to_string(&mut marker)
        .map_err(|error| error.to_string())?;
    if marker.is_empty()
        || std::env::var_os("APOLLO_SANDBOX_AUDIT").is_some()
        || !matches!(std::fs::metadata(&marker), Err(error) if error.kind() == io::ErrorKind::NotFound)
        || Path::new("/proc/self").exists()
        || TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok()
    {
        return Err("Recurso externo visível no renderizador de diagnóstico.".into());
    }
    print!("APOLLO-AUDIT-1");
    Ok(())
}

pub fn run(width: &str) -> Result<(), String> {
    let width: i32 = width.parse().map_err(|_| "Largura inválida.")?;
    if !(1..=8192).contains(&width) {
        return Err("Largura fora dos limites.".into());
    }
    let bytes = subresources::read_wire()?;
    let request: RenderInput =
        serde_json::from_slice(&bytes).map_err(|_| "Pedido IPC inválido.")?;
    let nodes = apollo_engine::parse(&request.html).map_err(|error| error.to_string())?;
    let page = super::desktop::render_worker(
        &nodes,
        subresources::decode(request.fetched, request.hidden, &nodes),
        width,
    )?;
    let mut output = io::stdout().lock();
    output
        .write_all(&PROTOCOL)
        .map_err(|error| error.to_string())?;
    serde_json::to_writer(output, &page).map_err(|error| error.to_string())
}

pub fn discover_child(scripting: bool) -> Result<(), String> {
    let mut html = String::new();
    io::stdin()
        .take(MAX_INPUT_BYTES as u64 + 1)
        .read_to_string(&mut html)
        .map_err(|error| error.to_string())?;
    let nodes = apollo_engine::parse(&html).map_err(|error| error.to_string())?;
    serde_json::to_writer(
        io::stdout().lock(),
        &assets::discover_document(&nodes, scripting),
    )
    .map_err(|error| error.to_string())
}

pub fn module_child() -> Result<(), String> {
    let bytes = subresources::read_wire()?;
    let input: RenderInput =
        serde_json::from_slice(&bytes).map_err(|_| "Pedido de módulos inválido.")?;
    let urls = crate::javascript::missing_modules(&input)?;
    serde_json::to_writer(io::stdout().lock(), &urls).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_failure_is_reported_and_the_next_exchange_can_run() {
        assert!(exchange(Command::new("/usr/bin/false"), b"document").is_err());
        assert_eq!(
            exchange(Command::new("/usr/bin/cat"), b"document").unwrap(),
            b"document"
        );
    }
}
