#!/usr/bin/env python3
"""Drives the real PanoCraft app through tauri-driver (WebDriver) on Linux.

Requires: tauri-driver (cargo install tauri-driver), WebKitWebDriver
(webkit2gtk-driver), a display (xvfb-run), Hugin tools on PATH, and a debug
build: `ui/node_modules/.bin/tauri build --debug --no-bundle`.

    xvfb-run -a python3 scripts/e2e_app.py testdata/photos out/
"""
import base64
import glob
import json
import os
import subprocess
import sys
import time
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
APP = os.path.join(ROOT, "target", "debug", "panocraft")
DRIVER = "http://127.0.0.1:4444"


def req(method, path, body=None):
    data = json.dumps(body).encode() if body is not None else None
    r = urllib.request.Request(DRIVER + path, data=data, method=method, headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(r, timeout=600) as resp:
        return json.loads(resp.read() or b"{}").get("value")


class Session:
    def __init__(self):
        caps = {"capabilities": {"alwaysMatch": {"tauri:options": {"application": APP}}}}
        self.id = req("POST", "/session", caps)["sessionId"]

    def js(self, script, *args):
        return req("POST", f"/session/{self.id}/execute/sync", {"script": script, "args": list(args)})

    def wait(self, selector, timeout=300):
        t0 = time.time()
        while time.time() - t0 < timeout:
            if self.js("return !!document.querySelector(arguments[0])", selector):
                return
            err = self.js("const e=document.querySelector('.error'); return e ? e.innerText : null")
            if err:
                raise RuntimeError(f"error shown while waiting for {selector}: {err}")
            time.sleep(0.5)
        raise TimeoutError(selector)

    def wait_idle(self, timeout=600):
        t0 = time.time()
        time.sleep(0.8)
        while time.time() - t0 < timeout:
            if not self.js("return !!document.querySelector('.scrim, .inline-busy')"):
                return
            time.sleep(0.5)
        raise TimeoutError("busy")

    def click(self, selector, text=None):
        ok = self.js(
            "const els=[...document.querySelectorAll(arguments[0])].filter(e=>!arguments[1]||e.innerText.trim()===arguments[1]);"
            "if(!els.length) return false; els[0].click(); return true;",
            selector,
            text,
        )
        if not ok:
            raise RuntimeError(f"no element {selector} {text or ''}")

    def shot(self, path):
        png = req("GET", f"/session/{self.id}/screenshot")
        with open(path, "wb") as f:
            f.write(base64.b64decode(png))

    def close(self):
        req("DELETE", f"/session/{self.id}")


def main(src, out):
    os.makedirs(out, exist_ok=True)
    driver = subprocess.Popen(["tauri-driver"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(2)
    s = None
    try:
        s = Session()
        s.wait(".drop", 60)
        s.shot(f"{out}/app-1-home.png")
        files = sorted(glob.glob(os.path.join(src, "*.jpg"))) or [src]
        s.js("window.__panocraftOpen(arguments[0])", [os.path.abspath(f) for f in files])
        s.wait(".sources")
        s.wait_idle()
        s.shot(f"{out}/app-2-sources.png")
        s.click(".go")
        s.wait(".editor", 900)
        s.wait_idle()
        time.sleep(1)
        s.shot(f"{out}/app-3-editor.png")
        s.click(".segmented button", "Cylindrique")
        s.wait_idle()
        s.click(".segmented button", "Panini")
        s.wait_idle()
        time.sleep(1)
        s.shot(f"{out}/app-4-panini.png")
        s.click(".segmented button", "Auto")
        s.wait_idle()
        s.click("button[role=tab]", "Recadrage")
        s.click(".segmented button", "Tout le contenu")
        time.sleep(1)
        s.wait_idle()
        s.wait("img.fill", 300)
        time.sleep(1)
        s.shot(f"{out}/app-5-crop-fill.png")
        s.click("button[role=tab]", "Exporter")
        target = os.path.abspath(f"{out}/app-export.jpg")
        if os.path.exists(target):
            os.remove(target)
        s.js("window.__PANOCRAFT_TEST_SAVE__ = arguments[0]", target)
        s.click(".btn.primary.large")
        s.wait(".done[role=status]", 900)
        s.shot(f"{out}/app-6-done.png")
        assert os.path.getsize(target) > 10000, "export missing"
        print("OK", target, os.path.getsize(target))
    finally:
        if s:
            try:
                s.close()
            except Exception:
                pass
        driver.terminate()


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2] if len(sys.argv) > 2 else "out")
