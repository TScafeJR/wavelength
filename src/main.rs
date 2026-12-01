//! The command line: render a page to a PNG, or compare pages against Chrome.

use std::path::PathBuf;
use std::process::ExitCode;

use wavelength::{Error, Page, Result, Viewport, report, url};

const USAGE: &str = "\
A from-scratch browser engine, measured against Chrome.

Usage:
  wavelength render <page.html or URL> [--out FILE] [--width N] [--height N] [--full] [--scale N] [--no-js]
  wavelength browse [URL]...
  wavelength mcp [--no-js] [--allow-sensitive]
  wavelength compare <page.html>... [--out DIR] [--width N] [--height N] [--max-diff PERCENT]

Commands:
  browse   Open the browser window, with one tab per URL given
  mcp      Serve the Model Context Protocol on standard input and output, so that
           any agent can open, read and use pages in background tabs, signed in
           where the browser is. --allow-sensitive lets it open sites for
           banking, health and mail, which it otherwise refuses
  render   Paint one page, local or on the web, and write a PNG (default: render.png)
  compare  Render each page with the engine and with Chrome, then write the
           images, diff overlays and an index.html report (default: report/)

Options:
  --out PATH          Where to write the output
  --width N           Viewport width in pixels (default: 800)
  --height N          Viewport height in pixels (default: 600)
  --full              Render the whole page, not just the first viewport
  --scale N           Device pixels to a CSS pixel, for high-density displays (default 1)
  --no-js             Do not run the page's scripts (builds with the `js` feature)
  --max-diff PERCENT  Exit with an error if any page differs by more than this
  -h, --help          Show this help
  -V, --version       Show the version

Environment:
  WAVELENGTH_CHROME  Path to the Chrome or Chromium binary used for references";

struct Options {
    pages: Vec<PathBuf>,
    out: Option<PathBuf>,
    viewport: Viewport,
    max_diff: Option<f64>,
    full: bool,
    /// Whether to leave scripts off.
    no_js: bool,
    /// Device pixels to a CSS pixel.
    scale: u32,
}

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            if matches!(error, Error::Usage(_)) {
                eprintln!("Run with --help for usage.");
            }
            ExitCode::FAILURE
        }
    }
}

