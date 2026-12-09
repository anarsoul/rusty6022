//! The MCP server: another program, an agent most of all, calls tools here
//! to do what the user does at the window.
//!
//! It is the Streamable HTTP transport of MCP with nothing that can be
//! left out: a POST of one JSON-RPC message, answered with JSON. No stream
//! from the server, no session. The threads here know nothing of the
//! window: a call of a tool is a [`Call`] for it to answer.
//!
//! Only for programs of this computer, and with no password: it listens on
//! 127.0.0.1 alone, and a page in a browser, which can send there too, is
//! told by its `Origin` and refused.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

/// The port it listens on unless told another.
pub const PORT: u16 = 6022;

/// Where on the server the endpoint is.
const PATH: &str = "/mcp";

/// The most a request may be: its head, and the message after it.
const HEAD_MOST: u64 = 16 << 10;
const BODY_MOST: usize = 1 << 20;

/// How long a client gets to send its request, and to take the answer.
const CLIENT_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the window gets to answer a call. It gives up on what it
/// waits for sooner than this: see `app::remote`.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);

/// How long a connection is not tried for after one could not be had.
const ACCEPT_PAUSE: Duration = Duration::from_millis(100);

/// The versions of the protocol whose clients are answered in their own,
/// the last first: a client of another version is answered in that one,
/// as the protocol has it. What is done here is the same in all of them.
const PROTOCOLS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// A part of what a tool answers with.
pub enum Content {
    Text(String),
    /// A picture, as a PNG file.
    Png(Vec<u8>),
}

/// What a tool answers: what it has to tell, or why it could not do what
/// was asked.
pub type Answer = Result<Vec<Content>, String>;

/// A tool called by a client, for the window to answer.
pub struct Call {
    pub tool: String,
    pub arguments: Value,
    answer: Sender<Answer>,
    given_up: Arc<AtomicBool>,
}

impl Call {
    /// Whether the client was told already that the window did not
    /// answer. Such a call is not to be done: a window that was hidden
    /// would, once it is shown, do all that was asked of it meanwhile,
    /// each as often as the client tried.
    pub fn given_up(&self) -> bool {
        self.given_up.load(Ordering::Relaxed)
    }

    pub fn answer(self, answer: Answer) {
        // The client may have given up waiting.
        let _ = self.answer.send(answer);
    }
}

/// What the threads of the server have of it.
struct Shared {
    /// As `tools/list` gives them.
    tools: Value,
    instructions: &'static str,
    calls: Sender<Call>,
    /// Has the window look at the calls.
    wake: Box<dyn Fn() + Send + Sync>,
    /// How long the window gets to answer a call.
    answer_timeout: Duration,
    stop: AtomicBool,
}

/// The server, for as long as this is kept.
pub struct Server {
    address: SocketAddr,
    shared: Arc<Shared>,
    calls: Receiver<Call>,
}

impl Server {
    /// Listens on `port` of this computer. `tools` are what `tools/list`
    /// tells; `wake` is called, from another thread, when there is a call
    /// to take.
    pub fn start(
        port: u16,
        tools: Value,
        instructions: &'static str,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> io::Result<Self> {
        Self::start_patient(port, tools, instructions, wake, ANSWER_TIMEOUT)
    }

    /// The same, with the time the window gets to answer a call.
    fn start_patient(
        port: u16,
        tools: Value,
        instructions: &'static str,
        wake: impl Fn() + Send + Sync + 'static,
        answer_timeout: Duration,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        let address = listener.local_addr()?;
        let (calls_tx, calls) = mpsc::channel();
        let shared = Arc::new(Shared {
            tools,
            instructions,
            calls: calls_tx,
            wake: Box::new(wake),
            answer_timeout,
            stop: AtomicBool::new(false),
        });
        let of_thread = shared.clone();
        thread::Builder::new()
            .name("mcp".to_owned())
            .spawn(move || accept(listener, of_thread))?;
        Ok(Self {
            address,
            shared,
            calls,
        })
    }

    /// What a client is to be given to connect.
    pub fn url(&self) -> String {
        format!("http://{}{PATH}", self.address)
    }

    /// The calls that came since they were last taken.
    pub fn calls(&self) -> impl Iterator<Item = Call> + '_ {
        self.calls.try_iter()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        // The thread waits for a connection: this is one, to have it look.
        let _ = TcpStream::connect(self.address);
    }
}

