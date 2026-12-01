//! What a script on one page may ask of other addresses: no local files, no
//! private network from a public page, and cross-origin replies only when the
//! server agrees (CORS).

use crate::cookies::same_site;
use crate::net::{Credentials, Reply, Request};

/// Scheme, host and port, for `http` and `https` addresses.
pub fn origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let authority = rest.split(['/', '?', '#', '\\']).next()?;
    let host = authority.rsplit('@').next()?.to_ascii_lowercase();
    let default_port = if scheme == "https" { ":443" } else { ":80" };
    let host = host.strip_suffix(default_port).unwrap_or(&host);
    (!host.is_empty()).then(|| format!("{scheme}://{host}"))
}

/// The host an `http` or `https` address names.
pub fn host(url: &str) -> Option<String> {
    let origin = origin(url)?;
    let host = origin.split_once("://")?.1;
    if let Some(v6) = host.strip_prefix('[') {
        return Some(v6.split(']').next()?.to_owned());
    }
    Some(host.split(':').next()?.trim_end_matches('.').to_owned())
}

/// Whether an address names this machine or a private network.
pub fn is_private(url: &str) -> bool {
    use std::net::{IpAddr, Ipv4Addr};
    let Some(host) = host(url) else {
        return true;
    };
    if host == "localhost"
        || [".localhost", ".local", ".internal"]
            .iter()
            .any(|suffix| host.ends_with(suffix))
    {
        return true;
    }
    let private_v4 = |ip: Ipv4Addr| {
        ip.is_private()
            || ip.is_loopback()
            || ip.is_link_local()
            || ip.is_unspecified()
            || ip.is_broadcast()
            || (ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1]))
    };
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => private_v4(ip),
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || (ip.segments()[0] & 0xFE00) == 0xFC00
                || (ip.segments()[0] & 0xFFC0) == 0xFE80
                || ip.to_ipv4_mapped().is_some_and(private_v4)
        }
        // Shorthands such as `127.1`, `2130706433` and `0x7f.1` are addresses too.
        Err(_) => {
            let last = host.rsplit('.').next().unwrap_or_default();
            last.starts_with(|c: char| c.is_ascii_digit())
        }
    }
}

/// Whether a page may send a request to an address at all.
pub fn may_request(page: &str, target: &str) -> bool {
    origin(target).is_some() && (!is_private(target) || origin(page).is_some() && is_private(page))
}

/// How a request is checked when it leaves the page's origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The reply is readable only if the server allows it.
    Cors,
    /// Plain resources such as classic scripts and stylesheets, which any page may load.
    Resource,
}

/// The header names a cross-origin request may carry without asking first.
fn is_simple_header(name: &str, value: &str) -> bool {
    match name.to_ascii_lowercase().as_str() {
        "accept" | "accept-language" | "content-language" => true,
        "content-type" => {
            let kind = value.split(';').next().unwrap_or_default().trim();
            matches!(
                kind.to_ascii_lowercase().as_str(),
                "text/plain" | "application/x-www-form-urlencoded" | "multipart/form-data"
            )
        }
        _ => false,
    }
}

