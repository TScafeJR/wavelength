//! Whole pages, with requests answered from memory.

#![allow(clippy::unwrap_used, reason = "a test that cannot go on should fail")]

use std::collections::HashMap;
use std::rc::Rc;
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
            }
            .into());
        };
        let kind = match body.starts_with("<html") {
            true => "text/html",
            false => "text/plain",
        };
        Ok(Reply {
            status: 200,
            url: request.url.clone(),
            headers: vec![("content-type".to_owned(), kind.to_owned())],
            body: body.clone().into_bytes(),
        }
        .into())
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
fn inner_text_is_what_the_page_shows() {
    let mut live = open(
        "<body><div id=t>  Hello   <b>bold</b>  world <style>p{}</style><script>var x=1</script><span hidden>secret</span><span style='display:none'>gone</span><p>Para  one</p><p>Para two</p>line<br>next<div style='text-transform:uppercase'>up</div><table><tr><td>a</td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table><pre>  keep   this</pre></div><div id=n style='display:none'>  as   it is </div><div id=s></div>",
        &[],
    );
    for (source, expected) in [
        (
            "JSON.stringify(t.innerText)",
            r#""Hello bold world\n\nPara one\n\nPara two\n\nline\nnext\nUP\na\tb\nc\td\n  keep   this""#,
        ),
        // What is not shown gives its text as it is.
        ("JSON.stringify(n.innerText)", r#""  as   it is ""#),
        ("s.innerText = 'one\\ntwo'; s.innerHTML", "one<br>two"),
        ("t.outerText === t.innerText", "true"),
    ] {
        assert_eq!(eval(&mut live, source), expected, "{source}");
    }
}

#[test]
fn the_navigator_lists_the_pdf_viewer() {
    check(&[
        (
            "[navigator.plugins.length, navigator.mimeTypes.length, navigator.pdfViewerEnabled, navigator.plugins[0].name, navigator.plugins.namedItem('Chrome PDF Viewer').filename, navigator.mimeTypes['application/pdf'].enabledPlugin === navigator.plugins[0], navigator.plugins[0][0].type, navigator.plugins instanceof PluginArray, [...navigator.plugins].length].join('|')",
            "5|2|true|PDF Viewer|internal-pdf-viewer|true|application/pdf|true|5",
        ),
        ("navigator.vendor", "Google Inc."),
        (
            "[typeof chrome, window.chrome === chrome, chrome.app.isInstalled, chrome.app.runningState(), chrome.app.InstallState.NOT_INSTALLED, typeof chrome.loadTimes().requestTime, typeof chrome.csi().pageT, 'runtime' in chrome].join('|')",
            "object|true|false|cannot_run|not_installed|number|number|false",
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
        }
        .into())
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

#[cfg(unix)]
#[test]
fn speech_is_asked_for_and_heard() {
    use std::os::unix::fs::PermissionsExt;
    let program = std::env::temp_dir().join(format!("wavelength-listen-{}", std::process::id()));
    let script = "#!/bin/sh\nprintf 'start\\nsound\\nresult\\tinterim\\t0\\thel\\n'\n\
        printf 'result\\tfinal\\t0.9\\thello %s %s\\n' \"$1\" \"$2\"\nread line\necho end\n";
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let context = Context {
        listener: Some(program.clone()),
        ..context(&[])
    };
    let html = "<button id=b style='width:100px;height:40px'>talk</button><script>
        log = []; const r = new webkitSpeechRecognition(); r.lang = 'en-GB'; r.interimResults = true;
        r.onresult = (e) => log.push(e.results[e.resultIndex][0].transcript + e.results[0].isFinal);
        r.onerror = (e) => log.push(e.error); for (const n of ['start', 'end']) r.addEventListener(n, () => log.push(n));
        b.onclick = () => r.start();</script>";
    let mut live = open_at(html, "https://talk.test/", &context);
    let run = |live: &mut LivePage, until: &str| {
        for _ in 0..1000 {
            live.turn();
            if eval(live, "log.join(' ')").contains(until) {
                break;
            }
            std::thread::sleep(Duration::from_millis(3));
        }
        eval(live, "log.splice(0).join(' ')")
    };
    // Not without a click.
    eval(&mut live, "r.start()");
    assert_eq!(run(&mut live, "end"), "not-allowed end");
    live.click(20.0, 20.0);
    let site = Some("https://talk.test".to_owned());
    assert_eq!(live.listening(), (site.clone(), None));
    live.let_listen(false);
    assert_eq!(run(&mut live, "end"), "not-allowed end");
    // What was decided holds for the session.
    live.click(20.0, 20.0);
    assert_eq!(live.listening(), (None, None));
    assert_eq!(run(&mut live, "end"), "not-allowed end");
    context.profile.let_listen("https://talk.test", true);
    live.click(20.0, 20.0);
    assert_eq!(live.listening(), (None, site));
    let heard = run(&mut live, "interim true");
    assert_eq!(heard, "start helfalse hello en-GB interimtrue");
    live.stop_listening();
    assert_eq!(run(&mut live, "end"), "end");
    assert_eq!(live.listening(), (None, None));
    live.click(20.0, 20.0);
    live.hush();
    assert!(run(&mut live, "end").ends_with("aborted end"));
    // Not over a connection anyone can change.
    let mut plain = open_at(html, "http://talk.test/", &context);
    plain.click(20.0, 20.0);
    assert_eq!(run(&mut plain, "end"), "not-allowed end");
    std::fs::remove_file(program).unwrap();
    // And where nothing can listen, pages can tell.
    let mut deaf = open("<p>", &[]);
    assert_eq!(
        eval(&mut deaf, "typeof webkitSpeechRecognition"),
        "undefined"
    );
}

#[test]
fn fonts_load_from_rules_and_scripts() {
    let font = std::fs::read("assets/fonts/ibm-plex-sans-latin.woff2")
        .or_else(|_| std::fs::read("corpus/fossik/fonts/syne-8vIH7w4qzmVxm2BL9G78HEY.woff2"));
    let Ok(font) = font else {
        return;
    };
    let transport: Transport = Arc::new(move |request| {
        let css =
            "@font-face{font-family:Deep;src:url(no.woff2),url(real.woff2)} p{font-family:Deep}";
        let body = match request.url.rsplit('/').next() {
            Some("real.woff2") => font.clone(),
            Some("in.css") => css.as_bytes().to_vec(),
            _ => Vec::new(),
        };
        Ok(Reply {
            status: if body.is_empty() { 404 } else { 200 },
            url: request.url.clone(),
            body,
            ..Reply::default()
        }
        .into())
    });
    let context = Context {
        transport,
        ..Context::new()
    };
    let html = "<style>@import 'css/in.css'; @font-face{font-family:Idle;src:url(idle.woff2)}</style>
        <p><span id=p>Wide text here</span></p><span id=s style='font-family:Made'>Wide text here</span>";
    let mut live = open_at(html, "https://font.test/", &context);
    live.settle(Duration::from_secs(8));
    let widths = "[p, s].map((e) => Math.round(e.getBoundingClientRect().width)).join()";
    let before = eval(&mut live, widths);
    let load = "done = ''; const f = new FontFace('Made', 'url(css/real.woff2)'); document.fonts.add(f);
        f.load().then(() => document.fonts.ready).then(() => done = f.status + document.fonts.check('16px Deep')); 1";
    eval(&mut live, load);
    live.settle(Duration::from_secs(8));
    assert_eq!(eval(&mut live, "done"), "loadedtrue");
    let after = eval(&mut live, widths);
    let (deep, made) = after.split_once(',').unwrap();
    assert_eq!(deep, made);
    let (kept, old) = before.split_once(',').unwrap();
    assert!(kept == deep && old != made, "{before} {after}");
    let states = "[...document.fonts].map((f) => f.family + f.status).join()";
    assert_eq!(
        eval(&mut live, states),
        "deeploaded,idleunloaded,Madeloaded"
    );
}

#[test]
fn stylesheets_have_rules_that_can_be_changed() {
    let mut live = open(
        "<style id=s>p { width: 10px } @media (min-width: 1px) { p { height: 5px } }</style><style id=e></style><p id=p>",
        &[],
    );
    let size = "p.getBoundingClientRect().width + 'x' + p.getBoundingClientRect().height";
    let mut check =
        |source: &str, expected: &str| assert_eq!(eval(&mut live, source), expected, "{source}");
    check(
        "document.styleSheets.length + s.sheet.cssRules[0].selectorText",
        "2p",
    );
    check(
        "e.sheet.insertRule('p { width: 20px }'), e.sheet.insertRule('p{width:30px}', 1)",
        "1",
    );
    check(size, "30x5");
    check("e.sheet.deleteRule(1)", "undefined");
    check(size, "20x5");
    check(
        "s.sheet.cssRules[1].cssRules[0].style.height = '7px'; e.sheet.cssRules[0].selectorText = 'q'",
        "q",
    );
    check(size, "10x7");
    check(
        "s.sheet.cssRules[1].insertRule('p { height: 9px }', 1)",
        "1",
    );
    check(size, "10x9");
    check("s.sheet.disabled = true, e.sheet.ownerNode === e", "true");
    check("getComputedStyle(p).width === '10px'", "false");
    check(
        "s.textContent = 'p { width: 40px }', s.sheet.cssRules.length",
        "1",
    );
    check("p.getBoundingClientRect().width", "40");
    check(
        "try { e.sheet.insertRule('nonsense') } catch (x) { x.name }",
        "SyntaxError",
    );
    check(
        "document.querySelector('p').closest('body').append(s), s.sheet.cssRules[0].cssText",
        "p { width: 40px }",
    );
}

#[test]
fn ports_go_on_working_in_the_page_they_are_handed_to() {
    // The frame hands the page a port; over it the page hands back another, and both carry.
    let inside = "<html><script>const c = new MessageChannel(); c.port1.onmessage = (e) => { e.ports[0].postMessage('over the second: ' + e.data.n); c.port1.postMessage({ back: e.data.n + 1 }); };
        parent.postMessage('take', '*', [c.port2]);</script>";
    let files = [("https://site.test/in", inside)];
    let html = "<body><select id=s><option>a<option selected>b</select><form id=m><input name=q><button>go</button></form><script>log = []; local = new MessageChannel(); local.port2.postMessage('early'); local.port1.onmessage = (e) => log.push(e.data);
        onmessage = (e) => { log.push(e.data + e.ports.length); const port = e.ports[0], more = new MessageChannel();
          port.onmessage = (e) => log.push(JSON.stringify(e.data)); more.port1.onmessage = (e) => log.push(e.data);
          port.postMessage({ n: 1 }, [more.port2]); };</script><iframe src='/in'></iframe>";
    let mut live = open(html, &files);
    live.settle(Duration::from_secs(8));
    let mut said: Vec<String> = eval(&mut live, "log.join('|')")
        .split('|')
        .map(str::to_owned)
        .collect();
    said.sort();
    assert_eq!(
        said,
        ["early", "over the second: 1", "take1", "{\"back\":2}"]
    );
    assert_eq!(
        eval(
            &mut live,
            "[s[1].innerText, s[5], m[0].name, m[1].localName].join()"
        ),
        "b,,q,button"
    );
}

#[test]
fn the_roots_overflow_is_the_viewports_and_clips_nothing() {
    // A root with no height of its own, as pages that pin their body have it.
    let mut live = open(
        "<!doctype html><html style='position:absolute;overflow-y:auto'><body style='margin:0;position:fixed'><div id=d style='position:absolute;width:100px;height:100px;background:#f00'></div>",
        &[],
    );
    assert_eq!(
        eval(
            &mut live,
            "[document.elementFromPoint(50, 50).id, getComputedStyle(document.documentElement).overflowY].join()"
        ),
        "d,auto"
    );
    let pixel = live.page().render_scaled(0.0, 1);
    let at = (50 * 800 + 50) * 4;
    assert_eq!(&pixel.data()[at..at + 4], &[255, 0, 0, 255]);
}

#[test]
fn the_console_reads_new_lines_and_names_the_picked_element() {
    let mut live = open(
        "<body style='margin:0'><p id=p class='a b' title='T' style='margin:0;width:120px;height:30px'>Hello</p><script>console.log('one'); console.warn('two')</script>",
        &[],
    );
    let (lines, all) = live.console_since(0);
    assert_eq!(
        (lines.as_slice(), all),
        (&["one".to_owned(), "warning: two".to_owned()][..], 2)
    );
    eval(&mut live, "console.log('three')");
    assert_eq!(live.console_since(all), (vec!["three".to_owned()], 3));
    assert_eq!(live.console_since(3).0, Vec::<String>::new());
    assert_eq!(eval(&mut live, "typeof $0"), "undefined");
    let node = live.page().select("p").unwrap()[0];
    live.inspect(Some(node));
    assert_eq!(eval(&mut live, "$0.id + $0.textContent"), "pHello");
    live.inspect(None);
    assert_eq!(eval(&mut live, "typeof $0"), "undefined");
}

#[test]
fn frames_show_pages_and_exchange_messages() {
    let inside = "<html><body style='margin:0;background:#0f0'><button id=b style='position:absolute;left:0;top:0;width:60px;height:30px'>b</button>
        <input id=i style='position:absolute;left:0;top:40px;width:60px;height:20px'><a href='/next' style='position:absolute;left:0;top:70px'>link</a>
        <script>onmessage = (e) => { if (e.data.ask) e.source.postMessage({ said: e.data.ask, own: location.href, map: new Map([[1, new Date(5)]]) }, e.origin); };
        b.onclick = () => parent.postMessage('clicked', '*'); i.oninput = () => parent.postMessage('typed ' + i.value, 'https://site.test');
        parent.postMessage('hello ' + (top === parent) + (parent !== self), '*'); parent.postMessage('secret', 'https://other.test');
        try { parent.document } catch (e) { parent.postMessage(e.name, '*') }</script>";
    let files = [
        ("https://site.test/in", inside),
        (
            "https://site.test/next",
            "<html><script>parent.postMessage('next', '*')</script>",
        ),
        (
            "https://else.test/x",
            "<html><script>parent.postMessage(origin + document.cookie, '*')</script>",
        ),
    ];
    let html = "<body style='margin:0'><script>log = []; window.addEventListener('message', (e) => log.push((typeof e.data === 'string' ? e.data : e.data.said + e.data.own + [...e.data.map][0][1].getTime()) + (e.source === f.contentWindow)));</script>
        <iframe id=f src='/in' width=100 height=90 style='border:0;display:block' onload='log.push(\"load\")'></iframe><iframe id=g sandbox srcdoc='<script>parent.postMessage(1)</scr' hidden></iframe>";
    let mut live = open(html, &files);
    let log = |live: &mut LivePage| {
        live.settle(Duration::from_secs(8));
        eval(live, "log.splice(0).join()")
    };
    assert_eq!(log(&mut live), "hello truetruetrue,SecurityErrortrue,load");
    let pixel = live.page().render_scaled(0.0, 1);
    let at = (80 * 800 + 90) * 4;
    assert_eq!(&pixel.data()[at..at + 4], &[0, 255, 0, 255]);
    eval(
        &mut live,
        "f.contentWindow.postMessage({ ask: 'x' }, '*'); frames[0] === f.contentWindow",
    );
    assert_eq!(log(&mut live), "xhttps://site.test/in5true");
    let mut view = crate::view::View::of(live);
    let turn = |view: &mut crate::view::View| {
        view.settle(Duration::from_secs(8));
        let live = view.live_page().unwrap();
        eval(live, "log.splice(0).join()")
    };
    view.press(20.0, 10.0, 1, false);
    view.release(20.0, 10.0, 1);
    assert_eq!(turn(&mut view), "clickedtrue");
    view.press(20.0, 50.0, 1, false);
    view.release(20.0, 50.0, 1);
    assert!(view.is_typing());
    view.edit(&crate::edit::Edit::Insert("hey".to_owned()));
    assert_eq!(turn(&mut view), "typed heytrue");
    view.press(5.0, 75.0, 1, false);
    view.release(5.0, 75.0, 1);
    assert_eq!(turn(&mut view), "nexttrue,load");
    assert!(view.take_navigation().is_none());
    eval(view.live_page().unwrap(), "f.src = 'https://else.test/x'");
    assert_eq!(turn(&mut view), "https://else.testtrue,load");
    eval(view.live_page().unwrap(), "f.remove(); length");
    assert_eq!(turn(&mut view), "");
}

#[test]
fn streams_carry_what_is_put_into_them() {
    let mut live = open("", &[]);
    let script = r"out = []; (async () => {
        const note = (...x) => out.push(x.join(' '));
        let pulls = 0;
        const lazy = new ReadableStream({ pull(c) { if (++pulls > 3) c.close(); else c.enqueue('p' + pulls); } }, { highWaterMark: 0 });
        let all = ''; for await (const x of lazy) all += x; note(all, pulls, lazy.locked);
        const bytes = new TextEncoder().encode('héllo wörld');
        const cut = new ReadableStream({ start(c) { for (const b of bytes) c.enqueue(new Uint8Array([b])); c.close(); } });
        let text = ''; for await (const x of cut.pipeThrough(new TextDecoderStream()).pipeThrough(new TransformStream({ transform(x, c) { c.enqueue(x.toUpperCase()); }, flush(c) { c.enqueue('!'); } }))) text += x; note(text);
        const [a, b] = ReadableStream.from([1, 2, 3]).tee(); const sum = async (s) => { let n = 0; for await (const x of s) n += x; return n; };
        note(await sum(a), await sum(b));
        const r = new Response(ReadableStream.from(['x', 'y']).pipeThrough(new TextEncoderStream())); const twin = r.clone(); note(await r.text(), await twin.text(), r.bodyUsed);
        try { await r.text(); } catch (e) { note(e.name); }
        const bad = new ReadableStream({ start(c) { c.error(new RangeError('bad')); } }); try { await bad.getReader().read(); } catch (e) { note(e.name); }
        const reader = new ReadableStream().getReader(), pending = reader.read(); reader.releaseLock(); try { await pending; } catch (e) { note(e.name); }
        let why; const c = new ReadableStream({ cancel(x) { why = x; } }); for await (const x of ReadableStream.from([1, 2])) { if (x === 1) break; } await c.cancel('done'); note(why);
        const got = []; const w = new WritableStream({ write(x) { got.push(x); }, close() { got.push('end'); } }); await ReadableStream.from([1, 2]).pipeTo(w); note(got.join());
        const byob = new Response('abcdef').body.getReader({ mode: 'byob' }); const first = await byob.read(new Uint8Array(4)); const second = await byob.read(new Uint8Array(4)); note(first.value.length, second.value.length, (await byob.read(new Uint8Array(4))).done);
        const slow = new TransformStream(); const writer = slow.writable.getWriter(); writer.write('late'); note((await slow.readable.getReader().read()).value);
        note(await new Request('/x', { method: 'POST', body: 'hi' }).text(), new Response().body, new Response('a').bodyUsed);
    })().catch((e) => out.push('failed ' + e.stack))";
    eval(&mut live, script);
    live.settle(Duration::from_secs(5));
    assert_eq!(
        eval(&mut live, "out.join('|')"),
        "p1p2p3 4 false|HÉLLO WÖRLD!|6 6|xy xy true|TypeError|RangeError|TypeError|done|1,2,end|4 2 true|late|hi  false"
    );
}

/// A server on this computer that sends replies a part at a time.
fn slow_server() -> (String, std::sync::mpsc::Receiver<String>) {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            let sender = sender.clone();
            std::thread::spawn(move || {
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let head: Vec<String> = lines
                    .by_ref()
                    .map_while(Result::ok)
                    .take_while(|line| !line.is_empty())
                    .collect();
                let path = head[0].split(' ').nth(1).unwrap_or("").to_owned();
                let again = head.iter().find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("last-event-id: ")
                        .map(str::to_owned)
                });
                let kind = if path == "/events" {
                    "text/event-stream"
                } else {
                    "text/plain"
                };
                let mut stream = stream;
                let mut put = |text: &str| {
                    stream
                        .write_all(text.as_bytes())
                        .and_then(|()| stream.flush())
                        .is_ok()
                };
                put(&format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nConnection: close\r\nTransfer-Encoding: chunked\r\n\r\n"
                ));
                let mut part = |text: &str| put(&format!("{:x}\r\n{text}\r\n", text.len()));
                match (path.as_str(), again) {
                    ("/events", None) => {
                        part(
                            "retry: 20\n: hello\n\nid: 7\nevent: named\ndata: one\ndata: two\n\nda",
                        );
                        std::thread::sleep(Duration::from_millis(60));
                        part("ta: last\r\n\r\n");
                    }
                    ("/events", Some(id)) => {
                        part(&format!("data: again {id}\n\n"));
                        while part(": still here\n\n") {
                            std::thread::sleep(Duration::from_millis(30));
                        }
                    }
                    ("/forever", _) => {
                        while part("x") {
                            std::thread::sleep(Duration::from_millis(30));
                        }
                    }
                    ("/broken", _) => {
                        part("half");
                        let _ = sender.send(path.clone());
                        return;
                    }
                    _ => {
                        for text in ["one ", "two ", "three"] {
                            part(text);
                            std::thread::sleep(Duration::from_millis(120));
                        }
                    }
                }
                put("0\r\n\r\n");
                let _ = sender.send(path);
            });
        }
    });
    (origin, receiver)
}

