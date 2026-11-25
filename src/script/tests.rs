//! Whole pages, with requests answered from memory.

#![allow(clippy::unwrap_used, reason = "a test that cannot go on should fail")]

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use super::{Context, LivePage, Transport};
use crate::net::{self, Reply};
use crate::page::{Page, Viewport};

const VIEWPORT: Viewport = Viewport {
    width: 800,
    height: 600,
};

fn server(files: &[(&str, &str)]) -> Transport {
    let files: HashMap<String, String> = files
        .iter()
        .map(|(url, body)| ((*url).to_owned(), (*body).to_owned()))
        .collect();
    Arc::new(move |request| {
        let Some(body) = files.get(&request.url) else {
            return Ok(Reply {
                status: 404,
                url: request.url.clone(),
                ..Reply::default()
            });
        };
        Ok(Reply {
            status: 200,
            url: request.url.clone(),
            headers: vec![("content-type".to_owned(), "text/plain".to_owned())],
            body: body.clone().into_bytes(),
        })
    })
}

fn context(files: &[(&str, &str)]) -> Context {
    Context {
        transport: server(files),
        ..Context::new()
    }
}

fn open(html: &str, files: &[(&str, &str)]) -> LivePage {
    let mut page = Page::load(html, VIEWPORT);
    page.set_url("https://site.test/dir/page");
    let mut live = LivePage::start(page, context(files)).unwrap();
    live.settle(Duration::from_secs(8));
    live
}

fn eval(live: &mut LivePage, source: &str) -> String {
    live.evaluate(source).unwrap_or_else(|error| error)
}

/// Evaluates expressions on an empty page and compares what they print.
fn check(cases: &[(&str, &str)]) {
    let mut live = open(
        "<body><div id=a class='x y'><p>one</p><p>two</p></div>",
        &[],
    );
    for (source, expected) in cases {
        assert_eq!(eval(&mut live, source), *expected, "{source}");
    }
}

#[test]
fn the_document_can_be_read_and_changed() {
    check(&[
        ("document.querySelectorAll('p').length", "2"),
        ("document.getElementById('a').tagName", "DIV"),
        (
            "a = document.getElementById('a'); a === document.querySelector('.x.y')",
            "true",
        ),
        ("a.classList.add('z'); a.className", "x y z"),
        ("a.dataset.fooBar = 1; a.getAttribute('data-foo-bar')", "1"),
        (
            "a.style.marginTop = '3px'; a.style.setProperty('--k', 'v'); a.getAttribute('style')",
            "margin-top: 3px; --k: v;",
        ),
        ("getComputedStyle(a).marginTop", "3px"),
        (
            "a.innerHTML = '<b>x</b>y<!--c-->'; [a.childNodes.length, a.textContent, a.innerHTML].join('|')",
            "3|xy|<b>x</b>y<!--c-->",
        ),
        (
            "a.append('t', document.createElement('i')); a.lastChild.tagName",
            "I",
        ),
        (
            "a.firstChild.replaceWith('r'); a.outerHTML.includes('>ry')",
            "true",
        ),
        (
            "a instanceof HTMLDivElement && a instanceof Node && a instanceof EventTarget",
            "true",
        ),
        (
            "s = document.createElementNS('http://www.w3.org/2000/svg', 'svg'); s.namespaceURI.slice(-3) + s.tagName",
            "svgsvg",
        ),
        (
            "n = a.cloneNode(true); n !== a && n.isEqualNode(a) && !n.isConnected",
            "true",
        ),
        (
            "f = document.createDocumentFragment(); f.append('1', '2'); a.replaceChildren(f); a.textContent + f.childNodes.length",
            "120",
        ),
        ("a.closest('body') === document.body", "true"),
        (
            "w = document.createTreeWalker(document.body, 4); w.nextNode().data",
            "1",
        ),
        ("document.head.compareDocumentPosition(document.body)", "4"),
        (
            "try { document.querySelector('<<') } catch (e) { e.name }",
            "SyntaxError",
        ),
        (
            "try { a.appendChild(document.documentElement) } catch (e) { e.name }",
            "HierarchyRequestError",
        ),
        (
            "try { a.removeChild(document.head) } catch (e) { e.name }",
            "NotFoundError",
        ),
        (
            "document.createElement('img').nonsense === undefined",
            "true",
        ),
        ("getComputedStyle(document.createElement('p')).display", ""),
        (
            "document.createElement('p').getBoundingClientRect().width",
            "0",
        ),
    ]);
}

#[test]
fn utilities_follow_the_standards() {
    check(&[
        (
            "new URL('../x?a=1&b=2#h', 'https://u:p@h.com:8080/a/b/c').href",
            "https://u:p@h.com:8080/a/x?a=1&b=2#h",
        ),
        ("new URL('https://H.com:443').href", "https://h.com/"),
        (
            "u = new URL('https://h/?q=a'); u.searchParams.append('r', 'b c'); u.href",
            "https://h/?q=a&r=b+c",
        ),
        ("try { new URL('nope') } catch (e) { e.name }", "TypeError"),
        (
            "new URLSearchParams('a=1&a=2&b=%20').getAll('a').join()",
            "1,2",
        ),
        ("atob(btoa('hello!'))", "hello!"),
        (
            "new TextDecoder().decode(new TextEncoder().encode('\u{e9}\u{4e2d}\u{1f600}'))",
            "\u{e9}\u{4e2d}\u{1f600}",
        ),
        (
            "new TextDecoder().decode(new Uint8Array([0xff, 65, 0xe4, 0xb8]))",
            "\u{fffd}A\u{fffd}",
        ),
        (
            "structuredClone({a: [1, new Map([[1, {b: 2}]])]}).a[1].get(1).b",
            "2",
        ),
        ("/^[0-9a-f-]{36}$/.test(crypto.randomUUID())", "true"),
        (
            "localStorage.setItem('k', 1); localStorage.k + localStorage.length",
            "11",
        ),
        (
            "matchMedia('(min-width: 700px)').matches + ' ' + matchMedia('(max-width: 700px)').matches",
            "true false",
        ),
        ("innerWidth + 'x' + innerHeight", "800x600"),
        (
            "history.pushState({a: 1}, '', '/other?x#y'); location.pathname + location.search + location.hash + history.state.a",
            "/other?x#y1",
        ),
        (
            "try { history.pushState(null, '', 'https://elsewhere.test/') } catch (e) { e.name }",
            "SecurityError",
        ),
        (
            "new Intl.NumberFormat('en-US', {style: 'currency', currency: 'USD'}).format(1234.5)",
            "$1,234.50",
        ),
        ("CSS.escape('1a b')", "\\31 a\\ b"),
        ("new Headers({'X-A': '1'}).get('x-a')", "1"),
    ]);
}

#[test]
fn events_capture_bubble_and_cancel() {
    check(&[
        (
            "log = []; a = document.getElementById('a'); p = a.firstChild;
             for (const [n, t] of [['w', window], ['d', document], ['a', a], ['p', p]]) {
               t.addEventListener('go', () => log.push(n + '>'), true);
               t.addEventListener('go', () => log.push(n));
             }
             p.dispatchEvent(new Event('go', {bubbles: true})); log.join(' ')",
            "w> d> a> p> p a d w",
        ),
        (
            "log = []; a.addEventListener('go', (e) => e.stopPropagation(), {once: true}); p.dispatchEvent(new Event('go', {bubbles: true})); log.join(' ')",
            "w> d> a> p> p a",
        ),
        (
            "a.addEventListener('no', (e) => e.preventDefault()); a.dispatchEvent(new Event('no', {cancelable: true}))",
            "false",
        ),
        (
            "c = new AbortController(); n = 0; a.addEventListener('q', () => n++, {signal: c.signal}); a.dispatchEvent(new Event('q')); c.abort(); a.dispatchEvent(new Event('q')); n",
            "1",
        ),
        ("a.onclick = () => { clicked = 1 }; a.click(); clicked", "1"),
        (
            "a.addEventListener('bad', () => { throw new Error('oops') }); a.dispatchEvent(new Event('bad')); 'still here'",
            "still here",
        ),
    ]);
}

