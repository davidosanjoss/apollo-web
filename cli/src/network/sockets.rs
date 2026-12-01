//! WebSockets for scripts. Each socket runs on a thread of the browser
//! process, after the same checks as `fetch` (`Session::websocket_target`).
//! The handshake carries the page `Origin` and no cookies. Messages either
//! way are limited to `MAX_SOCKET_MESSAGE`, and events wait in a bounded
//! queue until the page's next script task.

use super::{Blocked, Session};
use crate::javascript::{MAX_SOCKET_MESSAGE, SocketCommand, SocketEvent};
use reqwest::Url;
use std::{
    collections::{HashMap, VecDeque},
    io::ErrorKind,
    net::TcpStream,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    time::Duration,
};
use tungstenite::{Message, client::IntoClientRequest, protocol::WebSocketConfig};

/// Open sockets per page and events waiting for the page.
const MAX_SOCKETS: usize = 16;
const MAX_QUEUED: usize = 4096;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
/// How long a socket thread waits for data before checking for messages
/// to send.
const POLL: Duration = Duration::from_millis(30);

enum Outgoing {
    Text(String),
    Binary(Vec<u8>),
    Close(u16, String),
}

/// The sockets of one page.
#[derive(Default)]
pub struct Hub {
    sockets: HashMap<u32, Sender<Outgoing>>,
    events: Arc<Mutex<VecDeque<SocketEvent>>>,
}

impl Hub {
    /// Whether events wait for the page.
    pub fn pending(&self) -> bool {
        self.events.lock().is_ok_and(|events| !events.is_empty())
    }

    pub fn take_events(&self) -> Vec<SocketEvent> {
        self.events
            .lock()
            .map(|mut events| events.drain(..).collect())
            .unwrap_or_default()
    }

    /// Closes every socket, as when the page goes away.
    pub fn close_all(&mut self) {
        for (_, sender) in self.sockets.drain() {
            let _ = sender.send(Outgoing::Close(1001, String::new()));
        }
        if let Ok(mut events) = self.events.lock() {
            events.clear();
        }
    }

    pub fn apply(
        &mut self,
        commands: Vec<SocketCommand>,
        session: &Arc<Session>,
        origin: &Url,
        protect: bool,
    ) -> Blocked {
        let mut blocked = Blocked::default();
        for command in commands {
            match command {
                SocketCommand::Open { id, url, protocols } => {
                    self.open(id, &url, protocols, session, origin, protect, &mut blocked);
                }
                SocketCommand::Text { id, data } => self.send(id, Outgoing::Text(data)),
                SocketCommand::Binary { id, data } => self.send(id, Outgoing::Binary(data)),
                SocketCommand::Close { id, code, reason } => {
                    self.send(id, Outgoing::Close(code, reason));
                    self.sockets.remove(&id);
                }
            }
        }
        blocked
    }

