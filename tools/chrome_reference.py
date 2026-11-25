"""Capture Chrome reference screenshots over CDP.

usage: ref.py <page.html> <outdir> [WxH ...] [--eval JS]
Writes <outdir>/chrome-<W>.png (viewport) and chrome-<W>-full.png (whole page),
plus chrome-<W>.json with the document size.
"""
import asyncio, base64, json, os, subprocess, sys, tempfile, time, urllib.request, shutil
import websockets

CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"


async def main():
    args = sys.argv[1:]
    js = None
    if "--eval" in args:
        i = args.index("--eval")
        js = args[i + 1]
        del args[i:i + 2]
    page, out = args[0], args[1]
    sizes = args[2:] or ["1440x900", "768x1024", "390x844"]
    os.makedirs(out, exist_ok=True)
    url = page if "://" in page else "file://" + os.path.abspath(page)
    prof = tempfile.mkdtemp(prefix="wl-chrome-")
    port = 9333 + os.getpid() % 500
    proc = subprocess.Popen([
        CHROME, "--headless", "--hide-scrollbars", "--force-device-scale-factor=1",
        "--no-first-run", "--no-default-browser-check", "--disable-background-networking",
        "--password-store=basic", "--use-mock-keychain", "--allow-file-access-from-files",
        f"--remote-debugging-port={port}", f"--user-data-dir={prof}", *os.environ.get("WL_CHROME_FLAGS","").split(), "about:blank",
    ], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        ws_url = None
        for _ in range(100):
            try:
                tabs = json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}/json"))
                ws_url = [t for t in tabs if t["type"] == "page"][0]["webSocketDebuggerUrl"]
                break
            except Exception:
                time.sleep(0.1)
        async with websockets.connect(ws_url, max_size=None) as ws:
            n = 0

            async def call(method, **params):
                nonlocal n
                n += 1
                await ws.send(json.dumps({"id": n, "method": method, "params": params}))
                while True:
                    m = json.loads(await ws.recv())
                    if m.get("id") == n:
                        if "error" in m:
                            raise RuntimeError(m["error"])
                        return m["result"]

            await call("Page.enable")
            for size in sizes:
                w, h = map(int, size.split("x"))
                await call("Emulation.setDeviceMetricsOverride", width=w, height=h,
                           deviceScaleFactor=1, mobile=False)
                await call("Page.navigate", url=url)
                await asyncio.sleep(1.0)
                # Animations are switched off so that an endless one rests at its start;
                # the full-page capture relayouts and would otherwise restart it mid-flight.
                css = "*,*::before,*::after{animation:none!important}" + os.environ.get("WL_INJECT_CSS", "")
                await call("Runtime.evaluate", expression="(()=>{const s=document.createElement('style');s.textContent=%s;document.head.appendChild(s)})()" % json.dumps(css))
                await call("Runtime.evaluate", expression="document.fonts.ready.then(()=>1)",
                           awaitPromise=True)
                # Cancel running animations: an endless one then rests on its un-animated style.
                await call("Runtime.evaluate", expression="""
                    for (const a of document.getAnimations()) { a.cancel(); }
                    new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))
                """, awaitPromise=True)
                if js:
                    r = await call("Runtime.evaluate", expression=js, returnByValue=True)
                    print(json.dumps(r.get("result", {}).get("value"), indent=1))
                    continue
                shot = await call("Page.captureScreenshot", format="png")
                open(f"{out}/chrome-{w}.png", "wb").write(base64.b64decode(shot["data"]))
                m = await call("Page.getLayoutMetrics")
                cw, ch = m["cssContentSize"]["width"], m["cssContentSize"]["height"]
                shot = await call("Page.captureScreenshot", format="png", captureBeyondViewport=True,
                                  clip={"x": 0, "y": 0, "width": w, "height": ch, "scale": 1})
                open(f"{out}/chrome-{w}-full.png", "wb").write(base64.b64decode(shot["data"]))
                json.dump({"width": cw, "height": ch}, open(f"{out}/chrome-{w}.json", "w"))
                print(size, "content", cw, ch)
    finally:
        proc.terminate()
        proc.wait()
        shutil.rmtree(prof, ignore_errors=True)


asyncio.run(main())