#[test]
fn promises_timers_and_frames_run_in_order() {
    let mut live = open(
        "<body><script>
        log = [];
        setTimeout(() => { log.push('t1'); Promise.resolve().then(() => log.push('m2')); }, 0);
        setTimeout(() => log.push('t2'), 0);
        Promise.resolve().then(() => log.push('m1'));
        requestAnimationFrame(() => log.push('f'));
        log.push('s');
        const id = setInterval(() => { if (++n === 3) clearInterval(id); }, 5); n = 0;
        document.addEventListener('DOMContentLoaded', () => log.push('D'));
        window.addEventListener('load', () => log.push('L'));
        </script>",
        &[],
    );
    assert_eq!(
        eval(
            &mut live,
            "log.filter((x) => x !== 'f' && x !== 'L').join(' ')"
        ),
        "s m1 D t1 m2 t2"
    );
    assert_eq!(
        eval(&mut live, "log.includes('f') && log.includes('L') && n"),
        "3"
    );
}

#[test]
fn scripts_run_in_document_order() {
    let mut live = open(
        "<head><script>log = [document.readyState]</script>
         <script type=module>import {v} from './m.js'; log.push(v); log.push(document.readyState)</script>
         <script defer src=d.js></script><script src=c.js></script>
         <script>log.push('inline ' + (document.currentScript !== null))</script>
         <script type=application/json>{}</script><script src=missing.js onerror='log.push(\"gone\")'></script>",
        &[
            ("https://site.test/dir/m.js", "import './n.js'; export const v = 'module'; export const meta = import.meta.url;"),
            ("https://site.test/dir/n.js", "log.push('dependency')"),
            ("https://site.test/dir/c.js", "log.push('classic')"),
            ("https://site.test/dir/d.js", "log.push('deferred')"),
        ],
    );
    assert_eq!(
        eval(&mut live, "log.join()"),
        "loading,classic,inline true,gone,dependency,module,interactive,deferred"
    );
    assert_eq!(eval(&mut live, "document.readyState"), "complete");
}

#[test]
fn modules_import_dynamically_and_report_failure() {
    let mut live = open(
        "<body><script type=module>
         const m = await import('./a.js'); globalThis.out = m.default + m.url;
         try { await import('./none.js') } catch (e) { out += ' ' + e.name }
         try { await import('./syntax.js') } catch (e) { out += ' bad' }
         </script>",
        &[
            (
                "https://site.test/dir/a.js",
                "export default 'A'; export const url = import.meta.url.slice(-4); import './b.js'",
            ),
            ("https://site.test/dir/b.js", "import './a.js'"),
            ("https://site.test/dir/syntax.js", "export ]["),
        ],
    );
    assert_eq!(eval(&mut live, "out"), "Aa.js TypeError bad");
}

#[test]
fn fetch_resolves_rejects_and_aborts() {
    let mut live = open(
        "<body><script type=module>
         const r = await fetch('/api?x=1'); globalThis.out = [r.status, r.ok, (await r.json()).v, r.headers.get('content-type')];
         out.push((await fetch('/none')).status);
         await fetch('https://other.test/api').catch((e) => out.push(e.name));
         await fetch('http://127.0.0.1/').catch((e) => out.push(e.name));
         await fetch('file:///etc/passwd').catch((e) => out.push(e.name));
         const c = new AbortController(); const p = fetch('/api?x=1', {signal: c.signal}); c.abort();
         await p.catch((e) => out.push(e.name));
         const x = new XMLHttpRequest(); x.open('GET', '/api?x=1'); x.onload = () => out.push(x.responseText.length); x.send();
         </script>",
        &[
            ("https://site.test/api?x=1", "{\"v\": 7}"),
            ("https://other.test/api", "secret"),
            ("http://127.0.0.1/", "secret"),
        ],
    );
    assert_eq!(
        eval(&mut live, "out.join()"),
        "200,true,7,text/plain,404,TypeError,TypeError,TypeError,AbortError,8"
    );
}

#[test]
fn inserted_elements_load_what_they_name() {
    let live = &mut open(
        "<body><p id=p>x</p><script>
         log = [];
         const add = (name, set) => { const e = document.createElement(name); Object.assign(e, set); e.onload = () => log.push(name); e.onerror = () => log.push(name + '!'); document.head.append(e); };
         add('link', {rel: 'stylesheet', href: 's.css'}); add('link', {rel: 'stylesheet', href: 'none.css'});
         add('script', {src: 's.js'}); add('script', {textContent: 'inlined = 1'}); add('img', {src: 'none.png'});
         const d = document.createElement('div'); d.innerHTML = '<script>hacked = 1</' + 'script>'; document.body.append(d); document.body.append(d.cloneNode(true));
         </script>",
        &[
            ("https://site.test/dir/s.css", "#p { margin-left: 33px }"),
            ("https://site.test/dir/s.js", "loaded = 1"),
        ],
    );
    assert_eq!(eval(live, "log.sort().join()"), "img!,link,link!,script");
    assert_eq!(
        eval(live, "loaded + inlined + getComputedStyle(p).marginLeft"),
        "233px"
    );
    assert_eq!(eval(live, "typeof hacked"), "undefined");
}

#[test]
fn observers_see_changes() {
    let mut live = open(
        "<body style='margin:0'><div id=a style='width:100px;height:10px'></div><div style='height:3000px'></div><div id=far style='height:10px'></div><script>
         log = []; a = document.getElementById('a');
         new MutationObserver((r) => log.push(...r.map((x) => x.type + (x.attributeName || x.addedNodes.length)))).observe(a, {childList: true, attributes: true, subtree: true});
         new ResizeObserver((e) => log.push('size' + e[0].contentRect.width)).observe(a);
         new IntersectionObserver((e) => e.forEach((x) => log.push(x.target.id + x.isIntersecting))).observe(a);
         const io = new IntersectionObserver((e) => e.forEach((x) => log.push(x.target.id + x.isIntersecting))); io.observe(document.getElementById('far'));
         setTimeout(() => { a.append('x'); a.title = 't'; a.style.width = '50px'; }, 60);
         </script>",
        &[],
    );
    assert_eq!(
        eval(&mut live, "log.join(' ')"),
        "size100 atrue farfalse childList1 attributestitle attributesstyle size50"
    );
    live.set_scroll(2800.0);
    live.settle(Duration::from_secs(2));
    assert_eq!(
        eval(&mut live, "log.slice(-2).sort().join()"),
        "afalse,fartrue"
    );
}

#[test]
fn input_reaches_the_page() {
    let mut live = open(
        "<body style='margin:0'><form id=f><input id=i style='display:block;width:200px;height:20px'><label style='display:block;height:20px'><input type=checkbox id=c>agree</label>
         <button style='display:block;width:200px;height:20px'>go</button></form><script>
         log = []; const note = (t) => (e) => log.push(t);
         i.addEventListener('focus', note('focus')); i.addEventListener('input', () => log.push(i.value)); i.addEventListener('blur', note('blur'));
         i.addEventListener('keydown', (e) => log.push(e.key));
         c.addEventListener('change', () => log.push('checked ' + c.checked));
         f.addEventListener('submit', (e) => { e.preventDefault(); log.push('submit ' + new URLSearchParams(new FormData(f))); });
         i.name = 'q';
         </script>",
        &[],
    );
    live.click(50.0, 10.0);
    let field = live.page().document().ids().find(|&n| {
        live.host
            .page
            .borrow()
            .document()
            .element(n)
            .is_some_and(|e| e.attribute("id") == Some("i"))
    });
    live.type_text(field.unwrap(), "hi");
    live.key("x");
    live.click(100.0, 30.0);
    assert!(!live.click(100.0, 50.0), "the form handled the click");
    assert_eq!(
        eval(&mut live, "log.join('; ')"),
        "focus; hi; x; blur; checked true; submit q=hi"
    );
    assert_eq!(live.take_navigation(), None);
}