fn accept(listener: TcpListener, shared: Arc<Shared>) {
    // Whether the last `accept` failed: told once, not each time.
    let mut failing = false;
    for stream in listener.incoming() {
        if shared.stop.load(Ordering::Relaxed) {
            break;
        }
        let stream = match stream {
            Ok(stream) => {
                if failing {
                    log::debug!("MCP: connections are accepted again");
                }
                failing = false;
                stream
            }
            Err(error) => {
                if !failing {
                    log::warn!("MCP: no connection accepted: {error}");
                    failing = true;
                }
                // With no descriptors left it fails again at once, until
                // a client is done: without a pause that takes a core.
                thread::sleep(ACCEPT_PAUSE);
                continue;
            }
        };
        let shared = shared.clone();
        // A thread for each: a call may wait for a capture while the
        // next one asks how that goes.
        let spawned = thread::Builder::new()
            .name("mcp-client".to_owned())
            .spawn(move || {
                if let Err(error) = serve(stream, &shared) {
                    log::debug!("MCP: {error}");
                }
            });
        if let Err(error) = spawned {
            log::warn!("MCP: no thread for a client: {error}");
        }
    }
}

/// A request as HTTP has it.
#[derive(Debug, Default, PartialEq)]
struct Request {
    method: String,
    path: String,
    /// Names in lower case.
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(of, _)| of == name)
            .map(|(_, value)| value.as_str())
    }
}

/// Reads a request. Without one, the status to refuse it with: `None` if
/// nothing came at all, as of a connection made and closed.
fn read_request(stream: impl Read) -> Result<Request, Option<u16>> {
    let mut reader = BufReader::new(stream);
    let mut head = reader.by_ref().take(HEAD_MOST);
    let mut line = String::new();
    let mut next = |line: &mut String| -> Result<bool, Option<u16>> {
        line.clear();
        match head.read_line(line) {
            Ok(0) | Err(_) => Err(None),
            // Cut off by `HEAD_MOST`.
            Ok(_) if !line.ends_with('\n') => Err(Some(431)),
            Ok(_) => Ok(!line.trim_end().is_empty()),
        }
    };
    if !next(&mut line)? {
        return Err(Some(400));
    }
    let mut words = line.split_whitespace();
    let (Some(method), Some(path), Some(_)) = (words.next(), words.next(), words.next()) else {
        return Err(Some(400));
    };
    let mut request = Request {
        method: method.to_owned(),
        // Without what follows a `?`.
        path: path.split('?').next().unwrap_or(path).to_owned(),
        ..Request::default()
    };
    while next(&mut line)? {
        let (name, value) = line.split_once(':').ok_or(Some(400))?;
        request
            .headers
            .push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
    }
    // A body in chunks has no length: none of the clients sends one so.
    if request.header("transfer-encoding").is_some() {
        return Err(Some(411));
    }
    let length = match request.header("content-length") {
        Some(length) => length.parse::<usize>().map_err(|_| Some(400))?,
        None => 0,
    };
    if length > BODY_MOST {
        return Err(Some(413));
    }
    request.body = vec![0; length];
    reader.read_exact(&mut request.body).map_err(|_| None)?;
    Ok(request)
}

/// Whether `host`, of a `Host` or an `Origin`, with a port or without, is
/// this computer.
fn local(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        // An IPv6 address has colons of its own.
        Some(rest) => rest.split(']').next().unwrap_or(rest),
        None => host.split(':').next().unwrap_or(host),
    };
    name.eq_ignore_ascii_case("localhost") || name == "127.0.0.1" || name == "::1"
}

/// Whether a request is of a program of this computer, as far as it tells.
///
/// A browser sends the `Origin` of the page that asks: a page of the web
/// is not to control the device. And a name made to point at 127.0.0.1,
/// with which a page is of the same origin as this server, is still the
/// `Host` the browser sends.
fn allowed(request: &Request) -> bool {
    let origin = request.header("origin").is_none_or(|origin| {
        origin
            .split_once("://")
            .is_some_and(|(_, host)| local(host))
    });
    origin && request.header("host").is_none_or(local)
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        411 => "Length Required",
        413 => "Content Too Large",
        431 => "Request Header Fields Too Large",
        _ => "Error",
    }
}

