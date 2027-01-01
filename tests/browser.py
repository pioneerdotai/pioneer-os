"""Exercise the system browser on a loopback-only network in the CI guest."""

from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import pwd
import subprocess
import tempfile
import threading

from PIL import Image


class Page(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.end_headers()
        self.wfile.write(b"""<!doctype html><title>Ready</title>
            <p id="inter" style="font-family:Inter">Pioneer</p>
            <p id="geist" style="font-family:Geist">Pioneer</p>
            <p id="mono" style="font-family:'Geist Mono'">Pioneer</p>
            <button onclick="document.title='Clicked'">Click</button>""")


# Query the actual glyphs. A CSS family declaration alone can hide fallback.
RENDER = """
const assert = require('node:assert/strict');
const { browser } = require('/usr/share/pioneer-os/capabilities.json');
const { chromium } = require(browser.playwright_module);
(async () => {
    const instance = await chromium.launch({
        executablePath: browser.executable_path, headless: true, chromiumSandbox: true
    });
    try {
        const page = await instance.newPage();
        await page.goto(process.argv[1]);
        await page.evaluate(() => document.fonts.ready);
        const cdp = await page.context().newCDPSession(page);
        await cdp.send('DOM.enable');
        await cdp.send('CSS.enable');
        const { root } = await cdp.send('DOM.getDocument');
        for (const [selector, family] of [['#inter', 'Inter'], ['#geist', 'Geist'], ['#mono', 'Geist Mono']]) {
            const { nodeId } = await cdp.send('DOM.querySelector', { nodeId: root.nodeId, selector });
            const { fonts } = await cdp.send('CSS.getPlatformFontsForNode', { nodeId });
            assert.ok(fonts.some(f => f.familyName === family && f.glyphCount > 0), JSON.stringify(fonts));
        }
        await page.pdf({ path: 'output.pdf' });
    } finally {
        await instance.close();
    }
})().catch(error => { console.error(error); process.exitCode = 1; });
"""


def run(*args):
    return subprocess.check_output(
        args, cwd=work, env=env, text=True, timeout=30, stdin=subprocess.DEVNULL
    ).strip()


assert pwd.getpwuid(os.getuid()).pw_name == "pioneer"
with tempfile.TemporaryDirectory() as directory, ThreadingHTTPServer(("127.0.0.1", 0), Page) as server:
    work = Path(directory)
    env = {
        "PATH": "/usr/local/bin:/usr/bin", "HOME": directory, "LANG": "C.UTF-8",
        "AGENT_BROWSER_SOCKET_DIR": directory, "NO_COLOR": "1",
    }
    assert not run("ip", "route", "show", "default")
    url = f"http://127.0.0.1:{server.server_port}/"
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        run("playwright", "screenshot", url, "playwright.png")
        run("node", "-e", RENDER, url)
        assert (work / "output.pdf").read_bytes().startswith(b"%PDF-")
        client = ("agent-browser", "--session", "ci")
        try:
            run(*client, "open", url)
            run(*client, "click", "button")
            assert "Clicked" in run(*client, "get", "title")
            run(*client, "screenshot", str(work / "agent.png"))
        finally:
            run(*client, "close")
        for name in ("playwright.png", "agent.png"):
            with Image.open(work / name) as image:
                assert image.format == "PNG" and image.convert("L").getextrema()[0] < 128
    finally:
        server.shutdown()
print("Offline Chromium rendering, fonts, PDF and browser interaction verified")
