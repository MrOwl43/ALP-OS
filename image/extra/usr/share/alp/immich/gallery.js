// SPDX-License-Identifier: AGPL-3.0-or-later
// The console's gallery (nginx on 127.0.0.1:8412 adds this file to the web
// gallery's pages): "Secret folder" and "Upload" in the photo service's own
// side menu, under Trash (owner, 2026-12-24). Both open pages of ALP-OS on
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

  // The page draws its menu again when it goes from one page to another.
  new MutationObserver(() => { add(); hide(); dead(); }).observe(document.documentElement, { childList: true, subtree: true });
  add();

  // The gallery stays loaded while nobody looks at it, and new photos
  // come over its live line (nginx.conf, /api/socket.io/). Should that be cut:
  // while the window is out of sight the page asks how many photos there are, and loads
  // itself again when that changed. Never while someone looks at it.
  const EVERY = 30000;
  let known = null;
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
    if (known !== null && now !== known && document.hidden) {
      location.reload();
      return;
    }
    known ??= now;
  }
  look();
  setInterval(() => document.hidden && look(), EVERY);
  document.addEventListener("visibilitychange", () => document.hidden && look());
})();
