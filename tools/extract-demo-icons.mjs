// SPDX-License-Identifier: AGPL-3.0-or-later
// Writes the clickable demo's two icon sets as SVG files (plan 0.3 task A1).
// Run once from the repository root:
//   node tools/extract-demo-icons.mjs <icons-ui-set.js> <icon-pack-alpicons.js> assets/icons
// The demo files are read as data and run in an empty node:vm context with a
// stub document (they only define icons); nothing else of this machine is
// reachable from them.
//
// Output:
//   ui/<id>.svg          line icons, 24x24, stroke="currentColor"; the ones in
//                        tools/icon-overrides/ replace the demo's
//   pack/light/<id>.svg  glyph icons, 128x128, light-mode colours
//   pack/dark/<id>.svg   the same in dark-mode colours
// The glyph colour (--g) is currentColor in both, so it follows the text.
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';

const [uiFile, packFile, outDir] = process.argv.slice(2);
if (!uiFile || !packFile || !outDir) {
  console.error('usage: extract-demo-icons.mjs <icons-ui-set.js> <icon-pack-alpicons.js> <out-dir>');
  process.exit(2);
}

function run(file, extra) {
  const ctx = vm.createContext({
    document: { createElement: () => ({}), head: { appendChild() {} } },
    ...extra,
  });
  ctx.window = ctx;
  vm.runInContext(fs.readFileSync(file, 'utf8') + '\n;globalThis.__ICON = typeof ICON === "undefined" ? undefined : ICON;', ctx, { timeout: 5000 });
  return ctx;
}

const SAFE = /^[A-Za-z0-9_-]{1,40}$/;

// Browsers forgive an attribute given twice in one tag (the demo's gauge
// has two stroke-linecap); XML readers such as librsvg do not. The later
// one is what the demo meant, as in a browser's own override, so keep it.
function dedupe(svg) {
  return svg.replace(/<([a-zA-Z]+)((?:\s+[a-zA-Z:-]+="[^"]*")*)\s*(\/?)>/g, (all, tag, attrs, close) => {
    const seen = new Map();
    for (const m of attrs.matchAll(/([a-zA-Z:-]+)="([^"]*)"/g)) {
      seen.delete(m[1]);
      seen.set(m[1], m[2]);
    }
    const out = [...seen].map(([k, v]) => ` ${k}="${v}"`).join('');
    return `<${tag}${out}${close}>`;
  });
}
function write(dir, id, svg) {
  if (!SAFE.test(id)) throw new Error('odd icon id: ' + JSON.stringify(id));
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, id + '.svg'), dedupe(svg) + '\n');
}

// Line icons.
const ui = run(uiFile).__ICON;
const uiIds = Object.keys(ui).sort();
for (const id of uiIds) {
  write(path.join(outDir, 'ui'), id,
    '<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" ' +
    'stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">' + ui[id] + '</svg>');
}

// Line icons drawn for ALP-OS replace the demo's of the same id
// (tools/icon-overrides/README.md: the demo's were Lucide's drawings).
const overrides = path.join(path.dirname(new URL(import.meta.url).pathname), 'icon-overrides');
for (const f of fs.readdirSync(overrides).filter(f => f.endsWith('.svg'))) {
  const id = f.slice(0, -4);
  if (!uiIds.includes(id)) throw new Error('override for an unknown icon: ' + id);
  write(path.join(outDir, 'ui'), id, fs.readFileSync(path.join(overrides, f), 'utf8').trim());
}

// Glyph pack: colours are CSS variables in the demo; resolve them per mode.
const pack = run(packFile).ALPIcons;
const palette = src => Object.fromEntries(src.split(';').map(kv => kv.split(':')).map(([k, v]) => [k.replace(/^--/, ''), v]));
const LIGHT = palette('--g:#33363c;--ac:#0071e3;--ac3:#8cc2f5;--gn:#1e8e3e;--rd:#d70015;--or:#f29900;--yl:#f6c026;--pu:#8a2be2');
const DARK = palette('--g:#e4e6ea;--ac:#3b8eff;--ac3:#6aa9f5;--gn:#34c759;--rd:#ff453a;--or:#ffb340;--yl:#ffd60a;--pu:#b26bff');
const packIds = [...pack.ids].sort();
for (const [mode, pal] of [['light', LIGHT], ['dark', DARK]]) {
  for (const id of packIds) {
    let svg = pack.svg(id, id, 0)
      .replace('<svg class="alpi"', '<svg xmlns="http://www.w3.org/2000/svg"')
      .replace(/style="fill:var\(--([a-z0-9]+)\)"/g, (_, v) => v === 'g' ? 'fill="currentColor"' : `fill="${pal[v] ?? '#888888'}"`);
    // The demo names its stripe patterns at random; a fixed name keeps the
    // files the same on every run.
    let k = 0;
    const names = new Map();
    for (const [, old] of svg.matchAll(/<pattern id="([^"]+)"/g)) {
      if (!names.has(old)) names.set(old, `${id}_stripe${k++}`);
    }
    for (const [old, now] of names) svg = svg.split(`"${old}"`).join(`"${now}"`).split(`#${old})`).join(`#${now})`);
    if (svg.includes('var(--')) throw new Error(id + ': unresolved colour');
    write(path.join(outDir, 'pack', mode), id, svg);
  }
}
fs.writeFileSync(path.join(outDir, 'ids.txt'),
  '# ui\n' + uiIds.join('\n') + '\n# pack\n' + packIds.join('\n') + '\n');
console.log(`ui ${uiIds.length}, pack ${packIds.length}`);