#[test]
fn runaway_and_broken_scripts_are_contained() {
    let mut live = open(
        "<body><script>while (true) {}</script><script>syntax error here</script><script>throw new Error('thrown')</script>
         <script>(function f() { f() })()</script>
         <script>Promise.reject(new Error('unhandled')); setTimeout(() => { throw new Error('late') })</script>
         <script>survived = 1</script>",
        &[],
    );
    assert_eq!(eval(&mut live, "survived"), "1");
    let console = live.console().join("\n");
    for expected in ["SyntaxError", "thrown", "call stack", "unhandled", "late"] {
        assert!(console.contains(expected), "{expected} in {console}");
    }
}

#[test]
fn pages_do_not_share_anything() {
    let mut one = open(
        "<body><script>shared = 1; localStorage.x = 1; Array.prototype.evil = 1</script>",
        &[],
    );
    let mut two = open("<body>", &[]);
    assert_eq!(
        eval(
            &mut two,
            "typeof shared + typeof localStorage.x + typeof [].evil"
        ),
        "undefinedundefinedundefined"
    );
    assert_eq!(eval(&mut one, "shared + [].evil"), "2");
}

#[test]
fn navigation_is_left_to_the_browser() {
    let mut live = open("<body><a id=l href=/next>x</a>", &[]);
    assert_eq!(
        eval(&mut live, "location.hash = 'top'; location.href"),
        "https://site.test/dir/page#top"
    );
    assert_eq!(live.take_navigation(), None);
    eval(&mut live, "location.href = '/away'");
    assert_eq!(
        live.take_navigation().map(|request| request.url).as_deref(),
        Some("https://site.test/away")
    );
}

#[test]
fn forms_are_sent_without_any_help_from_scripts() {
    let mut live = open(
        "<body style='margin:0'><form id=f method=post action=/in>
         <input id=u name=user style='display:block;height:20px;border:0;padding:0' value='a&b'>
         <input type=hidden name=t value=1><input name=up type=file hidden>
         <button id=b name=b value=go style='display:block;height:20px;width:80px'>Go</button>
         <button id=m formenctype=multipart/form-data formaction='https://other.test/up'>M</button>
         <button id=g formmethod=get name=x value=1>G</button>
         <button id=p formenctype=text/plain>P</button></form>
         <input form=f name=far value=2>
         <dialog open id=d><form method=dialog><button id=c value=done>Close</button></form></dialog>",
        &[],
    );
    live.click(10.0, 30.0);
    let request = live.take_navigation().unwrap_or_default();
    assert_eq!(
        (request.method.as_str(), request.url.as_str()),
        ("POST", "https://site.test/in")
    );
    let text = |request: &net::Request| {
        String::from_utf8(request.body.clone().unwrap_or_default()).unwrap_or_default()
    };
    assert_eq!(text(&request), "user=a%26b&t=1&up=&b=go&far=2");
    assert!(
        request
            .headers
            .contains(&("Origin".to_owned(), "https://site.test".to_owned()))
    );
    // Enter presses the first button.
    live.click(10.0, 10.0);
    assert!(!live.key("Enter"));
    assert!(
        live.take_navigation()
            .is_some_and(|r| text(&r).contains("b=go"))
    );
    eval(&mut live, "m.click()");
    let request = live.take_navigation().unwrap_or_default();
    assert_eq!(request.url, "https://other.test/up");
    assert!(text(&request).contains("name=\"user\"\r\n\r\na&b\r\n"));
    assert!(
        text(&request).contains("name=\"up\"; filename=\"\""),
        "{}",
        text(&request)
    );
    eval(&mut live, "g.click()");
    assert_eq!(
        live.take_navigation().unwrap_or_default().url,
        "https://site.test/in?user=a%26b&t=1&up=&x=1&far=2"
    );
    eval(&mut live, "p.click()");
    assert!(
        live.take_navigation()
            .is_some_and(|r| text(&r).starts_with("user=a&b\r\nt=1"))
    );
    assert_eq!(
        eval(&mut live, "c.click(); d.open + f.method + f.enctype"),
        "falsepostapplication/x-www-form-urlencoded"
    );
    assert_eq!(live.take_navigation(), None);
    // A page can add to what is sent, or send it from a script.
    eval(
        &mut live,
        "f.addEventListener('formdata', (e) => e.formData.append('extra', 'yes')); f.submit()",
    );
    assert!(
        live.take_navigation()
            .is_some_and(|r| text(&r).ends_with("extra=yes"))
    );
}

#[test]
fn resizing_tells_media_queries() {
    let mut live = open(
        "<body><script>log = []; addEventListener('resize', () => log.push(innerWidth)); q = matchMedia('(max-width: 500px)'); q.addEventListener('change', (e) => log.push(e.matches))</script>",
        &[],
    );
    live.resize(Viewport {
        width: 400,
        height: 600,
    });
    assert_eq!(eval(&mut live, "log.join()"), "400,true");
}

#[test]
fn native_operations_survive_any_arguments() {
    use super::{Host, Value};
    let html = "<style>p:first-child + i { color: red }</style><body><p id=a>x<i>y</i><input value=v><svg><path d='M0 0'/></svg><table><tr><td>1</table><canvas width=9 height=9></canvas><x-a><template shadowrootmode=open><style>:host{color:red}</style><slot></slot></template>t</x-a>";
    for seed in 1..=150u64 {
        let mut page = Page::load(html, VIEWPORT);
        page.set_url("https://site.test/");
        let host = Host::new(page, context(&[]));
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut below = |limit: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % limit as u64) as usize
        };
        for _ in 0..400 {
            let (name, operation) = super::host::OPERATIONS[below(super::host::OPERATIONS.len())];
            // These start threads, and have their own tests.
            if matches!(
                name,
                "fetch" | "load" | "fetchNow" | "requestNow" | "socketOpen"
            ) {
                continue;
            }
            let arguments: Vec<Value> = (0..below(5))
                .map(|_| match below(14) {
                    0 => Value::Null,
                    1 => Value::Bool(true),
                    2 => Value::Number([-1.0, f64::NAN, f64::INFINITY, 1e300, 0.5][below(5)]),
                    3 => {
                        let odd = [0.0, 1.0, 3.0, -5.0, 1e9, f64::NAN, f64::INFINITY, 0.5];
                        let count = below(20);
                        let bytes = (0..count).flat_map(|_| odd[below(8)].to_le_bytes());
                        Value::Bytes(bytes.collect())
                    }
                    4 => Value::Texts(vec!["a".into()]),
                    5 | 6 => Value::Text(
                        [
                            "",
                            "p",
                            "<b>x<p>",
                            ":not(",
                            "\u{0}",
                            "https://site.test/z",
                            "color",
                            "div",
                            "a b",
                        ][below(9)]
                        .into(),
                    ),
                    _ => Value::Number(below(60) as f64),
                })
                .collect();
            operation(&host, &super::host::Arguments(arguments));
        }
        host.page.borrow_mut().update();
        host.page.borrow().render();
    }
}