#[test]
fn replies_are_read_as_they_arrive() {
    let (origin, ended) = slow_server();
    let page = Page::open("", &format!("{origin}/"), VIEWPORT, &mut |_| None);
    let mut live = LivePage::start(page, Context::new()).unwrap();
    let wait = |live: &mut LivePage, test: &str| {
        let started = std::time::Instant::now();
        while eval(live, test) != "true" && started.elapsed() < Duration::from_secs(8) {
            live.turn();
            std::thread::sleep(Duration::from_millis(3));
        }
        assert_eq!(eval(live, test), "true", "{test}: {:?}", live.console());
    };
    eval(
        &mut live,
        "parts = []; (async () => { const r = await fetch('/slow'); parts.push(r.status, r.bodyUsed); const reader = r.body.pipeThrough(new TextDecoderStream()).getReader(); for (;;) { const { value, done } = await reader.read(); if (done) break; parts.push(value); } parts.push('end'); })()",
    );
    wait(&mut live, "parts.length === 3");
    assert_eq!(eval(&mut live, "parts.join()"), "200,false,one ");
    wait(&mut live, "parts.at(-1) === 'end'");
    assert_eq!(
        eval(&mut live, "parts.slice(2).join('')"),
        "one two threeend"
    );
    // Everything at once works as it did.
    eval(
        &mut live,
        "fetch('/slow').then((r) => r.text()).then((t) => whole = t); whole = ''",
    );
    wait(&mut live, "whole === 'one two three'");
    eval(
        &mut live,
        "x = new XMLHttpRequest(); seen = []; x.onprogress = () => seen.push(x.readyState + x.responseText); x.onload = () => seen.push('done'); x.open('GET', '/slow'); x.send()",
    );
    wait(&mut live, "seen.at(-1) === 'done'");
    assert_eq!(eval(&mut live, "seen[0] + '/' + seen.length"), "3one /4");
    eval(
        &mut live,
        "es = new EventSource('/events'); log = []; es.onopen = () => log.push('open'); es.onerror = () => log.push('error' + es.readyState); es.onmessage = (e) => log.push(e.data + e.lastEventId); es.addEventListener('named', (e) => log.push(e.data.replace('\\n', '+') + e.lastEventId))",
    );
    wait(&mut live, "log.at(-1) === 'again 77'");
    assert_eq!(
        eval(&mut live, "log.join()"),
        "open,one+two7,last7,error0,open,again 77"
    );
    // A stream that never ends does not keep the page from settling.
    assert!(!live.is_busy());
    eval(&mut live, "es.close()");
    // One that is given up ends at the server, too, as it does when the page goes away.
    eval(
        &mut live,
        "why = ''; c = new AbortController(); fetch('/forever', { signal: c.signal }).then(async (r) => { const reader = r.body.getReader(); await reader.read(); c.abort(); try { for (;;) await reader.read(); } catch (e) { why = e.name; } })",
    );
    wait(&mut live, "why === 'AbortError'");
    let ends = |path: &str| {
        let wait = Duration::from_secs(8);
        while let Ok(ended) = ended.recv_timeout(wait) {
            if ended == path {
                return true;
            }
        }
        false
    };
    assert!(ends("/forever"));
    eval(
        &mut live,
        "fetch('/broken').then((r) => r.text()).catch((e) => why = e.name)",
    );
    wait(&mut live, "why === 'TypeError'");
    eval(
        &mut live,
        "left = 0; fetch('/forever').then((r) => left = r.status)",
    );
    wait(&mut live, "left === 200");
    drop(live);
    assert!(ends("/forever"));
}

