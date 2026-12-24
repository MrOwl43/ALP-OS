// SPDX-License-Identifier: AGPL-3.0-or-later
// Draws the boot menu's pictures (rEFInd, ADR 0065) as in the approved demo.
// rEFInd shows a name only for the selected entry, in its own font; so each
// picture carries its name. Run from the repository root (needs Playwright
// and the Inter font) with the demo's icon file, which defines ALPIcons:
//   node tools/make-refind-art.mjs <icons.js> image/refind/art
// The PNG files are committed; the image build only copies them and puts the
// version on the background (image/refind/add-menu.py).
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
const require = createRequire(import.meta.url);
const { chromium } = require('playwright');

const [iconsJs, out] = process.argv.slice(2);
if (!out) { console.error('usage: make-refind-art.mjs <icons.js> <out-dir>'); process.exit(2); }
fs.mkdirSync(out, { recursive: true });

const BIG = 152, TILE = BIG * 9 / 8; // rEFInd: the frame is 9/8 of the icon
const SMALL = 144, TOOL = SMALL * 4 / 3; // and 4/3 of a tool's icon

// rEFInd file name: icon, name, second line.
const entries = {
  'os_alp.png': ['alp', 'ALP-OS', ''],
  'os_alpmac.png': ['laptopmac', 'ALP-OS', 'older Macs'],
  'os_safe.png': ['display', 'ALP-OS', 'safe graphics'],
  'os_errors.png': ['info', 'ALP-OS', 'show start errors only'],
  'os_win.png': ['drvwin', 'Windows', 'on this computer'],
  'os_win8.png': ['drvwin', 'Windows', 'on this computer'],
  'os_mac.png': ['drvmac', 'macOS', 'on this computer'],
  'os_linux.png': ['drvlinux', 'Linux', 'on this computer'],
  'os_unknown.png': ['drvos', 'Other system', 'on this computer'],
};
const b = await chromium.launch();
const p = await b.newPage({ deviceScaleFactor: 1 });
await p.setContent(`<html><head><style>*{box-sizing:border-box;margin:0}
body{font-family:Inter,sans-serif;color:#33363c;background:transparent}
svg{width:100%;height:100%}</style></head><body><div id="r"></div></body></html>`);
await p.addScriptTag({ content: fs.readFileSync(iconsJs, 'utf8') + ';window.ALPIcons=ALPIcons;' });
async function shot(name, w, h, html, transparent = true) {
  await p.setViewportSize({ width: w, height: h });
  const cut = await p.evaluate(async (t) => {
    const r = document.getElementById('r');
    r.innerHTML = t;
    r.querySelectorAll('[data-i]').forEach((e) => { e.innerHTML = window.ALPIcons.svg(e.dataset.i); });
    await document.fonts.ready;
    return document.documentElement.scrollWidth > innerWidth || document.documentElement.scrollHeight > innerHeight
      || [...r.querySelectorAll('.fit')].some((e) => e.scrollWidth > e.clientWidth);
  }, html);
  if (cut) throw new Error(`${name}: something does not fit`);
  await p.screenshot({ path: path.join(out, name), omitBackground: transparent, clip: { x: 0, y: 0, width: w, height: h } });
}
for (const [name, [icon, title, sub]] of Object.entries(entries)) {
  await shot(name, BIG, BIG, `<div style="width:${BIG}px;height:${BIG}px;text-align:center;padding-top:6px">
    <div data-i="${icon}" style="width:88px;height:88px;margin:0 auto 8px"></div>
    <div class="fit" style="font-size:18px;font-weight:700;line-height:22px;white-space:nowrap">${title}</div>
    <div class="fit" style="font-size:13px;font-weight:600;line-height:17px;color:#6b7078;white-space:nowrap">${sub}</div></div>`);
}
await shot('func_firmware.png', SMALL, SMALL, `<div style="width:${SMALL}px;height:${SMALL}px;display:flex;align-items:center">
  <div class="fit" style="width:100%;height:52px;border-radius:26px;background:#f2f3f5;display:flex;align-items:center;justify-content:center;gap:8px;font-size:14px;font-weight:600;line-height:18px;white-space:nowrap">
  <span data-i="settings" style="width:22px;height:22px"></span><span>Reboot into<br>BIOS / UEFI</span></div></div>`);
const frame = (w, h, r, line) => `width:${w}px;height:${h}px;border:${line}px solid #0071e3;border-radius:${r}px;background:#eaf3fe`;
await shot('selection_big.png', TILE, TILE, `<div style="${frame(TILE, TILE, 24, 3)}"></div>`);
await shot('selection_small.png', TOOL, TOOL,
  `<div style="padding:${(TOOL - 66) / 2}px ${(TOOL - 158) / 2}px"><div style="${frame(158, 66, 33, 3)}"></div></div>`);
await shot('background.png', 1366, 768, `<div style="width:1366px;height:768px;background:#fff;position:relative;text-align:center">
   <div style="position:absolute;top:56px;width:100%;font-size:30px;font-weight:800;letter-spacing:.5px">Choose how to start</div>
   <div style="position:absolute;top:100px;width:100%;font-size:16px;font-weight:600;color:#6b7078">Use the arrow keys, then press Enter</div>
   <div style="position:absolute;bottom:40px;width:100%;font-size:16px;color:#6b7078">The last choice starts by itself in <b style="color:#33363c">10</b> seconds · press any key to stop</div>
   </div>`, false);
// The version chip in parts: left end, 0-9 (9 px each), the dot (5 px), right end.
const CHIP = 'font-size:14px;font-weight:700;color:#6b7078;line-height:26px;height:26px;background:#f2f3f5;font-feature-settings:\'tnum\'';
const cells = [...'0123456789.'].map((c) => `<span style="display:inline-block;width:${c === '.' ? 5 : 9}px;text-align:center;vertical-align:top">${c}</span>`).join('');
await shot('chip.png', 58 + 95 + 12, 26, `<div style="background:#fff;width:165px;height:26px;display:flex">
  <div style="${CHIP};width:58px;padding-left:14px;text-align:left;border-radius:13px 0 0 13px">alpha</div>
  <div style="${CHIP};width:95px;white-space:nowrap">${cells}</div>
  <div style="${CHIP};width:12px;border-radius:0 13px 13px 0"></div></div>`, false);
await b.close();
console.log(`wrote the pictures to ${out}`);
