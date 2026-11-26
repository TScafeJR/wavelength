//! Cookies: what sites ask to be remembered and when it is sent back.
//!
//! Those that are to outlive the session can be kept on disk by the window. Only requests to the site
//! of the page itself carry them, so one site cannot follow people across others.

use std::collections::HashSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::policy::{host, origin};
use crate::suffix;

/// How many cookies one site may keep.
const MAX_PER_SITE: usize = 180;
const MAX_LENGTH: usize = 4096;

/// When a cookie may be sent on the way from another site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SameSite {
    Strict,
    Lax,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Cookie {
    name: String,
    value: String,
    domain: String,
    /// Whether only the exact host that set it gets it back.
    host_only: bool,
    path: String,
    secure: bool,
    http_only: bool,
    same_site: SameSite,
    expires: Option<SystemTime>,
}

impl Cookie {
    fn key(&self) -> Key {
        (self.name.clone(), self.domain.clone(), self.path.clone())
    }

    /// Its fields, if it outlives the session.
    fn write(&self) -> Option<Vec<String>> {
        let expires = self.expires?.duration_since(UNIX_EPOCH).ok()?;
        let flag = |on: bool| if on { "1" } else { "" }.to_owned();
        let same_site = match self.same_site {
            SameSite::Strict => "strict",
            SameSite::Lax => "lax",
            SameSite::None => "none",
        };
        Some(vec![
            self.domain.clone(),
            self.path.clone(),
            self.name.clone(),
            self.value.clone(),
            expires.as_secs().to_string(),
            flag(self.host_only),
            flag(self.secure),
            flag(self.http_only),
            same_site.to_owned(),
        ])
    }

    fn read(fields: &[String]) -> Option<Self> {
        let [
            domain,
            path,
            name,
            value,
            expires,
            host_only,
            secure,
            http_only,
            same_site,
        ] = fields
        else {
            return None;
        };
        let expires = Duration::from_secs(expires.parse().ok()?);
        let plain = |text: &String| !text.bytes().any(|b| b < b' ' && b != b'\t' || b == 0x7F);
        if ![domain, path, name, value].into_iter().all(plain) || domain.is_empty() {
            return None;
        }
        Some(Self {
            name: name.clone(),
            value: value.clone(),
            domain: domain.clone(),
            host_only: host_only == "1",
            path: path.clone(),
            secure: secure == "1",
            http_only: http_only == "1",
            same_site: match same_site.as_str() {
                "strict" => SameSite::Strict,
                "none" => SameSite::None,
                _ => SameSite::Lax,
            },
            expires: Some(UNIX_EPOCH.checked_add(expires)?),
        })
    }
}

/// Where a request comes from, which decides what cookies go with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum From {
    /// A page of the same site, or an address the person typed.
    SameSite,
    /// A link or form on another site. The flag says whether it only reads, as `GET` does.
    OtherSite {
        /// Whether the request only reads.
        safe: bool,
    },
    /// A script reading `document.cookie`.
    Script,
}

/// What sets a cookie apart: its name, domain and path.
pub type Key = (String, String, String);

/// The cookies of a session.
#[derive(Debug, Default)]
pub struct Cookies {
    /// Oldest first.
    list: Vec<Cookie>,
    /// Those that were set or removed since they were last kept.
    touched: HashSet<Key>,
}

