//! The small amount of URL handling a browser cannot do without: resolving
//! relative references, tidying what was typed into the address bar and
//! encoding form data.

/// Whether the text starts with a URL scheme such as `https:`.
fn has_scheme(text: &str) -> bool {
    let Some((scheme, _)) = text.split_once(':') else {
        return false;
    };
    scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// Resolves a reference found in a document against that document's URL.
///
/// Returns `None` when the base is not a hierarchical URL of the form `scheme://…`.
pub fn resolve(base: &str, reference: &str) -> Option<String> {
    let reference = reference.trim();
    if has_scheme(reference) {
        return Some(reference.to_owned());
    }
    let (scheme, rest) = base.split_once("://")?;
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, path_and_more) = rest.split_at(authority_end);
    let without_fragment = path_and_more.split('#').next().unwrap_or_default();
    let base_path = without_fragment.split('?').next().unwrap_or_default();
    let origin = format!("{scheme}://{authority}");

    Some(if reference.is_empty() {
        format!("{origin}{without_fragment}")
    } else if let Some(rest) = reference.strip_prefix("//") {
        format!("{scheme}://{rest}")
    } else if reference.starts_with('/') {
        format!("{origin}{}", remove_dot_segments(reference))
    } else if reference.starts_with('#') {
        format!("{origin}{without_fragment}{reference}")
    } else if reference.starts_with('?') {
        format!(
            "{origin}{}{reference}",
            if base_path.is_empty() { "/" } else { base_path }
        )
    } else {
        let directory = base_path
            .rfind('/')
            .map_or("/", |slash| &base_path[..=slash]);
        format!(
            "{origin}{}",
            remove_dot_segments(&format!("{directory}{reference}"))
        )
    })
}

/// Collapses `.` and `..` in the path part of a reference, leaving any query or fragment alone.
fn remove_dot_segments(path_and_more: &str) -> String {
    let split = path_and_more
        .find(['?', '#'])
        .unwrap_or(path_and_more.len());
    let (path, tail) = path_and_more.split_at(split);
    let mut segments: Vec<&str> = Vec::new();
    let mut ends_in_directory = false;
    for segment in path.split('/') {
        ends_in_directory = matches!(segment, "." | "..");
        match segment {
            "." => {}
            ".." => {
                // The first segment is the empty one before the leading slash, which must stay.
                if segments.len() > 1 {
                    segments.pop();
                }
            }
            other => segments.push(other),
        }
    }
    if ends_in_directory {
        segments.push("");
    }
    format!("{}{tail}", segments.join("/"))
}

/// Turns what was typed into the address bar into a URL.
///
/// Existing files become `file://` URLs and anything without a scheme is assumed to be a web
/// address. Those on this computer and on private networks are not expected to be encrypted,
/// and a port alone is one on this computer.
pub fn from_input(text: &str) -> String {
    let text = text.trim();
    let scheme = text.find("://").filter(|&at| text.find(':') == Some(at));
    if scheme.is_some() && has_scheme(text) {
        return text.to_owned();
    }
    let port = text.strip_prefix(':').unwrap_or_default();
    if port.starts_with(|c: char| c.is_ascii_digit()) {
        return format!("http://localhost{text}");
    }
    if let Ok(path) = std::fs::canonicalize(text) {
        return format!(
            "file://{}",
            percent_encode(&path.to_string_lossy(), b"/-._~")
        );
    }
    let plain = format!("http://{text}");
    match is_nearby(&plain) {
        true => plain,
        false => format!("https://{text}"),
    }
}

/// Whether an address is of something on this computer or on a private network.
fn is_nearby(address: &str) -> bool {
    let Some(origin) = crate::policy::origin(address) else {
        return false;
    };
    let host = origin.split_once("://").map_or("", |(_, host)| host);
    let host = host.split(':').next().unwrap_or_default();
    let named = !host.is_empty() && !host.starts_with('[') && !host.contains('.');
    named || host.ends_with(".test") || crate::policy::is_private(address)
}

/// The bytes a `data:` address holds.
pub fn data(address: &str) -> Option<Vec<u8>> {
    let start = address.get(..5)?;
    if !start.eq_ignore_ascii_case("data:") {
        return None;
    }
    let (kind, content) = address[5..].split_once(',')?;
    let mut bytes = Vec::with_capacity(content.len());
    let mut rest = content.as_bytes();
    while let [byte, after @ ..] = rest {
        let code = match (byte, after) {
            (b'%', [high, low, ..]) => std::str::from_utf8(&[*high, *low])
                .ok()
                .and_then(|digits| u8::from_str_radix(digits, 16).ok()),
            _ => None,
        };
        bytes.push(code.unwrap_or(*byte));
        rest = &rest[if code.is_some() { 3 } else { 1 }..];
    }
    if !kind.trim_end().to_ascii_lowercase().ends_with(";base64") {
        return Some(bytes);
    }
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    let (mut held, mut count) = (0u32, 0);
    for byte in bytes {
        let digit = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b' ' | b'\t' | b'\r' | b'\n' => continue,
            _ => return None,
        };
        held = held << 6 | u32::from(digit);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((held >> count) as u8);
        }
    }
    Some(out)
}

