//! The public suffix list: the domains, such as `co.uk` or `github.io`, under which
//! unrelated people register names.

use std::collections::HashSet;
use std::sync::OnceLock;

/// From <https://publicsuffix.org/list/public_suffix_list.dat>, under the Mozilla Public License 2.0.
const LIST: &str = include_str!("../assets/public_suffix_list.dat");

#[derive(Default)]
struct Rules {
    plain: HashSet<String>,
    /// Domains every name directly under which is a suffix.
    wild: HashSet<String>,
    /// Names that would be suffixes by a wildcard, but are not.
    except: HashSet<String>,
}

fn rules() -> &'static Rules {
    static RULES: OnceLock<Rules> = OnceLock::new();
    RULES.get_or_init(|| {
        let mut rules = Rules::default();
        for line in LIST.lines() {
            let rule = line.split_whitespace().next().unwrap_or_default();
            if rule.is_empty() || rule.starts_with("//") {
                continue;
            }
            let (set, name) = if let Some(name) = rule.strip_prefix('!') {
                (&mut rules.except, name)
            } else if let Some(name) = rule.strip_prefix("*.") {
                (&mut rules.wild, name)
            } else {
                (&mut rules.plain, rule)
            };
            if !name.is_ascii() {
                set.insert(to_ascii(name));
            }
            set.insert(name.to_owned());
        }
        rules
    })
}

/// Whether a domain, in lowercase, is one that unrelated sites share.
pub fn is_shared(domain: &str) -> bool {
    let rules = rules();
    if rules.except.contains(domain) {
        return false;
    }
    let parent = domain.split_once('.').map(|(_, parent)| parent);
    rules.plain.contains(domain)
        || parent.is_some_and(|parent| rules.wild.contains(parent))
        // Top-level domains count even when they are not listed.
        || (parent.is_none() && domain != "localhost")
}

/// A domain name as it is written in DNS.
pub fn to_ascii(name: &str) -> String {
    let labels: Vec<String> = name
        .split('.')
        .map(|label| match label.is_ascii() {
            true => label.to_owned(),
            false => format!("xn--{}", punycode(label)),
        })
        .collect();
    labels.join(".")
}

fn punycode(label: &str) -> String {
    const BASE: u32 = 36;
    let mut out: String = label.chars().filter(char::is_ascii).collect();
    let basic = out.len() as u32;
    let total = label.chars().count() as u32;
    let mut handled = basic;
    if basic > 0 {
        out.push('-');
    }
    let (mut code, mut delta, mut bias) = (128u32, 0u32, 72u32);
    while handled < total {
        let next = label.chars().map(u32::from).filter(|&c| c >= code).min();
        let Some(next) = next else { break };
        delta = delta.saturating_add((next - code).saturating_mul(handled + 1));
        code = next;
        for c in label.chars().map(u32::from) {
            if c < code {
                delta = delta.saturating_add(1);
            }
            if c != code {
                continue;
            }
            let mut rest = delta;
            let mut step = BASE;
            loop {
                let threshold = step.saturating_sub(bias).clamp(1, 26);
                if rest < threshold {
                    break;
                }
                out.push(digit(threshold + (rest - threshold) % (BASE - threshold)));
                rest = (rest - threshold) / (BASE - threshold);
                step += BASE;
            }
            out.push(digit(rest));
            let mut spread = if handled == basic {
                delta / 700
            } else {
                delta / 2
            };
            spread += spread / (handled + 1);
            let mut steps = 0;
            while spread > 455 {
                spread /= BASE - 1;
                steps += BASE;
            }
            bias = steps + 36 * spread / (spread + 38);
            delta = 0;
            handled += 1;
        }
        delta = delta.saturating_add(1);
        code += 1;
    }
    out
}

fn digit(value: u32) -> char {
    let value = value as u8;
    char::from(if value < 26 {
        b'a' + value
    } else {
        b'0' + value - 26
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_wildcards_and_exceptions_are_followed() {
        for shared in [
            "com",
            "co.uk",
            "github.io",
            "s3.amazonaws.com",
            "anything.ck",
            "madeup",
            "公司.cn",
            "xn--55qx5d.cn",
            "xn--p1ai",
        ] {
            assert!(is_shared(shared), "{shared}");
        }
        for own in [
            "example.com",
            "www.ck",
            "city.kobe.jp",
            "me.github.io",
            "localhost",
        ] {
            assert!(!is_shared(own), "{own}");
        }
    }

    #[test]
    fn names_are_written_as_dns_has_them() {
        assert_eq!(to_ascii("bücher.example"), "xn--bcher-kva.example");
        assert_eq!(to_ascii("公司.cn"), "xn--55qx5d.cn");
        assert_eq!(to_ascii("рф"), "xn--p1ai");
    }
}
