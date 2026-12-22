// The installed application updates itself, on Windows:
//   node scripts/e2e_update_windows.mjs <installer.exe> <out>
// The installer just built is offered as a version 9.9.9. It must close
// PanoCraft, run, and open it again.
import { chromium } from "playwright-core";
import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";

const [setup, out] = process.argv.slice(2);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const ps = (c) => execFileSync("powershell", ["-NoProfile", "-Command", c], { encoding: "utf8" }).trim();
const pids = () => ps("(Get-Process panocraft -ErrorAction SilentlyContinue).Id -join ' '").split(" ").filter(Boolean);
const until = async (what, f, seconds) => {
  for (let i = 0; i < seconds; i++) {
    if (await f()) return console.log("ok   ", what);
    await sleep(1000);
  }
  throw new Error(what);
};

const at = "http://127.0.0.1:8765";
const name = "PanoCraft_9.9.9_x64-setup.exe";
const file = readFileSync(setup);
const release = { tag_name: "v9.9.9", body: "### Nouveautés\n\n- **Essai.**\n\n## Installation\n\nrien", assets: [{ name, size: file.length, digest: `sha256:${createHash("sha256").update(file).digest("hex")}`, browser_download_url: `${at}/${name}` }] };
const server = createServer((q, r) => r.end(q.url.endsWith(".exe") ? file : JSON.stringify(release))).listen(8765, "127.0.0.1");

try {
  const exe = ps("(Get-ItemProperty 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\PanoCraft').InstallLocation").replaceAll('"', "") + "\\panocraft.exe";
  console.log(exe);
  // what the former version left, that the new one removes
  const leftover = join(exe, "..", "DirectML.dll");
  writeFileSync(leftover, "x");
  const env = { ...process.env, PANOCRAFT_UPDATES: `${at}/latest`, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: "--remote-debugging-port=9222" };
  spawn(exe, [], { env, detached: true, stdio: "ignore" }).unref();
  let browser;
  await until("l'application s'ouvre", async () => (browser = await chromium.connectOverCDP("http://127.0.0.1:9222").catch(() => null)), 60);
  const page = browser.contexts()[0].pages()[0];
  await page.waitForSelector(".update .install", { timeout: 30000 });
  await page.click('.update button:has-text("Ce qui change")');
  await sleep(700);
  await page.screenshot({ path: join(out, "mise-a-jour.png") });
  const [old] = pids();
  const t0 = Date.now();
  await page.click(".update .install");
  await until("PanoCraft se ferme", () => !pids().includes(old), 90);
  await until("il se rouvre", () => pids().length > 0, 120);
  console.log(`en ${Math.round((Date.now() - t0) / 1000)} s`);
  await until("les restes de l'ancienne version sont partis", () => !existsSync(leftover), 20);
  if (statSync(exe).size < 1e6) throw new Error("programme abime");
  await sleep(6000);
  if (!pids().length) throw new Error("PanoCraft ne reste pas ouvert");
  console.log("TOUT EST BON");
  process.exitCode = 0;
} catch (e) {
  console.log("ECHEC", e.message);
  process.exitCode = 1;
} finally {
  server.close();
  ps("Get-Process panocraft -ErrorAction SilentlyContinue | Stop-Process");
  process.exit();
}
