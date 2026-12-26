// SPDX-License-Identifier: AGPL-3.0-or-later
// alpd's stand-in for the real screen program (screen-widths.sh): ui/live/mock.js
// behind the address the screen asks. CASE: phone (none yet), disk (one of
// two is gone, no network), failed or slow (the gallery), search (smart
// search asks about a graphics card); SCALE: the text size; PAGE: lock locks the screen.
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { createContext, runInContext } from "node:vm";

const { CASE = "phone", SCALE = "1", PAGE = "home" } = process.env;
const window = {};
const ctx = {
  window, location: { search: `?screen=${PAGE === "lock" ? "lock" : "home"}&fast=1` }, document: { write() {} },
  URLSearchParams, setTimeout, setInterval, clearTimeout, console, encodeURIComponent,
  ApiError: class extends Error { constructor(k, m, c, s) { super(m || k); this.key = k; this.status = s; } },
};
ctx.globalThis = ctx;
createContext(ctx);
runInContext(readFileSync(new URL("../../ui/live/mock.js", import.meta.url), "utf8"), ctx);
const none = { phones: 0, photos: 0, devices: [], paired: false };
const over = { prefs: { ui_scale: Number(SCALE) }, phone: none };
if (CASE === "disk") {
  over.archive = { missing_disks: ["WDC WD20EZBX-00AYRA0 (2.0 TB)"], health: "bad", safety: { disks: "mirror" } };
  over.network = { online: false, address: null };
  over.status = { level: "now", message: "One of the two disks of your ALP-Archive is not connected. New photos are not saved until it is back." };
}
if (CASE === "failed") over.immich = { state: "failed", gallery_url: null };
if (CASE === "slow") over.immich = { state: "starting", stuck: true, gallery_url: null };
const search = { available: true, model: "small", on: true, phase: "waiting", wait: "card3.wait.offer", done: 112640, total: 212640 };
if (CASE === "search") {
  over.search = search;
  over.gpu = { name: "NVIDIA GeForce RTX 3050 Laptop GPU", needs_driver: true, phase: "offer", note: true, download_bytes: 498000000 };
}
const merge = (a, b) => {
  for (const [k, v] of Object.entries(b)) a[k] = v && typeof v === "object" && !Array.isArray(v) && a[k] ? merge(a[k], v) : v;
  return a;
};
createServer((rq, rs) => {
  let body = "";
  rq.on("data", (d) => (body += d)).on("end", async () => {
    const path = rq.url.replace("/api/v1/", "");
    let code = 200;
    let out;
    try {
      if (CASE === "search" && path === "live/ml/status") out = search;
      else out = await window.MockApi.call(rq.method, path, body ? JSON.parse(body) : {}, {});
      if (CASE === "search" && path === "live/state") out.features.push("smart_search");
      if (path.split("?")[0] === "live/state") out = merge(JSON.parse(JSON.stringify(out)), over);
    } catch (e) {
      code = e.status || 500;
      out = { error: { key: e.key || "x", message: e.message || String(e) } };
    }
    const s = JSON.stringify(out ?? {});
    rs.writeHead(code, { "content-type": "application/json", "content-length": Buffer.byteLength(s), connection: "close" });
    rs.end(s);
  });
}).listen(8411, "127.0.0.1");
