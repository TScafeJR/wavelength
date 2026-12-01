//! The Model Context Protocol, spoken over standard input and output: how an agent of any
//! make finds out what the browser can do for it, and asks for it.
//!
//! Messages are JSON-RPC 2.0, one to a line. Nothing here knows of pages: what is offered
//! comes from a [`Tools`], so the same protocol can serve other things the browser does.

use std::io::{BufRead, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use crate::json::Json;

/// The versions of the protocol this speaks, the newest first.
const VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
/// How long the server waits for a message before giving its tools a turn.
const TICK: Duration = Duration::from_millis(15);

/// Something an agent can ask for.
#[derive(Debug, Clone)]
pub struct Tool {
    /// What it is called, in lower case with underscores.
    pub name: &'static str,
    /// What it does, and when to use it, for the agent to read.
    pub description: &'static str,
    /// The JSON Schema of what it takes.
    pub input: Json,
    /// Whether it only looks, changing nothing anywhere.
    pub read_only: bool,
    /// Whether what it does may send something somewhere, or cannot be taken back.
    pub destructive: bool,
}

/// A piece of what a tool gives back.
#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    /// Text.
    Text(String),
    /// A picture, as PNG.
    Png(Vec<u8>),
}

/// What a tool gave back.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    /// What it says.
    pub content: Vec<Content>,
    /// Whether it failed. The agent reads why in the content, and can try again.
    pub failed: bool,
}

impl Reply {
    /// A reply of text.
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![Content::Text(text.into())],
            failed: false,
        }
    }

    /// A failure, and why.
    pub fn failure(why: impl Into<String>) -> Self {
        Self {
            content: vec![Content::Text(why.into())],
            failed: true,
        }
    }

    fn json(&self) -> Json {
        let content = self.content.iter().map(|content| match content {
            Content::Text(text) => {
                Json::object([("type", "text".into()), ("text", text.as_str().into())])
            }
            Content::Png(bytes) => Json::object([
                ("type", "image".into()),
                ("data", Json::Str(base64(bytes))),
                ("mimeType", "image/png".into()),
            ]),
        });
        Json::object([
            ("content", Json::Array(content.collect())),
            ("isError", Json::Bool(self.failed)),
        ])
    }
}

/// What a server offers.
pub trait Tools {
    /// Its name and version, as clients show it.
    fn name(&self) -> (&str, &str);
    /// How to use it all, for the agent to read once.
    fn instructions(&self) -> &str;
    /// What can be asked for.
    fn tools(&self) -> Vec<Tool>;
    /// Does what was asked for.
    fn call(&mut self, name: &str, arguments: &Json) -> Reply;
    /// Lets what goes on by itself go on, between messages.
    fn idle(&mut self) {}
}

/// Answers one message, if it asks for an answer.
pub fn answer(tools: &mut impl Tools, message: &Json) -> Option<Json> {
    let id = message.get("id").cloned();
    let method = message.text("method");
    let params = message.get("params").cloned().unwrap_or(Json::Null);
    let outcome = match method {
        "initialize" => {
            let asked = params.text("protocolVersion");
            let version = VERSIONS.iter().find(|&&known| known == asked);
            let (name, version_of) = tools.name();
            Ok(Json::object([
                ("protocolVersion", (*version.unwrap_or(&VERSIONS[0])).into()),
                ("capabilities", Json::object([("tools", Json::object([]))])),
                (
                    "serverInfo",
                    Json::object([("name", name.into()), ("version", version_of.into())]),
                ),
                ("instructions", tools.instructions().into()),
            ]))
        }
        "ping" => Ok(Json::object([])),
        "tools/list" => {
            let listed = tools.tools().into_iter().map(|tool| {
                Json::object([
                    ("name", tool.name.into()),
                    ("description", tool.description.into()),
                    ("inputSchema", tool.input),
                    (
                        "annotations",
                        Json::object([
                            ("readOnlyHint", Json::Bool(tool.read_only)),
                            ("destructiveHint", Json::Bool(tool.destructive)),
                            ("openWorldHint", Json::Bool(true)),
                        ]),
                    ),
                ])
            });
            Ok(Json::object([("tools", Json::Array(listed.collect()))]))
        }
        "tools/call" => {
            let name = params.text("name");
            match tools.tools().iter().any(|tool| tool.name == name) {
                true => {
                    let arguments = params.get("arguments").cloned();
                    let arguments = arguments.unwrap_or_else(|| Json::object([]));
                    Ok(tools.call(name, &arguments).json())
                }
                false => Err((-32602, format!("there is no tool called {name:?}"))),
            }
        }
        // Notifications are not answered, nor is anything else without a number.
        _ if id.is_none() => return None,
        _ => Err((
            -32601,
            format!("{method:?} is not something this server does"),
        )),
    };
    let id = id?;
    Some(match outcome {
        Ok(result) => Json::object([("jsonrpc", "2.0".into()), ("id", id), ("result", result)]),
        Err((code, why)) => error(id, code, &why),
    })
}

fn error(id: Json, code: i32, why: &str) -> Json {
    Json::object([
        ("jsonrpc", "2.0".into()),
        ("id", id),
        (
            "error",
            Json::object([
                ("code", Json::Number(f64::from(code))),
                ("message", why.into()),
            ]),
        ),
    ])
}