fn open_at(html: &str, url: &str, context: &Context) -> LivePage {
    let mut page = Page::load(html, VIEWPORT);
    page.set_url(url);
    let mut live = LivePage::start(page, context.clone()).unwrap();
    live.settle(Duration::from_secs(8));
    live
}

#[test]
fn native_operations_have_names_of_their_own() {
    let mut names: Vec<&str> = super::host::OPERATIONS
        .iter()
        .map(|(name, _)| *name)
        .collect();
    let count = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), count);
}

#[test]
fn requests_can_hold_the_page_up() {
    let mut live = open("<body>", &[("https://site.test/dir/data", "two\nlines")]);
    assert_eq!(
        eval(
            &mut live,
            "x = new XMLHttpRequest(); x.open('GET', 'data', false); x.send(); x.status + x.responseText.slice(0, 3)"
        ),
        "200two"
    );
    assert_eq!(
        eval(
            &mut live,
            "x.open('GET', 'https://elsewhere.test/', false); try { x.send() } catch (e) { e.name }"
        ),
        "NetworkError"
    );
}

#[test]
fn storage_outlives_pages_and_tells_other_tabs() {
    let first = context(&[]);
    let second = Context {
        tab: std::sync::Arc::default(),
        ..first.clone()
    };
    let url = "https://site.test/one";
    let mut one = open_at(
        "<body><script>log = []; addEventListener('storage', (e) => log.push([e.key, e.oldValue, e.newValue, e.url].join()))</script>",
        url,
        &first,
    );
    eval(
        &mut one,
        "localStorage.setItem('k', 'v'); sessionStorage.s = 1; localStorage.j = '{}'",
    );
    let mut next = open_at("<body>", "https://site.test/two", &first);
    assert_eq!(
        eval(
            &mut next,
            "localStorage.k + sessionStorage.s + localStorage.length + Object.keys(localStorage)"
        ),
        "v12k,j"
    );
    let mut other_tab = open_at("<body>", "https://site.test/three", &second);
    assert_eq!(
        eval(
            &mut other_tab,
            "localStorage.k + sessionStorage.getItem('s')"
        ),
        "vnull"
    );
    let mut elsewhere = open_at("<body>", "https://else.test/", &first);
    assert_eq!(
        eval(
            &mut elsewhere,
            "'' + localStorage.getItem('k') + sessionStorage.getItem('s')"
        ),
        "nullnull"
    );
    eval(
        &mut other_tab,
        "localStorage.k = 'w'; delete localStorage.j; localStorage.clear()",
    );
    eval(&mut elsewhere, "localStorage.k = 'mine'");
    one.settle(Duration::from_secs(2));
    assert_eq!(
        eval(&mut one, "log.join(' ')"),
        "k,v,w,https://site.test/three j,{},,https://site.test/three ,,,https://site.test/three"
    );
    assert_eq!(
        eval(
            &mut one,
            "try { localStorage.x = 'x'.repeat(6e6) } catch (e) { e.name }"
        ),
        "QuotaExceededError"
    );
}

#[test]
fn scripts_have_cookies() {
    let shared = context(&[]);
    let mut live = open_at("<body>", "https://site.test/a/", &shared);
    assert_eq!(
        eval(
            &mut live,
            "document.cookie = 'a=1; Path=/'; document.cookie = 'b=2'; document.cookie = 'h=3; HttpOnly'; document.cookie"
        ),
        "b=2; a=1"
    );
    let mut next = open_at("<body>", "https://site.test/z", &shared);
    assert_eq!(eval(&mut next, "document.cookie"), "a=1");
    assert_eq!(
        eval(
            &mut next,
            "document.cookie = 'a=; Max-Age=0'; document.cookie"
        ),
        ""
    );
}

#[test]
fn scripts_write_into_the_page() {
    let mut live = open(
        "<body><p>1</p><script>document.write('<p>2</p>'); seen = document.querySelectorAll('p')[1].textContent; document.write('<p>'); document.write('3</p><scr' + 'ipt>document.write(\"<p>4</p>\"); inner = 1</scr' + 'ipt><p>5'); document.writeln('</p>')</script><p>6</p>
         <script>document.write('<script src=w.js></scr' + 'ipt>')</script><p>8</p><script defer src=d.js></script>",
        &[
            ("https://site.test/dir/w.js", "document.write('<p>7</p>'); loaded = 1"),
            ("https://site.test/dir/d.js", "document.write('<p>never</p>')"),
        ],
    );
    assert_eq!(
        eval(
            &mut live,
            "[...document.querySelectorAll('p')].map((p) => p.textContent.trim()).join('')"
        ),
        "12345678"
    );
    assert_eq!(eval(&mut live, "seen + inner + loaded"), "211");
    assert!(
        live.console()
            .join(" ")
            .contains("document.write was ignored")
    );
    eval(
        &mut live,
        "document.open(); document.write('<title>New</title><b>fresh'); document.write('</b>'); document.close()",
    );
    assert_eq!(
        eval(
            &mut live,
            "document.body.textContent.trim() + document.title"
        ),
        "NewfreshNew"
    );
}