#[test]
fn windows_open_for_clicks_and_talk() {
    use super::{Errand, Saying};
    let mut page = Page::load(
        "<body style='margin:0'><button style='width:80px;height:30px'>b</button><a id=a href='/far' target=_blank>far</a>",
        VIEWPORT,
    );
    page.set_url("https://site.test/dir/page");
    let mut live = LivePage::start(page, context(&[])).unwrap();
    live.settle(Duration::from_secs(8));
    // Nothing opens by itself.
    assert_eq!(eval(&mut live, "open('/x')"), "null");
    assert!(live.take_errands().is_empty());
    eval(
        &mut live,
        "heard = []; addEventListener('message', (e) => heard.push(e.data, e.origin, e.source === w)); document.querySelector('button').onclick = () => { w = open('/sign-in', 'auth', 'width=400'); second = open('/more'); }",
    );
    live.click(10.0, 10.0);
    let opened = Errand::Open(Some(2), "https://site.test/sign-in".to_owned());
    assert_eq!(live.take_errands(), [opened]);
    assert_eq!(
        eval(
            &mut live,
            "[w.closed, second === null, w.window === w].join()"
        ),
        "false,true,true"
    );
    assert_eq!(
        eval(&mut live, "try { w.document } catch (e) { e.name }"),
        "SecurityError"
    );
    eval(
        &mut live,
        "w.location = 'https://id.test/'; w.postMessage({ a: 1 }, 'https://id.test/x'); open('/again', 'auth') === w; w.close()",
    );
    let errands = live.take_errands();
    assert_eq!(errands[0], Errand::Go(2, "https://id.test/".to_owned()));
    assert!(
        matches!(&errands[1], Errand::Say(Some(2), said) if said.origin == "https://id.test" && said.sender == "https://site.test")
    );
    assert_eq!(
        errands[2],
        Errand::Go(2, "https://site.test/again".to_owned())
    );
    assert_eq!(errands.last(), Some(&Errand::Close(Some(2))));
    let saying = |origin: &str| Saying {
        data: "\"token\"".to_owned(),
        origin: origin.to_owned(),
        sender: "https://id.test".to_owned(),
    };
    live.told(Some(2), &saying("https://other.test"));
    live.told(Some(2), &saying("https://site.test"));
    assert_eq!(
        eval(&mut live, "heard.join()"),
        "token,https://id.test,true"
    );
    live.window_closed(2);
    assert_eq!(eval(&mut live, "w.closed"), "true");
    // Only what another page opened can close itself, and knows of it.
    eval(&mut live, "close()");
    assert!(live.take_errands().is_empty());
    assert_eq!(eval(&mut live, "opener"), "null");
    let opened = Context {
        opened: true,
        ..context(&[])
    };
    let mut popup = LivePage::start(Page::load("", VIEWPORT), opened).unwrap();
    eval(&mut popup, "opener.postMessage('done', '*'); close()");
    assert!(matches!(
        &popup.take_errands()[..],
        [Errand::Say(None, _), Errand::Close(None)]
    ));
    // Links that ask for a window of their own get one.
    live.key("Tab");
    eval(&mut live, "a.click()");
    let errands = live.take_errands();
    assert_eq!(
        errands,
        [Errand::Open(None, "https://site.test/far".to_owned())]
    );
    assert_eq!(
        eval(&mut live, "a.click(); location.href"),
        "https://site.test/dir/page"
    );
    assert!(live.take_errands().is_empty() && live.take_navigation().is_none());
}