impl Cookies {
    /// Stores a cookie from a `Set-Cookie` header, or from a script when `by_script` is set.
    /// One that is malformed or not the sender's to set is ignored.
    pub fn set(&mut self, url: &str, header: &str, by_script: bool, now: SystemTime) {
        let Some(cookie) = parse(url, header, now) else {
            return;
        };
        if by_script && cookie.http_only {
            return;
        }
        let same = |other: &Cookie| {
            other.name == cookie.name && other.domain == cookie.domain && other.path == cookie.path
        };
        let existing = self.list.iter().position(same);
        if let Some(index) = existing {
            // Scripts cannot replace what they are not allowed to see, nor can plain
            // http pages replace what was set over https.
            let old = &self.list[index];
            if (by_script && old.http_only) || (old.secure && !is_secure(url)) {
                return;
            }
            // Setting the same again, as many servers do with every reply, changes nothing.
            if *old == cookie {
                return;
            }
            self.list.remove(index);
        }
        self.touched.insert(cookie.key());
        if cookie.expires.is_some_and(|expires| expires <= now) {
            return;
        }
        let site = site(&cookie.domain);
        let mine = |cookie: &Cookie| self::site(&cookie.domain) == site;
        if self.list.iter().filter(|cookie| mine(cookie)).count() >= MAX_PER_SITE
            && let Some(oldest) = self.list.iter().position(mine)
        {
            let oldest = self.list.remove(oldest);
            self.touched.insert(oldest.key());
        }
        self.list.push(cookie);
    }

    /// Whether any changed since they were last kept.
    pub fn is_touched(&self) -> bool {
        !self.touched.is_empty()
    }

    /// Takes in what is kept on disk, except where something changed here since.
    pub fn adopt(&mut self, lines: &[Vec<String>], now: SystemTime) {
        let touched = &self.touched;
        self.list
            .retain(|cookie| cookie.expires.is_none() || touched.contains(&cookie.key()));
        for cookie in lines.iter().filter_map(|fields| Cookie::read(fields)) {
            let key = cookie.key();
            let known = self.list.iter().any(|other| other.key() == key);
            let alive = cookie.expires.is_some_and(|expires| expires > now);
            if alive && !known && !self.touched.contains(&key) {
                self.list.push(cookie);
            }
        }
    }

    /// The fields of every cookie that outlives the session, to keep.
    pub fn kept(&mut self, now: SystemTime) -> Vec<Vec<String>> {
        self.touched.clear();
        self.list
            .retain(|cookie| cookie.expires.is_none_or(|expires| expires > now));
        self.list.iter().filter_map(Cookie::write).collect()
    }

    /// The sites that have any.
    pub fn sites(&self) -> HashSet<String> {
        let sites = self.list.iter().map(|cookie| site(&cookie.domain));
        sites.map(str::to_owned).collect()
    }

    /// Removes all of them.
    pub fn clear(&mut self) {
        let gone = self.list.drain(..).map(|cookie| cookie.key());
        self.touched.extend(gone);
    }

    /// The value of the `Cookie` header for a request, or of `document.cookie`.
    pub fn get(&self, url: &str, from: From, now: SystemTime) -> Option<String> {
        let host = host(url)?;
        let path = path_of(url);
        let mut found: Vec<&Cookie> = self
            .list
            .iter()
            .filter(|cookie| {
                let domain = if cookie.host_only {
                    cookie.domain == host
                } else {
                    covers(&cookie.domain, &host)
                };
                let allowed = match from {
                    From::SameSite => true,
                    From::Script => !cookie.http_only,
                    From::OtherSite { safe } => match cookie.same_site {
                        SameSite::Strict => false,
                        SameSite::Lax => safe,
                        SameSite::None => true,
                    },
                };
                domain
                    && allowed
                    && path_covers(&cookie.path, path)
                    && (!cookie.secure || is_secure(url))
                    && cookie.expires.is_none_or(|expires| expires > now)
            })
            .collect();
        // Longer paths first, as servers expect.
        found.sort_by_key(|cookie| std::cmp::Reverse(cookie.path.len()));
        let pairs: Vec<String> = found
            .into_iter()
            .map(|cookie| match cookie.name.as_str() {
                "" => cookie.value.clone(),
                name => format!("{name}={}", cookie.value),
            })
            .collect();
        (!pairs.is_empty()).then(|| pairs.join("; "))
    }
}