#[test]
fn custom_elements_live_and_react() {
    let mut live = open(
        "<body><x-early n=1><b>kid</b></x-early><script>
         log = [];
         class Early extends HTMLElement {
           static observedAttributes = ['n'];
           #secret = 7;
           constructor() { super(); log.push('made ' + this.localName); this.made = true; }
           connectedCallback() { log.push('in ' + this.isConnected + this.#secret); }
           disconnectedCallback() { log.push('out'); }
           attributeChangedCallback(name, old, now) { log.push(name + ':' + old + '>' + now); }
         }
         customElements.whenDefined('x-early').then(() => log.push('when'));
         customElements.define('x-early', Early);
         first = document.querySelector('x-early');
         </script>",
        &[],
    );
    assert_eq!(
        eval(&mut live, "log.splice(0).join(' ')"),
        "made x-early n:null>1 in true7 when"
    );
    for (source, expected) in [
        (
            "first instanceof Early && first.matches(':defined') && first.made",
            "true",
        ),
        (
            "first.setAttribute('n', 2); first.removeAttribute('n'); first.setAttribute('m', 1); log.splice(0).join(' ')",
            "n:1>2 n:2>null",
        ),
        (
            "first.remove(); document.body.append(first); document.body.prepend(first); log.splice(0).join(' ')",
            "out in true7 out in true7",
        ),
        (
            "e = new Early(); e.outerHTML + log.splice(0).join(' ')",
            "<x-early></x-early>made x-early",
        ),
        (
            "document.body.innerHTML = '<p><x-early n=9></x-early></p>'; log.splice(0).join(' ')",
            "out made x-early n:null>9 in true7",
        ),
        (
            "c = document.body.firstChild.cloneNode(true); log.splice(0).join(' ') + c.firstChild.made",
            "made x-early n:null>9true",
        ),
        ("document.createElement('x-early') instanceof Early", "true"),
        (
            "document.createElement('x-late').matches(':defined')",
            "false",
        ),
        (
            "customElements.get('x-early') === Early && customElements.getName(Early)",
            "x-early",
        ),
        (
            "try { customElements.define('x-early', class extends HTMLElement {}) } catch (e) { e.name }",
            "NotSupportedError",
        ),
        (
            "try { customElements.define('nodash', class extends HTMLElement {}) } catch (e) { e.name }",
            "SyntaxError",
        ),
        (
            "try { new HTMLElement() } catch (e) { e.name }",
            "TypeError",
        ),
        (
            "customElements.define('x-bad', class extends HTMLElement { constructor() { super(); throw new Error('no') } }); document.createElement('x-bad').localName",
            "x-bad",
        ),
    ] {
        assert_eq!(eval(&mut live, source), expected, "{source}");
    }
}

#[test]
fn shadow_trees_are_styled_and_slotted() {
    let mut live = open(
        "<style>p { width: 300px } x-card { margin-left: 5px } ::part(label) { height: 13px }</style><body style='margin:0'><x-card class=big id=h><span slot=title id=t>Title</span><i id=d>rest</i><u id=u slot=none>lost</u></x-card><p id=p>out</p><script>
         h = document.getElementById('h');
         root = h.attachShadow({mode: 'open'});
         root.innerHTML = `<style>:host { display: block; margin-left: 9px; padding-top: 4px } :host(.big) { width: 200px } p { width: 100px; margin: 0 } ::slotted(span) { letter-spacing: 3px } slot { color: rgb(1, 2, 3) }</style>
           <p id=in>in</p><div part=label></div><slot name=title id=s></slot><slot id=def></slot><slot name=empty id=e><em id=f>fallback</em></slot>`;
         q = (id) => root.getElementById(id);
         w = (e) => e.getBoundingClientRect().width;
         </script>",
        &[],
    );
    for (source, expected) in [
        ("[w(q('in')), w(p), w(h)].join()", "100,300,200"),
        (
            "getComputedStyle(h).marginLeft + getComputedStyle(h).paddingTop",
            "5px4px",
        ),
        ("getComputedStyle(t).color", "rgb(1, 2, 3)"),
        (
            "root.querySelector('[part]').getBoundingClientRect().height",
            "13",
        ),
        (
            "u.getBoundingClientRect().width + f2().getBoundingClientRect().width > 0 ? 'shown' : 'hidden'; function f2() { return q('f') }",
            "shown",
        ),
        ("w(u)", "0"),
        (
            "t.assignedSlot === q('s') && d.assignedSlot === q('def') && u.assignedSlot === null",
            "true",
        ),
        (
            "q('s').assignedNodes().length + q('e').assignedNodes().length + q('e').assignedNodes({flatten: true})[0].id",
            "1f",
        ),
        (
            "document.querySelector('#in') === null && root.querySelector('#in') !== null && h.querySelector('#in') === null",
            "true",
        ),
        (
            "h.shadowRoot === root && root.host === h && root.mode",
            "open",
        ),
        (
            "q('in').getRootNode() === root && q('in').getRootNode({composed: true}) === document && q('in').isConnected",
            "true",
        ),
        (
            "h.innerHTML.includes('in</p>') || h.textContent.includes('in')",
            "false",
        ),
        ("h.className = ''; w(h) > 700", "true"),
        ("u.slot = 'title'; w(u) > 0", "true"),
        (
            "sheet = new CSSStyleSheet(); sheet.replaceSync('p { width: 42px }'); root.adoptedStyleSheets = [sheet]; w(q('in'))",
            "42",
        ),
        (
            "sheet.replaceSync('p { width: 43px }'); w(q('in')) + ',' + w(p)",
            "43,300",
        ),
        ("root.adoptedStyleSheets = []; w(q('in'))", "100"),
        (
            "document.adoptedStyleSheets.push(sheet); w(p) + ',' + w(q('in'))",
            "43,100",
        ),
        (
            "try { h.attachShadow({mode: 'open'}) } catch (e) { e.name }",
            "NotSupportedError",
        ),
        (
            "try { p.attachShadow({mode: 'shut'}) } catch (e) { e.name }",
            "TypeError",
        ),
        (
            "try { root.append(h) } catch (e) { e.name }",
            "HierarchyRequestError",
        ),
        (
            "c = document.createElement('div').attachShadow({mode: 'closed'}); c.host.shadowRoot",
            "null",
        ),
        ("k = h.cloneNode(true); k.shadowRoot", "null"),
    ] {
        assert_eq!(eval(&mut live, source), expected, "{source}");
    }
}

#[test]
fn events_cross_shadow_trees_under_another_name() {
    let mut live = open(
        "<body style='margin:0'><div id=h><b id=light style='display:block;height:20px'>x</b></div><script>
         log = []; root = h.attachShadow({mode: 'open'});
         root.innerHTML = '<button id=in style=\"display:block;height:20px;width:90px\">go</button><section><slot></slot></section>';
         inner = root.getElementById('in');
         const note = (where) => (e) => log.push(where + ':' + (e.target.id || e.target.localName));
         root.addEventListener('click', note('root')); h.addEventListener('click', note('host')); document.addEventListener('click', (e) => { note('doc')(e); path = e.composedPath().length });
         root.querySelector('section').addEventListener('click', note('section'));
         root.addEventListener('own', note('root')); h.addEventListener('own', note('host'));
         changes = 0; root.querySelector('slot').addEventListener('slotchange', () => changes++);
         </script>",
        &[],
    );
    live.click(20.0, 10.0);
    assert_eq!(
        eval(&mut live, "log.splice(0).join(' ') + path"),
        "root:in host:h doc:h7"
    );
    assert_eq!(
        eval(
            &mut live,
            "document.activeElement.id + root.activeElement.id"
        ),
        "hin"
    );
    live.click(20.0, 30.0);
    // What is shown in a slot passes through the shadow tree as itself.
    assert_eq!(
        eval(&mut live, "log.splice(0).join(' ')"),
        "section:light root:light host:light doc:light"
    );
    assert_eq!(
        eval(
            &mut live,
            "inner.dispatchEvent(new Event('own', {bubbles: true})); log.splice(0).join(' ')"
        ),
        "root:in"
    );
    assert_eq!(
        eval(
            &mut live,
            "inner.dispatchEvent(new Event('own', {bubbles: true, composed: true})); log.splice(0).join(' ')"
        ),
        "root:in host:h"
    );
    eval(&mut live, "h.append(document.createElement('i'))");
    live.settle(Duration::from_secs(2));
    assert_eq!(eval(&mut live, "changes"), "2");
}

#[test]
fn markup_can_declare_shadow_roots_and_templates_are_inert() {
    let mut live = open(
        "<body><x-y id=x><template shadowrootmode=open><style>i { display: block; width: 21px }</style><i>a</i><slot></slot></template>lit</x-y>
         <template id=t><style>body { width: 1px }</style><script>ran = 1</script><p>in</p></template>",
        &[],
    );
    for (source, expected) in [
        (
            "x.shadowRoot.querySelector('i').getBoundingClientRect().width",
            "21",
        ),
        ("x.textContent", "lit"),
        (
            "typeof ran + document.body.getBoundingClientRect().width",
            "undefined784",
        ),
        (
            "t.childNodes.length + t.content.querySelectorAll('p').length + document.querySelectorAll('#t p').length",
            "1",
        ),
        (
            "t.innerHTML.includes('<p>in</p>') && t.cloneNode(true).content.querySelector('p').textContent",
            "in",
        ),
        ("document.body.append(t.content.cloneNode(true)); ran", "1"),
        (
            "d = document.createElement('div'); d.innerHTML = '<template shadowrootmode=open>x</template>'; '' + d.shadowRoot + d.children.length",
            "null1",
        ),
        (
            "m = document.createElement('template'); m.innerHTML = '<tr><td>1</td></tr>'; m.content.querySelector('td').textContent",
            "1",
        ),
    ] {
        assert_eq!(eval(&mut live, source), expected, "{source}");
    }
}

#[test]
fn scripts_draw_on_canvases() {
    let mut live = open(
        "<body style='margin:0'><canvas id=c width=20 height=10 style='display:block;width:40px'></canvas><script>
         x = c.getContext('2d');
         px = (a, b) => [...x.getImageData(a, b, 1, 1).data].join();
         </script>",
        &[],
    );
    for (source, expected) in [
        (
            "[c.getBoundingClientRect().width, c.getBoundingClientRect().height, x === c.getContext('2d'), c.getContext('webgl')].join()",
            "40,20,true,",
        ),
        (
            "x.fillStyle = 'red'; x.fillRect(0, 0, 10, 10); px(5, 5) + ' ' + px(15, 5)",
            "255,0,0,255 0,0,0,0",
        ),
        ("x.fillStyle = 'nonsense'; x.fillStyle", "#ff0000"),
        (
            "x.fillStyle = 'rgb(0 128 0 / 50%)'; x.fillStyle",
            "rgba(0, 128, 0, 0.5)",
        ),
        ("x.fillRect(0, 0, 4, 4); px(1, 1)", "127,64,0,255"),
        ("x.clearRect(0, 0, 4, 4); px(1, 1)", "0,0,0,0"),
        (
            "x.save(); x.translate(10, 0); x.scale(2, 2); x.fillStyle = '#00f'; x.fillRect(0, 0, 2, 2); x.restore(); px(13, 3) + ' ' + px(15, 3) + x.fillStyle",
            "0,0,255,255 0,0,0,0rgba(0, 128, 0, 0.5)",
        ),
        (
            "x.beginPath(); x.arc(15, 5, 3, 0, 7); x.fillStyle = 'lime'; x.fill(); px(15, 5) + ' ' + px(19, 9) + x.isPointInPath(15, 7) + x.isPointInPath(19, 9)",
            "0,255,0,255 0,0,0,0truefalse",
        ),
        (
            "x.beginPath(); x.moveTo(0, 8); x.lineTo(20, 8); x.strokeStyle = '#fff'; x.lineWidth = 2; x.setLineDash([5]); x.stroke(); px(2, 8) + ' ' + px(12, 7) + ' ' + x.getLineDash()",
            "255,255,255,255 255,255,255,255 5,5",
        ),
        (
            "x.setLineDash([]); x.save(); x.beginPath(); x.rect(0, 0, 2, 2); x.clip(); x.fillStyle = 'aqua'; x.fillRect(0, 0, 20, 10); x.restore(); px(1, 1) + ' ' + px(3, 1)",
            "0,255,255,255 0,0,0,0",
        ),
        (
            "g = x.createLinearGradient(0, 0, 20, 0); g.addColorStop(0, 'black'); g.addColorStop(1, 'white'); x.fillStyle = g; x.fillRect(0, 0, 20, 10); px(0, 0).split(',')[0] < 20 && px(19, 0).split(',')[0] > 230",
            "true",
        ),
        (
            "d = x.createImageData(2, 1); d.data.set([1, 2, 3, 255, 9, 9, 9, 0]); x.putImageData(d, 4, 4); px(4, 4) + ' ' + px(5, 4)",
            "1,2,3,255 0,0,0,0",
        ),
        ("c.width = 20; px(4, 4) + x.lineWidth", "0,0,0,01"),
        (
            "x.font = 'bold 8px sans-serif'; x.textBaseline = 'top'; x.fillStyle = '#000'; x.fillText('M', 2, 1); w = x.measureText('M').width; w > 4 && w < 10 && x.getImageData(0, 0, 20, 10).data.some((v, i) => i % 4 === 3 && v > 100)",
            "true",
        ),
        (
            "x.font = 'rubbish'; x.font + x.measureText('MM').width / w",
            "bold 8px sans-serif2",
        ),
        (
            "o = new OffscreenCanvas(2, 2); y = o.getContext('2d'); y.fillStyle = 'red'; y.fillRect(0, 0, 2, 2); x.reset(); x.drawImage(o, 5, 5, 4, 4); px(6, 6) + ' ' + px(4, 6)",
            "255,0,0,255 0,0,0,0",
        ),
        (
            "x.fillStyle = x.createPattern(o, 'repeat'); x.fillRect(0, 0, 3, 3); px(2, 2)",
            "255,0,0,255",
        ),
        (
            "p = new Path2D('M0 0 H4 V4 H0 Z'); x.fillStyle = 'blue'; x.fill(p); px(3, 3) + x.isPointInPath(p, 5, 5)",
            "0,0,255,255false",
        ),
        (
            "x.globalCompositeOperation = 'destination-out'; x.fillRect(0, 0, 2, 2); x.globalCompositeOperation = 'bogus'; px(1, 1) + x.globalCompositeOperation",
            "0,0,0,0destination-out",
        ),
        (
            "x.reset(); x.shadowColor = 'red'; x.shadowOffsetX = 6; x.fillRect(0, 0, 3, 3); px(7, 1) + ' ' + px(1, 1)",
            "255,0,0,255 0,0,0,255",
        ),
        (
            "url = c.toDataURL(); url.startsWith('data:image/png;base64,iVBOR')",
            "true",
        ),
        (
            "try { x.arc(0, 0, -1, 0, 1) } catch (e) { e.name }",
            "IndexSizeError",
        ),
        (
            "big = document.createElement('canvas'); big.width = big.height = 60000; big.getContext('2d').fillRect(0, 0, 9, 9); 'fine'",
            "fine",
        ),
        (
            "m = new DOMMatrix([2, 0, 0, 2, 5, 5]); '' + m.inverse().multiply(m).isIdentity + m.transformPoint({x: 1, y: 1}).x",
            "true7",
        ),
    ] {
        assert_eq!(eval(&mut live, source), expected, "{source}");
    }
    // What is drawn is what is seen, stretched to the size it has on the page.
    eval(
        &mut live,
        "x.reset(); x.fillStyle = 'red'; x.fillRect(0, 0, 10, 10)",
    );
    let shown = live.page().render();
    assert_eq!(shown.pixel(5, 5), Some([255, 0, 0, 255]));
    assert_eq!(shown.pixel(30, 5), Some([255, 255, 255, 255]));
    // A picture made from a canvas can be loaded and drawn again.
    eval(
        &mut live,
        "i = new Image(); i.onload = () => { x.reset(); x.drawImage(i, 0, 0); back = px(2, 2) }; i.src = c.toDataURL(); c.toBlob((b) => { blob = b.size; fetch(URL.createObjectURL(b)).then((r) => r.blob()).then((b) => { again = b.size + b.type }) })",
    );
    live.settle(Duration::from_secs(2));
    assert_eq!(eval(&mut live, "back"), "255,0,0,255");
    assert_eq!(eval(&mut live, "again === blob + 'image/png'"), "true");
}

#[test]
fn pixels_from_other_origins_cannot_be_read() {
    let mut picture = crate::image::Image::new(2, 2, [1, 2, 3, 255]);
    picture.fill(0, 0, 1, 1, [9, 9, 9, 255]);
    let png = picture.encode().unwrap();
    let transport: Transport = Arc::new(move |request| {
        let mut headers = Vec::new();
        if request.url.contains("allowed") {
            headers.push(("access-control-allow-origin".to_owned(), "*".to_owned()));
        }
        if request.url.contains("redirect") {
            headers.push((
                "location".to_owned(),
                "https://other.test/secret.png".to_owned(),
            ));
        }
        Ok(Reply {
            status: if request.url.contains("redirect") {
                302
            } else {
                200
            },
            url: request.url.clone(),
            headers,
            body: png.clone(),
        })
    });
    let shared = Context {
        transport,
        ..Context::new()
    };
    let mut live = open_at(
        "<body><script>out = {};
         const load = (name, src, cross) => { const i = new Image(); if (cross) i.crossOrigin = 'anonymous'; i.onerror = () => { out[name] = 'refused' };
           i.onload = () => { const c = document.createElement('canvas'), x = c.getContext('2d'); x.drawImage(i, 0, 0);
             try { out[name] = x.getImageData(1, 1, 1, 1).data.join() } catch (e) { out[name] = e.name } try { c.toDataURL() } catch (e) { out[name] += '!' } }; i.src = src; };
         load('own', '/own.png'); load('other', 'https://other.test/x.png'); load('redirect', '/redirect.png'); load('allowed', 'https://other.test/allowed.png', true); load('denied', 'https://other.test/x.png', true);
         </script>",
        "https://site.test/",
        &shared,
    );
    for (name, expected) in [
        ("own", "1,2,3,255"),
        ("other", "SecurityError!"),
        ("redirect", "SecurityError!"),
        ("allowed", "1,2,3,255"),
        ("denied", "refused"),
    ] {
        assert_eq!(eval(&mut live, &format!("out.{name}")), expected, "{name}");
    }
}

#[test]
fn sockets_exchange_messages() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut head = Vec::new();
        let mut byte = [0];
        while !head.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        let head = String::from_utf8(head).unwrap();
        let key = head
            .lines()
            .find_map(|l| l.strip_prefix("Sec-WebSocket-Key: "))
            .unwrap();
        let accept = super::socket::accept(key);
        write!(stream, "HTTP/1.1 101 OK\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Protocol: chat\r\nSet-Cookie: ws=1\r\nSec-WebSocket-Accept: {accept}\r\n\r\n").unwrap();
        // Echo two frames, then answer the close.
        for _ in 0..3 {
            let mut start = [0; 2];
            stream.read_exact(&mut start).unwrap();
            let mut body = vec![0; 4 + usize::from(start[1] & 0x7F)];
            stream.read_exact(&mut body).unwrap();
            let (mask, data) = body.split_at(4);
            let data: Vec<u8> = data
                .iter()
                .zip(mask.iter().cycle())
                .map(|(b, m)| b ^ m)
                .collect();
            stream.write_all(&[start[0], data.len() as u8]).unwrap();
            stream.write_all(&data).unwrap();
        }
        head
    });
    let shared = context(&[]);
    let mut live = open_at(
        &format!("<body><script>log = []; w = new WebSocket('ws://127.0.0.1:{port}/x', ['chat']); w.binaryType = 'arraybuffer';
         w.onopen = () => {{ log.push('open ' + w.protocol); w.send('h\u{e9}'); w.send(new Uint8Array([1, 2])); }};
         w.onmessage = (e) => {{ log.push(typeof e.data === 'string' ? e.data : new Uint8Array(e.data).join('+')); if (log.length === 3) w.close(3001, 'bye'); }};
         w.onclose = (e) => log.push(['closed', e.code, e.reason, e.wasClean].join());</script>"),
        &format!("http://127.0.0.1:{port}/"),
        &shared,
    );
    for _ in 0..50 {
        live.settle(Duration::from_millis(50));
        if eval(&mut live, "w.readyState") == "3" {
            break;
        }
    }
    assert_eq!(
        eval(&mut live, "log.join(' ')"),
        "open chat h\u{e9} 1+2 closed,3001,bye,true"
    );
    assert_eq!(eval(&mut live, "document.cookie"), "ws=1");
    let head = server.join().unwrap();
    assert!(
        head.contains(&format!("Origin: http://127.0.0.1:{port}")),
        "{head}"
    );
}

