#!/usr/bin/env node
// Dump the React UI's computed layout as a spec for native screens.
//
// Usage: node native/tools/parity/dump-layout.mjs <url-path> <out.json> [--theme dark|light]
//          [--selector css] [--wait "text"] [--click "text"] [--width 1440 --height 900]
//          [--type "text"] [--context-click "text"] [--init file.js]
// --click clicks the first visible element containing the text (e.g. to expand a tool rail);
// --click-selector clicks the first element matching a CSS selector.
// --hover X,Y leaves the pointer at a viewport point (e.g. to expand the toast stack).
// --type focuses the composer editor and types the text (e.g. "/" for the command popup).
// Writes every visible element under --selector (default: body) with its box, text, font,
// colours, borders, radius and padding as Chrome computed them, plus a PNG next to the JSON.

import { createRequire } from 'node:module';
import { readdirSync, readFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';

const require = createRequire(resolve('packages/web/package.json'));
const { chromium } = require('playwright-core');

const args = process.argv.slice(2);
const opt = (name, fallback) => {
  const i = args.indexOf(`--${name}`);
  if (i < 0) return fallback;
  return args.splice(i, 2)[1];
};
const theme = opt('theme', 'dark');
const selector = opt('selector', 'body');
const waitText = opt('wait', null);
const clickText = opt('click', null);
const clickSelector = opt('click-selector', null);
const hoverAt = opt('hover', null);
const typeText = opt('type', null);
const contextText = opt('context-click', null);
const evalFile = opt('eval', null);
// --init FILE: a script run before the page's own (e.g. a stub desktop bridge).
const initFile = opt('init', null);
const width = Number(opt('width', 1440));
const height = Number(opt('height', 900));
const base = opt('base', 'http://127.0.0.1:5180');
const [path = '/', out = '/tmp/opencode/layout.json'] = args;

const cache = join(homedir(), '.cache/ms-playwright');
const dir = readdirSync(cache).find((d) => /^chromium-\d+$/.test(d));
const executablePath = join(cache, dir, 'chrome-linux64', 'chrome');

const browser = await chromium.launch({ executablePath, args: ['--force-color-profile=srgb', '--font-render-hinting=none'] });
const page = await browser.newPage({ viewport: { width, height }, deviceScaleFactor: 1, colorScheme: theme });
if (initFile) await page.addInitScript({ content: readFileSync(initFile, 'utf8') });
await page.goto(base + path, { waitUntil: 'networkidle' });
if (waitText) await page.getByText(waitText, { exact: false }).first().waitFor({ timeout: 30_000 });
// --eval FILE: run the file's async function body in the page (it may import dev-server
// modules, e.g. a store, to put the UI into a state that is hard to reach by clicking).
if (evalFile) {
  const body = readFileSync(evalFile, 'utf8');
  await page.evaluate(`(async () => { ${body} })()`);
  await page.waitForTimeout(600);
}
// A right-click runs first, so --click can pick an item from the menu it opens.
if (contextText) {
  await page.getByText(contextText, { exact: false }).first().click({ button: 'right' });
  await page.waitForTimeout(400);
}
if (clickSelector) {
  await page.locator(clickSelector).first().click();
  await page.waitForTimeout(400);
}
if (clickText) {
  await page.getByText(clickText, { exact: false }).first().click();
  await page.mouse.move(width - 1, height - 1);
}
if (typeText) {
  await page.locator('[contenteditable="true"], textarea').first().click();
  await page.keyboard.type(typeText, { delay: 30 });
}
if (hoverAt) {
  const [hx, hy] = hoverAt.split(',').map(Number);
  await page.mouse.move(hx, hy);
}
await page.waitForTimeout(800);

const nodes = await page.evaluate((sel) => {
  const root = document.querySelector(sel) ?? document.body;
  const out = [];
  const px = (v) => Math.round(parseFloat(v) * 100) / 100;
  const walk = (el, depth) => {
    const r = el.getBoundingClientRect();
    const cs = getComputedStyle(el);
    if (cs.display === 'none') return;
    const offscreen = r.bottom < 0 || r.right < 0 || r.top > innerHeight || r.left > innerWidth;
    if (cs.visibility === 'hidden' || r.width === 0 || r.height === 0 || offscreen) {
      for (const child of el.children) walk(child, depth + 1);
      return;
    }
    const own = [...el.childNodes].filter((n) => n.nodeType === 3).map((n) => n.textContent.trim()).join(' ').trim();
    const cls = typeof el.className === 'string' ? el.className : el.getAttribute('class') ?? '';
    const entry = {
      d: depth,
      tag: el.tagName.toLowerCase(),
      cls: cls.slice(0, 160),
      testid: el.getAttribute('data-testid') ?? undefined,
      aria: el.getAttribute('aria-label') ?? undefined,
      text: own ? own.slice(0, 80) : undefined,
      icon: el.tagName.toLowerCase() === 'svg'
        ? el.querySelector('use')?.getAttribute('href')?.replace(/^.*#(ri-)?/, '') ?? undefined
        : undefined,
      src: el.tagName === 'IMG' ? el.getAttribute('src')?.slice(0, 100) : undefined,
      box: [px(r.left), px(r.top), px(r.width), px(r.height)],
    };
    const style = {};
    if (own || el.tagName === 'INPUT' || el.tagName === 'TEXTAREA') {
      style.font = `${cs.fontWeight} ${cs.fontSize}/${cs.lineHeight} ${cs.fontFamily.split(',')[0]}`;
      style.color = cs.color;
      if (cs.letterSpacing !== 'normal') style.ls = cs.letterSpacing;
    }
    if (cs.backgroundColor !== 'rgba(0, 0, 0, 0)') style.bg = cs.backgroundColor;
    if (cs.backgroundImage !== 'none') style.bgImage = cs.backgroundImage.slice(0, 120);
    const bw = ['Top', 'Right', 'Bottom', 'Left'].map((s) => cs[`border${s}Width`]);
    if (bw.some((w) => w !== '0px')) style.border = `${bw.join(' ')} ${cs.borderTopColor}`;
    if (cs.borderRadius !== '0px') style.radius = cs.borderRadius;
    const pad = ['Top', 'Right', 'Bottom', 'Left'].map((s) => cs[`padding${s}`]);
    if (pad.some((p) => p !== '0px')) style.pad = pad.join(' ');
    if (cs.boxShadow !== 'none') style.shadow = cs.boxShadow.slice(0, 160);
    if (cs.opacity !== '1') style.opacity = cs.opacity;
    if (cs.backdropFilter && cs.backdropFilter !== 'none') style.backdrop = cs.backdropFilter;
    if (el.tagName === 'svg') style.svg = cs.color;
    if (Object.keys(style).length) entry.s = style;
    out.push(entry);
    for (const child of el.children) walk(child, depth + 1);
  };
  walk(root, 0);
  return out;
}, selector);

const fs = await import('node:fs');
fs.writeFileSync(out, JSON.stringify({ path, theme, width, height, nodes }, null, 1));
await page.screenshot({ path: out.replace(/\.json$/, '.png') });
await browser.close();
console.log(`${nodes.length} nodes -> ${out}`);
