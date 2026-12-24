// SPDX-License-Identifier: AGPL-3.0-or-later
// Draws the boot menu's pictures (rEFInd, ADR 0065; demo approved
// 2026-12-24, /boot-demo) from the ALP-OS icon pack (assets/icons/pack/light):
// 128 px entry icons, 48 px tool icons, the selection frames and the white
// background with the title. Run from the repository root (needs Playwright):
//   node tools/make-refind-art.mjs image/refind/art
// The PNG files are committed; the image build only copies them.
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
const require = createRequire(import.meta.url);
const { chromium } = require('playwright');

const out = process.argv[2];
if (!out) { console.error('usage: make-refind-art.mjs <out-dir>'); process.exit(2); }
fs.mkdirSync(out, { recursive: true });
const svg = (id) => fs.readFileSync(path.join('assets/icons/pack/light', `${id}.svg`), 'utf8')
  .replace('<svg ', '<svg style="color:#33363c;--g:#33363c;--ac:#0071e3;--ac3:#8cc2f5;--gn:#1e8e3e;--rd:#d70015;--or:#f29900;--yl:#f6c026;--pu:#8a2be2" width="100%" height="100%" ');

// rEFInd file name: icon of the pack.
const icons = {
  'os_alp.png': ['alp', 128], 'os_alpmac.png': ['laptopmac', 128],
  'os_safe.png': ['display', 128], 'os_errors.png': ['info', 128],
  'os_win.png': ['drvwin', 128], 'os_win8.png': ['drvwin', 128], 'os_mac.png': ['drvmac', 128],
  'func_firmware.png': ['settings', 48],
};
const font = "Cantarell,'Noto Sans','DejaVu Sans',sans-serif";
const b = await chromium.launch();
const p = await b.newPage({ deviceScaleFactor: 1 });
async function shot(name, w, h, html, transparent = true) {
  await p.setViewportSize({ width: w, height: h });
  await p.setContent(`<html><body style="margin:0;background:transparent">${html}</body></html>`);
  await p.screenshot({ path: path.join(out, name), omitBackground: transparent, clip: { x: 0, y: 0, width: w, height: h } });
}
for (const [name, [id, size]] of Object.entries(icons)) {
  const pad = Math.round(size * 0.06);
  await shot(name, size, size, `<div style="width:${size - 2 * pad}px;height:${size - 2 * pad}px;padding:${pad}px">${svg(id)}</div>`);
}
await shot('selection_big.png', 144, 144,
  '<div style="box-sizing:border-box;width:144px;height:144px;border:4px solid #0071e3;border-radius:24px;background:#eaf3fe"></div>');
await shot('selection_small.png', 64, 64,
  '<div style="box-sizing:border-box;width:64px;height:64px;border:3px solid #0071e3;border-radius:14px;background:#eaf3fe"></div>');
await shot('background.png', 1366, 768,
  `<div style="width:1366px;height:768px;background:#fff;font-family:${font};color:#33363c;position:relative">
   <div style="position:absolute;top:60px;width:100%;text-align:center;font-size:34px;font-weight:800">Choose how to start</div>
   <div style="position:absolute;top:112px;width:100%;text-align:center;font-size:18px;font-weight:600;color:#7a7f87">Use the arrow keys, then press Enter</div>
   <div style="position:absolute;bottom:40px;width:100%;text-align:center;font-size:17px;color:#7a7f87">The last choice starts by itself in <b style="color:#33363c">10</b> seconds · press any key to stop</div>
   </div>`, false);
await b.close();
console.log(`wrote ${Object.keys(icons).length + 3} pictures to ${out}`);