/// Sends a request for a page, following redirects and applying the policy at every step.
pub fn perform<R: AsRef<Reply>>(
    page: &str,
    mut request: Request,
    mode: Mode,
    send: &dyn Fn(&Request) -> Result<R, String>,
) -> Result<R, String> {
    const MAX_REDIRECTS: usize = 10;
    const CONTROLLED: &[&str] = &[
        "origin",
        "host",
        "cookie",
        "content-length",
        "connection",
        "referer",
        "user-agent",
        "transfer-encoding",
        "accept-encoding",
        "proxy-authorization",
        "te",
        "upgrade",
        "via",
    ];
    request.headers.retain(|(name, _)| {
        let name = name.to_ascii_lowercase();
        !CONTROLLED.contains(&name.as_str())
            && !name.starts_with("sec-")
            && !name.starts_with("access-control-")
    });
    let own = origin(page);
    let mut tainted = false;
    for _ in 0..=MAX_REDIRECTS {
        if !may_request(page, &request.url) {
            return Err(format!("{}: blocked", request.url));
        }
        let cross = tainted || origin(&request.url) != own;
        tainted = cross;
        let mut outgoing = request.clone();
        let include = match mode {
            Mode::Cors => request.credentials == Credentials::Include,
            Mode::Resource => true,
        };
        let wanted = include || request.credentials == Credentials::SameOrigin && !cross;
        // Whatever is asked for, nothing is remembered for sites other than the page's own.
        outgoing.credentials = if wanted && same_site(page, &request.url) {
            Credentials::Include
        } else {
            Credentials::Omit
        };
        let include = include && mode == Mode::Cors;
        // What every request of Chrome says of where it comes from and goes.
        let how = match mode {
            Mode::Cors => "cors",
            Mode::Resource => "no-cors",
        };
        crate::net::fetch_metadata(&mut outgoing, Some(page), how);
        let sends = !matches!(request.method.as_str(), "GET" | "HEAD");
        if !cross && mode == Mode::Cors && sends {
            outgoing.headers.push((
                "Origin".to_owned(),
                own.clone().unwrap_or_else(|| "null".to_owned()),
            ));
        }
        if cross && mode == Mode::Cors {
            let from = own.clone().unwrap_or_else(|| "null".to_owned());
            let unusual: Vec<String> = request
                .headers
                .iter()
                .filter(|(name, value)| !is_simple_header(name, value))
                .map(|(name, _)| name.to_ascii_lowercase())
                .collect();
            let simple_method = matches!(request.method.as_str(), "GET" | "HEAD" | "POST");
            if !simple_method || !unusual.is_empty() {
                preflight(&from, &request, &unusual, simple_method, include, send)?;
            }
            outgoing.headers.push(("Origin".to_owned(), from));
        }
        let reply = send(&outgoing)?;
        if cross && mode == Mode::Cors && !allows(reply.as_ref(), own.as_deref(), include) {
            return Err(format!("{}: not allowed across origins", request.url));
        }
        let status = reply.as_ref().status;
        let target = match status {
            301 | 302 | 303 | 307 | 308 => reply.as_ref().header("location"),
            _ => None,
        };
        let Some(target) = target.and_then(|target| crate::url::resolve(&request.url, target))
        else {
            return Ok(reply);
        };
        if status == 303 || (status < 303 && request.method == "POST") {
            request.method = "GET".to_owned();
            request.body = None;
            request
                .headers
                .retain(|(name, _)| !name.to_ascii_lowercase().starts_with("content-"));
        }
        if origin(&target) != origin(&request.url) {
            request
                .headers
                .retain(|(name, _)| !name.eq_ignore_ascii_case("authorization"));
        }
        request.url = target;
    }
    Err(format!("{}: too many redirects", request.url))
}

/// Whether a server lets an origin read a reply. With `credentials` it has to name it.
fn allows(reply: &Reply, own: Option<&str>, credentials: bool) -> bool {
    let named = reply
        .header("access-control-allow-origin")
        .is_some_and(|allowed| (allowed == "*" && !credentials) || Some(allowed) == own);
    named && (!credentials || reply.header("access-control-allow-credentials") == Some("true"))
}

