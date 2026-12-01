//! The same script, answered over a socket on this machine, for the layer that really sends.

use serde_json::Value;
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread,
    time::Duration,
};

use super::{Asked, Reply, Script};

/// A script answered over HTTP on this machine, at an address of its own. It answers until dropped.
pub struct Server {
    /// Where it answers, as `http://127.0.0.1:port`.
    pub url: String,
    /// The script it answers from: what it says and what it was asked.
    pub script: Arc<Mutex<Script>>,
    stop: Arc<AtomicBool>,
}

impl Server {
    /// Answering from `script`.
    pub fn start(script: Script) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a port on this machine");
        let url = format!("http://{}", listener.local_addr().expect("where it listens"));
        listener
            .set_nonblocking(true)
            .expect("not to block on nothing being asked");
        let script = Arc::new(Mutex::new(script));
        let stop = Arc::new(AtomicBool::new(false));
        let (watching, held) = (Arc::clone(&stop), Arc::clone(&script));
        thread::spawn(move || listen(listener, held, watching));
        Self { url, script, stop }
    }

    /// Everything that was asked of it, in the order it was.
    pub fn asked(&self) -> Vec<Asked> {
        self.script().asked()
    }

    /// What was asked of the paths holding `path`, in order.
    pub fn asked_at(&self, path: &str) -> Vec<Asked> {
        self.script().asked_at(path)
    }

    /// The bodies asked of the paths holding `path`, as JSON.
    pub fn bodies_at(&self, path: &str) -> Vec<Value> {
        self.script().bodies_at(path)
    }

    /// The built-in models with every provider answering from this server, and a key said for each.
    pub fn catalog(&self) -> crate::Catalog {
        let mut file = crate::built_in().clone();
        for provider in file.providers.values_mut() {
            provider.base_url = self.url.clone();
            provider.timeout = 30;
        }
        let keys = file
            .providers
            .keys()
            .map(|id| (id.clone(), "sk-said-in-the-view".to_owned()))
            .collect();
        crate::Catalog::new(&file, None, Vec::new(), keys).0
    }

    /// The script it answers from, to add answers to or to read what was asked.
    pub fn script(&self) -> std::sync::MutexGuard<'_, Script> {
        self.script.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// How often the listener looks for a request or for the end.
const TICK: Duration = Duration::from_millis(2);

/// The number of the next request, for the mark the Ark puts in its answers' headers.
static MARK: AtomicU32 = AtomicU32::new(1);

/// Takes what is asked, a thread to each, until told to stop.
fn listen(listener: TcpListener, script: Arc<Mutex<Script>>, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                let script = Arc::clone(&script);
                thread::spawn(move || serve(stream, script));
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => thread::sleep(TICK),
            // A connection that came to nothing while being taken is no reason to stop listening.
            Err(_) => thread::sleep(TICK),
        }
    }
}

/// Answers one request as the script says.
fn serve(mut stream: TcpStream, script: Arc<Mutex<Script>>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(120)));
    let Some(asked) = read(&mut stream) else {
        return;
    };
    let reply = script
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .answer(asked);
    let (status, kind, body) = said(reply);
    // Ending the connection without a word is an answer of its own, and writes none.
    if status == 0 {
        return;
    }
    let head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\
         X-Tt-Logid: fake-{}\r\n\r\n",
        reason(status),
        body.len(),
        MARK.fetch_add(1, Ordering::Relaxed)
    );
    // A stream that was let go of before the answer came writes nothing, and that is the one who let go's doing.
    if stream.write_all(head.as_bytes()).is_ok() {
        let _ = stream.write_all(&body);
    }
}

/// The reply as it goes over the wire: its status, what its body is said to be, and its body. A reply held for a
/// while is held here, whatever the one asking does meanwhile.
fn said(reply: Reply) -> (u16, &'static str, Vec<u8>) {
    match reply {
        Reply::Json(status, body) => (
            status,
            "application/json",
            serde_json::to_vec(&body).expect("JSON as bytes"),
        ),
        Reply::Bytes(status, kind, body) => (status, kind, body),
        Reply::Hold(wait, after) => {
            thread::sleep(wait);
            said(*after)
        }
        // Never this far: the script makes it a picture, as large as was asked, before the reply leaves it.
        Reply::Asked(colour) => (200, "image/png", image_png(64, 64, colour)),
        Reply::HangUp => (0, "text/plain", Vec::new()),
    }
}

/// A picture `w x h` of one colour as a PNG.
fn image_png(w: i32, h: i32, colour: [u8; 4]) -> Vec<u8> {
    Reply::flat(w, h, colour).picture()
}

/// The words that go with a status on the first line of an answer.
fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        403 => "Forbidden",
        404 => "Not Found",
        408 => "Request Timeout",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Status",
    }
}

/// One request off the stream: its line, its headers and its body; `None` when it cannot be read whole.
fn read(stream: &mut TcpStream) -> Option<Asked> {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    let head_end = loop {
        if let Some(at) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break at + 4;
        }
        let got = stream.read(&mut chunk).ok()?;
        if got == 0 {
            return None;
        }
        bytes.extend_from_slice(&chunk[..got]);
    };
    let head = String::from_utf8_lossy(&bytes[..head_end]).into_owned();
    let mut lines = head.lines();
    let mut words = lines.next()?.split_whitespace();
    let method = words.next()?.to_owned();
    let path = words.next()?.to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| {
            line.split_once(':')
                .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        })
        .collect();
    let length: usize = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse().ok())
        .unwrap_or(0);
    while bytes.len() < head_end + length {
        let got = stream.read(&mut chunk).ok()?;
        if got == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..got]);
    }
    Some(Asked {
        method,
        path,
        headers,
        body: bytes[head_end..].to_vec(),
    })
}
