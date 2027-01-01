//! mcp-stdio bridges MCP stdin/stdout to the app socket. Stdout carries one MCP message per line; diagnostics use stderr. Stores no vault or Odoo credentials and requires no proxy token.
//! The agent's session outlives the app: while Odx is closed or locked the connector keeps trying, and opens the session again when it is back.
use crate::{
    config::validate_json,
    transports::{
        mcp,
        socket::{MAX_FRAME, WIRE_VERSION, read_frame, write_frame},
    },
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    path::Path,
    time::Duration,
};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt},
    net::{
        UnixStream,
        unix::{OwnedReadHalf, OwnedWriteHalf},
    },
    sync::mpsc,
    time::Instant,
};

/// How often Odx is looked for while it is closed or locked.
const RETRY: Duration = Duration::from_millis(250);
/// How long a request waits for Odx before it is answered with an error; the session stays open.
const WAIT: Duration = Duration::from_secs(30);
/// Requests waiting for Odx; one more is answered with an error.
const MAX_WAITING: usize = 64;
/// Id of the `initialize` the connector repeats; its answer never reaches the agent.
const REPLAY_ID: &str = "odx-connector-initialize";

/// Read at most MAX_FRAME bytes per line; Ok(None) on EOF.
async fn read_line<R: AsyncBufRead + Unpin>(
    input: &mut R,
) -> std::io::Result<Option<Result<Vec<u8>, ()>>> {
    let mut line = Vec::new();
    let mut too_long = false;
    loop {
        let buf = input.fill_buf().await?;
        if buf.is_empty() {
            return Ok(if line.is_empty() && !too_long {
                None
            } else {
                Some(if too_long { Err(()) } else { Ok(line) })
            });
        }
        let (chunk, done) = match buf.iter().position(|b| *b == b'\n') {
            Some(i) => (&buf[..i], Some(i + 1)),
            None => (buf, None),
        };
        if !too_long {
            if line.len() + chunk.len() > MAX_FRAME {
                too_long = true;
                line.clear();
            } else {
                line.extend_from_slice(chunk);
            }
        }
        let consumed = done.unwrap_or(buf.len());
        input.consume(consumed);
        if done.is_some() {
            return Ok(Some(if too_long { Err(()) } else { Ok(line) }));
        }
    }
}

async fn emit<W: AsyncWrite + Unpin>(out: &mut W, message: &Value) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    out.write_all(&line).await?;
    out.flush().await
}

/// Answer the client's first request with `reason`, so MCP clients can show why Odx is unavailable instead of a bare failure.
/// Notifications get no reply; stop after one reply, EOF or 10 s.
pub async fn report<R, W>(mut input: R, mut output: W, reason: &str)
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let first_request = async {
        while let Ok(Some(Ok(line))) = read_line(&mut input).await {
            if let Ok(message) = validate_json(&line)
                && let Some(id) = message
                    .get("id")
                    .filter(|id| id.is_string() || id.is_number())
            {
                return Some(id.clone());
            }
        }
        None
    };
    if let Ok(Some(id)) = tokio::time::timeout(Duration::from_secs(10), first_request).await {
        let reply = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": format!("Odx unavailable: {reason}")}});
        let _ = emit(&mut output, &reply).await;
    }
}

/// Why there is no connection.
struct Lost {
    reason: String,
    /// Trying again cannot help: the app refused this connector or the user closed the connection.
    fatal: bool,
}
impl Lost {
    fn retry(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            fatal: false,
        }
    }
}

