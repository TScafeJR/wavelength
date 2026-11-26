//! WebSockets: the opening handshake, frames, and the threads that carry them.
//!
//! Encrypted ones go through [`super::tls`].

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use super::tls;
use crate::net::user_agent;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The largest message accepted, in bytes.
const MAX_MESSAGE: usize = 32 * 1024 * 1024;
const MAX_HANDSHAKE: usize = 32 * 1024;

/// Something that happened to a socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// It is open. Holds the protocol the server chose, and the cookies it set.
    Open(String, Vec<String>),
    /// A text message arrived.
    Text(String),
    /// A binary message arrived.
    Binary(Vec<u8>),
    /// It is closed. `clean` says whether both sides agreed to that.
    Closed {
        /// The code, such as 1000.
        code: u16,
        /// The reason the other side gave.
        reason: String,
        /// Whether the closing handshake was completed.
        clean: bool,
        /// What went wrong, for the console.
        error: Option<String>,
    },
}

/// A message on its way out.
enum Outgoing {
    Frame(u8, Vec<u8>),
}

/// How to cut a connection.
enum Line {
    Waiting,
    Abandoned,
    Tcp(TcpStream),
}

impl Line {
    fn cut(&mut self) {
        match self {
            Self::Tcp(stream) => {
                let _ = stream.shutdown(Shutdown::Both);
            }
            Self::Waiting | Self::Abandoned => {}
        }
        *self = Self::Abandoned;
    }
}

/// A page's end of a socket. Dropping it cuts the connection.
pub struct Socket {
    outgoing: Sender<Outgoing>,
    line: Arc<Mutex<Line>>,
}

impl Drop for Socket {
    fn drop(&mut self) {
        lock(&self.line).cut();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

const TEXT: u8 = 1;
const BINARY: u8 = 2;
const CLOSE: u8 = 8;
const PING: u8 = 9;
const PONG: u8 = 10;

impl Socket {
    /// Starts connecting. `headers` are added to the handshake; events go to `report`.
    pub fn open(
        url: &str,
        protocols: Vec<String>,
        headers: Vec<(String, String)>,
        report: impl Fn(Event) + Send + 'static,
    ) -> Self {
        let (outgoing, queue) = channel();
        let line = Arc::new(Mutex::new(Line::Waiting));
        let socket = Self {
            outgoing: outgoing.clone(),
            line: Arc::clone(&line),
        };
        let url = url.to_owned();
        std::thread::spawn(move || {
            let event = match run(&url, &protocols, &headers, &line, outgoing, queue, &report) {
                Ok(closed) => closed,
                Err(error) => Event::Closed {
                    code: 1006,
                    reason: String::new(),
                    clean: false,
                    error: Some(format!("{url}: {error}")),
                },
            };
            lock(&line).cut();
            report(event);
        });
        socket
    }

    /// Sends text.
    pub fn send_text(&self, text: &str) {
        let _ = self
            .outgoing
            .send(Outgoing::Frame(TEXT, text.as_bytes().to_vec()));
    }

    /// Sends bytes.
    pub fn send_binary(&self, bytes: Vec<u8>) {
        let _ = self.outgoing.send(Outgoing::Frame(BINARY, bytes));
    }

    /// Asks the other side to close.
    pub fn close(&self, code: Option<u16>, reason: &str) {
        let mut body = Vec::new();
        if let Some(code) = code {
            body.extend(code.to_be_bytes());
            body.extend(reason.as_bytes());
        }
        body.truncate(125);
        let _ = self.outgoing.send(Outgoing::Frame(CLOSE, body));
    }
}

/// The parts of a `ws:` or `wss:` address: whether it is encrypted, host, port and path.
fn parse(url: &str) -> Option<(bool, String, u16, String)> {
    let (scheme, rest) = url.split_once("://")?;
    let secure = match scheme.to_ascii_lowercase().as_str() {
        "wss" => true,
        "ws" => false,
        _ => return None,
    };
    let rest = rest.split('#').next()?;
    let at = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(at);
    let path = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    let default = if secure { 443 } else { 80 };
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !port.contains(']') => (host, port.parse().ok()?),
        _ => (authority, default),
    };
    let fine = |c: char| c.is_ascii_alphanumeric() || ".-_[]:".contains(c);
    let sound = !host.is_empty()
        && !host.starts_with('-')
        && host.chars().all(fine)
        && path.bytes().all(|b| b > b' ' && b != 0x7F);
    sound.then(|| (secure, host.to_owned(), port, path))
}

type Ends = (Box<dyn Read + Send>, Box<dyn Write + Send>);

fn connect(secure: bool, host: &str, port: u16) -> Result<(Ends, Line), String> {
    let name = host.trim_start_matches('[').trim_end_matches(']');
    let addresses = (name, port)
        .to_socket_addrs()
        .map_err(|error| error.to_string())?;
    let mut failure = "no address".to_owned();
    for address in addresses {
        match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                let copy = || stream.try_clone().map_err(|error| error.to_string());
                let line = Line::Tcp(copy()?);
                if secure {
                    let (reader, writer) = tls::open(stream, name)?;
                    return Ok(((Box::new(reader), Box::new(writer)), line));
                }
                return Ok(((Box::new(copy()?), Box::new(stream)), line));
            }
            Err(error) => failure = error.to_string(),
        }
    }
    Err(failure)
}