/// Encodes form fields as `application/x-www-form-urlencoded`.
pub fn encode_form(fields: &[(String, String)]) -> String {
    let encode = |text: &str| percent_encode(&lines(text), b"-._*").replace("%20", "+");
    fields
        .iter()
        .map(|(name, value)| format!("{}={}", encode(name), encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Encodes form fields the way a form asks for. Returns the content type and the bytes.
pub fn encode_body(encoding: &str, fields: &[(String, String)]) -> (String, Vec<u8>) {
    match encoding {
        "multipart/form-data" => {
            // A boundary must not occur in what it separates.
            let mut boundary = "----wavelength".to_owned();
            while fields.iter().any(|(_, value)| value.contains(&boundary)) {
                boundary.push('-');
            }
            let mut body = String::new();
            for (name, value) in fields {
                let name = lines(name)
                    .replace('\r', "%0D")
                    .replace('\n', "%0A")
                    .replace('"', "%22");
                body.push_str(&format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{}\r\n",
                    lines(value)
                ));
            }
            body.push_str(&format!("--{boundary}--\r\n"));
            let kind = format!("multipart/form-data; boundary={boundary}");
            (kind, body.into_bytes())
        }
        "text/plain" => {
            let body: String = fields
                .iter()
                .map(|(name, value)| format!("{}={}\r\n", lines(name), lines(value)))
                .collect();
            ("text/plain".to_owned(), body.into_bytes())
        }
        _ => {
            let kind = "application/x-www-form-urlencoded".to_owned();
            (kind, encode_form(fields).into_bytes())
        }
    }
}

/// Line breaks as forms send them.
fn lines(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\r\n")
}

fn percent_encode(text: &str, keep: &[u8]) -> String {
    let mut out = String::with_capacity(text.len());
    for &byte in text.as_bytes() {
        if byte.is_ascii_alphanumeric() || keep.contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Decodes `%XX` escapes. Invalid escapes are left as written.
pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let escaped = (bytes[index] == b'%')
            .then(|| text.get(index + 1..index + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match escaped {
            Some(byte) => {
                out.push(byte);
                index += 3;
            }
            None => {
                out.push(bytes[index]);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_resolve_against_the_base() {
        let base = "https://example.com/a/b/page.html?x=1#top";
        let resolved = |reference| resolve(base, reference);
        assert_eq!(
            resolved("https://other.org/z").as_deref(),
            Some("https://other.org/z")
        );
        assert_eq!(
            resolved("//cdn.example.com/i.png").as_deref(),
            Some("https://cdn.example.com/i.png")
        );
        assert_eq!(
            resolved("/root.css").as_deref(),
            Some("https://example.com/root.css")
        );
        assert_eq!(
            resolved("next.html").as_deref(),
            Some("https://example.com/a/b/next.html")
        );
        assert_eq!(
            resolved("../up/x.png?v=2").as_deref(),
            Some("https://example.com/a/up/x.png?v=2")
        );
        assert_eq!(
            resolved("../../../../x").as_deref(),
            Some("https://example.com/x")
        );
        assert_eq!(resolved("./").as_deref(), Some("https://example.com/a/b/"));
        assert_eq!(
            resolved("?y=2").as_deref(),
            Some("https://example.com/a/b/page.html?y=2")
        );
        assert_eq!(
            resolved("#end").as_deref(),
            Some("https://example.com/a/b/page.html?x=1#end")
        );
        assert_eq!(
            resolved("").as_deref(),
            Some("https://example.com/a/b/page.html?x=1")
        );
        assert_eq!(
            resolved("mailto:someone@example.com").as_deref(),
            Some("mailto:someone@example.com")
        );
    }

    #[test]
    fn a_bare_host_base_still_resolves() {
        assert_eq!(
            resolve("https://example.com", "a.png").as_deref(),
            Some("https://example.com/a.png")
        );
        assert_eq!(
            resolve("https://example.com", "?q=1").as_deref(),
            Some("https://example.com/?q=1")
        );
        assert_eq!(resolve("not a url", "a.png"), None);
    }

    #[test]
    fn address_bar_text_becomes_a_url() {
        assert_eq!(from_input(" google.com "), "https://google.com");
        assert_eq!(
            from_input("http://localhost:8000/x"),
            "http://localhost:8000/x"
        );
        let local = [
            "localhost",
            "localhost:3000",
            "LOCALHOST:3000/a",
            "app.localhost:8080",
            "127.0.0.1:61000",
            "[::1]:5173/x",
            "0.0.0.0:80",
            "192.168.1.4",
            "10.0.0.2:9000",
            "myserver:8000",
            "shop.test",
            "printer.local",
            "localhost:61000/?path=/story/a--b&u=https://b.com",
        ];
        for text in local {
            assert_eq!(from_input(text), format!("http://{text}"));
        }
        assert_eq!(from_input(":3000/a"), "http://localhost:3000/a");
        for text in [
            "8.8.8.8",
            "example.com:8443",
            "localhost.com",
            "a.com/?u=http://b",
        ] {
            assert_eq!(from_input(text), format!("https://{text}"));
        }
        assert_eq!(from_input("https://localhost:1"), "https://localhost:1");
        assert!(from_input("Cargo.toml").starts_with("file:///"));
        assert!(from_input("Cargo.toml").ends_with("/Cargo.toml"));
    }

    #[test]
    fn form_fields_are_encoded() {
        let fields = [
            ("q".to_owned(), "rust & c++ é".to_owned()),
            ("hl".to_owned(), "en".to_owned()),
        ];
        assert_eq!(encode_form(&fields), "q=rust+%26+c%2B%2B+%C3%A9&hl=en");
    }

    #[test]
    fn data_addresses_hold_their_bytes() {
        assert_eq!(data("data:text/plain;base64,aGk%3D"), Some(b"hi".to_vec()));
        assert_eq!(data("DATA:,a%20b%zz"), Some(b"a b%zz".to_vec()));
        assert_eq!(data("https://a/"), None);
        assert_eq!(data("data:x"), None);
    }

    #[test]
    fn percent_escapes_decode() {
        assert_eq!(percent_decode("/a%20b/%C3%A9%zz%2"), "/a b/é%zz%2");
    }
}
