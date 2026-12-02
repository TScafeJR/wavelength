<p align="center"><img src="assets/logo.svg" alt="wavelength" width="420"></p>

# wavelength

Wavelength is a web browser written from scratch in Rust, built so that AI agents can use it alongside the person at the keyboard. The engine does its own parsing, styling, layout, text and painting, and it has one measure of progress: render a page, overlay the result on Chrome's screenshot of the same page, and count the pixels that differ.

Because the whole engine lives in this repository, everything it knows about a page is available as data. An agent gets the text a person would see, the things that can be clicked, and a screenshot, without scraping any of it back out of pixels. That same access is what lets the browser hide from agents the text that pages hide from people, which is where prompt injections usually sit.

It is meant to be a browser you use every day, and on macOS it has most of what that takes. There are tabs, bookmarks, history, settings, find in page, downloads, PDFs and video, and page scripts run on V8. Plenty of the web platform is still missing, so some sites look incomplete or don't work, and the sections below say where the edges are.

![A spectrum of coloured bars rendered by the engine](assets/spectrum.png)

The image above is `fixtures/spectrum.html` as painted by the engine, and Chrome produces the same picture pixel for pixel. Exact parity holds for all five fixture pages, which cover boxes, borders, the cascade, generated content and blend modes. Text is close but not exact yet. On the calibration pages in `corpus/calib`, most differ from Chrome by under 2% of pixels, and the worst, a page of balanced headings, differs by 8%.

## Quick start

You need Rust 1.88 or newer and `cmake`, which the network library uses to build BoringSSL. Chrome or Chromium is only needed for the parity comparison.

```sh
make browse URL=google.com    # open the browser window (macOS)
make build                    # build and install Wavelength.app (macOS)
make report                   # compare the fixtures against Chrome and open the report
make render PAGE=https://example.com OUT=example.png
```

Without `make`, the same things are:

```sh
cargo run --release --features window,js -- browse google.com
cargo run --release -- compare fixtures/*.html
cargo run --release -- render https://example.com --out example.png --width 1000 --height 700
```

The window and JavaScript are optional features, because the window needs a display and V8 is a large download. On macOS, `make` turns both on. Without the `js` feature the engine still loads and draws pages, but nothing on them runs.

## The browser window

`browse` opens a window with a tab strip and a toolbar above the page, and opens one tab for each address you pass it. Type an address or a few words to search for, click links, fill in forms, select and copy text, and scroll with the wheel or the keys. As you type in the address bar, a list underneath suggests pages you've visited, ranked by how often and how recently you went there.

The browser remembers what a daily browser should. Cookies and site storage are kept on disk, so you stay signed in between sessions. Bookmarks are saved in the HTML format browsers exchange, so the file can be taken elsewhere. Visited pages are remembered for the address bar's suggestions unless you turn that off, and the History page lists what you opened since the window started.

Beyond pages themselves, the window handles the things sites hand to a browser. Downloads go to a folder you choose, PDFs open in a tab, and what pages ask of you, such as picking a file or answering an alert, comes up in the system's own dialogs. Video and sound play through AVFoundation on macOS, which covers MP4 files and HLS streams. Sites that stream through Media Source Extensions, which includes most large video sites, don't play yet.

Settings open with Cmd+, in a native window on macOS and as a page elsewhere. You can pick a light or dark theme, the page new tabs start on, the search engine (Google, DuckDuckGo or Bing), whether pages may run scripts, whether history is kept, and where downloads go.

| Keys | What they do |
|---|---|
| Cmd+T, Cmd+W, Cmd+Shift+T | Open a tab, close it, reopen the last one closed |
| Cmd+1 to Cmd+9, Ctrl+Tab, Cmd+Shift+[ and ] | Switch tabs |
| Cmd+L, Cmd+R | Focus the address bar, reload |
| Cmd+[ and Cmd+] | Back and forward |
| Cmd+F, Cmd+G | Find in page, next match |
| Cmd+D, Cmd+Shift+B, Cmd+Option+B | Bookmark the page, show the bookmarks bar, open the bookmarks page |
| Cmd+Y | History |
| Cmd+Shift+A | Show or hide the Atlas panel |
| Cmd+Option+J, Cmd+Shift+C | Open the console, pick an element to inspect |

There is a small developer console beside the page. It shows what the page's scripts logged and what went wrong in them, runs scripts you type, and lets you click an element to look at it.

If your hands know Vim, turn on Vim keys in settings. Then `j` and `k` scroll, `d` and `u` move half a window, `H` and `L` go back and forward, `J` and `K` switch tabs, `t` and `x` open and close them, `/` finds text, and `f` puts letters over every link so you can follow one without the mouse.

The window is built and used on macOS. Linux and Windows are untested.

## Agents