#[test]
fn sockets_follow_the_rules() {
    let mut live = open(
        "<body><script>log = []; const note = (w) => { w.onclose = (e) => log.push(e.code) }; note(new WebSocket('ws://127.0.0.1:9/')); note(new WebSocket('ws://other.test/'));</script>",
        &[],
    );
    live.settle(Duration::from_secs(2));
    // Neither private addresses nor unencrypted ones are open to an encrypted public page.
    assert_eq!(eval(&mut live, "log.join()"), "1006,1006");
    assert_eq!(
        eval(
            &mut live,
            "try { new WebSocket('ftp://x') } catch (e) { e.name }"
        ),
        "SyntaxError"
    );
    assert_eq!(
        eval(
            &mut live,
            "try { new WebSocket('wss://x', ['a', 'a']) } catch (e) { e.name }"
        ),
        "SyntaxError"
    );
}

/// The path of a bundled app to run, for checking against real frameworks.
#[test]
#[ignore = "needs WAVELENGTH_BUNDLE"]
fn a_bundled_app_runs() {
    let path = std::env::var("WAVELENGTH_BUNDLE").unwrap();
    let bundle = std::fs::read_to_string(path).unwrap();
    let started = std::time::Instant::now();
    let mut live = open(
        "<body><div id=root></div><script src=/app.js></script>",
        &[("https://site.test/app.js", &bundle)],
    );
    println!("started {:?}", started.elapsed());
    for line in std::env::var("WAVELENGTH_STEPS")
        .unwrap_or_default()
        .split(";;")
    {
        let started = std::time::Instant::now();
        let result = eval(&mut live, line);
        let ran = started.elapsed();
        live.page();
        println!(
            "{line} => {result} in {ran:?} + {:?} to draw",
            started.elapsed() - ran
        );
    }
    println!("{}", live.console().join("\n"));
}

