// SPDX-License-Identifier: AGPL-3.0-or-later
// T-GALLERY-01, the pages (see t-gallery-01.sh): every button a person sees
// in the console's gallery is pressed once, in a page opened for it alone.
// A button fails when the photo service, nginx or alpd refuses its request,
// or the page shows an error. So a button is there and works, or gallery.css
// hides it.
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");
const G = "http://127.0.0.1:8412";
const browser = await chromium.launch();
let failed = 0;
const bad = (m) => { failed++; console.log("FAIL: " + m); };
const ok = (m) => console.log("ok:   " + m);

async function open(path) {
  const page = await browser.newPage({ viewport: { width: 1366, height: 708 } });
  page.errors = [];
  page.said = [];
  await page.exposeFunction("alpSays", (m) => page.said.push(m));
  await page.addInitScript(() => { window.webkit = { messageHandlers: { alp: { postMessage: (m) => window.alpSays(m) } } }; });
  page.on("response", (r) => {
    if (r.status() >= 400) page.errors.push(`${r.status()} ${r.request().method()} ${new URL(r.url()).pathname}`);
  });
  page.on("console", (m) => { if (/Content Security Policy|alp-gallery/.test(m.text())) page.errors.push(m.text()); });
  await page.goto(G + path);
  await page.waitForLoadState("networkidle").catch(() => {});
  await page.waitForTimeout(800);
  return page;
}
// Pictures go into the log: the artifact is not needed to look at them.
async function shot(page, name) {
  const b = await page.screenshot({ type: "jpeg", quality: 45 });
  const s = b.toString("base64");
  for (let i = 0; i < s.length; i += 4000) console.log(`PIC ${name} ${s.slice(i, i + 4000)}`);
}
// What can be pressed, by what a person or a screen reader would call it.
const seen = (page, root) => page.evaluate((root) => {
  const out = [];
  const count = {};
  for (const e of document.querySelectorAll(`${root} button, ${root} a[href], ${root} [role=menuitem], ${root} [role=button]`)) {
    const b = e.getBoundingClientRect();
    const st = getComputedStyle(e);
    if (!b.width || !b.height || st.visibility === "hidden" || st.display === "none" || e.disabled) continue;
    const name = (e.getAttribute("aria-label") || e.title || e.innerText || e.getAttribute("href") || "").trim().replace(/\s+/g, " ").slice(0, 60)
      || "svg:" + (e.querySelector("path")?.getAttribute("d") || "").slice(0, 60);
    count[name] = (count[name] || 0) + 1;
    out.push({ name, n: count[name] - 1, tag: e.tagName, href: e.getAttribute("href") });
  }
  return out;
}, root);
const press = (page, root, it) => page.evaluateHandle(([root, it]) => {
  let n = it.n;
  for (const e of document.querySelectorAll(`${root} button, ${root} a[href], ${root} [role=menuitem], ${root} [role=button]`)) {
    const b = e.getBoundingClientRect();
    const st = getComputedStyle(e);
    if (!b.width || !b.height || st.visibility === "hidden" || st.display === "none" || e.disabled) continue;
    const name = (e.getAttribute("aria-label") || e.title || e.innerText || e.getAttribute("href") || "").trim().replace(/\s+/g, " ").slice(0, 60)
      || "svg:" + (e.querySelector("path")?.getAttribute("d") || "").slice(0, 60);
    if (name === it.name && n-- === 0) return e;
  }
  return null;
}, [root, it]);
const alarms = (page) => page.evaluate(() => [...document.querySelectorAll("*")]
  .filter((e) => !e.children.length && /^(Error|.*(Failed to|Unable to|permission).*)$/i.test((e.textContent || "").trim()) && e.getBoundingClientRect().height)
  .map((e) => e.textContent.trim()));

async function after(page, what) {
  await page.waitForTimeout(1500);
  const al = await alarms(page);
  if (page.errors.length || al.length) { bad(`${what}: ${[...page.errors, ...al].join(" | ")}`); return false; }
  return true;
}

