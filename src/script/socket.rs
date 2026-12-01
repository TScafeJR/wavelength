//! WebSockets: the opening handshake, frames, and the threads that carry them.
//!
//! Encrypted ones go through [`super::tls`].

use wreq::header::{HeaderMap, HeaderName, HeaderValue, OrigHeaderMap};
use wreq::ws::message::{CloseCode, CloseFrame, Message};

use crate::net::{LANGUAGES, describe, network, user_agent};

/// The largest message accepted, in bytes.
const MAX_MESSAGE: usize = 32 * 1024 * 1024;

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

/// A page's end of a socket. Dropping it cuts the connection.
pub struct Socket {
    outgoing: tokio::sync::mpsc::UnboundedSender<Message>,
}

impl Socket {
    /// Starts connecting. `headers` are added to the handshake; events go to `report`.
    ///
    /// The connection is made by the browser's one network client, as Chrome makes it, and
    /// over HTTP/1.1, as Chrome makes a new WebSocket's.
    pub fn open(
        url: &str,
        protocols: Vec<String>,
        headers: Vec<(String, String)>,
        report: impl Fn(Event) + Send + Sync + 'static,
    ) -> Self {
        let (outgoing, queue) = tokio::sync::mpsc::unbounded_channel();
        let url = url.to_owned();
        let broken = |error: String| Event::Closed {
            code: 1006,
            reason: String::new(),
            clean: false,
            error: Some(error),
        };
        match network() {
            Some(network) => {
                let client = network.client.clone();
                network.runtime.spawn(async move {
                    let ran = run(&client, &url, protocols, &headers, queue, &report).await;
                    report(ran.unwrap_or_else(|error| broken(format!("{url}: {error}"))));
                });
            }
            None => report(broken(format!("{url}: the network could not be set up"))),
        }
        Self { outgoing }
    }

    /// Sends text.
    pub fn send_text(&self, text: &str) {
        let _ = self.outgoing.send(Message::text(text.to_owned()));
    }

    /// Sends bytes.
    pub fn send_binary(&self, bytes: Vec<u8>) {
        let _ = self.outgoing.send(Message::binary(bytes));
    }

    /// Asks the other side to close.
    pub fn close(&self, code: Option<u16>, reason: &str) {
        let frame = code.map(|code| {
            // A close frame holds no more than 123 bytes of reason, cut where a character ends.
            let mut end = reason.len().min(123);
            while !reason.is_char_boundary(end) {
                end -= 1;
            }
            CloseFrame {
                code: CloseCode::from(code),
                reason: reason[..end].to_owned().into(),
            }
        });
        let _ = self.outgoing.send(Message::close(frame));
    }
}

/// Whether an address is one a socket may be opened to: `ws:` or `wss:`, with a sound host and
/// path.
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

/// The handshake's headers as Chrome sends them: its own, then the page's, in Chrome's order
/// and with its capitals. The client adds the key, the version and the upgrade.
fn handshake_headers(page: &[(String, String)]) -> Result<(HeaderMap, OrigHeaderMap), String> {
    const ORDER: [&str; 13] = [
        "Host",
        "Connection",
        "Pragma",
        "Cache-Control",
        "User-Agent",
        "Upgrade",
        "Origin",
        "Sec-WebSocket-Version",
        "Accept-Encoding",
        "Accept-Language",
        "Cookie",
        "Sec-WebSocket-Key",
        "Sec-WebSocket-Protocol",
    ];
    let mut named = vec![
        ("Pragma".to_owned(), "no-cache".to_owned()),
        ("Cache-Control".to_owned(), "no-cache".to_owned()),
        ("User-Agent".to_owned(), user_agent().to_owned()),
        (
            "Accept-Encoding".to_owned(),
            "gzip, deflate, br, zstd".to_owned(),
        ),
        ("Accept-Language".to_owned(), LANGUAGES.to_owned()),
    ];
    for (name, value) in page {
        if value.bytes().all(|b| b >= b' ')
            && !named.iter().any(|(own, _)| own.eq_ignore_ascii_case(name))
        {
            named.push((name.clone(), value.clone()));
        }
    }
    let place = |name: &str| {
        ORDER
            .iter()
            .position(|known| known.eq_ignore_ascii_case(name))
            .unwrap_or(ORDER.len())
    };
    named.sort_by_key(|(name, _)| place(name));
    let (mut headers, mut order) = (HeaderMap::new(), OrigHeaderMap::new());
    // The names the client adds itself still go where Chrome puts them, spelt as it spells them.
    let mut spelt: Vec<String> = ORDER.iter().map(|name| (*name).to_owned()).collect();
    for (name, value) in named {
        let key = HeaderName::from_bytes(name.as_bytes()).map_err(|_| "invalid header")?;
        let value = HeaderValue::from_str(&value).map_err(|_| "invalid header")?;
        headers.append(key, value);
        if !spelt.iter().any(|known| known.eq_ignore_ascii_case(&name)) {
            spelt.push(name);
        }
    }
    spelt.sort_by_key(|name| place(name));
    for name in spelt {
        order.insert(name);
    }
    Ok((headers, order))
}

