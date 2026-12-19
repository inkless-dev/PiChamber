// Regenerates pc-theme's golden token maps from the real TypeScript theme code.
//
//   cd native/tools/theme-golden && bun gen.mjs
//
// For every built-in theme (the `themes` list in packages/ui/src/lib/theme/themes/index.ts,
// which already applies withPrColors), runs CSSVariableGenerator.generate() and writes the
// effective custom-property map to native/crates/pc-theme/tests/golden/<id>.json.
//
// "Effective" means what one CSS rule block holding those declarations resolves to:
// an `!important` declaration beats a normal one, otherwise the later one wins. The
// ` !important` suffix is dropped from the value. Declarations whose value is the
// literal `undefined` (a missing theme field interpolated by the template) are
// left out: the browser treats them as invalid, so the variable is unset.
import { mkdirSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const repo = resolve(here, '../../..');
const themeDir = join(repo, 'packages/ui/src/lib/theme');
const outDir = resolve(here, '../../crates/pc-theme/tests/golden');

const { themes } = await import(join(themeDir, 'themes/index.ts'));
const { CSSVariableGenerator } = await import(join(themeDir, 'cssGenerator.ts'));

const declaration = /^\s*--([A-Za-z0-9_-]+):\s*(.*?);\s*$/;

export function effectiveVariables(css) {
  const vars = new Map();
  for (const line of css.split('\n')) {
    const match = line.match(declaration);
    if (!match) continue;
    let value = match[2];
    const important = value.endsWith(' !important');
    if (important) value = value.slice(0, -' !important'.length);
    const name = match[1];
    const previous = vars.get(name);
    if (previous && previous.important && !important) continue;
    vars.set(name, { value, important });
  }
  const out = {};
  for (const name of [...vars.keys()].sort()) {
    const { value } = vars.get(name);
    if (value === 'undefined') continue;
    out[name] = value;
  }
  return out;
}

const generator = new CSSVariableGenerator();
mkdirSync(outDir, { recursive: true });
for (const file of readdirSync(outDir)) {
  if (file.endsWith('.json')) rmSync(join(outDir, file));
}

for (const theme of themes) {
  const vars = effectiveVariables(generator.generate(theme));
  writeFileSync(join(outDir, `${theme.metadata.id}.json`), `${JSON.stringify(vars, null, 2)}\n`);
}
console.log(`wrote ${themes.length} golden files to ${outDir}`);