/// Answers the one request of a connection, and closes it: a client that
/// would keep it for the next request is told so.
fn serve(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    stream.set_read_timeout(Some(CLIENT_TIMEOUT))?;
    stream.set_write_timeout(Some(CLIENT_TIMEOUT))?;
    let (status, body) = match read_request(&stream) {
        Ok(request) => respond(&request, shared),
        Err(Some(status)) => (status, None),
        Err(None) => return Ok(()),
    };
    let body = body.map(|body| body.to_string()).unwrap_or_default();
    let mut head = format!(
        "HTTP/1.1 {status} {}\r\nConnection: close\r\nContent-Length: {}\r\n",
        reason(status),
        body.len()
    );
    if !body.is_empty() {
        head += "Content-Type: application/json\r\n";
    }
    if status == 405 {
        head += "Allow: POST\r\n";
    }
    head += "\r\n";
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    stream.flush()
}

/// The status and the body a request is answered with.
fn respond(request: &Request, shared: &Shared) -> (u16, Option<Value>) {
    if !allowed(request) {
        return (403, None);
    }
    if request.path != PATH {
        return (404, None);
    }
    // A GET would open a stream of what the server has to tell unasked:
    // there is nothing of that. A DELETE ends a session: there is none.
    if request.method != "POST" {
        return (405, None);
    }
    let Ok(message) = serde_json::from_slice::<Value>(&request.body) else {
        return (
            400,
            Some(error(
                &Value::Null,
                -32700,
                "The request body is not valid JSON.",
            )),
        );
    };
    let Some(message) = message.as_object() else {
        let text = "Batches are not supported. Send one message per request.";
        return (400, Some(error(&Value::Null, -32600, text)));
    };
    // What needs no answer: an answer of the client, to nothing that was
    // asked of it, or a notification, which has no id.
    let (Some(method), Some(id)) = (
        message.get("method").and_then(Value::as_str),
        message.get("id").filter(|id| !id.is_null()),
    ) else {
        return (202, None);
    };
    let params = message.get("params").unwrap_or(&Value::Null);
    let body = match dispatch(shared, method, params) {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err((code, text)) => error(id, code, &text),
    };
    (200, Some(body))
}

fn error(id: &Value, code: i32, text: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": text}})
}

