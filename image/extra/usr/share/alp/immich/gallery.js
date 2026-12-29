// SPDX-License-Identifier: AGPL-3.0-or-later
// The console's gallery (nginx on 127.0.0.1:8412 adds this file to the web
// gallery's pages): "Secret folder" and "Upload" in the photo service's own
// side menu, under Trash (owner, 2026-12-24), and what a search can find so far. All open pages of ALP-OS on
// the main screen: a press only says so to the window around this page
// (crates/alp-screen/src/gallery.rs). Nothing of the Secret folder is ever here.
(() => {
  "use strict";
  const ITEMS = [
    { id: "alp-secret", say: "secret", text: "Secret folder", // files3.secret
      icon: "M12 17a2 2 0 0 0 2-2 2 2 0 0 0-2-2 2 2 0 0 0-2 2 2 2 0 0 0 2 2m6-9a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V10a2 2 0 0 1 2-2h1V6a5 5 0 0 1 10 0v2h1m-6-5a3 3 0 0 0-3 3v2h6V6a3 3 0 0 0-3-3Z" },
    { id: "alp-upload", say: "upload", text: "Upload", // gallery.upload
      icon: "M9 16v-6H5l7-7 7 7h-4v6H9m-4 4v-2h14v2H5Z" },
  ];
  const tell = (word) => window.webkit?.messageHandlers?.alp?.postMessage(word);

  // A row like the one it is copied from, with our icon, words and press.
  function row(from, item) {
    const el = from.cloneNode(true);
    const a = el.matches("a") ? el : el.querySelector("a");
    a.id = item.id;
    a.setAttribute("href", "#");
    a.removeAttribute("aria-current");
    a.setAttribute("role", "button");
    a.querySelectorAll("svg path").forEach((p, i) => (i ? p.remove() : p.setAttribute("d", item.icon)));
    a.querySelectorAll("svg title, svg desc").forEach((t) => t.remove());
    a.querySelector("svg")?.removeAttribute("aria-label");
    const words = document.createTreeWalker(a, NodeFilter.SHOW_TEXT);
    let set = false;
    for (let t; (t = words.nextNode()); ) {
      if (!t.data.trim()) continue;
      t.data = set ? "" : item.text;
      set = true;
    }
    a.setAttribute("aria-label", item.text);
    a.removeAttribute("title");
    // Before the page's own router sees it.
    a.addEventListener("click", (e) => { e.preventDefault(); e.stopImmediatePropagation(); tell(item.say); }, true);
    return el;
  }

  function add() {
    if (document.getElementById(ITEMS[0].id)) return;
    let trash = [...document.querySelectorAll('a[href="/trash"]')].find((a) => a.querySelector("svg"));
    if (!trash) return;
    // The whole row, when the link stands alone in it.
    while (trash.parentElement && trash.parentElement.children.length === 1) trash = trash.parentElement;
    // The Trash page itself marks its row; a copy must look like the others.
    const here = trash.querySelector("[aria-current]") || trash.matches("[aria-current]");
    const plain = here ? [...trash.parentElement.children].find((c) =>
      c !== trash && c.tagName === trash.tagName && !c.querySelector("[aria-current]") && !c.matches("[aria-current]")
      && (c.matches("a") || c.querySelector("a")) && c.querySelector("svg")) : trash;
    let at = trash;
    for (const item of ITEMS) {
      const el = row(plain || trash, item);
      at.after(el);
      at = el;
    }
  }

  // An album's options offer to add another account: there is only the
  // family's, so the button leads nowhere.
  function hide() {
    for (const b of document.querySelectorAll('[role="dialog"] button, dialog button')) {
      if (b.textContent.trim() === "Add user") b.style.display = "none";
    }
  }

  // A part of the page could not be loaded (the photo service was not there
  // for a moment): the photo service shows its own error with links that lead
  // nowhere here. The window shows our page instead and loads this one again.
  // Only an error page is this short.
  let broken = false;
  function dead() {
    if (broken || document.querySelectorAll("img, a").length > 12) return;
    if (!/module script failed|dynamically imported module/i.test(document.body?.textContent || "")) return;
    broken = true;
    tell("broken");
  }

  // A search by what is in the photos finds only what smart search has looked
  // at. The page itself says nothing about that: while it is off, or before the
  // first photo, our words stand where the photos would be, and until all are
  // looked at a line says how many were (owner, 2026-12-26, demo 0.45).
  // The words are those of ui/live/i18n/en.json, search4.* .
  const SAY = {
    off: ["Smart search is off", "It finds photos by what is in them. You can turn it on in Settings, or search by file name now.", "Turn it on in Settings"],
    none: ["Smart search is not ready yet", "It has not looked at any photo yet.", "See how far it is"],
    stopped: ["Smart search is not ready yet", "The scan was stopped before it looked at any photo. Start it in Settings, or search by file name now.", "See how far it is"],
    soon: "The first ones are searchable in a few minutes.",
    name: "Search by file name",
    some: "Searched {done} of {total} photos so far.",
    halted: "The scan is stopped.",
    failed: "The scan cannot go on.",
    open: "Open Settings",
  };
  const find = { words: null, told: null, drawn: "" };

  // What was typed, when the page looks by what is in the photos.
  function typed() {
    if (location.pathname !== "/search") return null;
    try {
      const q = JSON.parse(new URLSearchParams(location.search).get("query"))?.query;
      return typeof q === "string" && q.trim() ? q : null;
    } catch {
      return null;
    }
  }
  function make(tag, text, press) {
    const el = document.createElement(tag);
    el.textContent = text;
    if (press) {
      el.type = "button";
      el.addEventListener("click", press);
    }
    return el;
  }
  function draw() {
    const t = find.told;
    const kind = find.words === null || !t ? "" : { off: "off", none: t.stopped ? "stopped" : "none", some: "some" }[t.state] || "";
    const now = kind && `${kind} ${t.done} ${t.total} ${t.stopped} ${t.failed} ${t.soon} ${find.words}`;
    const old = document.getElementById("alp-search");
    if (now === find.drawn && (!now || old)) return;
    // The line stands under what was typed; that part comes a moment later.
    const chips = document.getElementById("search-chips");
    if (kind === "some" && !chips) return;
    old?.remove();
    find.drawn = now;
    if (!kind) return;
    const box = make("div", "");
    box.id = "alp-search";
    box.className = kind === "some" ? "line" : "page";
    box.setAttribute("role", "status");
    const settings = () => tell("search");
    if (kind === "some") {
      const n = (x) => x.toLocaleString("en-GB");
      const more = t.stopped ? ` ${SAY.halted}` : t.failed ? ` ${SAY.failed}` : "";
      box.append(make("span", SAY.some.replace("{done}", n(t.done)).replace("{total}", n(t.total)) + more), make("button", SAY.open, settings));
      chips.append(box);
      return;
    }
    const [title, text, main] = SAY[kind];
    // No time is promised while nothing goes on.
    const more = kind !== "none" ? "" : t.failed ? ` ${SAY.failed}` : t.soon ? ` ${SAY.soon}` : "";
    const row = make("div", "");
    const go = make("button", main, settings);
    go.className = "main";
    row.append(go, make("button", SAY.name, () => {
      location.href = "/search?query=" + encodeURIComponent(JSON.stringify({ originalFileName: find.words }));
    }));
    const inner = make("div", "");
    inner.append(make("h2", title), make("p", text + more), row);
    box.append(inner);
    document.body.append(box);
  }
  let asking = false;
  async function ask() {
    if (asking || find.words === null) return;
    asking = true;
    try {
      const r = await fetch("/alp-search", { cache: "no-store" });
      const t = r.ok ? await r.json() : null;
      const empty = (x) => x === "off" || x === "none";
      if (t && find.told && empty(find.told.state) && !empty(t.state) && t.state !== "unknown") {
        // It can find something now: the page searches again.
        location.reload();
        return;
      }
      if (t) find.told = t;
    } catch {
      // The next look asks again.
    } finally {
      asking = false;
    }
    draw();
  }
  function search() {
    // A photo is open in front of what was found: the line waits under it.
    if (IN_PHOTO.test(location.pathname)) return;
    const words = typed();
    if (words !== find.words) {
      find.words = words;
      find.told = null;
      ask();
    }
    draw();
  }
  setInterval(() => !document.hidden && find.told?.state !== "all" && ask(), 10000);
  document.addEventListener("visibilitychange", () => !document.hidden && ask());

  // Coming back to what was found lands where the person was (owner,
  // 2026-12-29). The photo service means to do that itself, but in this
  // screen's web view its scroll comes before the photos are laid out again,
  // and is lost. The same for the photos a search was started from.
  const IN_PHOTO = /^\/search\/photos\//;
  const place = { path: location.pathname, at: new Map(), back: 0, left: false, empty: false };
  // What scrolls: the page itself, or the grid of all photos.
  const scroller = () => (location.pathname === "/photos" ? document.getElementById("asset-grid") : location.pathname === "/search" ? document.scrollingElement : null);
  const key = () => (location.pathname === "/search" ? location.search : location.pathname);
  function still() {
    clearInterval(place.back);
    place.back = 0;
  }
  function back(to) {
    still();
    const [end, k] = [Date.now() + 5000, key()];
    let held = 0;
    place.back = setInterval(() => {
      if (key() !== k || Date.now() > end || held > 8) return still();
      const el = scroller();
      // As far as there are photos yet: the next ones load at the end.
      if (!el || Math.abs(el.scrollTop - to) < 2) held += el ? 1 : 0;
      else {
        held = 0;
        el.scrollTop = to;
      }
    }, 50);
  }
  // The person scrolls: that goes before.
  for (const e of ["wheel", "pointerdown", "keydown", "touchstart"]) addEventListener(e, still, { capture: true, passive: true });

  function moved() {
    const [now, old] = [location.pathname, place.path];
    if (now !== old) {
      place.path = now;
      const left = old.startsWith("/search") && !now.startsWith("/search");
      if (left) place.left = true;
      const to = place.at.get(key());
      if (to && ((now === "/search" && old !== "/photos") || (now === "/photos" && left))) back(to);
      else still();
    }
    // Every filter was taken away: this is no search any more.
    // Asked for once: adding the link below is a change of the page too.
    const empty = now === "/search" && !new URLSearchParams(location.search).get("query");
    if (empty && !place.empty) setTimeout(() => go("/photos"));
    place.empty = empty;
    // What was typed belongs to the search that was left. The photo service
    // keeps it in the box of every page.
    if (place.left && !now.startsWith("/search")) {
      const form = document.querySelector('form[role="search"]');
      if (form) {
        place.left = false;
        form.reset();
      }
    } else place.left = false;
  }
  document.addEventListener("scroll", (e) => {
    moved();
    const el = scroller();
    if (!el || place.back || (e.target !== el && e.target !== document)) return;
    place.at.set(key(), el.scrollTop);
  }, true);

  // To another page of the gallery, without loading everything again.
  function go(href) {
    const a = make("a", "");
    a.href = href;
    document.body.append(a);
    a.click();
    a.remove();
  }
  // The X in the search box ends the search. The photo service only empties
  // the box, and goes on showing what was found (owner, 2026-12-29). Other
  // filters stay.
  function clear() {
    let q = {};
    try {
      q = JSON.parse(new URLSearchParams(location.search).get("query")) || {};
    } catch {
      // Nothing to keep.
    }
    for (const k of ["query", "originalFileName", "originalPath", "description", "ocr"]) delete q[k];
    document.activeElement?.blur();
    go(Object.keys(q).length ? "/search?query=" + encodeURIComponent(JSON.stringify(q)) : "/photos");
  }
  document.addEventListener("click", (e) => {
    // Once the page itself has emptied the box: that takes the button away.
    if (location.pathname === "/search" && e.target.closest?.('form[role="search"] > div.absolute button:not([type="submit"])')) setTimeout(clear);
  }, true);

  // "People" is in the side menu once there are any: ALP-OS makes them, and
  // only while it looks for faces. There a person is named, and two that are
  // the same are merged (owner, 2026-12-28).
  async function showPeople() {
    try {
      const r = await fetch("/api/people?size=1");
      if (r.ok) document.documentElement.classList.toggle("alp-people", (await r.json()).total > 0);
    } catch {
      // The next look asks again.
    }
  }
  showPeople();
  document.addEventListener("visibilitychange", () => !document.hidden && showPeople());
  // The photo service leaves "People" out of its side menu until the account
  // asks for it. Asked once, before there are any, so that it is there then.
  async function wantPeople() {
    const at = "/api/users/me/preferences";
    try {
      const r = await fetch(at);
      if (!r.ok || (await r.json()).people?.sidebarWeb) return;
      await fetch(at, {
        method: "PUT",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ people: { sidebarWeb: true } }),
      });
    } catch {
      // The next page asks again.
    }
  }
  wantPeople();

  // Enter searches for the people that were chosen: the page's own Search
  // button stands at the end of a long list, out of sight (owner, 2026-12-28).
  // Enter on a person who was reached by the keyboard still chooses the first.
  document.addEventListener("keydown", (e) => {
    if (e.key !== "Enter" || e.isComposing || e.repeat || e.ctrlKey || e.altKey || e.metaKey || e.shiftKey) return;
    const list = document.querySelector('form[role="search"] [role="listbox"] > div');
    const people = list?.querySelector("#people-selection");
    // The mark on a chosen person.
    if (!people?.querySelector("button div.absolute.bg-primary")) return;
    const at = e.target;
    const typed = at.id === "main-search-bar" && at.value;
    const here = at === document.body || at.id === "main-search-bar" || (people.contains(at) && (at.matches("input") || at.querySelector("img")));
    if (typed || !here) return;
    const go = list.querySelector(":scope > div:last-child > button:last-child");
    if (!go) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    go.click();
  }, true);

  // The page draws its menu again when it goes from one page to another.
  new MutationObserver(() => { add(); hide(); dead(); moved(); search(); }).observe(document.documentElement, { childList: true, subtree: true });
  add();
  search();

  // The gallery stays loaded while nobody looks at it, and new photos
  // come over its live line (nginx.conf, /api/socket.io/). Should that be cut:
  // while the window is out of sight the page asks how many photos there are, and loads
  // itself again when that changed. Never while someone looks at it.
  // While a phone sends its photos the number changes all the time, and each
  // load is heavy: so only once it has stayed the same for a while.
  const EVERY = 30000;
  const QUIET = 60000;
  let known = null;
  let last = { now: null, at: 0 };
  async function count() {
    try {
      const r = await fetch("/api/timeline/buckets?visibility=timeline&withPartners=true&withStacked=true");
      return r.ok ? await r.text() : null;
    } catch {
      return null;
    }
  }
  async function look() {
    const now = await count();
    if (now === null) return;
    known ??= now;
    if (now !== last.now) last = { now, at: Date.now() };
    if (now !== known && document.hidden && Date.now() - last.at >= QUIET) location.reload();
  }
  look();
  setInterval(() => document.hidden && look(), EVERY);
  document.addEventListener("visibilitychange", () => document.hidden && look());
})();