fn run(
    url: &str,
    protocols: &[String],
    headers: &[(String, String)],
    line: &Mutex<Line>,
    outgoing: Sender<Outgoing>,
    queue: Receiver<Outgoing>,
    report: &dyn Fn(Event),
) -> Result<Event, String> {
    let (secure, host, port, path) = parse(url).ok_or("not a WebSocket address")?;
    let ((mut reader, mut writer), connection) = connect(secure, &host, port)?;
    {
        let mut line = lock(line);
        let abandoned = matches!(*line, Line::Abandoned);
        *line = connection;
        if abandoned {
            line.cut();
            return Err("closed".to_owned());
        }
    }
    let key = base64(&random::<16>()?);
    let default = if secure { 443 } else { 80 };
    let authority = if port == default {
        host.clone()
    } else {
        format!("{host}:{port}")
    };
    let agent = user_agent();
    let mut request = format!(
        "GET {path} HTTP/1.1\r\nHost: {authority}\r\nUser-Agent: {agent}\r\n\
         Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\n\
         Sec-WebSocket-Key: {key}\r\n"
    );
    if !protocols.is_empty() {
        request.push_str(&format!(
            "Sec-WebSocket-Protocol: {}\r\n",
            protocols.join(", ")
        ));
    }
    for (name, value) in headers {
        if value.bytes().all(|b| b >= b' ') {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    request.push_str("\r\n");
    let failed = |error: std::io::Error| error.to_string();
    writer.write_all(request.as_bytes()).map_err(failed)?;
    writer.flush().map_err(failed)?;

    let mut input = Input {
        reader: &mut *reader,
        ahead: VecDeque::new(),
    };
    let (protocol, cookies) = input.handshake(&key, protocols)?;
    report(Event::Open(protocol, cookies));

    std::thread::spawn(move || {
        while let Ok(Outgoing::Frame(kind, body)) = queue.recv() {
            let sent = random::<4>()
                .map_err(std::io::Error::other)
                .and_then(|mask| writer.write_all(&frame(kind, &body, mask)))
                .and_then(|()| writer.flush());
            // Nothing may follow a close frame.
            if sent.is_err() || kind == CLOSE {
                break;
            }
        }
        // Held until the connection is over, so that the answer can still be delivered.
        while queue.recv().is_ok() {}
    });
    input.messages(&outgoing, report)
}

struct Input<'a> {
    reader: &'a mut dyn Read,
    ahead: VecDeque<u8>,
}

impl Input<'_> {
    fn byte(&mut self) -> Result<u8, String> {
        if let Some(byte) = self.ahead.pop_front() {
            return Ok(byte);
        }
        let mut buffer = [0; 8192];
        let count = self
            .reader
            .read(&mut buffer)
            .map_err(|error| error.to_string())?;
        if count == 0 {
            return Err("connection lost".to_owned());
        }
        self.ahead.extend(&buffer[1..count]);
        Ok(buffer[0])
    }

    fn bytes(&mut self, count: usize) -> Result<Vec<u8>, String> {
        let ready = self.ahead.len().min(count);
        let mut out: Vec<u8> = self.ahead.drain(..ready).collect();
        out.resize(count, 0);
        self.reader
            .read_exact(&mut out[ready..])
            .map_err(|_| "connection lost".to_owned())?;
        Ok(out)
    }

    /// Reads the server's answer. Returns the protocol it chose and the cookies it set.
    fn handshake(
        &mut self,
        key: &str,
        protocols: &[String],
    ) -> Result<(String, Vec<String>), String> {
        let mut text = Vec::new();
        while !text.ends_with(b"\r\n\r\n") {
            if text.len() >= MAX_HANDSHAKE {
                return Err("answer too long".to_owned());
            }
            text.push(self.byte()?);
        }
        let text = String::from_utf8_lossy(&text);
        let mut lines = text.lines();
        let status = lines.next().unwrap_or_default();
        if status.split_whitespace().nth(1) != Some("101") {
            return Err(format!("refused: {status}"));
        }
        let headers: Vec<(String, &str)> = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim()))
            .collect();
        let get = |name: &str| {
            let found = headers.iter().find(|(key, _)| key == name);
            found.map_or("", |(_, value)| value)
        };
        let upgrades = get("upgrade").eq_ignore_ascii_case("websocket")
            && get("connection")
                .split(',')
                .any(|part| part.trim().eq_ignore_ascii_case("upgrade"));
        if !upgrades || get("sec-websocket-accept") != accept(key) {
            return Err("not a WebSocket server".to_owned());
        }
        if !get("sec-websocket-extensions").is_empty() {
            return Err("unknown extension".to_owned());
        }
        let protocol = get("sec-websocket-protocol").to_owned();
        if !protocol.is_empty() && !protocols.contains(&protocol) {
            return Err("unknown protocol".to_owned());
        }
        let cookies = headers
            .iter()
            .filter(|(name, _)| name == "set-cookie")
            .map(|(_, value)| (*value).to_owned())
            .collect();
        Ok((protocol, cookies))
    }

    /// Reads messages until the connection is closed.
    fn messages(
        &mut self,
        outgoing: &Sender<Outgoing>,
        report: &dyn Fn(Event),
    ) -> Result<Event, String> {
        let mut message = Vec::new();
        let mut kind = None;
        loop {
            let first = self.byte()?;
            let second = self.byte()?;
            let (last, opcode) = (first & 0x80 != 0, first & 0x0F);
            if first & 0x70 != 0 || second & 0x80 != 0 {
                return Err("malformed frame".to_owned());
            }
            let length = match second & 0x7F {
                126 => u64::from(u16::from_be_bytes([self.byte()?, self.byte()?])),
                127 => {
                    let bytes = self.bytes(8)?;
                    bytes
                        .iter()
                        .fold(0, |value, &byte| value << 8 | u64::from(byte))
                }
                short => u64::from(short),
            };
            if length > MAX_MESSAGE as u64 || message.len() as u64 + length > MAX_MESSAGE as u64 {
                return Err("message too long".to_owned());
            }
            if opcode >= CLOSE && (!last || length > 125) {
                return Err("malformed frame".to_owned());
            }
            let body = self.bytes(length as usize)?;
            match (opcode, kind) {
                (PING, _) => {
                    let _ = outgoing.send(Outgoing::Frame(PONG, body));
                }
                (PONG, _) => {}
                (CLOSE, _) => {
                    let _ = outgoing.send(Outgoing::Frame(CLOSE, body.clone()));
                    let code = match body[..] {
                        [high, low, ..] => u16::from_be_bytes([high, low]),
                        _ => 1005,
                    };
                    let reason = body.get(2..).unwrap_or_default();
                    return Ok(Event::Closed {
                        code,
                        reason: String::from_utf8_lossy(reason).into_owned(),
                        clean: true,
                        error: None,
                    });
                }
                (TEXT | BINARY, None) => {
                    message = body;
                    kind = Some(opcode);
                }
                (0, Some(_)) => message.extend(body),
                _ => return Err("malformed frame".to_owned()),
            }
            if opcode < CLOSE
                && last
                && let Some(finished) = kind.take()
            {
                let message = std::mem::take(&mut message);
                report(if finished == TEXT {
                    Event::Text(String::from_utf8(message).map_err(|_| "text is not UTF-8")?)
                } else {
                    Event::Binary(message)
                });
            }
        }
    }
}