fn run(arguments: Vec<String>) -> Result<()> {
    let mut arguments = arguments.into_iter();
    let command = arguments.next().unwrap_or_default();
    match command.as_str() {
        "render" => render(parse_options(arguments)?),
        "compare" => compare(parse_options(arguments)?),
        "browse" => browse(arguments.collect()),
        "mcp" => mcp(arguments.collect()),
        "boxes" => boxes(parse_options(arguments)?),
        "texts" => texts(parse_options(arguments)?),
        "" | "-h" | "--help" | "help" => {
            println!("{USAGE}");
            Ok(())
        }
        "-V" | "--version" => {
            println!("wavelength {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        other => Err(Error::Usage(format!("unknown command: {other}"))),
    }
}

#[cfg(feature = "window")]
fn browse(addresses: Vec<String>) -> Result<()> {
    wavelength::browse::run(&addresses)
}

#[cfg(feature = "window")]
fn mcp(flags: Vec<String>) -> Result<()> {
    let mut allowed = wavelength::agent::Allowed {
        scripts: cfg!(feature = "js"),
        sensitive: false,
    };
    for flag in flags {
        match flag.as_str() {
            "--no-js" => allowed.scripts = false,
            "--allow-sensitive" => allowed.sensitive = true,
            other => return Err(Error::Usage(format!("unknown option for mcp: {other}"))),
        }
    }
    wavelength::agent::serve(allowed)
}

#[cfg(not(feature = "window"))]
fn mcp(_flags: Vec<String>) -> Result<()> {
    Err(Error::Usage(
        "this build has no browser; rebuild with `cargo build --release --features window`"
            .to_owned(),
    ))
}

#[cfg(not(feature = "window"))]
fn browse(_addresses: Vec<String>) -> Result<()> {
    Err(Error::Usage(
        "this build has no window; rebuild with `cargo build --release --features window`"
            .to_owned(),
    ))
}

fn parse_options(mut arguments: impl Iterator<Item = String>) -> Result<Options> {
    let mut options = Options {
        pages: Vec::new(),
        out: None,
        viewport: Viewport::default(),
        max_diff: None,
        full: false,
        no_js: false,
        scale: 1,
    };
    while let Some(argument) = arguments.next() {
        let mut value = |flag: &str| {
            arguments
                .next()
                .ok_or_else(|| Error::Usage(format!("{flag} needs a value")))
        };
        match argument.as_str() {
            "--full" => options.full = true,
            "--no-js" => options.no_js = true,
            "--out" | "-o" => options.out = Some(PathBuf::from(value("--out")?)),
            "--width" => options.viewport.width = dimension("--width", &value("--width")?)?,
            "--height" => options.viewport.height = dimension("--height", &value("--height")?)?,
            "--scale" => {
                // Four is already more than any display has.
                options.scale = dimension("--scale", &value("--scale")?)?.min(4);
            }
            "--max-diff" => {
                let text = value("--max-diff")?;
                let percent = text
                    .parse::<f64>()
                    .ok()
                    .filter(|p| (0.0..=100.0).contains(p));
                options.max_diff = Some(percent.ok_or_else(|| {
                    Error::Usage(format!("--max-diff must be between 0 and 100, got {text}"))
                })?);
            }
            flag if flag.starts_with('-') => {
                return Err(Error::Usage(format!("unknown option: {flag}")));
            }
            _ => options.pages.push(PathBuf::from(argument)),
        }
    }
    Ok(options)
}

fn dimension(flag: &str, text: &str) -> Result<u32> {
    text.parse()
        .ok()
        .filter(|n| (1..=16_384).contains(n))
        .ok_or_else(|| Error::Usage(format!("{flag} must be between 1 and 16384, got {text}")))
}

fn render(options: Options) -> Result<()> {
    let [page] = &options.pages[..] else {
        return Err(Error::Usage("render takes exactly one page".to_owned()));
    };
    let out = options
        .out
        .clone()
        .unwrap_or_else(|| PathBuf::from("render.png"));
    let target = url::from_input(&page.to_string_lossy());
    let picture = |page: &Page| {
        if options.full {
            page.render_full(options.scale)
        } else {
            page.render_scaled(0.0, options.scale)
        }
    };
    render_target(&target, &options, &picture)?.save(&out)?;
    println!("wrote {}", out.display());
    Ok(())
}

/// Loads a page, runs its scripts unless told not to, and draws it.
#[cfg(feature = "js")]
fn render_target(
    target: &str,
    options: &Options,
    picture: &dyn Fn(&Page) -> wavelength::image::Image,
) -> Result<wavelength::image::Image> {
    use wavelength::script::LivePage;
    const PATIENCE: std::time::Duration = std::time::Duration::from_secs(15);
    if options.no_js {
        return Ok(picture(&Page::fetch(target, options.viewport)?));
    }
    let mut live = LivePage::fetch(target, options.viewport)?;
    live.settle(PATIENCE);
    if std::env::var_os("WAVELENGTH_CONSOLE").is_some() {
        for line in live.console() {
            eprintln!("{line}");
        }
    }
    let drawn = picture(&live.page());
    Ok(drawn)
}

/// Loads a page and draws it.
#[cfg(not(feature = "js"))]
fn render_target(
    target: &str,
    options: &Options,
    picture: &dyn Fn(&Page) -> wavelength::image::Image,
) -> Result<wavelength::image::Image> {
    Ok(picture(&Page::fetch(target, options.viewport)?))
}

fn compare(options: Options) -> Result<()> {
    if options.pages.is_empty() {
        return Err(Error::Usage("compare needs at least one page".to_owned()));
    }
    let out = options.out.unwrap_or_else(|| PathBuf::from("report"));
    let entries = report::run(&options.pages, &out, options.viewport)?;
    for entry in &entries {
        println!(
            "{:<24} {:>9} of {} pixels differ ({:.3}%)",
            entry.name, entry.differing, entry.total, entry.percent
        );
    }
    println!("report: {}", out.join("index.html").display());

    if let Some(limit) = options.max_diff {
        let over: Vec<&str> = entries
            .iter()
            .filter(|entry| entry.percent > limit)
            .map(|entry| entry.name.as_str())
            .collect();
        if !over.is_empty() {
            return Err(Error::Parity(format!(
                "{} differ from Chrome by more than {limit}%",
                over.join(", ")
            )));
        }
    }
    Ok(())
}

fn boxes(options: Options) -> Result<()> {
    use std::collections::HashMap;
    use wavelength::engine::layout::{BoxFragment, Content, Fragment};
    let target = url::from_input(&options.pages[0].to_string_lossy());
    let page = Page::fetch(&target, options.viewport)?;
    let doc = page.document();
    let mut rects: HashMap<usize, [f64; 4]> = HashMap::new();
    fn walk(frag: &BoxFragment, rects: &mut HashMap<usize, [f64; 4]>) {
        if frag.content != Content::Anonymous {
            let r = [
                frag.rect.x.to_f64(),
                frag.rect.y.to_f64(),
                frag.rect.right().to_f64(),
                frag.rect.bottom().to_f64(),
            ];
            rects
                .entry(frag.node.index())
                .and_modify(|u| {
                    *u = [
                        u[0].min(r[0]),
                        u[1].min(r[1]),
                        u[2].max(r[2]),
                        u[3].max(r[3]),
                    ]
                })
                .or_insert(r);
        }
        for child in &frag.children {
            if let Fragment::Box(child) = child {
                walk(child, rects);
            }
        }
    }
    if let Some(root) = page.fragments() {
        walk(root, &mut rects);
    }
    let mut order = Vec::new();
    let mut stack = vec![doc.root()];
    while let Some(id) = stack.pop() {
        order.push(id);
        stack.extend(doc.node(id).children.iter().rev());
    }
    let mut out = String::from("[");
    let mut first = true;
    for id in order {
        let Some(element) = doc.element(id) else {
            continue;
        };
        if !first {
            out.push(',');
        }
        first = false;
        match rects.get(&id.index()) {
            Some(r) => out.push_str(&format!(
                "\n[\"{}\",{},{},{},{}]",
                element.name,
                r[0],
                r[1],
                r[2] - r[0],
                r[3] - r[1]
            )),
            None => out.push_str(&format!("\n[\"{}\"]", element.name)),
        }
    }
    out.push_str("\n]");
    println!("{out}");
    Ok(())
}

fn texts(options: Options) -> Result<()> {
    use wavelength::engine::layout::{BoxFragment, Fragment};
    let target = url::from_input(&options.pages[0].to_string_lossy());
    let page = Page::fetch(&target, options.viewport)?;
    let mut out = String::from("[");
    fn walk(frag: &BoxFragment, out: &mut String) {
        for child in &frag.children {
            match child {
                Fragment::Box(child) => walk(child, out),
                Fragment::Text(text) => {
                    let glyphs = &text.shaped.glyphs[text.glyphs.0..text.glyphs.1];
                    let start = glyphs.first().map_or(0, |g| g.cluster as usize);
                    let end = text
                        .shaped
                        .glyphs
                        .get(text.glyphs.1)
                        .map_or(text.shaped.text.len(), |g| g.cluster as usize);
                    let content: String = text.shaped.text[start..end]
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == ' ')
                        .collect();
                    if out.len() > 1 {
                        out.push(',');
                    }
                    out.push_str(&format!(
                        "\n[{},{},{},{},\"{}\"]",
                        text.x.to_f64(),
                        (text.baseline - text.ascent).to_f64(),
                        text.width.to_f64(),
                        (text.ascent + text.descent).to_f64(),
                        content.replace('"', "\\\"")
                    ));
                }
            }
        }
    }
    if let Some(root) = page.fragments() {
        walk(root, &mut out);
    }
    out.push_str("\n]");
    println!("{out}");
    Ok(())
}