/// Whether a page at an address counts as protected from eavesdropping.
fn is_secure(url: &str) -> bool {
    url.starts_with("https://")
        || host(url).is_some_and(|host| {
            host == "localhost" || host == "127.0.0.1" || host.ends_with(".localhost")
        })
}

fn path_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let path = rest.find('/').map_or("/", |at| &rest[at..]);
    path.split(['?', '#']).next().unwrap_or("/")
}

/// Whether a cookie for `domain` goes to `host`: the domain itself and everything under it.
fn covers(domain: &str, host: &str) -> bool {
    host == domain
        || (host.ends_with(domain)
            && host[..host.len() - domain.len()].ends_with('.')
            && !is_address(host))
}

fn path_covers(cookie: &str, path: &str) -> bool {
    path == cookie
        || (path.starts_with(cookie)
            && (cookie.ends_with('/') || path[cookie.len()..].starts_with('/')))
}

fn is_address(host: &str) -> bool {
    host.parse::<std::net::IpAddr>().is_ok()
}

fn parse(url: &str, header: &str, now: SystemTime) -> Option<Cookie> {
    if header.bytes().any(|b| b < b' ' && b != b'\t' || b == 0x7F) {
        return None;
    }
    let host = host(url).filter(|_| origin(url).is_some())?;
    let mut parts = header.split(';');
    let pair = parts.next()?;
    let (name, value) = pair.split_once('=').unwrap_or(("", pair));
    let (name, value) = (name.trim(), value.trim());
    if (name.is_empty() && value.is_empty()) || name.len() + value.len() > MAX_LENGTH {
        return None;
    }
    let path = path_of(url);
    let default_path = match path.rfind('/') {
        Some(0) | None => "/",
        Some(end) => &path[..end],
    };
    let mut cookie = Cookie {
        name: name.to_owned(),
        value: value.to_owned(),
        domain: host.clone(),
        host_only: true,
        path: default_path.to_owned(),
        secure: false,
        http_only: false,
        same_site: SameSite::Lax,
        expires: None,
    };
    let mut age = None;
    for part in parts {
        let (key, value) = part.split_once('=').unwrap_or((part, ""));
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "domain" => {
                let domain = value.trim_start_matches('.').to_ascii_lowercase();
                if domain.is_empty() {
                    continue;
                }
                // A site cannot set cookies for others, nor for everyone under a shared suffix.
                if !covers(&domain, &host) {
                    return None;
                }
                if suffix::is_shared(&domain) {
                    if domain != host {
                        return None;
                    }
                    continue;
                }
                cookie.host_only = is_address(&host);
                cookie.domain = domain;
            }
            "path" if value.starts_with('/') => cookie.path = value.to_owned(),
            "secure" => cookie.secure = true,
            "httponly" => cookie.http_only = true,
            "samesite" => {
                cookie.same_site = match value.to_ascii_lowercase().as_str() {
                    "strict" => SameSite::Strict,
                    "none" => SameSite::None,
                    _ => SameSite::Lax,
                }
            }
            "max-age" => age = value.parse::<i64>().ok().or(age),
            "expires" => cookie.expires = parse_date(value).or(cookie.expires),
            _ => {}
        }
    }
    if let Some(age) = age {
        // Nothing needs to outlive four hundred days, which is what browsers allow.
        let age = age.clamp(0, 400 * 24 * 3600) as u64;
        cookie.expires = Some(now + Duration::from_secs(age));
    }
    if cookie.secure && !is_secure(url) || cookie.same_site == SameSite::None && !cookie.secure {
        return None;
    }
    let prefix = name.to_ascii_lowercase();
    let secure_prefix = prefix.starts_with("__secure-") || prefix.starts_with("__host-");
    let host_prefix = prefix.starts_with("__host-");
    if secure_prefix && !cookie.secure || host_prefix && (!cookie.host_only || cookie.path != "/") {
        return None;
    }
    Some(cookie)
}