#[test]
fn the_clipboard_is_used_after_clicks() {
    use super::Errand;
    let html = "<body style='margin:0'><input id=i value='hello world' style='display:block;width:100px;height:30px'><p id=p>text";
    let mut live = open(html, &[]);
    let copied = |live: &mut LivePage| {
        let errands = live.take_errands().into_iter();
        let texts = errands.map(|errand| match errand {
            Errand::Copy(text) => text,
            other => format!("{other:?}"),
        });
        texts.collect::<Vec<_>>()
    };
    eval(
        &mut live,
        "log = []; say = (p) => p.then((x) => log.push('ok ' + x), (e) => log.push(e.name))",
    );
    eval(
        &mut live,
        "say(navigator.clipboard.writeText('no')); say(navigator.clipboard.readText())",
    );
    live.settle(Duration::from_secs(2));
    assert_eq!(
        eval(&mut live, "log.splice(0).join()"),
        "NotAllowedError,NotAllowedError"
    );
    assert!(copied(&mut live).is_empty());
    live.click(10.0, 10.0);
    eval(&mut live, "say(navigator.clipboard.writeText('one'))");
    eval(
        &mut live,
        "say(navigator.clipboard.write([new ClipboardItem({ 'text/plain': Promise.resolve(new Blob(['two'])) })]))",
    );
    live.settle(Duration::from_secs(2));
    assert_eq!(copied(&mut live), ["one", "two"]);
    assert_eq!(
        eval(&mut live, "log.splice(0).join()"),
        "ok undefined,ok undefined"
    );
    eval(
        &mut live,
        "i.focus(); i.setSelectionRange(6, 11); done = document.execCommand('copy')",
    );
    assert_eq!(copied(&mut live), ["world"]);
    eval(&mut live, "document.execCommand('cut')");
    assert_eq!(
        (copied(&mut live), eval(&mut live, "i.value")),
        (vec!["world".to_owned()], "hello ".to_owned())
    );
    // Pages may say what is copied, and take what is pasted.
    assert_eq!(live.copying(false), None);
    eval(
        &mut live,
        "document.oncopy = null; document.addEventListener('copy', (e) => { e.clipboardData.setData('text/plain', 'mine'); e.preventDefault(); }); document.addEventListener('paste', (e) => { log.push(e.clipboardData.getData('text')); if (stop) e.preventDefault(); }); stop = false",
    );
    assert_eq!(live.copying(false).as_deref(), Some("mine"));
    eval(&mut live, "document.execCommand('copy')");
    assert_eq!(copied(&mut live), ["mine"]);
    assert!(live.pasting("a"));
    eval(&mut live, "stop = true");
    assert!(!live.pasting("b"));
    assert_eq!(eval(&mut live, "log.splice(0).join()"), "a,b");
    eval(
        &mut live,
        "say(navigator.clipboard.readText()); say(navigator.clipboard.readText())",
    );
    assert_eq!(live.take_errands().len(), 2);
    let first = eval(&mut live, "log.length");
    assert_eq!(first, "0");
    live.pasted(2, Some("secret".to_owned()));
    live.pasted(3, None);
    live.settle(Duration::from_secs(2));
    assert_eq!(eval(&mut live, "log.join()"), "ok secret,NotAllowedError");
}

