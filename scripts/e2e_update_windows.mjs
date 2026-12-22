// The installed application updates itself, on Windows:
//   node scripts/e2e_update_windows.mjs <installer.exe> <out>
// The installer just built is offered as a version 9.9.9. It must close
// PanoCraft, run, and open it again.
import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join, resolve } from "node:path";

const [setup, out] = process.argv.slice(2);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const ps = (c) => execFileSync("powershell", ["-NoProfile", "-EncodedCommand", Buffer.from(`$ProgressPreference = "SilentlyContinue"; ${c}`, "utf16le").toString("base64")], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim();
const pids = () => ps("(Get-Process panocraft -ErrorAction SilentlyContinue).Id -join ' '").split(" ").filter(Boolean);
const until = async (what, f, seconds) => {
  for (let i = 0; i < seconds; i++) {
    if (await f()) return console.log("ok   ", what);
    await sleep(1000);
  }
  throw new Error(what);
};

const shot = (n) => ps(`Add-Type -AssemblyName System.Windows.Forms, System.Drawing; $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds; $i = New-Object System.Drawing.Bitmap $b.Width, $b.Height; [System.Drawing.Graphics]::FromImage($i).CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size); $i.Save('${resolve(out, n)}.png')`);
/** Presses a button of the window as a screen reader would; false if it is not there. */
const press = (label) =>
  ps(`Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$a = [System.Windows.Automation.AutomationElement]
$p = Get-Process panocraft -ErrorAction SilentlyContinue | Where-Object MainWindowHandle -ne 0 | Select-Object -First 1
if (-not $p) { 'non'; exit }
$w = $a::FromHandle($p.MainWindowHandle)
$b = $w.FindFirst('Descendants', (New-Object System.Windows.Automation.PropertyCondition($a::NameProperty, '${label}')))
if (-not $b) { 'non'; exit }
$b.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke(); 'oui'`).endsWith("oui");

/** What the window shows that looks like this. */
const says = (pattern) =>
  ps(`Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$a = [System.Windows.Automation.AutomationElement]
$p = Get-Process panocraft -ErrorAction SilentlyContinue | Where-Object MainWindowHandle -ne 0 | Select-Object -First 1
if ($p) { [Console]::OutputEncoding = [Text.Encoding]::UTF8; $a::FromHandle($p.MainWindowHandle).FindAll('Descendants', [System.Windows.Automation.Condition]::TrueCondition) | ForEach-Object { $_.Current.Name } }`).split(/\r?\n/).map((l) => l.trim()).find((l) => pattern.test(l));

const at = "http://127.0.0.1:8765";
const name = "PanoCraft_9.9.9_x64-setup.exe";
const file = readFileSync(setup);
const release = { tag_name: "v9.9.9", body: "### Nouveautés\n\n- **Essai.**\n\n## Installation\n\nrien", assets: [{ name, size: file.length, digest: `sha256:${createHash("sha256").update(file).digest("hex")}`, browser_download_url: `${at}/${name}` }] };
const server = createServer((q, r) => r.end(q.url.endsWith(".exe") ? file : JSON.stringify(release))).listen(8765, "127.0.0.1");

try {
  const exe = ps("(Get-ItemProperty 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\PanoCraft').InstallLocation").replaceAll('"', "") + "\\panocraft.exe";
  console.log(exe);
  // the real GitHub answers
  spawn(exe, [], { detached: true, stdio: "ignore" }).unref();
  let answer;
  await until("GitHub repond", () => {
    answer = says(/^\u00c0 jour$|est disponible$|40[39]|429/);
    if (!answer) press("Rechercher une mise \u00e0 jour");
    return answer;
  }, 60);
  console.log("     ", answer);
  ps("Get-Process panocraft | Stop-Process");
  await until("ferme", () => !pids().length, 20);
  await sleep(3000);
  // what the former version left, that the new one removes
  const leftover = join(exe, "..", "DirectML.dll");
  writeFileSync(leftover, "x");
  spawn(exe, [], { env: { ...process.env, PANOCRAFT_UPDATES: `${at}/latest` }, detached: true, stdio: "ignore" }).unref();
  await until("la nouvelle version est proposee", () => press("Ce qui change"), 60);
  await sleep(1200);
  shot("maj-1-proposee");
  const [old] = pids();
  const t0 = Date.now();
  if (!press("Mettre à jour")) throw new Error("bouton introuvable");
  await until("PanoCraft se ferme", () => !pids().includes(old), 90);
  await until("il se rouvre", () => pids().length > 0, 120);
  console.log(`en ${Math.round((Date.now() - t0) / 1000)} s`);
  await until("les restes de l'ancienne version sont partis", () => !existsSync(leftover), 20);
  if (statSync(exe).size < 1e6) throw new Error("programme abime");
  await sleep(8000);
  shot("maj-2-rouvert");
  if (!pids().length) throw new Error("PanoCraft ne reste pas ouvert");
  console.log("TOUT EST BON");
  process.exitCode = 0;
} catch (e) {
  console.log("ECHEC", e.message);
  try {
    shot("maj-echec");
    console.log(ps("Get-Process panocraft, msedgewebview2, *setup* -ErrorAction SilentlyContinue | Format-Table Id, ProcessName, MainWindowTitle | Out-String"));
  } catch {}
  process.exitCode = 1;
} finally {
  server.close();
  ps("Get-Process panocraft -ErrorAction SilentlyContinue | Stop-Process");
  process.exit();
}