fn unavailable(id: &Value, reason: &str) -> Value {
    failure(id, -32000, &format!("Odx unavailable: {reason}"))
}
fn failure(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// A request's id: strings and numbers only, as JSON-RPC allows.
fn request_id(message: &Value) -> Option<&Value> {
    message
        .get("id")
        .filter(|id| id.is_string() || id.is_number())
        .filter(|_| message.get("method").is_some())
}

/// The app's side of a session: frames to it, and what it sends until it closes.
struct Link {
    writer: OwnedWriteHalf,
    messages: mpsc::Receiver<Result<Value, Lost>>,
}

impl Link {
    /// Connect and, when the agent already opened a 2025-06-18 session, open it again.
    async fn open(socket: &Path, session: Option<&Value>) -> Result<Self, Lost> {
        let (mut reader, mut writer) = connect(socket).await?;
        if let Some(initialize) = session {
            let mut message = initialize.clone();
            message["id"] = json!(REPLAY_ID);
            let reopened = async {
                write_frame(&mut writer, &request_frame(&message)).await?;
                loop {
                    match read_frame(&mut reader).await? {
                        Some(frame) if frame["message"]["id"] == REPLAY_ID => return Ok(()),
                        Some(_) => {}
                        None => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                    }
                }
            };
            tokio::time::timeout(Duration::from_secs(5), reopened)
                .await
                .map_err(|_| Lost::retry("Odx did not respond to the connection"))?
                .map_err(|_: std::io::Error| Lost::retry("Odx connection lost"))?;
        }
        let (tx, messages) = mpsc::channel(64);
        tokio::spawn(async move {
            loop {
                let next = match read_frame(&mut reader).await {
                    Ok(Some(frame)) if frame["v"] == WIRE_VERSION => match frame["kind"].as_str() {
                        Some("response" | "notification") => Ok(frame["message"].clone()),
                        Some("error") => Err(refusal(&frame)),
                        _ => Err(Lost::retry("Odx sent an unknown message")),
                    },
                    _ => Err(Lost::retry("Odx was closed")),
                };
                let ended = next.is_err();
                if tx.send(next).await.is_err() || ended {
                    return;
                }
            }
        });
        Ok(Self { writer, messages })
    }
}

fn request_frame(message: &Value) -> Value {
    json!({"v": WIRE_VERSION, "kind": "request", "id": "1", "message": message})
}

/// The agent's session as the connector sees it.
struct Session {
    out: mpsc::Sender<Value>,
    link: Result<Link, Lost>,
    /// The app accepted this connector at least once.
    connected: bool,
    /// The agent's `initialize`, to open the session again.
    initialize: Option<Value>,
    /// Requests the app has and has not answered, by id.
    sent: HashMap<String, Value>,
    /// Requests that arrived while there was no app, oldest first.
    waiting: VecDeque<(Instant, Value)>,
}

impl Session {
    async fn emit(&self, message: Value) {
        let _ = self.out.send(message).await;
    }

    /// One message from the agent.
    async fn handle_agent(&mut self, message: Value) {
        if message["method"] == "notifications/cancelled" {
            let id = &message["params"]["requestId"];
            self.sent.remove(&id.to_string());
            self.waiting.retain(|(_, waiting)| waiting["id"] != *id);
        }
        if self.link.is_ok() {
            return self.forward(message).await;
        }
        let Some(id) = request_id(&message).cloned() else {
            return; // Notifications mean nothing to a later connection.
        };
        // What an agent needs to start is answered here, so opening it before Odx does not leave it without Odx.
        let local = match message["method"].as_str() {
            Some("initialize") if self.initialize.is_none() => {
                self.initialize = Some(message.clone());
                Some(mcp::session_opening(true))
            }
            _ if self.initialize.is_none() => None,
            Some("ping") => Some(json!({})),
            // Announced as changed once Odx is back.
            Some("tools/list") => Some(json!({"tools": []})),
            Some("resources/list") => Some(json!({"resources": []})),
            Some("prompts/list") => Some(json!({"prompts": []})),
            _ => None,
        };
        if let Some(result) = local {
            self.emit(json!({"jsonrpc": "2.0", "id": id, "result": result}))
                .await;
        } else if self.waiting.len() >= MAX_WAITING {
            self.emit(unavailable(&id, "too many requests waiting for it"))
                .await;
        } else {
            self.waiting.push_back((Instant::now() + WAIT, message));
        }
    }

    async fn forward(&mut self, message: Value) {
        let Ok(link) = &mut self.link else { return };
        let frame = request_frame(&message);
        // Reject envelopes exceeding the frame limit even if the input line fits; keep the session open.
        if !serde_json::to_vec(&frame).is_ok_and(|b| b.len() <= MAX_FRAME) {
            let id = message.get("id").cloned().unwrap_or(Value::Null);
            return self.emit(failure(&id, -32600, TOO_LONG)).await;
        }
        if let Some(id) = request_id(&message) {
            self.sent.insert(id.to_string(), id.clone());
        }
        if message["method"] == "initialize" && self.initialize.is_none() {
            self.initialize = Some(message);
        }
        if write_frame(&mut link.writer, &frame).await.is_err() {
            self.lose(Lost::retry("Odx was closed")).await;
        }
    }

    async fn handle_app(&mut self, message: Result<Value, Lost>) {
        match message {
            Ok(message) => {
                if message.get("method").is_none() {
                    self.sent.remove(&message["id"].to_string());
                }
                self.emit(message).await;
            }
            Err(lost) => self.lose(lost).await,
        }
    }

    /// The app is gone: what it had is answered, never sent again, because it may have run.
    async fn lose(&mut self, lost: Lost) {
        let reason = format!(
            "{} before it answered. If this was a write it may have been applied: check it before repeating it",
            lost.reason
        );
        let opening = self.initialize.as_ref().map(|m| m["id"].to_string());
        // Never opened: the agent has to ask again.
        if opening.is_some_and(|id| self.sent.contains_key(&id)) {
            self.initialize = None;
        }
        for (_, id) in std::mem::take(&mut self.sent) {
            self.emit(unavailable(&id, &reason)).await;
        }
        self.link = Err(lost);
    }

    /// Try the app again; once it is back, send what was waiting and have the agent read its tools again.
    async fn reconnect(&mut self, socket: &Path) {
        self.link = Link::open(socket, self.initialize.as_ref()).await;
        if self.link.is_err() {
            return;
        }
        self.connected = true;
        if self.initialize.is_some() {
            for list in ["tools", "resources", "prompts"] {
                let method = format!("notifications/{list}/list_changed");
                self.emit(json!({"jsonrpc": "2.0", "method": method})).await;
            }
        }
        for (_, message) in std::mem::take(&mut self.waiting) {
            // Lost again: the rest keeps waiting.
            self.handle_agent(message).await;
        }
    }

    /// Answer the waiting requests that have waited enough, or all of them.
    async fn give_up(&mut self, all: bool) {
        let Err(lost) = &self.link else { return };
        let reason = format!(
            "{}. The connection resumes by itself; repeat the request then",
            lost.reason
        );
        while let Some((deadline, _)) = self.waiting.front()
            && (all || *deadline <= Instant::now())
        {
            if let Some((_, message)) = self.waiting.pop_front() {
                self.emit(unavailable(&message["id"], &reason)).await;
            }
        }
    }
}

const TOO_LONG: &str = "Invalid Request: message exceeds 1 MiB";

/// Run until stdin EOF, reconnecting to the app as needed. Errors, for stderr: the app refused the connector, the user
/// closed the connection, or the agent left while there was no app.
pub async fn run<R, W>(socket: &Path, mut input: R, mut output: W) -> Result<(), String>
where
    R: AsyncBufRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    // One stdout writer handles app messages and local answers.
    let (out, mut out_rx) = mpsc::channel::<Value>(64);
    let stdout_task = tokio::spawn(async move {
        while let Some(message) = out_rx.recv().await {
            if emit(&mut output, &message).await.is_err() {
                break;
            }
        }
    });
    // A task of its own: reading a line cannot be interrupted halfway.
    let (line_tx, mut lines) = mpsc::channel(1);
    let stdin_task = tokio::spawn(async move {
        while let Some(line) = read_line(&mut input).await.transpose() {
            let ended = line.is_err();
            if line_tx.send(line).await.is_err() || ended {
                return;
            }
        }
    });
    let link = Link::open(socket, None).await;
    let mut session = Session {
        out,
        connected: link.is_ok(),
        link,
        initialize: None,
        sent: HashMap::new(),
        waiting: VecDeque::new(),
    };
    let mut retry_at = Instant::now() + RETRY;
    let mut result = loop {
        if let Err(lost) = &session.link
            && lost.fatal
        {
            let reason = lost.reason.clone();
            // An agent that was refused at once has not asked anything yet: its first request gets the reason.
            if !session.connected && session.initialize.is_none() && session.waiting.is_empty() {
                let first = async {
                    while let Some(Ok(line)) = lines.recv().await {
                        if let Some(Ok(message)) = line.ok().map(|line| validate_json(&line))
                            && let Some(id) = request_id(&message)
                        {
                            return Some(id.clone());
                        }
                    }
                    None
                };
                if let Ok(Some(id)) = tokio::time::timeout(Duration::from_secs(10), first).await {
                    session.emit(unavailable(&id, &reason)).await;
                }
            }
            session.give_up(true).await;
            break Err(reason);
        }
        let received = async {
            match &mut session.link {
                Ok(link) => link.messages.recv().await,
                Err(_) => {
                    tokio::time::sleep_until(retry_at).await;
                    None
                }
            }
        };
        tokio::select! {
            line = lines.recv() => match line {
                None => break Ok(()),
                Some(Err(_)) => break Err("could not read stdin".to_string()),
                Some(Ok(Err(()))) => session.emit(failure(&Value::Null, -32600, TOO_LONG)).await,
                Some(Ok(Ok(bytes))) if bytes.iter().all(u8::is_ascii_whitespace) => {}
                Some(Ok(Ok(bytes))) => match validate_json(&bytes) {
                    Ok(message) => session.handle_agent(message).await,
                    Err(_) => session.emit(failure(&Value::Null, -32700, "Parse error")).await,
                },
            },
            message = received => match message {
                Some(message) => session.handle_app(message).await,
                None if session.link.is_ok() => session.lose(Lost::retry("Odx was closed")).await,
                None => {
                    session.reconnect(socket).await;
                    retry_at = Instant::now() + RETRY;
                    session.give_up(false).await;
                }
            },
        }
    };
    session.give_up(true).await;
    match session.link {
        Ok(Link {
            writer,
            mut messages,
        }) => {
            drop(writer); // App EOF cancels this connection's unsent work.
            // Deliver buffered messages without retrying.
            let _ = tokio::time::timeout(Duration::from_millis(500), async {
                while let Some(Ok(message)) = messages.recv().await {
                    let _ = session.out.send(message).await;
                }
            })
            .await;
        }
        Err(lost) if result.is_ok() => result = Err(lost.reason),
        Err(_) => {}
    }
    stdin_task.abort();
    drop(session.out);
    let _ = stdout_task.await;
    result
}

