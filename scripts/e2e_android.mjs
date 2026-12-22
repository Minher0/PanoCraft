// Drives the real application in an Android emulator (or a rooted device) with
// a debug build: node scripts/e2e_android.mjs app-debug.apk <photos> <out>
import { _android as android } from "playwright-core";
import { createHash } from "node:crypto";
import { createServer } from "node:http";
import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const [apk, photos, out] = process.argv.slice(2);
const PKG = "app.panocraft";
mkdirSync(out, { recursive: true });
/** (the link with the emulator drops now and then) */
function adb(...a) {
  for (let k = 0; ; k++) {
    try {
      return execFileSync("adb", a, { encoding: "utf8", maxBuffer: 1 << 28 });
    } catch (e) {
      if (k === 4 || !/closed|offline|no devices|not found/.test(`${e.stderr}`)) throw e;
      execFileSync("sleep", ["3"]);
      execFileSync("timeout", ["60", "adb", "wait-for-device"]);
    }
  }
}
const sh = (c) => adb("shell", c).trim();
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const shot = (name) => writeFileSync(join(out, `${name}.png`), execFileSync("adb", ["exec-out", "screencap", "-p"], { maxBuffer: 1 << 28 }));
let wrong = 0;
const check = (ok, what) => {
  console.log(ok ? "ok   " : "ECHEC", what);
  if (!ok) wrong++;
};

/** A real finger, where the element is on the screen. */
async function touch(page, selector) {
  const at = page.locator(selector).filter({ visible: true }).first();
  await at.waitFor();
  await at.scrollIntoViewIfNeeded();
  await sleep(350);
  const b = await at.boundingBox();
  const d = await page.evaluate(() => devicePixelRatio);
  sh(`input tap ${Math.round((b.x + b.width / 2) * d)} ${Math.round((b.y + b.height / 2) * d)}`);
  await sleep(150);
}

/** What another application shows: where the element with this text is. */
function seen(pattern) {
  sh("uiautomator dump /sdcard/ui.xml >/dev/null 2>&1 || true");
  const xml = sh("cat /sdcard/ui.xml");
  for (const node of xml.match(/<node [^>]*>/g) ?? []) {
    const label = [/ text="([^"]*)"/, / content-desc="([^"]*)"/].map((r) => node.match(r)?.[1] ?? "");
    const b = node.match(/ bounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]"/)?.slice(1).map(Number);
    if (b && label.some((l) => pattern.test(l))) return [Math.round((b[0] + b[2]) / 2), Math.round((b[1] + b[3]) / 2)];
  }
  return null;
}
async function find(pattern, tries = 10) {
  for (let i = 0; i < tries; i++) {
    const at = seen(pattern);
    if (at) return at;
    // lower in the list, then back to its top
    if (i > 2) sh(i % 6 < 4 ? "input swipe 540 1700 540 1000 300" : "input swipe 540 1000 540 2200 200");
    await sleep(1200);
  }
  throw new Error(`rien a l'ecran comme ${pattern}`);
}

/** The page of the application now running (one that was closed stays listed). */
async function attach() {
  for (let i = 0; i < 40; i++) {
    const pid = Number(sh(`pidof ${PKG} || true`).split(" ")[0]);
    const [device] = await android.devices();
    const view = pid && device?.webViews().find((v) => v.pid() === pid);
    if (view) {
      const page = await view.page();
      page.setDefaultTimeout(60000);
      page.on("pageerror", (e) => console.log("PAGE", e.message));
      return page;
    }
    await sleep(1500);
  }
  throw new Error("l'application n'a pas de page");
}