fn preflight<R: AsRef<Reply>>(
    from: &str,
    request: &Request,
    headers: &[String],
    simple_method: bool,
    credentials: bool,
    send: &dyn Fn(&Request) -> Result<R, String>,
) -> Result<(), String> {
    let mut ask = Request {
        method: "OPTIONS".to_owned(),
        url: request.url.clone(),
        headers: vec![
            ("Origin".to_owned(), from.to_owned()),
            (
                "Access-Control-Request-Method".to_owned(),
                request.method.clone(),
            ),
        ],
        credentials: Credentials::Omit,
        ..Request::default()
    };
    if !headers.is_empty() {
        ask.headers.push((
            "Access-Control-Request-Headers".to_owned(),
            headers.join(","),
        ));
    }
    let reply = send(&ask)?;
    let reply = reply.as_ref();
    let listed = |name: &str, wanted: &str, wildcard: bool| {
        reply.header(name).is_some_and(|value| {
            value
                .split(',')
                .map(str::trim)
                .any(|entry| entry.eq_ignore_ascii_case(wanted) || (wildcard && entry == "*"))
        })
    };
    let fine = (200..300).contains(&reply.status)
        && allows(reply, Some(from), credentials)
        && (simple_method || listed("access-control-allow-methods", &request.method, true))
        && headers.iter().all(|name| {
            listed(
                "access-control-allow-headers",
                name,
                name != "authorization",
            )
        });
    if fine {
        Ok(())
    } else {
        Err(format!("{}: not allowed across origins", request.url))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn private_addresses_are_recognised() {
        for url in [
            "http://localhost:3000/",
            "http://127.0.0.1/",
            "http://127.1/",
            "http://2130706433/",
            "http://0x7f.0.0.1/",
            "http://10.0.0.8/",
            "http://192.168.1.1",
            "http://169.254.169.254/",
            "http://[::1]:80/",
            "http://[fd00::1]/",
            "http://[::ffff:10.0.0.1]/",
            "http://printer.local",
            "http://user@localhost/",
            "http://localhost./",
            "file:///etc/passwd",
            "http://0.0.0.0/",
        ] {
            assert!(is_private(url), "{url}");
        }
        for url in [
            "https://example.com",
            "http://8.8.8.8/",
            "https://local.example.com/",
        ] {
            assert!(!is_private(url), "{url}");
        }
        assert!(!may_request("https://example.com/", "http://127.0.0.1/"));
        assert!(may_request("http://localhost/", "http://127.0.0.1/"));
        assert!(!may_request("file:///a.html", "http://127.0.0.1/"));
        assert!(!may_request("https://example.com/", "file:///etc/passwd"));
    }

    fn get(url: &str) -> Request {
        Request {
            method: "GET".to_owned(),
            url: url.to_owned(),
            ..Request::default()
        }
    }

    #[test]
    fn cross_origin_replies_need_permission() {
        let reply = |allowed: Option<&str>| {
            let headers = allowed
                .map(|value| ("access-control-allow-origin".to_owned(), value.to_owned()))
                .into_iter()
                .collect();
            Reply {
                status: 200,
                headers,
                ..Reply::default()
            }
        };
        let run = |target: &str, mode, allowed: Option<&'static str>| {
            perform("https://a.com/x", get(target), mode, &|_| {
                Ok(reply(allowed))
            })
            .is_ok()
        };
        assert!(run("https://a.com/y", Mode::Cors, None));
        assert!(!run("https://b.com/y", Mode::Cors, None));
        assert!(run("https://b.com/y", Mode::Cors, Some("*")));
        assert!(run("https://b.com/y", Mode::Cors, Some("https://a.com")));
        assert!(!run("https://b.com/y", Mode::Cors, Some("https://c.com")));
        assert!(run("https://b.com/y", Mode::Resource, None));
    }

    #[test]
    fn credentials_stay_within_the_site_and_need_permission_across_origins() {
        let run = |target: &str, credentials, allow: &[(&str, &str)]| {
            let sent = RefCell::new(Credentials::SameOrigin);
            let headers: Vec<_> = allow
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect();
            let mut request = get(target);
            request.credentials = credentials;
            let ok = perform("https://a.com/x", request, Mode::Cors, &|r| {
                *sent.borrow_mut() = r.credentials;
                Ok(Reply {
                    status: 200,
                    headers: headers.clone(),
                    ..Reply::default()
                })
            })
            .is_ok();
            (ok, *sent.borrow())
        };
        let any = [("access-control-allow-origin", "*")];
        let named = [
            ("access-control-allow-origin", "https://a.com"),
            ("access-control-allow-credentials", "true"),
        ];
        let (same, include, omit) = (
            Credentials::SameOrigin,
            Credentials::Include,
            Credentials::Omit,
        );
        assert_eq!(run("https://a.com/", same, &[]), (true, include));
        assert_eq!(run("https://a.com/", omit, &[]), (true, omit));
        assert_eq!(run("https://api.a.com/", same, &any), (true, omit));
        assert_eq!(run("https://api.a.com/", include, &any), (false, include));
        assert_eq!(run("https://api.a.com/", include, &named), (true, include));
        assert_eq!(run("https://b.com/", include, &named), (true, omit));
    }

    #[test]
    fn redirects_cannot_reach_private_addresses() {
        let sent = RefCell::new(Vec::new());
        let result = perform(
            "https://a.com/",
            get("https://a.com/go"),
            Mode::Resource,
            &|r| {
                sent.borrow_mut().push(r.url.clone());
                Ok(Reply {
                    status: 302,
                    headers: vec![("location".into(), "http://169.254.169.254/secret".into())],
                    ..Reply::default()
                })
            },
        );
        assert!(result.is_err());
        assert_eq!(*sent.borrow(), ["https://a.com/go"]);
    }

    #[test]
    fn unusual_requests_are_asked_about_first() {
        let sent = RefCell::new(Vec::new());
        let mut request = get("https://b.com/");
        request.method = "POST".to_owned();
        request.headers = vec![
            ("Content-Type".into(), "application/json".into()),
            ("Cookie".into(), "a=b".into()),
        ];
        let result = perform("https://a.com/", request, Mode::Cors, &|r| {
            sent.borrow_mut().push(r.clone());
            Ok(Reply {
                status: 200,
                ..Reply::default()
            })
        });
        assert!(result.is_err());
        let sent = sent.borrow();
        assert_eq!(sent.len(), 1, "the request itself must not be sent");
        assert_eq!(sent[0].method, "OPTIONS");
        assert!(sent[0].headers.iter().all(|(name, _)| name != "Cookie"));
    }
}