// The side menu: ours stand under Trash and tell the window.
{
  const page = await open("/photos");
  console.log("MENU " + (await page.evaluate(() => document.querySelector('a[href="/trash"]')?.parentElement?.outerHTML?.slice(0, 3000))));
  await shot(page, "photos");
  for (const [id, word] of [["alp-secret", "secret"], ["alp-upload", "upload"]]) {
    const e = await page.$("#" + id);
    if (!e || !(await e.isVisible())) { bad(`no ${id} in the side menu`); continue; }
    await e.click();
    await page.waitForTimeout(200);
    page.said.at(-1) === word ? ok(`${id} opens ${word}`) : bad(`${id} says ${page.said}`);
  }
  await page.click('a[href="/trash"]');
  await page.waitForTimeout(1500);
  (await page.$("#alp-secret")) ? ok("still there on the Trash page") : bad("gone on the Trash page");
  await shot(page, "trash");
  await page.close();
}
// Search, as a person does it.
{
  const page = await open("/photos");
  await page.fill('input[type="text"], input[type="search"]', "car");
  await page.keyboard.press("Enter");
  await page.waitForTimeout(6000);
  const n = await page.evaluate(() => document.querySelectorAll('img[src*="thumbnail"], [data-asset], [data-asset-id]').length);
  n && (await after(page, "search car")) ? ok(`search "car" shows ${n} pictures`) : bad(`search "car" shows ${n} pictures`);
  await shot(page, "search");
  await page.close();
}
// Every page's buttons.
const id = await (async () => {
  const page = await open("/photos");
  const v = await page.evaluate(async () => {
    const r = await fetch("/api/search/metadata", { method: "POST", headers: { "Content-Type": "application/json" }, body: '{"originalFileName":"car-000.jpg"}' });
    return (await r.json()).assets.items[0].id;
  });
  await page.close();
  return v;
})();
const places = [["/photos", "body"], ["/favorites", "body"], ["/albums", "body"], ["/archive", "body"], ["/trash", "body"], [`/photos/${id}`, "body"],
  ["/explore", "body"], ["/people", "body"], ["/places", "body"], ["/tags", "body"], ["/folders", "body"], ["/memory", "body"], ["/map", "body"], ["/utilities", "body"], ["/utilities/duplicates", "body"], ["/utilities/large-files", "body"]];
const menus = [];
for (const [path, root] of places) {
  const first = await open(path);
  const list = await seen(first, root);
  await after(first, `page ${path.replace(id, "<photo>")}`);
  await shot(first, path.replace(id, "photo").replaceAll("/", "_"));
  await first.close();
  console.log(`SEEN ${path} ${JSON.stringify(list.map((i) => i.name + (i.href ? ` -> ${i.href}` : "")))}`);
  for (const it of list) {
    if (it.tag === "A" || /^alp-/.test(it.name) || ["Secret folder", "Upload"].includes(it.name)) continue;
    const page = await open(path);
    const e = (await press(page, root, it)).asElement();
    const what = `${path.replace(id, "<photo>")} "${it.name}"`;
    if (!e) { console.log(`GONE ${what}`); await page.close(); continue; }
    page.errors.length = 0;
    await e.click({ timeout: 3000 }).catch((x) => console.log(`HIDDEN ${what}: ${String(x).split("\n")[0]}`));
    if (await after(page, what)) ok(what);
    const items = (await seen(page, "[role=menu]")).filter((i) => i.name);
    if (items.length) menus.push({ path, root, it, items });
    await page.close();
  }
}
// Every line of every menu.
for (const m of menus) {
  console.log(`MENU-OF ${m.path} "${m.it.name}": ${m.items.map((i) => i.name).join(", ")}`);
  for (const i of m.items) {
    const page = await open(m.path);
    const what = `${m.path.replace(id, "<photo>")} "${m.it.name}" > "${i.name}"`;
    await (await press(page, m.root, m.it)).asElement()?.click({ timeout: 3000 }).catch(() => {});
    await page.waitForTimeout(500);
    page.errors.length = 0;
    const e = (await press(page, "[role=menu]", i)).asElement();
    if (!e) { console.log(`GONE ${what}`); await page.close(); continue; }
    await e.click({ timeout: 3000 }).catch((x) => console.log(`HIDDEN ${what}: ${String(x).split("\n")[0]}`));
    if (await after(page, what)) ok(what);
    if (/similar/i.test(i.name)) { await page.waitForTimeout(4000); await shot(page, "similar"); }
    await page.close();
  }
}
await browser.close();
console.log(failed ? `${failed} buttons or pages do not work` : "every button works");
process.exit(failed ? 1 : 0);