    fn send(&mut self, id: u32, message: Outgoing) {
        if let Some(sender) = self.sockets.get(&id)
            && sender.send(message).is_err()
        {
            self.sockets.remove(&id);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn open(
        &mut self,
        id: u32,
        address: &str,
        protocols: Vec<String>,
        session: &Arc<Session>,
        origin: &Url,
        protect: bool,
        blocked: &mut Blocked,
    ) {
        let events = self.events.clone();
        if self.sockets.len() >= MAX_SOCKETS || self.sockets.contains_key(&id) {
            fail(&events, id, "WebSockets demais nesta página.".into());
            return;
        }
        let (url, addresses) = match session.websocket_target(origin, address, protect, blocked) {
            Ok(target) => target,
            Err(error) => {
                fail(&events, id, error);
                return;
            }
        };
        let (sender, receiver) = mpsc::channel();
        self.sockets.insert(id, sender);
        let page = origin.origin().ascii_serialization();
        std::thread::spawn(move || {
            if let Err(error) = run(id, &url, &addresses, &protocols, &page, &events, &receiver) {
                fail(&events, id, error);
            }
        });
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.close_all();
    }
}

fn push(events: &Mutex<VecDeque<SocketEvent>>, event: SocketEvent) -> bool {
    let Ok(mut events) = events.lock() else {
        return false;
    };
    if events.len() >= MAX_QUEUED {
        return false;
    }
    events.push_back(event);
    true
}

fn fail(events: &Mutex<VecDeque<SocketEvent>>, id: u32, message: String) {
    push(events, SocketEvent::Error { id, message });
    push(
        events,
        SocketEvent::Close {
            id,
            code: 1006,
            reason: String::new(),
            clean: false,
        },
    );
}

fn run(
    id: u32,
    url: &Url,
    addresses: &[std::net::SocketAddr],
    protocols: &[String],
    origin: &str,
    events: &Mutex<VecDeque<SocketEvent>>,
    outgoing: &Receiver<Outgoing>,
) -> Result<(), String> {
    let stream = addresses
        .iter()
        .find_map(|address| TcpStream::connect_timeout(address, CONNECT_TIMEOUT).ok())
        .ok_or("Falha ao conectar o WebSocket.")?;
    let control = stream.try_clone().map_err(|error| error.to_string())?;
    control
        .set_read_timeout(Some(CONNECT_TIMEOUT))
        .and_then(|()| control.set_write_timeout(Some(CONNECT_TIMEOUT)))
        .map_err(|error| error.to_string())?;
    let _ = control.set_nodelay(true);
    let mut request = url
        .as_str()
        .into_client_request()
        .map_err(|error| error.to_string())?;
    let headers = request.headers_mut();
    let header = |value: &str| {
        tungstenite::http::HeaderValue::from_str(value)
            .map_err(|_| "Cabeçalho inválido.".to_owned())
    };
    headers.insert("Origin", header(origin)?);
    headers.insert("User-Agent", header(crate::javascript::USER_AGENT)?);
    if !protocols.is_empty() {
        headers.insert("Sec-WebSocket-Protocol", header(&protocols.join(", "))?);
    }
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_SOCKET_MESSAGE))
        .max_frame_size(Some(MAX_SOCKET_MESSAGE));
    let (mut socket, response) =
        tungstenite::client_tls_with_config(request, stream, Some(config), None)
            .map_err(|error| format!("Handshake do WebSocket falhou: {error}"))?;
    let protocol = response
        .headers()
        .get("Sec-WebSocket-Protocol")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    if !protocol.is_empty() && !protocols.contains(&protocol) {
        return Err("O servidor escolheu um subprotocolo não oferecido.".into());
    }
    control
        .set_read_timeout(Some(POLL))
        .map_err(|error| error.to_string())?;
    push(events, SocketEvent::Open { id, protocol });
    loop {
        loop {
            let message = match outgoing.try_recv() {
                Ok(Outgoing::Text(text)) => Message::text(text),
                Ok(Outgoing::Binary(data)) => Message::binary(data),
                Ok(Outgoing::Close(code, reason)) => {
                    let _ = socket.close(Some(tungstenite::protocol::CloseFrame {
                        code: code.into(),
                        reason: reason.into(),
                    }));
                    let _ = socket.flush();
                    push(
                        events,
                        SocketEvent::Close {
                            id,
                            code,
                            reason: String::new(),
                            clean: true,
                        },
                    );
                    return Ok(());
                }
                Err(TryRecvError::Empty) => break,
                // The page is gone.
                Err(TryRecvError::Disconnected) => {
                    let _ = socket.close(None);
                    let _ = socket.flush();
                    return Ok(());
                }
            };
            socket.send(message).map_err(|error| error.to_string())?;
        }
        let event = match socket.read() {
            Ok(Message::Text(text)) => SocketEvent::Text {
                id,
                data: text.to_string(),
            },
            Ok(Message::Binary(data)) => SocketEvent::Binary {
                id,
                data: data.to_vec(),
            },
            Ok(Message::Close(frame)) => {
                let (code, reason) = frame.map_or((1005, String::new()), |frame| {
                    (frame.code.into(), frame.reason.to_string())
                });
                let _ = socket.flush();
                push(
                    events,
                    SocketEvent::Close {
                        id,
                        code,
                        reason,
                        clean: true,
                    },
                );
                return Ok(());
            }
            Ok(_) => continue,
            Err(tungstenite::Error::Io(error))
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                let _ = socket.flush();
                continue;
            }
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                push(
                    events,
                    SocketEvent::Close {
                        id,
                        code: 1006,
                        reason: String::new(),
                        clean: false,
                    },
                );
                return Ok(());
            }
            Err(error) => return Err(error.to_string()),
        };
        if !push(events, event) {
            let _ = socket.close(Some(tungstenite::protocol::CloseFrame {
                code: 1008u16.into(),
                reason: "fila cheia".into(),
            }));
            return Err("A página não acompanhou as mensagens do WebSocket.".into());
        }
    }
}