let page;
try {
  adb("root");
  await sleep(4000);
  adb("wait-for-device");
  adb("install", "-r", "-g", apk);
  sh(`am start -W -n ${PKG}/.MainActivity`);
  page = await attach();
  await page.waitForSelector(".library h1");
  await sleep(1500);
  shot("1-bibliotheque-vide");
  console.log("ecran", await page.evaluate(() => [innerWidth, innerHeight, devicePixelRatio, getComputedStyle(document.documentElement).getPropertyValue("--safe-top"), navigator.userAgent.match(/Chrome\/\d+/)?.[0]].join(" ")));
  check(!(await page.locator(".broken").count()), "moteur complet");

  // the real GitHub answers (nothing newer than this version, or a newer one)
  await page.waitForFunction(() => document.querySelector(".look") || document.querySelector(".update"), null, { timeout: 40000 });
  if (await page.locator(".look").count()) await touch(page, ".look");
  const answer = await page.waitForFunction(() => document.querySelector(".update h2, .which-one [role=alert]")?.textContent ?? document.querySelector(".which-one")?.textContent.match(/\u00c0 jour/)?.[0], null, { timeout: 40000 }).then((h) => h.jsonValue());
  // (GitHub limits the questions from one address: it was reached all the same)
  check(/\u00c0 jour|disponible|40[39]|429/.test(answer), `GitHub repond : ${answer}`);
  if (await page.locator(".update").count()) await touch(page, '.update [aria-label="Plus tard"]');

  // files, as the picker leaves them
  const dir = `/data/data/${PKG}/cache/import/test`;
  sh(`mkdir -p ${dir}`);
  for (const f of readdirSync(photos)) adb("push", join(photos, f), `${dir}/${f}`);
  sh(`chown -R $(stat -c %u:%g /data/data/${PKG}) /data/data/${PKG}/cache/import && restorecon -R /data/data/${PKG}/cache/import`);
  await touch(page, ".new");
  await page.waitForSelector(".sheet .menu", { timeout: 20000 });
  await sleep(900);
  shot("2-nouveau");
  sh("input keyevent KEYCODE_BACK");
  await page.waitForSelector(".sheet", { state: "detached", timeout: 20000 });
  check(await page.locator(".library").count(), "le bouton retour ferme la feuille");
  await page.evaluate((f) => window.__panocraftOpen(f), readdirSync(photos).map((f) => `${dir}/${f}`));
  await page.waitForSelector(".sources .go");
  await sleep(1200);
  shot("3-photos");

  // long job, with another application in front
  const t0 = Date.now();
  await touch(page, ".go");
  await page.waitForSelector(".card .what");
  await sleep(2500);
  shot("4-calcul");
  sh("input keyevent KEYCODE_HOME");
  await sleep(2500);
  const note = sh("dumpsys notification --noredact | grep -A120 'NotificationRecord.*pkg=app.panocraft' | grep -E 'android.title|android.progress=|android.text' | head -3");
  console.log(note);
  check(/android\.title/.test(note), "notification du travail en cours");
  check(sh(`dumpsys activity services ${PKG}`).includes("isForeground=true"), "service au premier plan");
  sh("cmd statusbar expand-notifications");
  await sleep(1500);
  shot("5-notification");
  sh("cmd statusbar collapse");
  sh("input keyevent KEYCODE_POWER"); // screen off
  for (let i = 0; i < 120 && sh(`dumpsys activity services ${PKG}`).includes("isForeground=true"); i++) await sleep(1000);
  console.log(`assemble ecran eteint en ${Math.round((Date.now() - t0) / 1000)} s`);
  sh("input keyevent KEYCODE_WAKEUP; wm dismiss-keyguard");
  sh(`am start -n ${PKG}/.MainActivity`);
  await page.waitForSelector(".editor .pano");
  await sleep(2500);
  shot("6-editeur");
  for (let i = 0; i < 30 && !sh(`ls /data/data/${PKG}/files/projets 2>/dev/null`); i++) await sleep(500);
  check(sh(`ls /data/data/${PKG}/files/projets`).includes(".panocraft"), "projet garde tout seul");

  // another projection
  const picture = () => page.evaluate(() => getComputedStyle(document.querySelector(".pano")).getPropertyValue("--img"));
  const before = await picture();
  const t1 = Date.now();
  await touch(page, '[role=radio]:has-text("Panini")');
  while ((await picture()) === before && Date.now() - t1 < 60000) await sleep(50);
  console.log(`projection changee en ${Date.now() - t1} ms`);
  await sleep(1500);
  shot("7-panini");

  // frame, export, gallery
  await touch(page, '[role=tab]:has-text("Recadrage")');
  await sleep(1200);
  shot("8-cadre");
  await touch(page, ".export");
  await sleep(900);
  shot("9-export");
  await touch(page, ".bare .primary");
  await page.waitForSelector(".done[role=status]", { timeout: 300000 });
  await sleep(900);
  shot("10-exporte");
  const file = sh("ls /sdcard/Pictures/PanoCraft | head -1");
  check(/\.jpg$/.test(file), `dans la galerie : ${file}`);
  adb("pull", `/sdcard/Pictures/PanoCraft/${file}`, join(out, "panorama.jpg"));

  // back to the library with the phone's own button, then open it again
  sh("input keyevent KEYCODE_BACK");
  await page.waitForSelector(".library li");
  await sleep(1500);
  shot("11-bibliotheque");
  check(await page.evaluate(() => document.querySelector(".library img")?.naturalWidth > 100), "vignette du projet");
  await touch(page, ".library .open");
  await page.waitForSelector(".editor .pano");
  await sleep(1500);
  check(!(await page.locator(".error").count()), "projet rouvert");

  // the holes filled
  {
    await touch(page, '[role=tab]:has-text("Recadrage")');
    await touch(page, '[role=radio]:has-text("Tout le contenu")');
    const t2 = Date.now();
    await page.waitForSelector("img.fill", { timeout: 60000 });
    console.log(`rempli en ${Date.now() - t2} ms :`, await page.locator(".facts").innerText());
    await sleep(800);
    shot("12-rempli");
    // the picture itself: what is put in the holes is never black here
    const at = sh(`find /data/data/${PKG}/ -name 'fill_*.png' | tail -1`);
    adb("pull", at, join(out, "rempli.png"));
    const black = await page.evaluate(async (b64) => {
      const img = new Image();
      img.src = `data:image/png;base64,${b64}`;
      await img.decode();
      const c = Object.assign(document.createElement("canvas"), { width: img.naturalWidth, height: img.naturalHeight });
      const g = c.getContext("2d");
      g.drawImage(img, 0, 0);
      const d = g.getImageData(0, 0, c.width, c.height).data;
      let n = 0;
      for (let i = 0; i < d.length; i += 4) if (d[i] + d[i + 1] + d[i + 2] < 24) n++;
      return (100 * n) / (c.width * c.height);
    }, readFileSync(join(out, "rempli.png")).toString("base64"));
    check(black < 0.05, `pas de noir dans l'image remplie (${black.toFixed(3)} %)`);
  }
  // HEIC photos, chosen by hand in Android's own list
  if (process.env.HEIC) {
    const names = readdirSync(process.env.HEIC).filter((f) => f.endsWith(".heic")).sort();
    sh("mkdir -p /sdcard/Pictures/Vacances");
    for (const f of names) adb("push", join(process.env.HEIC, f), `/sdcard/Pictures/Vacances/${f}`);
    sh("content call --uri content://media --method scan_volume --arg external_primary");
    await sleep(3000);
    sh("input keyevent KEYCODE_BACK");
    await page.waitForSelector(".library li");
    await touch(page, ".new");
    await sleep(700);
    await touch(page, '.sheet .menu button:has-text("Photos")');
    await sleep(3000);
    for (const [k, f] of names.entries()) {
      const [x, y] = await find(new RegExp(`^${f.replace(".", "\\.")}`));
      sh(k ? `input tap ${x} ${y}` : `input swipe ${x} ${y} ${x} ${y} 1200`);
      await sleep(700);
    }
    shot("13-choix");
    const [x, y] = await find(/^(select|open|s\u00e9lectionner|ouvrir)$/i, 3);
    const t3 = Date.now();
    sh(`input tap ${x} ${y}`);
    await page.waitForSelector(".sources .go", { timeout: 120000 });
    console.log(`${names.length} photos HEIC lues en ${Date.now() - t3} ms`);
    await sleep(1500);
    shot("14-heic");
    const at = sh(`ls -td /data/data/${PKG}/cache/import/*/ | head -1`);
    mkdirSync(join(out, "heic"), { recursive: true });
    for (const f of sh(`ls ${at}`).split(/\s+/)) adb("pull", `${at}${f}`, join(out, "heic", f));
    check(readdirSync(join(out, "heic")).length === names.length, "toutes les photos choisies sont la");
    await touch(page, ".go");
    await page.waitForSelector(".editor .pano", { timeout: 300000 });
    await sleep(2000);
    shot("15-panorama-heic");
    check(!(await page.locator(".error").count()), "panorama de photos HEIC");
  }
  // a newer version, as GitHub would offer it, installed from the application
  if (process.env.NEWER) {
    const file = readFileSync(process.env.NEWER);
    const at = "http://127.0.0.1:8765";
    const name = "PanoCraft_9.0.0_android.apk";
    const release = { tag_name: "v9.0.0", body: "### Corrections\n\n- **Une chose** corrig\u00e9e.\n\n## Installation\n\nrien", assets: [{ name, size: file.length, digest: `sha256:${createHash("sha256").update(file).digest("hex")}`, browser_download_url: `${at}/${name}` }] };
    // (adb blocks this process: the server needs its own turns, see `sleep`)
    const server = createServer((q, r) => r.end(q.url.endsWith(".apk") ? file : JSON.stringify(release))).listen(8765, "127.0.0.1");
    adb("reverse", "tcp:8765", "tcp:8765");
    const version = () => sh(`dumpsys package ${PKG} | grep versionName`).split("\n")[0].trim();
    console.log("avant :", version());
    const before = sh(`ls /data/data/${PKG}/files/projets`);
    sh(`am force-stop ${PKG}`);
    sh(`echo ${at}/latest > /data/data/${PKG}/updates.txt && chown $(stat -c %u:%g /data/data/${PKG}) /data/data/${PKG}/updates.txt && restorecon /data/data/${PKG}/updates.txt`);
    sh(`am start -W -n ${PKG}/.MainActivity`);
    page = await attach();
    await page.waitForSelector(".update .install");
    await touch(page, '.update button:has-text("Ce qui change")');
    await sleep(700);
    shot("16-mise-a-jour");
    await touch(page, ".update .install");
    // Android's own screens: this source must be allowed once, then it asks
    let screens = 0, allowed = false, idle = 0;
    for (let i = 0; i < 60 && !version().includes("9.0.0"); i++) {
      await sleep(1500);
      const source = seen(/^allow from this source$/i);
      if (source) {
        shot(`17-android-${++screens}`);
        if (!allowed) sh(`input tap ${source.join(" ")}`);
        allowed = true;
        await sleep(1500);
        sh("input keyevent KEYCODE_BACK");
        continue;
      }
      const go = seen(/^(update|install)$/i) ?? (allowed ? null : seen(/^settings$/i));
      if (go) {
        shot(`17-android-${++screens}`);
        sh(`input tap ${go.join(" ")}`);
        idle = 0;
      } else if (allowed && ++idle === 8) {
        // Android may close an application whose permission changes: the file is
        // already there, the button goes on from it
        console.log("PanoCraft ferme par Android : relance");
        sh(`am start -W -n ${PKG}/.MainActivity`);
        page = await attach();
        await touch(page, ".update .install");
      }
    }
    check(version().includes("9.0.0"), `mise a jour installee : ${version()}`);
    check(sh(`ls /data/data/${PKG}/files/projets`) === before && before.length > 0, "les projets sont toujours la");
    sh(`am start -W -n ${PKG}/.MainActivity`);
    page = await attach();
    await page.waitForSelector(".library li");
    await sleep(1500);
    shot("18-apres-mise-a-jour");
    server.close();
  }
  console.log(wrong ? `${wrong} verification(s) ratee(s)` : "TOUT EST BON");
  process.exit(wrong ? 1 : 0);
} catch (e) {
  console.log("ECHEC", e.message);
  try {
    console.log("a l'ecran :", (await page.evaluate(() => document.body.innerText)).slice(0, 1500));
  } catch {}
  try {
    shot("echec");
    console.log(adb("logcat", "-d", "-t", "400").split("\n").filter((l) => /panocraft|Tauri|chromium|AndroidRuntime|libc|DEBUG/i.test(l) && !/AppsFilter/.test(l)).slice(-60).join("\n"));
  } catch {}
  process.exit(1);
}
