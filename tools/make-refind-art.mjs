// SPDX-License-Identifier: AGPL-3.0-or-later
// Draws the boot menu's pictures (rEFInd, ADR 0065) as in demo 0.70.
// rEFInd shows no name beside a picture, so each picture carries its own.
// Four sizes, and the page with the title in seven shapes:
// crates/alp-start picks by the screen.
// Run from the repository root (needs Playwright and the fonts Inter and
// DejaVu Sans Mono); the drawings come from assets/icons:
//   node tools/make-refind-art.mjs image/refind/art
// The PNG files are committed; the image build only copies them.
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
const require = createRequire(import.meta.url);
const { chromium } = require('playwright');

const [out] = process.argv.slice(2);
if (!out) { console.error('usage: make-refind-art.mjs <out-dir>'); process.exit(2); }

const BIG = 144, TILE = BIG * 9 / 8; // rEFInd: the frame is 9/8 of the icon
const SMALL = 78, TOOL = SMALL * 4 / 3; // and 4/3 of a tool's icon
const icon = (id) => fs.readFileSync(`assets/icons/pack/light/${id}.svg`, 'utf8');
// The menu cannot know whether a disk is an SSD or a hard disk: the drive
// stands there without the word.
const drive = (id) => icon(id).replace(/<text .*?<\/text>/g, '');
const unknown = drive('drvwin').replace(/<circle cx="104".*?<\/g>/, '');

// rEFInd file name: drawing, name, second line.
const systems = {
  'os_alp.png': [icon('alp'), 'ALP-OS', ''],
  'os_win.png': [drive('drvwin'), 'Windows', 'on this computer'],
  'os_win8.png': [drive('drvwin'), 'Windows', 'on this computer'],
  'os_mac.png': [drive('drvmac'), 'macOS', 'on this computer'],
  'os_linux.png': [drive('drvlinux'), 'Linux', 'on this computer'],
  'os_unknown.png': [unknown, 'Other system', 'on this computer'],
};
const quiet = {
  'os_alpmac.png': [icon('laptopmac'), 'ALP-OS, older Macs'],
  'os_safe.png': [icon('display'), 'Safe graphics'],
  'os_errors.png': [icon('checklist'), 'Start errors only'],
};
const b = await chromium.launch();
// A letter is a whole number of pixels wide in each size.
for (const [size, scale, cell, line] of [['0.83', 5 / 6, 9, 18], ['1', 1, 11, 22], ['1.5', 1.5, 17, 33], ['2', 2, 22, 44]]) {
  fs.mkdirSync(path.join(out, size), { recursive: true });
  const whole = (n) => (Math.floor(n * scale + 0.01) + 0.5) / scale; // whole pixels
  const p = await b.newPage({ deviceScaleFactor: scale });
  await p.setContent(`<html><head><style>*{box-sizing:border-box;margin:0}
body{font-family:Inter,sans-serif;color:#33363c;background:transparent}
svg{display:block;width:100%;height:100%}
.tile{width:${BIG}px;height:${BIG}px;text-align:center}
.grey{color:#7a7f87;filter:grayscale(1)}
.mono{font-family:'DejaVu Sans Mono',monospace}</style></head><body><div id="r"></div></body></html>`);
  async function shot(name, w, h, html, transparent = true) {
    await p.setViewportSize({ width: Math.ceil(w), height: Math.ceil(h) });
    const fault = await p.evaluate(async (t) => {
      const r = document.getElementById('r');
      r.innerHTML = t;
      await document.fonts.ready;
      if (!document.fonts.check('14px Inter') || !document.fonts.check("18px 'DejaVu Sans Mono'")) return 'font';
      return document.documentElement.scrollWidth > innerWidth || document.documentElement.scrollHeight > innerHeight
        || [...r.querySelectorAll('.fit')].some((e) => e.scrollWidth > e.clientWidth);
    }, html);
    if (fault) throw new Error(`${name}: something does not fit (${fault})`);
    await p.screenshot({ path: path.join(out, size, name), omitBackground: transparent, clip: { x: 0, y: 0, width: whole(w), height: whole(h) } });
  }
  for (const [name, [svg, title, sub]] of Object.entries(systems)) {
    await shot(name, BIG, BIG, `<div class="tile" style="padding-top:5px">
      <div style="width:84px;height:84px;margin:0 auto 12px">${svg}</div>
      <div class="fit" style="font-size:20px;font-weight:700;line-height:24px;white-space:nowrap">${title}</div>
      <div class="fit" style="font-size:14px;line-height:17px;color:#5d636c;white-space:nowrap">${sub}</div></div>`);
  }
  for (const [name, [svg, title]] of Object.entries(quiet)) {
    await shot(name, BIG, BIG, `<div class="tile grey" style="padding-top:38px">
      <div style="width:38px;height:38px;margin:0 auto 12px">${svg}</div>
      <div class="fit" style="font-size:14px;line-height:18px;color:#5d636c;white-space:nowrap">${title}</div></div>`);
  }
  // The gear, and its name under it while it is chosen.
  const GEAR = (TOOL - 64) / 2, TOP = 4;
  await shot('func_firmware.png', SMALL, SMALL,
    `<div class="grey" style="width:34px;height:34px;margin:${TOP + 15 - (TOOL - SMALL) / 2}px auto 0">${icon('settings')}</div>`);
  const frame = (w, h, r) => `width:${w}px;height:${h}px;border:3px solid #0071e3;border-radius:${r}px;background:#eaf3fe`;
  await shot('selection_big.png', TILE, TILE, `<div style="${frame(TILE, TILE, 22)}"></div>`);
  await shot('selection_small.png', TOOL, TOOL,
    `<div style="padding-top:${TOP}px"><div style="${frame(64, 64, 14)};margin:0 ${GEAR}px"></div>
     <div class="fit" style="margin-top:8px;font-size:14px;font-weight:600;line-height:18px;text-align:center;white-space:nowrap">BIOS settings</div></div>`);
  // The page is stretched over the screen, so there is one for each shape.
  // The title stands 80 px above the row, which is in the middle.
  for (const [shape, w, h] of [['', 1366, 768], ['-32x9', 2732, 768], ['-21x9', 1824, 768], ['-16x10', 1366, 854],
    ['-3x2', 1366, 911], ['-4x3', 1366, 1024], ['-10x16', 1366, 2260]]) {
    await shot(`background${shape}.png`, w, h, `<div style="width:${w}px;height:${h}px;background:#fff;text-align:center;padding-top:${h / 2 - TILE / 2 - 80}px">
      <div style="font-size:28px;font-weight:700;line-height:34px">Choose how to start</div></div>`, false);
  }
  // The letters of the line that counts: the characters 32 to 126 and, at the
  // end, an empty place for any other (rEFInd libeg/text.c).
  const cells = [...Array(95).keys(), 0].map((n) => `<i>&#${n + 32};</i>`).join('');
  await shot('font.png', 96 * cell / scale, line / scale, `<style>i{font-style:normal;width:${cell / scale}px;height:${line / scale}px;flex:none;text-align:center}</style>
    <div class="mono" style="display:flex;white-space:pre;font-size:${cell / scale * 1.661}px;line-height:${line / scale}px">${cells}</div>`);
  await p.close();
}
await b.close();
console.log(`wrote the pictures to ${out}`);
