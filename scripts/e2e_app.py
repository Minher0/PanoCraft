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


# the tab in front, and the picture it shows
TAB = ".pane:not(.off)"
SHOWN = "return getComputedStyle(document.querySelector('.pane:not(.off) .pano')).getPropertyValue('--img')"


def req(method, path, body=None):
    data = json.dumps(body).encode() if body is not None else None
    r = urllib.request.Request(DRIVER + path, data=data, method=method, headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(r, timeout=600) as resp:
        return json.loads(resp.read() or b"{}").get("value")


class Session:
    def __init__(self, *args):
        caps = {"capabilities": {"alwaysMatch": {"tauri:options": {"application": APP, "args": list(args)}}}}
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
        s.wait(f"{TAB} .sources")
        s.wait_idle()
        s.shot(f"{out}/app-2-sources.png")
        s.click(".toolbar .go")
        # the progress card must move on, step by step
        seen = set()
        t0 = time.time()
        while time.time() - t0 < 900 and not s.js("return !!document.querySelector('.editor')"):
            seen.add(s.js("const c=document.querySelector('.scrim .card'); return c ? [...c.querySelectorAll('li.now .what, .line span')].map(e=>e.innerText).join(' | ') : ''"))
            if len(seen) == 4:
                s.shot(f"{out}/app-2b-progress.png")
            time.sleep(0.2)
        print("progress:", len(seen), "states, such as", sorted(x for x in seen if x)[:3])
        assert len(seen) > 5, seen
        s.wait(f"{TAB} .editor", 10)
        s.wait_idle()
        time.sleep(1)
        s.shot(f"{out}/app-3-editor.png")
        t0 = time.time()
        before = s.js(SHOWN)
        s.click(".segmented button", "Cylindrique")
        while s.js(SHOWN) == before and time.time() - t0 < 60:
            time.sleep(0.02)
        print(f"change of projection: {time.time() - t0:.2f} s")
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
        s.click(".toolbar .export")
        s.wait(".panel", 5)
        time.sleep(0.6)
        s.shot(f"{out}/app-5b-export.png")
        target = os.path.abspath(f"{out}/app-export.jpg")
        if os.path.exists(target):
            os.remove(target)
        project = os.path.abspath(f"{out}/projet été.panocraft")
        s.js("window.__PANOCRAFT_TEST_SAVE__ = {jpg: arguments[0], panocraft: arguments[1]}", target, project)
        s.click(".panel .btn.primary")
        s.wait(".done[role=status]", 900)
        s.shot(f"{out}/app-6-done.png")
        assert os.path.getsize(target) > 10000, "export missing"
        print("OK", target, os.path.getsize(target))

        # closing a tab with unsaved work asks first
        s.click(".new")
        assert s.js("return document.querySelectorAll('.tab').length") == 2
        s.click("[role=tab]")
        s.click(".tab.on .close")
        s.wait("[role=alertdialog]", 5)
        time.sleep(0.6)
        s.shot(f"{out}/app-7-ask.png")
        s.click("[role=alertdialog] button", "Enregistrer")
        t0 = time.time()
        while s.js("return document.querySelectorAll('.tab').length") == 2 and time.time() - t0 < 60:
            time.sleep(0.2)
        assert s.js("return !document.querySelector('.editor')") and os.path.getsize(project) > 10000
        s.close()

        # started on a project, as by a double-click
        s = Session(project)
        s.wait(f"{TAB} .editor", 60)
        s.wait_idle()
        time.sleep(1)
        s.shot(f"{out}/app-8-reopened.png")
        assert s.js("return document.querySelector('.tab .text').innerText") == "projet été"
        assert s.js("return document.querySelector('.segmented.tabs .on').innerText") == "Recadrage"
        s.click("button[role=tab]", "Projection")
        before = s.js(SHOWN)
        s.click(".segmented button", "Panini")
        t0 = time.time()
        while s.js(SHOWN) == before:
            assert time.time() - t0 < 60
            time.sleep(0.1)
        s.wait_idle()
        s.click(".toolbar .export")
        again = os.path.abspath(f"{out}/app-export-2.jpg")
        if os.path.exists(again):
            os.remove(again)
        s.js("window.__PANOCRAFT_TEST_SAVE__ = {jpg: arguments[0]}", again)
        s.click(".panel .btn.primary")
        s.wait(".done[role=status]", 900)
        assert os.path.getsize(again) > 10000, "export of the reopened project missing"
        print("OK", project, os.path.getsize(project))

        # closing the window with unsaved changes asks first, and « Annuler » stays
        close = "window.__TAURI_INTERNALS__.invoke('plugin:window|close', {label: 'main'})"
        for answer in ("Annuler", "Ne pas enregistrer"):
            s.js(close)
            s.wait("[role=alertdialog]", 10)
            assert "quitter" in s.js("return document.querySelector('[role=alertdialog]').innerText")
            time.sleep(0.4)
            if answer == "Annuler":
                s.click("[role=alertdialog] button", answer)
                time.sleep(0.5)
                assert s.js("return !!document.querySelector('.editor') && !document.querySelector('[role=alertdialog]')")
        try:
            s.click("[role=alertdialog] button", "Ne pas enregistrer")
            time.sleep(3)
            s.js("return 1")
        except Exception:
            s = None  # the application is gone, as it should
        assert s is None, "the application is still there"
        print("OK close")
    finally:
        if s:
            try:
                s.close()
            except Exception:
                pass
        driver.terminate()


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2] if len(sys.argv) > 2 else "out")