/// Reads an HTTP date such as `Wed, 21 Oct 2026 07:28:00 GMT`, in any of its spellings.
fn parse_date(text: &str) -> Option<SystemTime> {
    const MONTHS: &[&str] = &[
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let (mut time, mut day, mut month, mut year) = (None, None, None, None);
    for part in text.split(|c: char| c == ',' || c == '-' || c.is_ascii_whitespace()) {
        let lower = part.to_ascii_lowercase();
        if let [hours, minutes, seconds] = part.split(':').collect::<Vec<_>>()[..]
            && time.is_none()
        {
            let number = |text: &str| text.parse::<i64>().ok();
            time = Some((number(hours)?, number(minutes)?, number(seconds)?));
        } else if let Ok(number) = part.parse::<i64>() {
            if day.is_none() && part.len() <= 2 {
                day = Some(number);
            } else if year.is_none() {
                year = Some(match number {
                    0..70 => number + 2000,
                    70..100 => number + 1900,
                    _ => number,
                });
            }
        } else if month.is_none() && lower.len() >= 3 {
            month = MONTHS
                .iter()
                .position(|name| lower.get(..3) == Some(*name))
                .map(|index| index as i64 + 1);
        }
    }
    let ((hours, minutes, seconds), day, month, year) = (time?, day?, month?, year?);
    if !(1..=31).contains(&day) || hours > 23 || minutes > 59 || seconds > 59 {
        return None;
    }
    if !(1601..=9999).contains(&year) {
        return None;
    }
    // Days since 1970, counting years from March so that leap days come last.
    let (y, m) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + day - 1 - 719_468;
    let total = days * 86_400 + hours * 3600 + minutes * 60 + seconds;
    let span = Duration::from_secs(total.unsigned_abs());
    if total >= 0 {
        SystemTime::UNIX_EPOCH.checked_add(span)
    } else {
        // Anything before 1970 has long expired.
        Some(SystemTime::UNIX_EPOCH)
    }
}

/// The part of a host that one owner controls: `example.co.uk` for `www.example.co.uk`.
pub fn site(host: &str) -> &str {
    if is_address(host) || suffix::is_shared(host) {
        return host;
    }
    let mut start = 0;
    while let Some(dot) = host[start..].find('.') {
        let rest = &host[start + dot + 1..];
        if suffix::is_shared(rest) {
            return &host[start..];
        }
        start += dot + 1;
    }
    host
}

/// Whether two addresses belong to one site.
pub fn same_site(a: &str, b: &str) -> bool {
    let key = |url: &str| {
        let host = host(url)?;
        let scheme = url.split_once("://")?.0.to_ascii_lowercase();
        Some((scheme, site(&host).to_owned()))
    };
    key(a).is_some_and(|a| Some(a) == key(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
    }

    fn jar(url: &str, headers: &[&str]) -> Cookies {
        let mut jar = Cookies::default();
        for header in headers {
            jar.set(url, header, false, now());
        }
        jar
    }

    fn sent(jar: &Cookies, url: &str, from: From) -> String {
        jar.get(url, from, now()).unwrap_or_default()
    }

    #[test]
    fn cookies_go_back_to_where_they_came_from() {
        let set = "https://shop.example.com/a/b";
        let jar = jar(
            set,
            &[
                "here=1",
                "wide=2; Domain=example.com; Path=/",
                "deep=3; Path=/a/b/c",
            ],
        );
        let to = |url| sent(&jar, url, From::SameSite);
        assert_eq!(to("https://shop.example.com/a/b"), "here=1; wide=2");
        assert_eq!(
            to("https://shop.example.com/a/b/c/d"),
            "deep=3; here=1; wide=2"
        );
        assert_eq!(to("https://shop.example.com/ab"), "wide=2");
        assert_eq!(to("https://other.example.com/a/"), "wide=2");
        assert_eq!(to("https://notexample.com/"), "");
        assert_eq!(to("https://sub.shop.example.com/a/"), "wide=2");
    }

    #[test]
    fn nobody_sets_cookies_for_others() {
        for (url, header) in [
            ("https://a.com/", "x=1; Domain=b.com"),
            ("https://a.com/", "x=1; Domain=com"),
            ("https://a.co.uk/", "x=1; Domain=co.uk"),
            ("https://me.github.io/", "x=1; Domain=github.io"),
            ("http://a.com/", "x=1; Secure"),
            ("https://a.com/", "x=1; SameSite=None"),
            ("http://a.com/", "__Secure-x=1"),
            ("https://a.com/", "__Host-x=1; Secure; Path=/; Domain=a.com"),
            ("https://a.com/", "x=1\r\nInjected: yes"),
            ("file:///etc/passwd", "x=1"),
        ] {
            assert_eq!(jar(url, &[header]).list, [], "{url} {header}");
        }
        assert_eq!(
            jar("https://a.com/", &["__Host-x=1; Secure; Path=/"])
                .list
                .len(),
            1
        );
    }

    #[test]
    fn scripts_neither_see_nor_replace_http_only_cookies() {
        let url = "https://a.com/";
        let mut jar = jar(url, &["id=secret; HttpOnly", "theme=dark"]);
        assert_eq!(sent(&jar, url, From::Script), "theme=dark");
        jar.set(url, "id=forged", true, now());
        jar.set(url, "new=1; HttpOnly", true, now());
        jar.set(url, "theme=light", true, now());
        assert_eq!(sent(&jar, url, From::SameSite), "id=secret; theme=light");
    }

    #[test]
    fn same_site_limits_what_other_sites_can_trigger() {
        let url = "https://a.com/";
        let jar = jar(
            url,
            &[
                "s=1; SameSite=Strict",
                "l=2; SameSite=Lax",
                "n=3; SameSite=None; Secure",
                "d=4",
            ],
        );
        assert_eq!(
            sent(&jar, url, From::OtherSite { safe: true }),
            "l=2; n=3; d=4"
        );
        assert_eq!(sent(&jar, url, From::OtherSite { safe: false }), "n=3");
        assert_eq!(sent(&jar, "http://a.com/", From::SameSite), "s=1; l=2; d=4");
    }

    #[test]
    fn cookies_expire_and_can_be_removed() {
        let url = "https://a.com/";
        let mut jar = jar(
            url,
            &[
                "a=1; Max-Age=60",
                "b=2; Expires=Wed, 21 Oct 2015 07:28:00 GMT",
                "c=3",
            ],
        );
        assert_eq!(sent(&jar, url, From::SameSite), "a=1; c=3");
        assert_eq!(
            jar.get(url, From::SameSite, now() + Duration::from_secs(61))
                .as_deref(),
            Some("c=3")
        );
        jar.set(url, "c=; Max-Age=0", false, now());
        assert_eq!(sent(&jar, url, From::SameSite), "a=1");
        let at = |text| {
            parse_date(text)
                .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
        };
        assert_eq!(at("Thu, 01 Jan 1970 00:00:10 GMT"), Some(10));
        assert_eq!(at("Wednesday, 09-Nov-99 23:12:40 GMT"), Some(942_189_160));
        assert_eq!(at("Sat, 29 Feb 2020 12:00:00 GMT"), Some(1_582_977_600));
        assert_eq!(at("nonsense"), None);
    }

    #[test]
    fn sites_are_recognised() {
        assert_eq!(site("www.example.co.uk"), "example.co.uk");
        assert_eq!(site("a.b.example.com"), "example.com");
        assert_eq!(site("me.github.io"), "me.github.io");
        assert_eq!(site("127.0.0.1"), "127.0.0.1");
        assert!(same_site(
            "https://a.example.com/x",
            "https://b.example.com/y"
        ));
        assert!(!same_site(
            "https://one.github.io/",
            "https://two.github.io/"
        ));
        assert!(!same_site("http://example.com/", "https://example.com/"));
    }
}