/// Serves until the input ends: reads messages a line at a time, and writes each answer on a
/// line of its own. Between messages the tools are given their turns.
pub fn serve(
    tools: &mut impl Tools,
    input: impl BufRead + Send + 'static,
    mut output: impl Write,
) -> std::io::Result<()> {
    let (sender, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for line in input.lines() {
            let Ok(line) = line else {
                break;
            };
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    loop {
        let line = match lines.recv_timeout(TICK) {
            Ok(line) => line,
            Err(RecvTimeoutError::Timeout) => {
                tools.idle();
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        };
        if line.trim().is_empty() {
            continue;
        }
        let answered = match Json::parse(&line) {
            // A batch, from older clients, is answered with one.
            Some(Json::Array(messages)) => {
                let answers: Vec<Json> = messages
                    .iter()
                    .filter_map(|message| answer(tools, message))
                    .collect();
                (!answers.is_empty()).then_some(Json::Array(answers))
            }
            Some(message) => answer(tools, &message),
            None => Some(error(Json::Null, -32700, "that was not JSON")),
        };
        if let Some(answered) = answered {
            writeln!(output, "{}", answered.write())?;
        }
        output.flush()?;
        tools.idle();
    }
}

/// Bytes as Base64, as pictures are sent.
pub fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (index, &byte)| {
            n | u32::from(byte) << (16 - 8 * index)
        });
        for place in 0..4 {
            match place <= chunk.len() {
                true => out.push(char::from(LETTERS[(n >> (18 - 6 * place) & 63) as usize])),
                false => out.push('='),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Echo(Vec<String>);

    impl Tools for Echo {
        fn name(&self) -> (&str, &str) {
            ("echo", "1")
        }

        fn instructions(&self) -> &str {
            "Says it back."
        }

        fn tools(&self) -> Vec<Tool> {
            vec![Tool {
                name: "say",
                description: "Says it back.",
                input: Json::object([("type", "object".into())]),
                read_only: true,
                destructive: false,
            }]
        }

        fn call(&mut self, _: &str, arguments: &Json) -> Reply {
            self.0.push(arguments.text("what").to_owned());
            match arguments.text("what") {
                "" => Reply::failure("nothing to say"),
                what => Reply::text(what),
            }
        }
    }

    fn ask(echo: &mut Echo, text: &str) -> Option<String> {
        let message = Json::parse(text)?;
        answer(echo, &message).map(|json| json.write())
    }

    #[test]
    fn a_client_is_told_what_there_is_and_gets_it() {
        let mut echo = Echo(Vec::new());
        let hello = ask(
            &mut echo,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"any","version":"0"}}}"#,
        );
        let hello = hello.unwrap_or_default();
        assert!(
            hello.contains(r#""protocolVersion":"2025-03-26""#),
            "{hello}"
        );
        assert!(hello.contains(r#""serverInfo":{"name":"echo","version":"1"}"#));
        assert!(hello.contains(r#""id":1,"#));
        // A version it does not know gets the newest it does.
        let newer = ask(
            &mut echo,
            r#"{"jsonrpc":"2.0","id":"a","method":"initialize","params":{"protocolVersion":"2099-01-01"}}"#,
        );
        assert!(newer.unwrap_or_default().contains(VERSIONS[0]));
        assert_eq!(
            ask(
                &mut echo,
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
            ),
            None
        );
        let listed = ask(
            &mut echo,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        );
        let listed = listed.unwrap_or_default();
        assert!(listed.contains(r#""name":"say""#) && listed.contains(r#""readOnlyHint":true"#));
        let said = ask(
            &mut echo,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"say","arguments":{"what":"hi"}}}"#,
        );
        assert_eq!(
            said.as_deref(),
            Some(
                r#"{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"hi"}],"isError":false}}"#
            )
        );
        let failed = ask(
            &mut echo,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"say"}}"#,
        );
        assert!(failed.unwrap_or_default().contains(r#""isError":true"#));
        let unknown = ask(
            &mut echo,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"shout"}}"#,
        );
        assert!(unknown.unwrap_or_default().contains("-32602"));
        let other = ask(
            &mut echo,
            r#"{"jsonrpc":"2.0","id":6,"method":"resources/list"}"#,
        );
        assert!(other.unwrap_or_default().contains("-32601"));
        assert_eq!(echo.0, ["hi", ""]);
    }

    #[test]
    fn lines_in_are_answered_by_lines_out() {
        let input = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n\nnot json\n\
             [{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"},{\"jsonrpc\":\"2.0\",\"method\":\"x\"}]\n";
        let mut out = Vec::new();
        let served = serve(&mut Echo(Vec::new()), std::io::Cursor::new(input), &mut out);
        assert!(served.is_ok());
        let out = String::from_utf8(out).unwrap_or_default();
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 3, "{out}");
        assert_eq!(lines[0], r#"{"jsonrpc":"2.0","id":1,"result":{}}"#);
        assert!(lines[1].contains("-32700") && lines[1].contains(r#""id":null"#));
        assert_eq!(lines[2], r#"[{"jsonrpc":"2.0","id":2,"result":{}}]"#);
    }

    #[test]
    fn pictures_go_as_base64() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xff, 0xfe, 0x00, 0x01]), "//4AAQ==");
    }
}