/// What a method of the protocol gives, or the code and the text of the
/// error it ends with.
fn dispatch(shared: &Shared, method: &str, params: &Value) -> Result<Value, (i32, String)> {
    match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let protocol = PROTOCOLS
                .into_iter()
                .find(|protocol| Some(*protocol) == asked)
                .unwrap_or(PROTOCOLS[0]);
            Ok(json!({
                "protocolVersion": protocol,
                "capabilities": {"tools": {}},
                "serverInfo": {
                    "name": "rusty6022",
                    "title": "Rusty6022",
                    "version": crate::app::VERSION,
                },
                "instructions": shared.instructions,
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": shared.tools})),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let known = shared
                .tools
                .as_array()
                .is_some_and(|tools| tools.iter().any(|tool| tool["name"] == name));
            if !known {
                return Err((-32602, format!("Unknown tool `{name}`.")));
            }
            let arguments = match params.get("arguments") {
                None | Some(Value::Null) => json!({}),
                Some(arguments) => arguments.clone(),
            };
            Ok(call(shared, name, arguments))
        }
        other => Err((-32601, format!("Unknown method `{other}`."))),
    }
}

/// Has the window answer a call, and makes of that the result of
/// `tools/call`: what did not work is a result too, told as an error.
fn call(shared: &Shared, name: &str, arguments: Value) -> Value {
    let (answer_tx, answer) = mpsc::channel();
    let given_up = Arc::new(AtomicBool::new(false));
    let sent = shared.calls.send(Call {
        tool: name.to_owned(),
        arguments,
        answer: answer_tx,
        given_up: given_up.clone(),
    });
    let answer = match sent {
        Ok(()) => {
            (shared.wake)();
            answer.recv_timeout(shared.answer_timeout)
        }
        Err(_) => Err(RecvTimeoutError::Disconnected),
    };
    // The call is still where the window takes them: it is not to do it
    // after the client was told that it did not.
    if answer.is_err() {
        given_up.store(true, Ordering::Relaxed);
    }
    let answer = match answer {
        Ok(answer) => answer,
        // A window that is not drawn takes nothing: one that is hidden,
        // on Wayland, is not.
        Err(RecvTimeoutError::Timeout) => Err(
            "The window did not answer. It answers only while it is drawn: make sure it \
             is not hidden or minimized."
                .to_owned(),
        ),
        Err(RecvTimeoutError::Disconnected) => Err("The MCP server was turned off.".to_owned()),
    };
    let failed = answer.is_err();
    let content: Vec<Value> = match answer {
        Ok(content) => content
            .into_iter()
            .map(|content| match content {
                Content::Text(text) => json!({"type": "text", "text": text}),
                Content::Png(file) => {
                    json!({"type": "image", "data": base64(&file), "mimeType": "image/png"})
                }
            })
            .collect(),
        Err(text) => vec![json!({"type": "text", "text": text})],
    };
    json!({"content": content, "isError": failed})
}

/// Bytes as text, as a picture is given in JSON.
fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let bits = chunk.iter().enumerate().fold(0u32, |bits, (idx, byte)| {
            bits | (*byte as u32) << (16 - 8 * idx)
        });
        for digit in 0..4 {
            // Of three bytes four digits, of fewer one more than bytes.
            if digit <= chunk.len() {
                text.push(DIGITS[(bits >> (18 - 6 * digit)) as usize & 63] as char);
            } else {
                text.push('=');
            }
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_of_bytes() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xfb, 0xff, 0xfe]), "+//+");
    }

    #[test]
    fn requests() {
        let text = "POST /mcp?x=1 HTTP/1.1\r\nHost: localhost:6022\r\nContent-Length: 4\r\n\r\n{}  and more";
        let request = read_request(text.as_bytes()).unwrap();
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, "/mcp");
        assert_eq!(request.header("host"), Some("localhost:6022"));
        assert_eq!(request.body, b"{}  ");

        assert_eq!(read_request("".as_bytes()), Err(None));
        assert_eq!(read_request("nonsense\r\n\r\n".as_bytes()), Err(Some(400)));
        // Cut short.
        let text = "POST /mcp HTTP/1.1\r\nContent-Length: 10\r\n\r\n{}";
        assert_eq!(read_request(text.as_bytes()), Err(None));
        let text = format!(
            "POST /mcp HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            BODY_MOST + 1
        );
        assert_eq!(read_request(text.as_bytes()), Err(Some(413)));
        let text = format!("GET /mcp HTTP/1.1\r\nX: {}\r\n\r\n", "x".repeat(20_000));
        assert_eq!(read_request(text.as_bytes()), Err(Some(431)));
        let text = "POST /mcp HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n";
        assert_eq!(read_request(text.as_bytes()), Err(Some(411)));
    }

    #[test]
    fn who_is_allowed() {
        let with = |headers: &[(&str, &str)]| Request {
            headers: headers
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect(),
            ..Request::default()
        };
        assert!(allowed(&with(&[])));
        assert!(allowed(&with(&[("host", "127.0.0.1:6022")])));
        assert!(allowed(&with(&[("host", "localhost")])));
        assert!(allowed(&with(&[("host", "[::1]:6022")])));
        assert!(allowed(&with(&[
            ("host", "localhost:6022"),
            ("origin", "http://localhost:3000")
        ])));
        // A page of the web, and one of a name that points here.
        assert!(!allowed(&with(&[
            ("host", "127.0.0.1:6022"),
            ("origin", "https://example.com")
        ])));
        assert!(!allowed(&with(&[("host", "example.com:6022")])));
        assert!(!allowed(&with(&[("host", "127.0.0.1.example.com")])));
        assert!(!allowed(&with(&[("origin", "null")])));
    }

    /// Sends a request and gives the status and the body of the answer.
    fn send(server: SocketAddr, head: &str, body: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(server).unwrap();
        let request = format!(
            "{head}\r\nHost: {server}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        (status, body.to_owned())
    }

    fn post(server: SocketAddr, message: Value) -> (u16, Value) {
        let (status, body) = send(server, "POST /mcp HTTP/1.1", &message.to_string());
        (status, serde_json::from_str(&body).unwrap_or(Value::Null))
    }

    #[test]
    fn served() {
        let tools = json!([{"name": "echo", "inputSchema": {"type": "object"}}]);
        let started = Server::start(0, tools.clone(), "How to.", || {}).unwrap();
        assert!(started.url().starts_with("http://127.0.0.1:"));
        let server = started.address;

        let (status, answer) = post(
            server,
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                   "params": {"protocolVersion": "2025-03-26"}}),
        );
        assert_eq!(status, 200);
        assert_eq!(answer["id"], 1);
        assert_eq!(answer["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(answer["result"]["instructions"], "How to.");
        assert_eq!(answer["result"]["serverInfo"]["name"], "rusty6022");
        // A version that is not known is answered in the last that is.
        let (_, answer) = post(
            server,
            json!({"jsonrpc": "2.0", "id": "a", "method": "initialize",
                   "params": {"protocolVersion": "1999-01-01"}}),
        );
        assert_eq!(answer["id"], "a");
        assert_eq!(answer["result"]["protocolVersion"], "2025-11-25");

        let notification = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        assert_eq!(post(server, notification), (202, Value::Null));

        let (_, answer) = post(
            server,
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        );
        assert_eq!(answer["result"]["tools"], tools);
        let (_, answer) = post(server, json!({"jsonrpc": "2.0", "id": 3, "method": "ping"}));
        assert_eq!(answer["result"], json!({}));

        let (_, answer) = post(
            server,
            json!({"jsonrpc": "2.0", "id": 4, "method": "resources/list"}),
        );
        assert_eq!(answer["error"]["code"], -32601);
        let (_, answer) = post(
            server,
            json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "other"}}),
        );
        assert_eq!(answer["error"]["code"], -32602);

        assert_eq!(send(server, "POST /mcp HTTP/1.1", "{nonsense").0, 400);
        assert_eq!(send(server, "POST /mcp HTTP/1.1", "[]").0, 400);
        assert_eq!(send(server, "GET /mcp HTTP/1.1", "").0, 405);
        assert_eq!(send(server, "POST /other HTTP/1.1", "{}").0, 404);
        let head = "POST /mcp HTTP/1.1\r\nOrigin: https://example.com";
        assert_eq!(send(server, head, "{}").0, 403);
    }

    #[test]
    fn calls() {
        let tools = json!([{"name": "echo"}, {"name": "fail"}, {"name": "picture"}]);
        let (woken_tx, woken) = mpsc::channel();
        let server = Server::start(0, tools, "", move || {
            let _ = woken_tx.send(());
        })
        .unwrap();
        let address = server.address;
        thread::scope(|scope| {
            // The window: it answers each call once it is woken.
            scope.spawn(move || {
                for _ in 0..3 {
                    woken.recv().unwrap();
                    for call in server.calls() {
                        let answer = match call.tool.as_str() {
                            "echo" => Ok(vec![Content::Text(call.arguments.to_string())]),
                            "picture" => Ok(vec![Content::Png(b"foo".to_vec())]),
                            _ => Err("it can not".to_owned()),
                        };
                        call.answer(answer);
                    }
                }
            });
            let call = |name: &str, arguments: Value| {
                let params = json!({"name": name, "arguments": arguments});
                let message = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                                     "params": params});
                post(address, message).1["result"].clone()
            };
            assert_eq!(
                call("echo", json!({"a": 1})),
                json!({"content": [{"type": "text", "text": "{\"a\":1}"}], "isError": false})
            );
            assert_eq!(
                call("fail", Value::Null),
                json!({"content": [{"type": "text", "text": "it can not"}], "isError": true})
            );
            assert_eq!(
                call("picture", json!({}))["content"][0],
                json!({"type": "image", "data": "Zm9v", "mimeType": "image/png"})
            );
        });
    }

    #[test]
    fn given_up() {
        let tools = json!([{"name": "echo"}]);
        let patience = Duration::from_millis(50);
        let server = Server::start_patient(0, tools, "", || {}, patience).unwrap();
        let message = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                             "params": {"name": "echo"}});
        // A window that is not drawn: nothing takes the call.
        let (_, answer) = post(server.address, message);
        assert_eq!(answer["result"]["isError"], true);
        // It is there when the window is drawn again, marked.
        let calls: Vec<Call> = server.calls().collect();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].given_up());
    }

    #[test]
    fn stopped() {
        let server = Server::start(0, json!([]), "", || {}).unwrap();
        let address = server.address;
        drop(server);
        // The port is free again once the thread has ended.
        let free = (0..100).any(|_| {
            thread::sleep(Duration::from_millis(10));
            TcpListener::bind(address).is_ok()
        });
        assert!(free);
    }
}