#[test]
fn form_states_are_seen_as_they_change() {
    let html = "<style>b { color: black } input:placeholder-shown + b, input:checked + b, fieldset:disabled b, label:has(:checked) b { color: red }
        label:has(:disabled) { color: blue }</style>
        <input id=a placeholder=x><b id=ab></b><input id=c type=checkbox><b id=cb></b>
        <fieldset id=f><legend><button id=lb>l</button></legend><button id=fb>x</button><b id=fbb></b></fieldset>
        <label id=l><input id=lc type=checkbox><b id=lcb></b></label><input id=ro readonly><input id=rq required>";
    let mut live = open(html, &[]);
    let mut check = |source: &str, expected: &str| {
        assert_eq!(eval(&mut live, source), expected, "{source}");
    };
    check(
        "col = (e) => getComputedStyle(e).color === 'rgb(255, 0, 0)'; [col(ab), col(cb), col(fbb), col(lcb)].join()",
        "true,false,false,false",
    );
    check("a.value = 't'; col(ab)", "false");
    check("a.value = ''; col(ab)", "true");
    check(
        "c.checked = true; col(cb) + ' ' + c.matches(':checked')",
        "true true",
    );
    check("c.checked = false; col(cb)", "false");
    check("lc.checked = true; col(lcb)", "true");
    check(
        "lc.disabled = true; getComputedStyle(l).color",
        "rgb(0, 0, 255)",
    );
    check(
        "f.disabled = true; [col(fbb), fb.matches(':disabled'), lb.matches(':disabled'), fb.matches(':enabled')].join()",
        "true,true,false,false",
    );
    check("getComputedStyle(fb).color", "rgba(16, 16, 16, 0.3)");
    check(
        "f.disabled = false; [col(fbb), fb.matches(':disabled')].join()",
        "false,false",
    );
    check(
        "[ro.matches(':read-only'), a.matches(':read-write'), rq.matches(':required'), a.matches(':optional')].join()",
        "true,true,true,true",
    );
    check(
        "a.disabled = true; getComputedStyle(a).color + a.matches(':read-only')",
        "rgb(84, 84, 84)true",
    );
    check(
        "rq.outerHTML.includes('zz') || document.querySelector(':has(> legend)') === f",
        "true",
    );
}