/// What the app's `error` frame says.
fn refusal(frame: &Value) -> Lost {
    let message = frame["message"].as_str().unwrap_or("unknown error");
    Lost {
        reason: message.to_owned(),
        fatal: matches!(
            frame["code"].as_str(),
            Some("incompatible_connector" | "disconnected")
        ),
    }
}

/// Connect to the app socket, check its user and complete the hello handshake.
async fn connect(socket: &Path) -> Result<(OwnedReadHalf, OwnedWriteHalf), Lost> {
    let stream = tokio::time::timeout(Duration::from_secs(5), UnixStream::connect(socket))
        .await
        .map_err(|_| Lost::retry("timed out connecting to Odx"))?
        .map_err(|_| Lost::retry("Odx is not open; could not connect to its local socket"))?;
    let peer = stream
        .peer_cred()
        .map_err(|_| Lost::retry("could not verify the Odx user"))?;
    // SAFETY: geteuid takes no pointers and does not modify the process.
    if peer.uid() != unsafe { libc::geteuid() } {
        return Err(Lost {
            reason: "MCP socket belongs to another user".into(),
            fatal: true,
        });
    }
    let (mut reader, mut writer) = stream.into_split();
    write_frame(&mut writer, &json!({"v": WIRE_VERSION, "kind": "hello"}))
        .await
        .map_err(|_| Lost::retry("could not establish the Odx connection"))?;
    let reply = tokio::time::timeout(Duration::from_secs(5), read_frame(&mut reader))
        .await
        .map_err(|_| Lost::retry("Odx did not respond to the connection"))?
        .map_err(|_| Lost::retry("Odx connection lost"))?
        .ok_or_else(|| Lost::retry("Odx connection closed"))?;
    if reply["v"] != WIRE_VERSION {
        return Err(Lost {
            reason: "Odx and its MCP connector are different versions; restart the agent".into(),
            fatal: true,
        });
    }
    if reply["kind"] != "ready" {
        return Err(refusal(&reply));
    }
    Ok((reader, writer))
}