/// Wraps a message in a frame, masked as everything a client sends must be.
fn frame(kind: u8, body: &[u8], mask: [u8; 4]) -> Vec<u8> {
    let mut out = vec![0x80 | kind];
    match body.len() {
        short @ 0..126 => out.push(0x80 | short as u8),
        medium @ 126..65_536 => {
            out.push(0x80 | 126);
            out.extend((medium as u16).to_be_bytes());
        }
        long => {
            out.push(0x80 | 127);
            out.extend((long as u64).to_be_bytes());
        }
    }
    out.extend(mask);
    out.extend(body.iter().zip(mask.iter().cycle()).map(|(b, m)| b ^ m));
    out
}

fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut bytes = [0; N];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut bytes))
        .map_err(|error| error.to_string())?;
    Ok(bytes)
}

/// What a server answers to a handshake key.
pub(super) fn accept(key: &str) -> String {
    base64(&sha1(
        format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes(),
    ))
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let value = (0..3).fold(0u32, |value, index| {
            value << 8 | u32::from(chunk.get(index).copied().unwrap_or(0))
        });
        for index in 0..4 {
            if index <= chunk.len() {
                let digit = value >> (18 - 6 * index) & 63;
                out.push(char::from(DIGITS[digit as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// SHA-1, which the handshake uses only to show that the server understood it.
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut state: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let mut padded = data.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend((data.len() as u64 * 8).to_be_bytes());
    for block in padded.chunks_exact(64) {
        let mut words = [0u32; 80];
        for (word, bytes) in words.iter_mut().zip(block.chunks_exact(4)) {
            *word = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
        for index in 16..80 {
            words[index] =
                (words[index - 3] ^ words[index - 8] ^ words[index - 14] ^ words[index - 16])
                    .rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = state;
        for (index, word) in words.iter().enumerate() {
            let (mix, constant) = match index / 20 {
                0 => ((b & c) | (!b & d), 0x5A82_7999),
                1 => (b ^ c ^ d, 0x6ED9_EBA1),
                2 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let next = a
                .rotate_left(5)
                .wrapping_add(mix)
                .wrapping_add(e)
                .wrapping_add(constant)
                .wrapping_add(*word);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, next);
        }
        for (total, value) in state.iter_mut().zip([a, b, c, d, e]) {
            *total = total.wrapping_add(value);
        }
    }
    let mut out = [0; 20];
    for (bytes, word) in out.chunks_exact_mut(4).zip(state) {
        bytes.copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn the_handshake_matches_the_standard() {
        assert_eq!(
            accept("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(base64(b"ab"), "YWI=");
        let masked = frame(TEXT, b"Hello", [0x37, 0xfa, 0x21, 0x3d]);
        assert_eq!(
            masked,
            [
                0x81, 0x85, 0x37, 0xfa, 0x21, 0x3d, 0x7f, 0x9f, 0x4d, 0x51, 0x58
            ]
        );
        assert_eq!(frame(BINARY, &[0; 300], [0; 4])[..4], [0x82, 0xFE, 1, 44]);
    }

    #[test]
    fn addresses_are_taken_apart() {
        let parts = parse;
        assert_eq!(
            parts("wss://a.com/x?y#z"),
            Some((true, "a.com".into(), 443, "/x?y".into()))
        );
        assert_eq!(
            parts("ws://[::1]:81?q"),
            Some((false, "[::1]".into(), 81, "/?q".into()))
        );
        for bad in [
            "http://a",
            "ws://",
            "wss://-connect/",
            "ws://a/ b",
            "wss://a b/",
        ] {
            assert_eq!(parts(bad), None, "{bad}");
        }
    }

    /// Answers one connection with the given bytes after the handshake, and returns what came in.
    fn serve(reply: &'static [u8], good: bool) -> (u16, std::thread::JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
        let port = listener.local_addr().map_or(0, |address| address.port());
        let thread = std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return Vec::new();
            };
            let mut head = Vec::new();
            let mut byte = [0];
            while !head.ends_with(b"\r\n\r\n") && stream.read_exact(&mut byte).is_ok() {
                head.push(byte[0]);
            }
            let text = String::from_utf8_lossy(&head).into_owned();
            let key = text
                .lines()
                .find_map(|line| line.strip_prefix("Sec-WebSocket-Key: "))
                .unwrap_or_default()
                .to_owned();
            let key = if good { accept(&key) } else { accept("wrong") };
            let _ = stream.write_all(
                format!("HTTP/1.1 101 OK\r\nUpgrade: WebSocket\r\nConnection: keep-alive, Upgrade\r\nSet-Cookie: a=b\r\nSec-WebSocket-Accept: {key}\r\n\r\n").as_bytes(),
            );
            let _ = stream.write_all(reply);
            let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
            let mut rest = Vec::new();
            let _ = stream.read_to_end(&mut rest);
            head.extend(rest);
            head
        });
        (port, thread)
    }

    fn events(reply: &'static [u8], good: bool) -> (Vec<Event>, Vec<u8>) {
        let (port, server) = serve(reply, good);
        let (sender, receiver) = channel();
        let socket = Socket::open(
            &format!("ws://127.0.0.1:{port}/p"),
            Vec::new(),
            vec![("Origin".to_owned(), "https://a.com".to_owned())],
            move |event| {
                let _ = sender.send(event);
            },
        );
        socket.send_text("hi");
        let mut events = Vec::new();
        while let Ok(event) = receiver.recv_timeout(Duration::from_secs(5)) {
            let done = matches!(event, Event::Closed { .. });
            events.push(event);
            if done {
                break;
            }
        }
        drop(socket);
        (events, server.join().unwrap_or_default())
    }

    #[test]
    fn messages_arrive_whole_and_pings_are_answered() {
        // A text in two fragments with a ping in between, some bytes, and a close with a reason.
        let reply = b"\x01\x02He\x89\x01!\x80\x03llo\x82\x02\x00\xff\x88\x05\x03\xe8bye";
        let (events, received) = events(reply, true);
        assert_eq!(
            events,
            [
                Event::Open(String::new(), vec!["a=b".to_owned()]),
                Event::Text("Hello".to_owned()),
                Event::Binary(vec![0, 255]),
                Event::Closed {
                    code: 1000,
                    reason: "bye".to_owned(),
                    clean: true,
                    error: None
                },
            ]
        );
        let head = String::from_utf8_lossy(&received);
        assert!(head.starts_with("GET /p HTTP/1.1\r\n") && head.contains("Origin: https://a.com"));
    }

    #[test]
    fn servers_that_break_the_rules_are_dropped() {
        let failed = |events: &[Event]| {
            matches!(
                events.last(),
                Some(Event::Closed {
                    code: 1006,
                    clean: false,
                    ..
                })
            )
        };
        assert!(failed(&events(b"", false).0));
        for reply in [
            &b"\x81\x85\x00\x00\x00\x00Hello"[..],
            b"\x80\x01x",
            b"\x81\x01\xff",
            b"\x89\x7e\x01\x00",
            b"\x82\x7f\xff\xff\xff\xff\xff\xff\xff\xff",
            b"\xc1\x00",
            b"\x81",
        ] {
            let (events, _) = events(reply, true);
            assert!(failed(&events), "{reply:?} {events:?}");
        }
    }
}