#[test]
fn databases_keep_what_is_put_in_them() {
    let profile: Arc<crate::profile::Profile> = Arc::default();
    let page_at = |url: &str| {
        let mut page = Page::load("", VIEWPORT);
        page.set_url(url);
        let shared = Context {
            profile: Arc::clone(&profile),
            ..context(&[])
        };
        LivePage::start(page, shared).unwrap()
    };
    let mut live = page_at("https://site.test/dir/page");
    let run = |live: &mut LivePage, script: &str| {
        eval(
            live,
            &format!(
                "done = undefined; ({script})().then((x) => done = x, (e) => done = 'failed ' + (e && (e.stack || e.name || e)))"
            ),
        );
        let started = std::time::Instant::now();
        while eval(live, "done === undefined") == "true"
            && started.elapsed() < Duration::from_secs(8)
        {
            live.turn();
            std::thread::sleep(Duration::from_millis(2));
        }
        eval(
            live,
            "typeof done === 'string' ? done : JSON.stringify(done)",
        )
    };
    let helpers = "async () => { window.ask = (request) => new Promise((resolve, reject) => { request.onsuccess = () => resolve(request.result); request.onerror = () => reject(request.error); }); window.ended = (tx) => new Promise((resolve, reject) => { tx.oncomplete = () => resolve('complete'); tx.onabort = () => reject(tx.error || 'aborted'); }); return 'ok'; }";
    assert_eq!(run(&mut live, helpers), "ok");
    let made = run(&mut live, "async () => {
        const request = indexedDB.open('notes', 2); const steps = [];
        request.onupgradeneeded = (e) => { steps.push(e.oldVersion + '>' + e.newVersion); const db = request.result;
            const notes = db.createObjectStore('notes', { keyPath: 'id', autoIncrement: true }); notes.createIndex('byTag', 'tags', { multiEntry: true }); notes.createIndex('bySlug', 'slug', { unique: true });
            db.createObjectStore('plain'); };
        const db = await ask(request); window.db = db;
        return steps.join() + ' ' + db.version + ' ' + [...db.objectStoreNames].join() + ' ' + db.transaction('notes').objectStore('notes').indexNames.contains('byTag');
    }");
    assert_eq!(made, "0>2 2 notes,plain true");
    let filled = run(&mut live, "async () => {
        const tx = db.transaction(['notes', 'plain'], 'readwrite'), notes = tx.objectStore('notes'), plain = tx.objectStore('plain');
        const ids = [];
        for (const [title, tags, slug] of [['First', ['a', 'b'], 'one'], ['Second', ['b'], 'two'], ['Third', [], 'three']]) ids.push(await ask(notes.add({ title, tags, slug, when: new Date(5), blob: new Blob(['hi'], { type: 'text/plain' }) })));
        await ask(plain.put({ deep: [1, { x: new Map([[1, 2]]) }] }, ['k', 2]));
        await ask(plain.put('text', 7)); await ask(plain.put('later', 'z')); await ask(plain.put('bytes', new Uint8Array([1, 2])));
        const clash = await ask(notes.add({ title: 'Again', tags: [], slug: 'one' })).catch((e) => e.name);
        return ids.join() + ' ' + clash + ' ' + await ended(tx).catch((e) => 'aborted ' + e.name);
    }");
    assert_eq!(filled, "1,2,3 ConstraintError aborted ConstraintError");
    let again = run(&mut live, "async () => {
        const tx = db.transaction(['notes', 'plain'], 'readwrite'), notes = tx.objectStore('notes'), plain = tx.objectStore('plain');
        for (const [title, tags, slug] of [['First', ['a', 'b'], 'one'], ['Second', ['b'], 'two'], ['Third', [], 'three']]) await ask(notes.put({ title, tags, slug, when: new Date(5), blob: new Blob(['hi'], { type: 'text/plain' }) }));
        await ask(plain.put({ deep: [1, { x: new Map([[1, 2]]) }] }, ['k', 2])); await ask(plain.put('text', 7)); await ask(plain.put('later', 'z')); await ask(plain.put('bytes', new Uint8Array([1, 2])));
        return ended(tx);
    }");
    assert_eq!(again, "complete");
    let read = run(&mut live, "async () => {
        const tx = db.transaction(['notes', 'plain']), notes = tx.objectStore('notes'), plain = tx.objectStore('plain'), out = [];
        const first = await ask(notes.get(1)); out.push(first.title, first.when instanceof Date, first.blob instanceof Blob && first.blob.size, await first.blob.text());
        out.push((await ask(notes.index('byTag').getAll('b'))).map((n) => n.title).join('+'));
        out.push(await ask(notes.index('byTag').count()), await ask(notes.index('bySlug').getKey('two')));
        out.push((await ask(plain.getAllKeys())).map((k) => JSON.stringify(k instanceof ArrayBuffer ? [...new Uint8Array(k)] : k)).join(' '));
        out.push((await ask(plain.get(['k', 2]))).deep[1].x.get(1));
        out.push((await ask(notes.getAll(IDBKeyRange.bound(1, 3, true)))).map((n) => n.slug).join('+'));
        const cursor = []; await new Promise((resolve) => { const r = notes.index('byTag').openCursor(null, 'prev'); r.onsuccess = () => { const c = r.result; if (!c) return resolve(); cursor.push(c.key + c.primaryKey); c.continue(); }; });
        out.push(cursor.join(' '));
        const unique = []; await new Promise((resolve) => { const r = notes.index('byTag').openKeyCursor(null, 'nextunique'); r.onsuccess = () => { const c = r.result; if (!c) return resolve(); unique.push(c.key); c.continue(); }; });
        out.push(unique.join(''), indexedDB.cmp([1], 'a'), indexedDB.cmp(2, 10));
        return out.join('|');
    }");
    assert_eq!(
        read,
        "First|true|2|hi|First+Second|3|2|7 \"z\" [1,2] [\"k\",2]|2|two+three|b2 b1 a1|ab|1|-1"
    );
    let changed = run(&mut live, "async () => {
        const tx = db.transaction('notes', 'readwrite'), notes = tx.objectStore('notes'); const seen = [];
        await new Promise((resolve) => { const r = notes.openCursor(); r.onsuccess = () => { const c = r.result; if (!c) return resolve(); seen.push(c.value.title); if (c.key === 2) c.update({ ...c.value, title: 'Changed' }); if (c.key === 3) c.delete(); c.continue(); }; });
        await ended(tx); const after = await ask(db.transaction('notes').objectStore('notes').getAll());
        const gone = db.transaction('notes', 'readwrite'); gone.objectStore('notes').clear(); gone.abort(); await ended(gone).catch(() => {});
        return seen.join() + ' > ' + after.map((n) => n.title).join() + ' ' + await ask(db.transaction('notes').objectStore('notes').count());
    }");
    assert_eq!(changed, "First,Second,Third > First,Changed 2");
    // Another page of the origin sees it, and asks this one to make way for a new version.
    let mut other = page_at("https://site.test/other");
    assert_eq!(run(&mut other, helpers), "ok");
    eval(
        &mut live,
        "db.onversionchange = () => { db.close(); window.closedForOther = true; }",
    );
    let upgrade = "async () => {
        const request = indexedDB.open('notes', 3); let blocked = false; request.onblocked = () => blocked = true;
        request.onupgradeneeded = () => request.result.deleteObjectStore('plain');
        const db = await ask(request); const titles = (await ask(db.transaction('notes').objectStore('notes').getAll())).map((n) => n.title);
        return [db.version, [...db.objectStoreNames].join(), titles.join(), blocked, (await indexedDB.databases()).map((d) => d.name + d.version).join()].join(' ');
    }";
    eval(
        &mut other,
        &format!(
            "done = undefined; ({upgrade})().then((x) => done = x, (e) => done = 'failed ' + e)"
        ),
    );
    for _ in 0..400 {
        live.turn();
        other.turn();
        if eval(&mut other, "done !== undefined") == "true" {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let upgraded = eval(&mut other, "done");
    assert_eq!(upgraded, "3 notes First,Changed true notes3");
    assert_eq!(eval(&mut live, "window.closedForOther"), "true");
    // Pages of other origins have their own.
    let mut elsewhere = page_at("https://else.test/");
    assert_eq!(
        run(
            &mut elsewhere,
            "async () => (await indexedDB.databases()).length"
        ),
        "0"
    );
}

#[test]
fn pages_of_one_origin_reach_into_each_other() {
    let files = [
        (
            "https://site.test/inner",
            "<html><body><p id=p>inside</p><script>window.answer = 42; function shout(x) { return x.toUpperCase(); }</script>",
        ),
        ("https://else.test/x", "<html><body>elsewhere"),
    ];
    let html = "<body><iframe id=f src='/inner'></iframe><iframe id=g src='https://else.test/x'></iframe><iframe id=h sandbox='allow-scripts' src='/inner'></iframe>";
    let mut live = open(html, &files);
    let check = |live: &mut LivePage, source: &str, expected: &str| {
        assert_eq!(eval(live, source), expected, "{source}");
    };
    check(
        &mut live,
        "[f.contentWindow.answer, f.contentDocument.getElementById('p').textContent, f.contentWindow.shout('hi')].join()",
        "42,inside,HI",
    );
    check(
        &mut live,
        "f.contentDocument.body.append(f.contentDocument.createElement('i')); f.contentWindow.document.querySelectorAll('i').length",
        "1",
    );
    check(
        &mut live,
        "f.contentWindow.parent === window && f.contentWindow.location.pathname",
        "/inner",
    );
    check(
        &mut live,
        "[g.contentDocument, (() => { try { return g.contentWindow.document } catch (e) { return e.name } })()].join()",
        ",SecurityError",
    );
    check(
        &mut live,
        "(() => { try { return h.contentWindow.answer } catch (e) { return e.name } })()",
        "SecurityError",
    );
    // From inside, the page around it is reached the same way.
    check(
        &mut live,
        "window.outer = 'me'; f.contentWindow.eval('parent.outer + top.document.querySelectorAll(\"iframe\").length')",
        "me3",
    );
}

/// Answers what pages ask as a person might, and notes what they asked.
struct Answers {
    files: Vec<std::path::PathBuf>,
    asked: std::cell::RefCell<Vec<String>>,
}

impl super::Asker for Answers {
    fn shows(&self, _: u64) -> bool {
        true
    }
    fn alert(&self, site: &str, text: &str) {
        self.asked.borrow_mut().push(format!("alert {site} {text}"));
    }
    fn confirm(&self, _: &str, text: &str) -> bool {
        self.asked.borrow_mut().push(format!("confirm {text}"));
        text.contains("yes")
    }
    fn prompt(&self, _: &str, text: &str, default: &str) -> Option<String> {
        self.asked.borrow_mut().push(format!("prompt {text}"));
        Some(format!("{default}!"))
    }
    fn files(&self, accept: &[String], many: bool, _: bool) -> Vec<std::path::PathBuf> {
        self.asked
            .borrow_mut()
            .push(format!("files {} {many}", accept.join("+")));
        self.files.clone()
    }
    fn choose(&self, entries: &[(String, bool)], current: Option<usize>) -> Option<usize> {
        let usable: Vec<&str> = entries
            .iter()
            .filter(|e| e.1)
            .map(|e| e.0.as_str())
            .collect();
        self.asked
            .borrow_mut()
            .push(format!("choose {} {current:?}", usable.join("+")));
        Some(entries.len() - 1)
    }
    fn date(&self, kind: &str, value: &str) -> Option<String> {
        self.asked.borrow_mut().push(format!("date {kind} {value}"));
        Some("2027-01-02".to_owned())
    }
    fn color(&self, value: &str) -> Option<String> {
        self.asked.borrow_mut().push(format!("color {value}"));
        Some("#123456".to_owned())
    }
}

#[test]
fn pages_ask_people_and_save_files() {
    use super::{Errand, Saving};
    let folder = std::env::temp_dir().join(format!("wavelength-{}-chosen", std::process::id()));
    let _ = std::fs::create_dir_all(&folder);
    let (first, second) = (folder.join("cv.pdf"), folder.join("notes.txt"));
    std::fs::write(&first, b"%PDF-1.4 tiny").unwrap();
    std::fs::write(&second, "hello file").unwrap();
    let answers = Rc::new(Answers {
        files: vec![first, second],
        asked: std::cell::RefCell::default(),
    });
    let html = "<body style='margin:0'><input id=f type=file multiple accept='.pdf,text/plain' style='display:block;width:200px;height:20px'>
        <select id=s style='display:block;width:100px;height:20px'><option>a<option disabled>b<option>c</select>
        <input id=d type=date style='display:block;width:100px;height:20px'><input id=c type=color style='display:block'>
        <a id=a download='report.csv' href='#'>save</a>";
    let mut page = Page::load(html, VIEWPORT);
    page.set_url("https://site.test/");
    let context = Context {
        asker: Some(Rc::clone(&answers) as Rc<dyn super::Asker>),
        ..context(&[])
    };
    let mut live = LivePage::start(page, context).unwrap();
    live.settle(Duration::from_secs(4));
    // Nothing is asked without a click.
    assert_eq!(
        eval(&mut live, "try { f.showPicker() } catch (e) { e.name }"),
        "NotAllowedError"
    );
    eval(
        &mut live,
        "log = []; f.onchange = () => log.push('change ' + f.files.length); f.oninput = () => log.push('input')",
    );
    live.click(10.0, 10.0);
    live.settle(Duration::from_secs(2));
    assert_eq!(eval(&mut live, "log.join()"), "input,change 2");
    let read = "(async () => { const [a, b] = f.files; window.read = [a.name, a.type, a.size, b.name, b.type, await b.text(), f.value, new FormData().constructor.name].join('|'); })().catch((e) => window.read = String(e))";
    eval(&mut live, read);
    live.settle(Duration::from_secs(2));
    assert_eq!(
        eval(&mut live, "read"),
        "cv.pdf|application/pdf|13|notes.txt|text/plain|hello file|C:\\fakepath\\cv.pdf|FormData"
    );
    live.click(10.0, 30.0);
    assert_eq!(eval(&mut live, "s.value + s.selectedIndex"), "c2");
    live.click(10.0, 50.0);
    live.click(10.0, 75.0);
    assert_eq!(
        eval(&mut live, "d.value + ' ' + c.value"),
        "2027-01-02 #123456"
    );
    eval(
        &mut live,
        "ok = confirm('say yes'); no = confirm('nope'); typed = prompt('name?', 'Ada'); alert('hi')",
    );
    assert_eq!(eval(&mut live, "[ok, no, typed].join()"), "true,false,Ada!");
    // A page that asks again and again is answered for, as if each were closed at once.
    eval(
        &mut live,
        "for (let i = 0; i < 6; i++) last = confirm('yes ' + i)",
    );
    assert_eq!(eval(&mut live, "last"), "false");
    let asked = answers.asked.borrow().clone();
    assert_eq!(
        asked[..6],
        [
            "files .pdf+text/plain true",
            "choose a+c Some(0)",
            "date date ",
            "color #000000",
            "confirm say yes",
            "confirm nope",
        ]
    );
    assert!(
        asked
            .iter()
            .filter(|a| a.starts_with("confirm yes"))
            .count()
            < 6
    );
    assert!(asked.contains(&"alert https://site.test hi".to_owned()));
    // Links that ask to be saved hand what they lead to over.
    eval(
        &mut live,
        "a.href = URL.createObjectURL(new Blob(['x,y'])); a.click()",
    );
    let saved = live.take_errands();
    assert_eq!(
        saved,
        [Errand::Save(
            "report.csv".to_owned(),
            Saving::Bytes(b"x,y".to_vec())
        )]
    );
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn scripts_scroll_boxes_and_hear_of_it() {
    let html = "<body style='margin:0'><div id=s style='height:100px;overflow:auto'><p style='height:300px;margin:0'>a</p><p id=end style='height:50px;margin:0'>b</p></div>";
    let mut live = open(html, &[]);
    eval(&mut live, "heard = 0; s.onscroll = () => heard++");
    assert_eq!(
        eval(
            &mut live,
            "[s.scrollTop, s.scrollHeight, s.clientHeight].join()"
        ),
        "0,350,100"
    );
    // A chat shows its newest message this way.
    assert_eq!(
        eval(&mut live, "s.scrollTop = s.scrollHeight; s.scrollTop"),
        "250"
    );
    live.settle(Duration::from_millis(200));
    assert_eq!(eval(&mut live, "heard"), "1");
    eval(
        &mut live,
        "s.scrollTop = 0; end.scrollIntoView({ block: 'end' })",
    );
    assert_eq!(eval(&mut live, "s.scrollTop"), "250");
    assert_eq!(
        eval(&mut live, "Math.round(end.getBoundingClientRect().bottom)"),
        "100"
    );
    // The wheel scrolls it too.
    eval(&mut live, "s.scrollTop = 0");
    assert!(live.scroll_inside(10.0, 50.0, 40.0));
    assert_eq!(eval(&mut live, "s.scrollTop"), "40");
}

#[test]
fn clicks_focus_without_a_ring() {
    let html = "<style>a { display: block; height: 30px } a:focus-visible { outline: 2px solid red }</style><body style='margin:0'><a id=l href='#x' tabindex=0>link</a>";
    let mut view = crate::view::View::of(open(html, &[]));
    view.press(10.0, 10.0, 1, false);
    view.release(10.0, 10.0, 1);
    let Some(live) = view.live_page() else {
        panic!("not live");
    };
    let state =
        "[document.activeElement === l, l.matches(':focus'), l.matches(':focus-visible')].join()";
    assert_eq!(eval(live, state), "true,true,false");
}

#[test]
fn drawings_keep_the_capitals_of_their_names() {
    let mut live = open(
        "<svg><clipPath id=c><rect/></clipPath><linearGradient id=\"g\"/></svg><p>x",
        &[],
    );
    let names = "[c.localName, c.tagName, g.nodeName, document.querySelector('clipPath') === c, document.querySelector('p').tagName, c.namespaceURI].join()";
    assert_eq!(
        eval(&mut live, names),
        "clipPath,clipPath,linearGradient,true,P,http://www.w3.org/2000/svg"
    );
}

#[test]
fn boxes_made_before_content_belong_to_their_element() {
    let html = "<style>body{margin:0} #a::before{content:'';display:block;height:40px} #a::after{content:'end'}</style><div id=a>text</div>";
    let mut live = open(html, &[]);
    // The page's tree has only what it was given.
    assert_eq!(
        eval(
            &mut live,
            "[a.childNodes.length, a.textContent, a.innerHTML].join('|')"
        ),
        "1|text|text"
    );
    // A box made before the content is hit as its element.
    assert_eq!(
        eval(&mut live, "document.elementFromPoint(5, 5) === a"),
        "true"
    );
    assert_eq!(
        eval(
            &mut live,
            "Math.round(a.getBoundingClientRect().height) > 40"
        ),
        "true"
    );
    // Taking the rule away takes the box away.
    eval(
        &mut live,
        "document.querySelector('style').textContent = 'body{margin:0}'",
    );
    assert_eq!(
        eval(
            &mut live,
            "Math.round(a.getBoundingClientRect().height) < 40"
        ),
        "true"
    );
}

/// Turns the page until an expression is true, for what arrives from other threads.
fn waited(live: &mut LivePage, condition: &str) -> bool {
    let started = std::time::Instant::now();
    while started.elapsed() < Duration::from_secs(10) {
        live.turn();
        if eval(live, condition) == "true" {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

#[test]
fn workers_run_beside_the_page_and_talk_in_messages() {
    let html = "<script>
        const code = `self.onmessage = (e) => postMessage({ doubled: e.data.n * 2, bytes: e.data.b.length,
            document: typeof document, window: typeof window, self: self === globalThis,
            scope: self instanceof WorkerGlobalScope, name, protocol: location.protocol, map: e.data.m.get('k') });`;
        var said = null, worker = new Worker(URL.createObjectURL(new Blob([code])), { name: 'echo' });
        worker.onmessage = (e) => { said = e.data; };
        worker.postMessage({ n: 21, b: new Uint8Array(3), m: new Map([['k', 'v']]) });
        </script>";
    let mut live = open(html, &[]);
    assert!(waited(&mut live, "said !== null"));
    assert_eq!(
        eval(&mut live, "JSON.stringify(said)"),
        r#"{"doubled":42,"bytes":3,"document":"undefined","window":"undefined","self":true,"scope":true,"name":"echo","protocol":"blob:","map":"v"}"#
    );
}

#[test]
fn workers_load_from_their_site_import_scripts_and_run_modules() {
    let files = [
        (
            "https://site.test/dir/work.js",
            "importScripts('lib.js'); postMessage(add(2, 3) + ' ' + typeof fetch);",
        ),
        (
            "https://site.test/dir/lib.js",
            "function add(a, b) { return a + b; }",
        ),
        (
            "https://site.test/dir/mod.js",
            "import { twice } from './twice.js'; postMessage(twice(4));",
        ),
        (
            "https://site.test/dir/twice.js",
            "export const twice = (n) => n * 2;",
        ),
    ];
    let html = "<script>
        var heard = [];
        new Worker('work.js').onmessage = (e) => heard.push(e.data);
        new Worker('mod.js', { type: 'module' }).onmessage = (e) => heard.push(e.data);
        var refused = '';
        try { new Worker('https://other.test/x.js'); } catch (e) { refused = e.name; }
        </script>";
    let mut live = open(html, &files);
    assert!(waited(&mut live, "heard.length === 2"));
    assert_eq!(eval(&mut live, "heard.sort().join()"), "5 function,8");
    assert_eq!(eval(&mut live, "refused"), "SecurityError");
}

#[test]
fn what_a_worker_does_not_handle_reaches_its_page_and_it_can_be_ended() {
    let html = "<script>
        var errors = [], ticks = 0;
        const make = (code) => new Worker(URL.createObjectURL(new Blob([code])));
        make('throw new Error(\"boom\")').onerror = (e) => { errors.push(e.message); e.preventDefault(); };
        make('self.onmessage = () => { null.x; }').addEventListener('error', (e) => errors.push(e.message.split(':')[0]));
        var later = make('self.onmessage = () => {}; setTimeout(() => {}, 0);');
        var ticker = make('setInterval(() => postMessage(1), 5)');
        ticker.onmessage = () => { ticks++; if (ticks === 3) ticker.terminate(); };
        </script>";
    let mut live = open(html, &[]);
    eval(
        &mut live,
        "(() => { const w = new Worker(URL.createObjectURL(new Blob(['self.onmessage = () => { null.x; }']))); w.onerror = (e) => errors.push('handler ' + e.message.split(':')[0]); w.postMessage(0); })()",
    );
    assert!(waited(&mut live, "errors.length >= 2 && ticks >= 3"));
    assert!(eval(&mut live, "errors.join('|')").contains("Uncaught Error: boom"));
    assert!(eval(&mut live, "errors.join('|')").contains("handler Uncaught TypeError"));
    // Ended, it says nothing more.
    let before = eval(&mut live, "ticks");
    std::thread::sleep(Duration::from_millis(60));
    live.turn();
    assert_eq!(eval(&mut live, "ticks"), before);
    assert_eq!(eval(&mut live, "typeof later.terminate"), "function");
}

#[test]
fn media_says_plainly_when_nothing_here_can_play_it() {
    // The program that plays is not beside the tests, as it is not where it was never built.
    let html = "<video id=v src='https://site.test/a.mp4'></video><script>
        var v = document.getElementById('v'), events = [], outcome = '';
        for (const type of ['loadstart', 'error', 'play']) v.addEventListener(type, () => events.push(type));
        v.muted = true;
        v.play().then(() => { outcome = 'played'; }, (e) => { outcome = e.name; });
        </script>";
    let mut live = open(html, &[]);
    assert!(waited(&mut live, "outcome !== ''"));
    assert_eq!(eval(&mut live, "outcome"), "NotSupportedError");
    assert_eq!(
        eval(
            &mut live,
            "[v.canPlayType('video/mp4'), v.paused, v.readyState, isNaN(v.duration), v.error && v.error.code, events.join()].join(' ')"
        ),
        " true 0 true 4 loadstart,error"
    );
    // Sound waits for someone to do something on the page.
    assert_eq!(
        eval(
            &mut live,
            "var said = ''; const a = document.createElement('audio'); a.src = 'https://site.test/a.mp3'; a.play().catch((e) => { said = e.name; }); 0"
        ),
        "0"
    );
    assert!(waited(&mut live, "said !== ''"));
    assert_eq!(eval(&mut live, "said"), "NotAllowedError");
    assert_eq!(
        eval(
            &mut live,
            "[HTMLMediaElement.HAVE_ENOUGH_DATA, v.buffered.length, typeof v.videoWidth].join()"
        ),
        "4,0,number"
    );
}

#[test]
fn what_someone_does_is_trusted_and_what_pages_make_is_not() {
    let html = "<button id=b style='width:100px;height:40px'>go</button><script>
        var seen = [];
        b.addEventListener('click', (e) => { seen.push('click ' + e.isTrusted); const made = new Event('made'); seen.push('made ' + made.isTrusted); });
        b.addEventListener('mousedown', (e) => seen.push('down ' + e.isTrusted));
        </script>";
    let mut live = open(html, &[]);
    live.click(20.0, 20.0);
    eval(&mut live, "b.click(); 0");
    assert_eq!(
        eval(&mut live, "seen.join()"),
        "down true,click true,made false,click false,made false"
    );
}