/// Opens a socket and carries its messages until it closes.
async fn run(
    client: &wreq::Client,
    url: &str,
    protocols: Vec<String>,
    headers: &[(String, String)],
    mut queue: tokio::sync::mpsc::UnboundedReceiver<Message>,
    report: &(dyn Fn(Event) + Send + Sync),
) -> Result<Event, String> {
    parse(url).ok_or("not a WebSocket address")?;
    let (headers, order) = handshake_headers(headers)?;
    let mut asked = client
        .websocket(url)
        .version(wreq::Version::HTTP_11)
        .max_message_size(MAX_MESSAGE)
        .max_frame_size(MAX_MESSAGE)
        .headers(headers)
        .orig_headers(order);
    if !protocols.is_empty() {
        asked = asked.protocols(protocols);
    }
    let answer = asked.send().await.map_err(|error| describe(&error))?;
    // Extensions are not taken up, so a server that insists on one is not understood.
    if answer
        .headers()
        .get("sec-websocket-extensions")
        .is_some_and(|value| !value.is_empty())
    {
        return Err("unknown extension".to_owned());
    }
    let cookies = answer
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
        .collect();
    let mut socket = answer
        .into_websocket()
        .await
        .map_err(|error| describe(&error))?;
    let protocol = socket
        .protocol()
        .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
        .unwrap_or_default();
    report(Event::Open(protocol, cookies));
    loop {
        tokio::select! {
            received = socket.recv() => match received {
                None => return Err("connection lost".to_owned()),
                Some(Err(error)) => return Err(describe(&error)),
                Some(Ok(Message::Text(text))) => report(Event::Text(text.as_str().to_owned())),
                Some(Ok(Message::Binary(bytes))) => report(Event::Binary(bytes.to_vec())),
                // Pings are answered by the client.
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(Message::Close(frame))) => {
                    let (code, reason) = frame.map_or((1005, String::new()), |frame| {
                        (u16::from(frame.code), frame.reason.as_str().to_owned())
                    });
                    // Taking what is left lets the client send its answer to the close.
                    let rest = async { while let Some(Ok(_)) = socket.recv().await {} };
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), rest).await;
                    return Ok(Event::Closed { code, reason, clean: true, error: None });
                }
            },
            outgoing = queue.recv() => match outgoing {
                Some(message) => socket.send(message).await.map_err(|error| describe(&error))?,
                // The page let go of it.
                None => return Err("closed".to_owned()),
            },
        }
    }
}

/// What a server answers to a key, worked out here for tests that play the server.
#[cfg(test)]
/// What a server answers to a handshake key.
pub(super) fn accept(key: &str) -> String {
    base64(&sha1(
        format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes(),
    ))
}

#[cfg(test)]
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
#[cfg(test)]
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
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc::channel;
    use std::time::Duration;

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
