// SPDX-License-Identifier: AGPL-3.0-or-later
// T-GALLERY-01, the pages (see t-gallery-01.sh): every button a person sees
// in the console's gallery is pressed once, in a page opened for it alone.
// A button fails when the photo service, nginx or alpd refuses its request,
// or the page shows an error. So a button is there and works, or gallery.css
// hides it.
import { readFileSync, writeFileSync } from "node:fs";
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
// Only what a person sees: a closed menu's lines are in the page too.
const WHAT = ["button", "a[href]", "[role=menuitem]", "[role=button]"];
function pick([what, root, it]) {
  const out = [];
  const count = {};
  for (const e of document.querySelectorAll(what.map((w) => `${root} ${w}`).join(","))) {
    if (e.disabled || !e.checkVisibility({ opacityProperty: true, visibilityProperty: true }) || e.closest("[inert]")) continue;
    let b = e.getBoundingClientRect();
    if (!b.width || !b.height) continue;
    if (b.bottom < 0 || b.top > innerHeight) { e.scrollIntoView({ block: "center" }); b = e.getBoundingClientRect(); }
    const at = document.elementFromPoint(b.x + b.width / 2, b.y + b.height / 2);
    if (!at || !(e.contains(at) || at.contains(e))) continue;
    const d = e.querySelector("path")?.getAttribute("d") || "";
    const name = (e.getAttribute("aria-label") || e.title || e.innerText || e.getAttribute("href") || "").trim().replace(/\s+/g, " ").slice(0, 60) || "svg:" + d.slice(0, 60);
    count[name] = (count[name] || 0) + 1;
    if (it && name === it.name && count[name] - 1 === it.n) return e;
    out.push({ name, n: count[name] - 1, tag: e.tagName, href: e.getAttribute("href"), d: d.slice(0, 80), line: e.matches("[role=menuitem]") });
  }
  return it ? null : out;
}
const seen = (page, root) => page.evaluate(pick, [WHAT, root, null]);
const press = (page, root, it) => page.evaluateHandle(pick, [WHAT, root, it]);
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
// A part of the page does not load (the photo service was away): the window
// is told, so that it shows its own page instead of the photo service's.
{
  const page = await open("/photos");
  await page.route("**/_app/immutable/**", (r) => r.fulfill({ status: 502, body: "" }));
  await page.reload().catch(() => {});
  await page.waitForTimeout(2000);
  if (!page.said.includes("broken")) {
    await page.unroute("**/_app/immutable/**");
    await page.goto(G + "/photos");
    await page.waitForTimeout(1500);
    await page.route("**/_app/immutable/nodes/**", (r) => r.fulfill({ status: 502, body: "" }));
    await page.evaluate(() => document.querySelector('a[href="/albums"]')?.click());
    await page.waitForTimeout(2500);
  }
  page.said.includes("broken") ? ok("a page that did not load says so") : bad(`a page that did not load says nothing: ${await page.evaluate(() => document.body.innerText.slice(0, 300))}`);
  await shot(page, "broken");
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
// Back from a photo stands where the person was, and the X in the box ends the
// search. A low window, so that few photos are enough to scroll.
{
  const page = await open("/photos");
  await page.setViewportSize({ width: 900, height: 320 });
  const at = () => page.evaluate(() => [location.pathname + location.search, Math.round(scrollY), document.getElementById("main-search-bar")?.value]);
  const found = "/search?query=" + encodeURIComponent('{"originalFileName":".jpg"}');
  await page.evaluate((h) => { const a = document.createElement("a"); a.href = h; document.body.append(a); a.click(); a.remove(); }, found);
  await page.waitForTimeout(3000);
  const down = async () => {
    await page.evaluate(() => scrollTo(0, 400));
    await page.waitForTimeout(600);
    return (await at())[1];
  };
  for (const [how, leave] of [["Escape", () => page.keyboard.press("Escape")], ["the arrow", () => page.click('button[aria-label="Go back"]')], ["the browser's back", () => page.goBack()]]) {
    const was = await down();
    await page.mouse.click(300, 200);
    await page.waitForTimeout(1500);
    const [photo] = await at();
    await leave();
    await page.waitForTimeout(1500);
    const [url, y] = await at();
    was > 100 && photo.includes("/photos/") && url.startsWith("/search?") && Math.abs(y - was) < 5 ? ok(`back with ${how} stands at ${y}`) : bad(`back with ${how}: from ${was} by ${photo} to ${url} at ${y}`);
  }
  await page.evaluate(() => scrollTo(0, 0));
  await page.click('button[aria-label="Clear"]');
  await page.waitForTimeout(1500);
  let [url, , typed] = await at();
  url === "/photos" && typed === "" ? ok("the X ends the search") : bad(`the X leads to ${url} with "${typed}"`);
  await page.fill("#main-search-bar", "car");
  await page.keyboard.press("Enter");
  await page.waitForTimeout(3000);
  await page.click('button[aria-label="Go back"], button[aria-label="Close"]').catch(() => {});
  await page.waitForTimeout(1500);
  [url, , typed] = await at();
  !url.startsWith("/search") && typed === "" ? ok("a search that was left leaves no words") : bad(`after the search: ${url} with "${typed}"`);
  await after(page, "back in a search");
  await page.close();
}
// What the page says while smart search is off, not begun or not done.
{
  const say = (o) => writeFileSync(process.env.SAID, JSON.stringify({ state: "all", done: 9, total: 9, stopped: false, failed: false, ...o }));
  const text = (page) => page.evaluate(() => document.getElementById("alp-search")?.innerText.replace(/\s+/g, " ") || "");
  const at = "/search?query=" + encodeURIComponent('{"query":"car"}');
  say({ state: "some", done: 4812, total: 12640, stopped: true });
  let page = await open(at);
  let t = await text(page);
  t === "Searched 4,812 of 12,640 photos so far. The scan is stopped. Open Settings" ? ok(t) : bad(`the line of a search says "${t}"`);
  await shot(page, "search-some");
  await page.click("#alp-search button");
  await page.waitForTimeout(300);
  page.said.at(-1) === "search" ? ok("it opens Settings") : bad(`it says ${page.said}`);
  await page.close();
  say({ state: "off", done: null, total: null });
  page = await open(at);
  t = await text(page);
  t.startsWith("Smart search is off") ? ok(t) : bad(`a search without smart search says "${t}"`);
  const covered = await page.evaluate(() => {
    const b = document.querySelector('#alp-search').getBoundingClientRect();
    return document.elementFromPoint(b.x + 40, b.y + b.height - 40)?.id === "alp-search" && !!document.querySelector("#dashboard-navbar, input")?.checkVisibility();
  });
  covered || bad("the words do not stand in front of the photos");
  await shot(page, "search-off");
  await page.click("#alp-search button:not(.main)");
  await page.waitForTimeout(4000);
  const q = await page.evaluate(() => new URLSearchParams(location.search).get("query"));
  const n = await page.evaluate(() => {
    // A photo is an element with its picture in it: counted once.
    const one = '[data-asset], [data-asset-id], img[src*="thumbnail"]';
    return [...document.querySelectorAll(one)].filter((e) => !e.parentElement.closest(one)).length;
  });
  q === '{"originalFileName":"car"}' && n === 4 && !(await text(page)) && (await after(page, "search by name")) ? ok(`by file name: ${n} photos`) : bad(`by file name: ${q}, ${n} photos, "${await text(page)}"`);
  await shot(page, "search-name");
  await page.close();
  // It has begun by the time the person looks again.
  say({ state: "none", done: 0, total: 9 });
  page = await open(at);
  t = await text(page);
  t.startsWith("Smart search is not ready yet") ? ok(t) : bad(`a search before the first photo says "${t}"`);
  await shot(page, "search-none");
  say({});
  await page.waitForTimeout(14000);
  (await text(page)) ? bad(`it still says "${await text(page)}"`) : ok("the words go when it can search");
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
// Whole tasks, to their end, asked of the photo service afterwards.
const api = (page, path, body, method) => page.evaluate(async ([path, body, method]) => {
  const r = await fetch("/api" + path, body ? { method: method || "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) } : {});
  const s = await r.text();
  try { return JSON.parse(s); } catch { return s; }
}, [path, body, method]);
const names = async (page, root = "body") => (await seen(page, root)).map((i) => i.name).join(" | ");
async function hit(page, name, root = "body") {
  for (let i = 0; i < 20; i++) {
    const list = await seen(page, root);
    const it = list.find((x) => (name instanceof RegExp ? name.test(x.name) : x.name === name));
    const e = it && (await press(page, root, it)).asElement();
    if (e) { await e.click({ timeout: 3000 }); await page.waitForTimeout(700); return it.name; }
    await page.waitForTimeout(250);
  }
  throw new Error(`no "${name}" among: ${await names(page, root)}`);
}
async function task(what, path, f) {
  const page = await open(path);
  try {
    const said = await f(page);
    if (said === false) bad(`task ${what}: not done`);
    else if (await after(page, `task ${what}`)) ok(`task ${what}${said ? ": " + said : ""}`);
  } catch (x) {
    bad(`task ${what}: ${String(x.message || x).split("\n")[0].slice(0, 700)} | ${page.errors.join(" | ")}`);
    await shot(page, "bad-" + what.replaceAll(" ", "-"));
  }
  await page.close();
}
const byName = async (n) => {
  const page = await open("/photos");
  const v = (await api(page, "/search/metadata", { originalFileName: n })).assets.items[0].id;
  await page.close();
  return v;
};
const dog = await byName("dog-000.jpg");
const sea = await byName("beach-000.jpg");
await task("favorite", `/photos/${dog}`, async (page) => {
  await hit(page, "Favorite");
  return (await api(page, `/assets/${dog}`)).isFavorite;
});
await task("favorite is on its page", "/favorites", async (page) => {
  const n = await page.evaluate(() => document.querySelectorAll('img[src*="thumbnail"]').length);
  return n >= 1 && `${n}`;
});
await task("archive", `/photos/${sea}`, async (page) => {
  await hit(page, "More");
  await hit(page, "Archive", "[role=menu]");
  return (await api(page, `/assets/${sea}`)).visibility === "archive";
});
await task("take out of the archive", `/photos/${sea}`, async (page) => {
  await hit(page, "More");
  await hit(page, /^Unarchive$/, "[role=menu]");
  return (await api(page, `/assets/${sea}`)).visibility === "timeline";
});
await task("rotate and save", `/photos/${dog}`, async (page) => {
  await hit(page, "Editor");
  console.log("EDITOR " + (await names(page)));
  await shot(page, "editor");
  await hit(page, /rotate.*(right|90)|90/i);
  await hit(page, /^save$/i);
  await page.waitForTimeout(5000);
  const still = (await seen(page, "body")).some((i) => /^save$/i.test(i.name));
  if (still || (await alarms(page)).length) throw new Error(`the editor does not finish: ${(await alarms(page)).join(" | ")}`);
  console.log("EDITOR after " + (await names(page)));
  await shot(page, "editor-after");
  const e = await api(page, `/assets/${dog}/edits`);
  return JSON.stringify(e).includes("rotate") && JSON.stringify(e).slice(0, 200);
});
await task("description", `/photos/${dog}`, async (page) => {
  await hit(page, "Info");
  await page.waitForTimeout(800);
  console.log("INFO " + (await names(page)));
  await shot(page, "info");
  const f = page.locator("textarea").first();
  await f.fill("A good dog");
  await f.blur();
  await page.waitForTimeout(1500);
  return (await api(page, `/assets/${dog}`)).exifInfo.description === "A good dog";
});
await task("new album", "/albums", async (page) => {
  await hit(page, "Create album");
  await page.waitForTimeout(1500);
  console.log(`ALBUM ${page.url()} ` + (await names(page)));
  await shot(page, "album");
  await page.locator("textarea, input[type=text]").first().fill("Summer");
  await page.keyboard.press("Enter");
  await page.waitForTimeout(1500);
  return (await api(page, "/albums")).some((a) => a.albumName === "Summer");
});
await task("add to the album", `/photos/${dog}`, async (page) => {
  await hit(page, "More");
  await hit(page, "Add to album", "[role=menu]");
  await page.waitForTimeout(1500);
  console.log("ADD " + (await names(page)));
  await shot(page, "add");
  await hit(page, /Summer/);
  await page.waitForTimeout(500);
  if (/Add to album/.test(await names(page, "[role=dialog], dialog").catch(() => ""))) await hit(page, /^Add to album/, "[role=dialog], dialog").catch(() => {});
  await page.waitForTimeout(1500);
  const a = (await api(page, "/albums")).find((x) => x.albumName === "Summer");
  return a?.assetCount === 1;
});
await task("a new photo shows by itself", "/photos", async (page) => {
  const f = new FormData();
  const when = new Date().toISOString();
  for (const [k, v] of Object.entries({ deviceAssetId: "late", deviceId: "test", filename: "late.jpg", fileCreatedAt: when, fileModifiedAt: when })) f.set(k, v);
  f.set("assetData", new Blob([readFileSync(process.env.LATE)]), "late.jpg");
  const r = await fetch("http://127.0.0.1:2283/api/assets", { method: "POST", headers: { "x-api-key": process.env.KEY }, body: f });
  if (!r.ok) throw new Error(`upload ${r.status}`);
  const it = (await r.json()).id;
  for (let i = 0; i < 40; i++) {
    await page.waitForTimeout(500);
    if (await page.$(`img[src*="${it}"]`)) return `${(i + 1) / 2} s`;
  }
  return false;
});
await task("slide show", `/photos/${dog}`, async (page) => {
  await hit(page, "More");
  await hit(page, "Slideshow", "[role=menu]");
  await page.waitForTimeout(7000);
  await shot(page, "slideshow");
  return page.url().includes(dog) ? false : "goes on by itself";
});
// Photos ticked on the page of all photos: every button of that bar.
async function tick(page) {
  const boxes = page.locator('[role="checkbox"]');
  for (let i = 0; i < 2; i++) {
    await page.locator('img[src*="thumbnail"]').nth(i).hover();
    await page.waitForTimeout(300);
    await boxes.nth(i).click({ timeout: 3000 });
    await page.waitForTimeout(300);
  }
}
{
  const page = await open("/photos");
  let bar = [];
  await tick(page).catch((x) => bad(`photos cannot be ticked: ${String(x).split("\n")[0]}`));
  bar = (await seen(page, "body")).filter((i) => i.tag !== "A");
  console.log(`TICKED ${bar.map((i) => `${i.name} [${i.d}]`).join(" | ")}`);
  await shot(page, "ticked");
  await page.close();
  for (const it of bar) {
    if (it.n > 0 || /^svg:/.test(it.name)) continue;
    const page = await open("/photos");
    const what = `ticked "${it.name}"`;
    await tick(page).catch(() => {});
    page.errors.length = 0;
    const e = (await press(page, "body", it)).asElement();
    await e?.click({ timeout: 3000 }).catch((x) => page.errors.push(`cannot be pressed: ${String(x).split("\n")[0]}`));
    if (await after(page, what)) ok(what);
    const items = it.name === "Menu" ? await seen(page, "[role=menu]") : [];
    if (items.length) console.log(`MENU-OF ${what}: ${items.map((i) => `${i.name} [${i.d}]`).join(", ")}`);
    await page.close();
    for (const i of items) {
      const page = await open("/photos");
      await tick(page).catch(() => {});
      await (await press(page, "body", it)).asElement()?.click({ timeout: 3000 }).catch(() => {});
      await page.waitForTimeout(500);
      page.errors.length = 0;
      const m = (await press(page, "[role=menu]", i)).asElement();
      await m?.click({ timeout: 3000 }).catch((x) => page.errors.push(`cannot be pressed: ${String(x).split("\n")[0]}`));
      if (await after(page, `${what} > "${i.name}"`)) ok(`${what} > "${i.name}"`);
      await page.close();
    }
  }
}
const album = await (async () => {
  const page = await open("/albums");
  const v = (await api(page, "/albums")).find((a) => a.albumName === "Summer")?.id;
  await page.close();
  return v;
})();
// People, as ALP-OS makes them (crates/alp-faces/src/immich.rs).
const people = [];
await task("no people yet", "/photos", async (page) => !(await page.locator('a[href="/people"]').first().isVisible()));
await task("make people", "/photos", async (page) => {
  for (const [name, photos] of [["Dana", ["dog-000.jpg", "dog-001.jpg"]], ["Dana B", ["beach-000.jpg"]]]) {
    const who = (await api(page, "/people", { name })).id;
    people.push(who);
    for (const n of photos) {
      const assetId = (await api(page, "/search/metadata", { originalFileName: n })).assets.items[0].id;
      const said = await api(page, "/faces", { assetId, personId: who, imageWidth: 1000, imageHeight: 750, x: 300, y: 200, width: 200, height: 200 });
      if (said) return false;
    }
    for (let i = 0; i < 40; i++) {
      if (await page.evaluate((id) => fetch(`/api/people/${id}/thumbnail`).then((r) => r.ok), who)) break;
      await page.waitForTimeout(500);
    }
  }
  page.errors.length = 0;
  return people.join(" ");
});
await task("people in the side menu", "/photos", async (page) => {
  await page.locator('a[href="/people"]').first().click();
  await page.waitForTimeout(1500);
  await shot(page, "people");
  return new URL(page.url()).pathname === "/people" && (await page.locator(`a[href^="/people/${people[0]}"]`).count()) > 0;
});
for (const [what, keys] of [["mouse", false], ["keyboard", true]]) {
  await task(`Enter searches for a person, ${what}`, "/photos", async (page) => {
    await page.click("#main-search-bar");
    await hit(page, "People", 'form[role="search"]');
    const one = page.locator("#people-selection button:has(img)").first();
    await one.waitFor();
    if (keys) {
      await one.focus();
      await page.keyboard.press("Enter");
    } else await one.click();
    await page.waitForTimeout(400);
    await shot(page, "search-person");
    if (new URL(page.url()).pathname === "/search") return false;
    await page.keyboard.press("Enter");
    await page.waitForTimeout(3000);
    const q = JSON.parse(new URL(page.url()).searchParams.get("query") || "{}");
    const n = await page.evaluate(() => document.querySelectorAll("[data-asset], [data-asset-id]").length);
    return q.personIds?.length === 1 && n > 0 && `${n} photos`;
  });
}
// The pages a person can get to, and the search box with the cursor in it.
const box = async (page) => { await page.locator('input[type="text"], input[type="search"]').first().click(); await page.waitForTimeout(600); };
const places = [["/photos"], ["/photos", box], ["/favorites"], ["/albums"], [`/albums/${album}`], ["/archive"], ["/trash"], [`/photos/${id}`],
  ["/search?query=%7B%22query%22%3A%22car%22%7D"], ["/explore"], ["/people"], [`/people/${people[0]}`]];
const root = "body";
const OPENS = /^(More|Menu|Album options)$/;
const menus = [];
for (const [path, prep] of places) {
  const enter = async () => { const page = await open(path); if (prep) await prep(page); return page; };
  const say = path.replace(id, "<photo>").replace(album, "<album>") + (prep ? " (search box)" : "");
  const first = await enter();
  const list = (await seen(first, root)).filter((i) => !i.line);
  await after(first, `page ${say}`);
  await shot(first, say.replace(/[^a-z]+/g, "_"));
  await first.close();
  console.log(`SEEN ${say} ${JSON.stringify(list.map((i) => i.name + (i.href ? ` -> ${i.href}` : "")))}`);
  for (const it of list) {
    // Many photos in a row are the same button.
    if (it.n > 1) continue;
    if (it.tag === "A" || /^alp-/.test(it.name) || ["Secret folder", "Upload"].includes(it.name)) continue;
    const page = await enter();
    const e = (await press(page, root, it)).asElement();
    const what = `${say} "${it.name}"`;
    if (!e) { bad(`${what}: not there the second time`); await page.close(); continue; }
    page.errors.length = 0;
    await e.click({ timeout: 3000 }).catch((x) => page.errors.push(`cannot be pressed: ${String(x).split("\n")[0]}`));
    if (await after(page, what)) ok(what);
    if (OPENS.test(it.name)) menus.push({ enter, say, it, items: await seen(page, "[role=menu]") });
    await page.close();
  }
}
// Every line of every menu.
for (const m of menus) {
  console.log(`MENU-OF ${m.say} "${m.it.name}": ${m.items.map((i) => `${i.name} [${i.d}]`).join(", ")}`);
  if (!m.items.length) bad(`${m.say} "${m.it.name}": opens nothing`);
  for (const i of m.items) {
    const page = await m.enter();
    const what = `${m.say} "${m.it.name}" > "${i.name}"`;
    try {
      await hit(page, m.it.name);
      page.errors.length = 0;
      await hit(page, i.name, "[role=menu]");
      if (await after(page, what)) ok(what);
    } catch (x) {
      bad(`${what}: ${String(x.message || x).split("\n")[0].slice(0, 400)}`);
    }
    if (i.name === "Options") await shot(page, "album_options");
    if (i.name === "Options" && (await seen(page, "body")).some((b) => /add user/i.test(b.name))) bad(`${what}: "Add user" is there`);
    // The next lines are those of a photo that is not archived.
    if (/archive$/i.test(i.name)) {
      const code = await page.evaluate((id) => fetch(`/api/assets/${id}`, { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify({ visibility: "timeline" }) }).then((r) => r.status), id);
      if (code !== 200) bad(`${what}: not taken back (${code})`);
    }
    if (/similar/i.test(i.name)) { await page.waitForTimeout(4000); await shot(page, "similar"); }
    await page.close();
  }
}
// Two people are one: the name of the first stays.
// Another person's name, and yes: the same person (owner, 2026-12-28).
await task("merge two people", `/people/${people[1]}`, async (page) => {
  await hit(page, "Edit name");
  await page.keyboard.press("Control+A");
  await page.keyboard.type("Dana", { delay: 60 });
  await page.waitForTimeout(1000);
  await shot(page, "same-name");
  await page.keyboard.press("Enter");
  await page.waitForTimeout(1200);
  await shot(page, "same-person");
  await hit(page, "Yes", '[role="dialog"]');
  await page.waitForTimeout(1500);
  await shot(page, "one-person");
  const all = (await api(page, "/people?withHidden=true")).people;
  return all.length === 1 && all[0].id === people[0] && (await api(page, `/people/${people[0]}/statistics`)).assets === 3;
});
await browser.close();
console.log(failed ? `${failed} buttons or pages do not work` : "every button works");
process.exit(failed ? 1 : 0);