/// A context that draws one triangle over the left half of its canvas.
const TRIANGLE: &str = "
    c = document.createElement('canvas'); c.width = 16; c.height = 8; document.body.append(c);
    gl = c.getContext(kind, { antialias: false, preserveDrawingBuffer: true });
    shader = (type, source) => { const s = gl.createShader(type); gl.shaderSource(s, source); gl.compileShader(s); if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s)); return s; };
    program = (v, f) => { const p = gl.createProgram(); gl.attachShader(p, shader(gl.VERTEX_SHADER, v)); gl.attachShader(p, shader(gl.FRAGMENT_SHADER, f)); gl.linkProgram(p); if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(p)); gl.useProgram(p); return p; };
    quad = (p, name, data) => { gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer()); gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(data), gl.STATIC_DRAW); const l = gl.getAttribLocation(p, name); gl.enableVertexAttribArray(l); gl.vertexAttribPointer(l, 2, gl.FLOAT, false, 0, 0); };
    at = (x, y) => { const b = new Uint8Array(4); gl.readPixels(x, y, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, b); return [...b].join(); };";

#[test]
fn webgl_draws_with_shaders_textures_and_blending() {
    let mut live = open("<body>", &[]);
    let setup = format!("kind = 'webgl'; {TRIANGLE}
        p = program('attribute vec2 a; varying vec2 v; uniform mat2 m[2]; void main() {{ v = a * 0.5 + 0.5; gl_Position = vec4(m[1] * a, 0, 1); }}',
            `precision mediump float; varying vec2 v; uniform sampler2D t; uniform float k; struct S {{ vec3 c; float a; }};
             void tint(inout S s, const float by) {{ for (int i = 0; i < 2; i++) {{ if (i == 1) continue; s.c.zx *= by; }} }}
             void main() {{ S s = S(texture2D(t, v).rgb, 1.0); tint(s, k); if (v.x > 0.5) discard; gl_FragColor = vec4(s.c, s.a); }}`);
        quad(p, 'a', [-1, -1, 1, -1, -1, 1, 1, 1]);
        gl.uniformMatrix2fv(gl.getUniformLocation(p, 'm'), false, [0, 0, 0, 0, 1, 0, 0, 1]);
        gl.uniform1f(gl.getUniformLocation(p, 'k'), 0.5);
        gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGB, 1, 2, 0, gl.RGB, gl.UNSIGNED_BYTE, new Uint8Array([200, 100, 50, 0, 100, 40, 20, 0]));
        for (const n of [gl.TEXTURE_MIN_FILTER, gl.TEXTURE_MAG_FILTER]) gl.texParameteri(gl.TEXTURE_2D, n, gl.NEAREST);
        for (const n of [gl.TEXTURE_WRAP_S, gl.TEXTURE_WRAP_T]) gl.texParameteri(gl.TEXTURE_2D, n, gl.CLAMP_TO_EDGE);
        gl.clearColor(0, 0, 1, 1); gl.clear(gl.COLOR_BUFFER_BIT); gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
        [at(1, 1), at(1, 6), at(12, 1), gl.getError()].join(' ')");
    assert_eq!(
        eval(&mut live, &setup),
        "100,100,25,255 50,40,10,255 0,0,255,255 0"
    );
    assert_eq!(
        eval(
            &mut live,
            "gl.enable(gl.BLEND); gl.blendFunc(gl.ONE, gl.ONE); gl.enable(gl.SCISSOR_TEST); gl.scissor(0, 0, 2, 2); gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4); [at(1, 1), at(3, 1)].join(' ')"
        ),
        "200,200,50,255 100,100,25,255"
    );
    // What is drawn reaches the page, the right way up, and scripts that ask for it.
    live.settle(Duration::from_millis(300));
    let node = live.page().select("canvas").unwrap()[0];
    let shown = live.page().image(node).unwrap();
    assert_eq!(shown.pixel(1, 1), Some([50, 40, 10, 255]));
    assert_eq!(shown.pixel(0, 7), Some([200, 200, 50, 255]));
    assert_eq!(
        eval(
            &mut live,
            "d = document.createElement('canvas').getContext('2d'); d.drawImage(c, 0, 0); [...d.getImageData(3, 6, 1, 1).data].join()"
        ),
        "100,100,25,255"
    );
}