`wavelength mcp` lets an agent use the browser. It speaks the [Model Context Protocol](https://modelcontextprotocol.io) on standard input and output, so any agent that can start an MCP server can use it: Claude Code, Codex, Gemini CLI, Cursor, or one you write yourself. Each agent that starts it gets tabs of its own. Nobody sees those tabs, and they're signed in wherever the browser window is, because both read and write the same file of cookies and site storage.

An agent sees a page as the text a person would see on it, in reading order:

```text
# Rust (programming language)
- [link e388: (Top)]
- [link e397: History]
[textbox e193: Search Wikipedia = ""] [button e201: Search]
```

Anything that can be pressed or typed in is shown in brackets with a reference like `e193`. The agent passes that reference back to `click`, `type` or `choose`. Text that's hidden from people is never given to the agent. That covers text set to `display: none`, invisible, transparent, tiny, clipped to a sliver or moved off the page, which is where pages hide instructions meant only for agents. Password fields show `••••`.

There are 14 tools:

- **Opening and moving:** `open` (an address, or words to search for), `back`, `forward`, `scroll` and `wait`.
- **Reading:** `read` (in parts for long pages), `find` and `screenshot`.
- **Acting:** `click`, `type`, `choose` and `press`.
- **Tabs:** `tabs` and `close`.

Tools that can send something are marked as destructive in the protocol, so clients that ask before acting will ask. Pages the agent visits stay out of your history. Sites for banking, health and mail are refused unless you start it with `--allow-sensitive`. Pass `--no-js` to keep pages from running scripts.

To connect an agent, point it at the binary. In Claude Code, for example:

```bash
claude mcp add wavelength -- /Applications/Wavelength.app/Contents/MacOS/wavelength mcp
```

In clients configured with JSON, such as Cursor, Claude Desktop and Gemini CLI:

```json
{ "mcpServers": { "wavelength": { "command": "/Applications/Wavelength.app/Contents/MacOS/wavelength", "args": ["mcp"] } } }
```

## Atlas

Atlas is the author's own service for keeping track of a professional network and a job search, and Wavelength has a side panel for it. The panel is only useful if you run an Atlas of your own, but it shows how the browser connects to a service that has agents in it.

With the panel open, the browser shows what Atlas already knows about the page you're on, saves the page to it, and answers questions about the page in a chat that streams its reply. Atlas results also appear in the address bar as you type. Agents running in Atlas can stage actions for the browser, such as opening tabs, and each one waits for your approval before anything happens.

The connection is built to be careful with what it sends. The browser signs in as a device of its own, with a code you approve in Atlas, so it never sees a password. The token is kept in the system keychain and only goes to the Atlas you connected. Pages on banking, health and mail sites are never sent, and you can exclude any other site from the panel.

## The parity report

`compare` renders each page with the engine and with headless Chrome, then writes both images, a diff overlay and an `index.html` that shows the three side by side with the number of differing pixels. Pass `--max-diff 0` to make the command fail when any page is not an exact match, which is how the test suite uses it. If Chrome is installed somewhere unusual, set `WAVELENGTH_CHROME` to the path of its binary. When no browser is found, `compare` reuses the reference screenshots left in the output directory by an earlier run.

## Using it as a library

`Page` wraps the whole pipeline, and the window and the MCP server are both built on it. It gives a program a screenshot, a way to find elements, the position of each element on screen and the page's text, and it lets the program follow links and fill in forms.

```rust
use wavelength::{Page, Viewport};

let mut page = Page::fetch("https://www.google.com", Viewport::default())?;
let image = page.render();                          // RGBA pixels, savable as PNG
let text = page.text();                             // the text of the body
let fields = page.select("input")?;                 // elements matching a selector
let bounds = page.bounds(fields[0]);                // where an element is drawn
let link = page.link_at(60.0, 20.0);                // where a click would lead
page.set_value(fields[0], "rust".to_owned());       // type into a form field
let next = page.submission(fields[0]);              // the request the form would make
```

`Page::load` does the same for an HTML string without touching the network.

## How it works

A page moves through the stages below in order, and each stage is a module or a small group of them in `src/`.

| Stage | Modules | What it does today |
|---|---|---|
| Fetch | `net.rs`, `url.rs`, `cookies.rs`, `policy.rs` | HTTP and HTTPS through one client that connects the way Chrome does, cookies, and the rules about what a script on one site may ask of another |
| Parse | `html.rs`, `dom.rs`, `css.rs`, `values.rs` | HTML into a document tree, and CSS rules, selectors, media queries, `calc()` and colours |
| Cascade | `engine/cascade.rs`, `engine/style.rs` | Matches rules to elements and computes a typed style for each one, with custom properties and inheritance |
| Fonts and text | `sfnt.rs`, `cff.rs`, `woff2.rs`, `brotli.rs`, `shape.rs`, `autohint.rs`, `engine/text.rs` | TrueType, CFF and variable fonts, WOFF and WOFF2 web fonts with the engine's own Brotli decoder, Latin shaping that follows HarfBuzz step for step, grid fitting, and emoji |
| Layout | `engine/layout/` | Block flow, inline text, floats, flexbox, grid, positioned boxes, simple tables and replaced elements, on the same 1/64 pixel grid Chrome uses |
| Paint | `engine/paint.rs`, `engine/raster.rs`, `engine/svg.rs`, `engine/filter.rs`, `engine/blend.rs` | Backgrounds, borders, text, inline SVG, filters and blend modes, drawn by the engine's own rasteriser |
| Images | `image/` | PNG, JPEG, GIF, WebP and ICO decoded by the engine, including animated GIF and WebP. On macOS the system decodes AVIF and HEIC |
| Scripts | `script/` | V8 runs JavaScript, and the web platform on top of it is built here: the DOM, events, canvas, WebGL drawn in software, workers, iframes, WebSockets, storage and IndexedDB |
| Window | `browse.rs`, `toolbar.rs`, `view.rs`, `settings.rs`, `bookmarks.rs`, `find.rs`, `vim.rs`, `inspect.rs` | Tabs, the address bar and its suggestions, bookmarks, settings, find in page, Vim keys and the console (optional `window` feature) |
| Agents | `agent.rs`, `mcp.rs`, `reading.rs`, `atlas.rs` | Background tabs for agents over MCP, the page as an agent reads it, and the Atlas panel |
| Verify | `chrome.rs`, `diff.rs`, `report.rs` | Chrome reference screenshots, pixel diff and the HTML report |

The window's own interface, including the tab strip, the toolbar, the start page and the Atlas panel, is written as HTML and drawn by the engine like any other page.

A few things are handed to macOS because writing them would be a project of its own: video and sound (AVFoundation), PDFs (PDFKit), speech recognition, and the AVIF and HEIC image formats. Each runs as a small separate program, with its source in `macos/`, and is restricted to what it needs. The PDF and picture programs, for example, can't reach the network or write files.

[ROADMAP.md](ROADMAP.md) lists what is planned, though parts of it describe an earlier state of the engine.

## Development

A `Makefile` wraps the common tasks, and `make help` lists them. `make check` runs everything below in one go, and `make report` runs the comparison and opens the result.

On macOS, `make build` also assembles `Wavelength.app` and copies it into `/Applications`. Opening the app starts the browser window. The installed copy is only replaced when the build has changed. When it is, macOS may say your terminal was prevented from modifying apps, and allowing the terminal under System Settings, Privacy & Security, App Management stops that. Use `make binary` to build without installing, `make build APP_DIR=~/Applications` to install elsewhere, and `make uninstall` to remove it.

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test                      # unit tests, integration tests and the doc example
cargo test -- --include-ignored # also checks the fixtures against a local Chrome
```

Add `--features window,js` to include the browser window and JavaScript in any of these. CI runs the first three on Linux and macOS. `rust-toolchain.toml` pins the Rust version that CI and `rustup` use, because a newer clippy brings new lints that would fail the build. To move to a newer Rust, change the version there and fix what it reports in the same commit.

The fonts are checked against other implementations as well as against Chrome. `tests/font_oracle.rs` compares glyph advances, outlines and shaping with what HarfBuzz and fontTools produce for the same fonts, and `tools/font_oracle.py` regenerates those expectations.

The crate forbids `unsafe` code and treats missing documentation as a warning. Parsing, layout and painting never return errors, since a browser has to do something sensible with any input, and the error type only covers files, images, the network and the command line.

### Dependencies

The engine's parsing, style, layout, fonts, image decoding and painting are all written here. Around that, `png` reads and writes PNG files, `minifb` opens the window when the optional `window` feature is on, and with the optional `js` feature `v8` runs JavaScript. The network, WebSockets included, is `wreq` on BoringSSL with `wreq-util`'s Chrome profile, run by `tokio`, so that sites see connections made the way Chrome makes them. BoringSSL is built from source, which needs `cmake`. On macOS the window also uses the `objc2` crates for native menus, dialogs and the settings window. Versions are pinned exactly in `Cargo.toml` and `Cargo.lock` is committed. Please keep it that way and prefer writing a small amount of code over adding a crate.

## License

[MIT](LICENSE). `assets/public_suffix_list.dat` is the [public suffix list](https://publicsuffix.org/list/) and is under the Mozilla Public License 2.0. The fonts in `assets/fonts`, `tests/data/fonts` and `corpus/fossik/fonts` are under the SIL Open Font License 1.1, and each folder has an `OFL.txt` with their copyright lines and the license text.
