// SPDX-License-Identifier: AGPL-3.0-or-later
// Draws the pictures of the loading screen (Plymouth, ADR 0075) as in the
// approved demo, in four sizes (screens of about 768, 1080, 1440 and 2160
// lines). Run from the repository root (needs Playwright and the Inter and
// DejaVu Sans Mono fonts) with the demo's icon file, which defines ALPIcons:
//   node tools/make-bootload-art.mjs <icons.js> image/bootload/art
// The PNG files are committed. The loading screen has no text engine: the
// words are pictures, and the details are put together from glyphs*.png.
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
const require = createRequire(import.meta.url);
const { chromium } = require('playwright');

const [iconsJs, out] = process.argv.slice(2);
if (!out) { console.error('usage: make-bootload-art.mjs <icons.js> <out-dir>'); process.exit(2); }
// The same characters, in the same order, as CHARS in alp.script.
const CHARS = ' .0123456789[]()-ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz';
const b = await chromium.launch();
for (const [dir, scale] of [['1', 1], ['1.5', 1.5], ['2', 2], ['3', 3]]) {
  fs.mkdirSync(path.join(out, dir), { recursive: true });
  const p = await b.newPage({ deviceScaleFactor: scale });
  await p.setContent(`<html><head><style>*{box-sizing:border-box;margin:0}
body{font-family:Inter,sans-serif;color:#33363c;background:transparent}
svg{display:block;width:100%;height:100%}
.dd{width:640px;border:1px solid #d9dce1;border-radius:14px;background:#fff;overflow:hidden}
.dd h4{display:flex;justify-content:space-between;align-items:center;padding:0 18px;height:44px;font-size:16px;font-weight:700}
.dd h4 em{font-style:normal;font-weight:600;color:#7a7f87;font-size:14px}
.dd div{border-top:1px solid #e6e8eb;height:190px;background:#fafbfc}
.m{font:13px/20px 'DejaVu Sans Mono',monospace;color:#4a4f57;white-space:pre;display:flex}
.m i{font-style:normal;width:8px;height:20px;flex:none}</style></head><body><div id="r"></div></body></html>`);
  await p.addScriptTag({ content: fs.readFileSync(iconsJs, 'utf8') + ';window.ALPIcons=ALPIcons;' });
  const shot = async (name, w, h, html) => {
    await p.setViewportSize({ width: w, height: h });
    const cut = await p.evaluate(async (t) => {
      const r = document.getElementById('r');
      r.innerHTML = t;
      r.querySelectorAll('[data-i]').forEach((e) => { e.innerHTML = window.ALPIcons.svg(e.dataset.i); });
      await document.fonts.ready;
      if (!document.fonts.check('24px Inter') || !document.fonts.check("13px 'DejaVu Sans Mono'")) return 'font';
      return document.documentElement.scrollWidth > innerWidth || document.documentElement.scrollHeight > innerHeight;
    }, html);
    if (cut) throw new Error(`${name}: something does not fit (${cut})`);
    await p.screenshot({ path: path.join(out, dir, name), omitBackground: true, clip: { x: 0, y: 0, width: w, height: h } });
  };
  for (const n of [150, 110]) await shot(`logo${n}.png`, n, n, `<div data-i="alp" style="width:${n}px;height:${n}px"></div>`);
  await shot('title.png', 320, 32, '<div style="font-size:24px;font-weight:700;line-height:32px;text-align:center;white-space:nowrap">Starting ALP-OS…</div>');
  for (const [n, c] of [['track', '#e6e8eb'], ['fill', '#0071e3']])
    await shot(`${n}.png`, 420, 8, `<div style="width:420px;height:8px;border-radius:4px;background:${c}"></div>`);
  await shot('closed.png', 640, 46, '<div class="dd"><h4><span>▸ Show details</span><em>D</em></h4></div>');
  await shot('open.png', 640, 236, '<div class="dd"><h4><span>▾ Hide details</span><em>D</em></h4><div></div></div>');
  const row = (style) => `<div class="m" style="${style}">${[...CHARS].map((c) => `<i>${c}</i>`).join('')}</div>`;
  await shot('glyphs.png', 8 * CHARS.length, 20, row(''));
  await shot('glyphs-ok.png', 8 * CHARS.length, 20, row('color:#1e8e3e;font-weight:700'));
  // A start that failed (ADR 0090).
  const big = (t) => `<div style="font-size:27px;font-weight:700;line-height:40px;text-align:center;white-space:nowrap;color:#2d3036">${t}</div>`;
  const small = (t) => `<div style="font-size:18px;line-height:29px;text-align:center;color:#5b616b">${t}</div>`;
  await shot('failed.png', 900, 40, big('ALP-OS could not start'));
  await shot('failed3.png', 900, 40, big('ALP-OS could not start after 3 tries'));
  for (const n of [1, 2, 3])
    await shot(`try${n}.png`, 900, 87, small(`It will try again by itself in 30 seconds. Try ${n} of 3.`));
  await shot('help.png', 900, 87, small('Switch the computer off, check that its disks and cables are connected well, then switch it on again.<br>If this page comes back, start from the ALP-OS USB stick.'));
  await p.close();
}
await b.close();