#[test]
fn webgl2_has_integers_arrays_and_feedback() {
    let mut live = open("<body>", &[]);
    let setup = format!("kind = 'webgl2'; {TRIANGLE}
        p = program(`#version 300 es
            in vec2 a; flat out ivec2 n; layout(std140) uniform B {{ vec4 shift; mat2 unused; float scale[2]; }};
            void main() {{ n = ivec2(gl_VertexID, gl_InstanceID + 7); gl_Position = vec4(a * scale[1] + shift.xy, 0, 1); }}`,
            `#version 300 es
            precision highp float; precision highp usampler2D; flat in ivec2 n; uniform usampler2D t; layout(location = 0) out vec4 o; layout(location = 1) out vec4 q;
            void main() {{ uvec4 u = texelFetch(t, ivec2(1, 0), 0); float w[3] = float[3](1.0, 2.0, 3.0); int i = 0; switch (n.y) {{ case 7: i = 2; break; default: i = 1; }}
              mat2 m = mat2(1.0); m[i - 1][0] = w[i]; o = vec4(float(u.r >> 1u), float(n.y * 10), m[1].x * 10.0, 255) / 255.0; q = vec4(dFdx(gl_FragCoord.x), 0, 1, 1); }}`);
        quad(p, 'a', [-1, -1, 1, -1, -1, 1, 1, 1]);
        ubo = gl.createBuffer(); gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, ubo); block = gl.getUniformBlockIndex(p, 'B');
        data = new Float32Array(gl.getActiveUniformBlockParameter(p, block, gl.UNIFORM_BLOCK_DATA_SIZE) / 4); data[16] = 1; gl.bufferData(gl.UNIFORM_BUFFER, data, gl.STATIC_DRAW);
        gl.bindTexture(gl.TEXTURE_2D, gl.createTexture()); gl.texStorage2D(gl.TEXTURE_2D, 1, gl.R8UI, 2, 1); gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1); gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, 2, 1, gl.RED_INTEGER, gl.UNSIGNED_BYTE, new Uint8Array([1, 200]));
        for (const n of [gl.TEXTURE_MIN_FILTER, gl.TEXTURE_MAG_FILTER]) gl.texParameteri(gl.TEXTURE_2D, n, gl.NEAREST);
        targets = [0, 1].map((i) => {{ const t = gl.createTexture(); gl.activeTexture(gl.TEXTURE1); gl.bindTexture(gl.TEXTURE_2D, t); gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, 4, 4); return t; }});
        gl.bindFramebuffer(gl.FRAMEBUFFER, gl.createFramebuffer()); targets.forEach((t, i) => gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0 + i, gl.TEXTURE_2D, t, 0)); gl.drawBuffers([gl.COLOR_ATTACHMENT0, gl.COLOR_ATTACHMENT1]);
        gl.viewport(0, 0, 4, 4); gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, 1); first = at(2, 2); gl.readBuffer(gl.COLOR_ATTACHMENT1); [first, at(2, 2), gl.getError()].join(' ')");
    assert_eq!(eval(&mut live, &setup), "100,70,30,255 255,0,255,255 0");
    let feedback = "
        v = gl.createProgram(); gl.attachShader(v, shader(gl.VERTEX_SHADER, `#version 300 es\nin vec2 a; out vec2 r; void main() { r = a.yx * 3.0; }`)); gl.attachShader(v, shader(gl.FRAGMENT_SHADER, `#version 300 es\nvoid main() {}`));
        gl.transformFeedbackVaryings(v, ['r'], gl.SEPARATE_ATTRIBS); gl.linkProgram(v); gl.useProgram(v); quad(v, 'a', [1, 2, 3, 4]); out = gl.createBuffer(); gl.bindBufferBase(gl.TRANSFORM_FEEDBACK_BUFFER, 0, out); gl.bufferData(gl.TRANSFORM_FEEDBACK_BUFFER, 16, gl.STREAM_READ);
        gl.enable(gl.RASTERIZER_DISCARD); gl.beginTransformFeedback(gl.POINTS); gl.drawArrays(gl.POINTS, 0, 2); gl.endTransformFeedback(); got = new Float32Array(4); gl.getBufferSubData(gl.TRANSFORM_FEEDBACK_BUFFER, 0, got); [...got].join() + gl.getError()";
    assert_eq!(eval(&mut live, feedback), "6,3,12,90");
}

#[test]
fn broken_shaders_say_what_is_wrong() {
    let mut live = open("<body>", &[]);
    eval(&mut live, &format!("kind = 'webgl'; {TRIANGLE} 1"));
    for (source, expected) in [
        (
            "void main() { gl_FragColor = vec4(1.0) }",
            "ERROR: 0:1: '}' : syntax error",
        ),
        (
            "void main() {\n x = 1.0; }",
            "ERROR: 0:2: 'x' : undeclared identifier",
        ),
        (
            "void main() { float f = 1; }",
            "cannot convert from 'int' to 'float'",
        ),
        ("void f() { f(); } void main() { f(); }", "recursion"),
        ("#error stop\nvoid main() {}", "#error stop"),
        (
            "uniform vec3 a[2]; void main() { gl_FragColor.rgb = a[2]; }",
            "out of range",
        ),
        ("#define F(x) F(x)\nvoid main() { F(1); }", "no matching"),
        ("", "'main' : function is missing"),
    ] {
        let got = eval(
            &mut live,
            &format!(
                "s = gl.createShader(gl.FRAGMENT_SHADER); gl.shaderSource(s, {source:?}); gl.compileShader(s); gl.getShaderParameter(s, gl.COMPILE_STATUS) + ' ' + gl.getShaderInfoLog(s)"
            ),
        );
        assert!(
            got.starts_with("false") && got.contains(expected),
            "{source}: {got}"
        );
    }
    // A shader cannot say anything but what it means: names and numbers never become code.
    assert_eq!(
        eval(
            &mut live,
            "p = program('void main() { gl_Position = vec4(0); }', 'precision mediump float; float constructor, __proto__, eval; void main() { constructor = 2.0; eval = 1.0; __proto__ = constructor * eval; gl_FragColor = vec4(__proto__); }'); gl.getError()"
        ),
        "0"
    );
}
