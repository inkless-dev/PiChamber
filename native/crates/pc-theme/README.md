# pc-theme

Theme loading and token derivation for the native client. It is a line-by-line
port of the React app's theme code, so every theme draws with the exact values
the web UI computes. It is pure Rust with no GPUI dependency.

## What it mirrors

| TypeScript (`packages/ui/src/...`) | Rust |
|---|---|
| `types/theme.ts`, `contexts/theme-validation.ts` (`isValidTheme`) | `src/model.rs` |
| `lib/theme/themes/prColors.ts` (`withPrColors`) | `Theme::with_pr_colors` in `src/model.rs` |
| `lib/theme/themes/index.ts`, `presets.ts`; `availableThemes` / `ensureThemeById` in `contexts/ThemeSystemContext.tsx` | `src/presets.rs` |
| `lib/theme/contrast.ts` (`parseColor`, `ensureContrast`, `deriveSubtle`, ...) | `src/color.rs`, `src/contrast.rs` |
| `lib/theme/inkStates.ts` (`withInkStates`) | `src/ink.rs` |
| `lib/theme/cssGenerator.ts` (`CSSVariableGenerator.generate`) | `src/generator.rs`, `src/css_fns.rs` (its private helpers), `src/typography.rs` |
| `lib/typography.ts` (`SEMANTIC_TYPOGRAPHY`) | `src/typography.rs` |
| JS built-ins those files depend on (`parseInt`, `Math.round`, `>>`, `toString(16)`, truthiness) | `src/js.rs` |

The preset JSON is not copied. `include_str!` embeds it straight from
`packages/ui/src/lib/theme/themes/`.

## API

- `presets()` lists the 42 built-in themes (21 families, light and dark) in the
  app's order, with `withPrColors` applied.
- `preset(id)` mirrors `getThemeById` and accepts the legacy `app-light` and
  `app-dark` ids. `default_theme(variant)` mirrors `getDefaultTheme`.
- `load_theme_json(json)` / `Theme::from_json` parse and validate a user theme,
  such as one served from `~/.config/pichamber/themes/*.json` by
  `GET /api/pi/themes`. Like the app, they do not apply `withPrColors`.
- `ThemeRegistry` puts user themes ahead of the built-ins.
  `set_custom_json` skips invalid documents and returns their errors. `get(id)`
  looks up a theme, and `ensure(id, variant)` mirrors `ensureThemeById`.
- `derive_tokens(&theme) -> Tokens` gives every custom property `generate()`
  emits. `Tokens::get("--border")` returns the raw value, `resolve` follows
  `var(--x)` references, and `color` parses the value into an `Rgba`.
- `with_ink_states(&theme)` returns the ink-state theme that the app hands to
  editors, terminals, and diagrams.
- `Rgba` (f32 channels, 0 to 1) has `Rgba::parse` with `parseColor`'s formats:
  `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb()`, and `rgba()`.
- `contrast_ratio`, `ensure_contrast`, `derive_subtle`, `relative_luminance`,
  and `MIN_TEXT_CONTRAST` are also exported.

## Invariants

- **Output matches the app string for string.** Token values are the exact
  strings the app writes. No colour normalisation is applied. Colours keep
  their notation: hex as written in the JSON (including upper case and the
  odd `#0000000050`), derived `#rrggbbaa`, `rgb(r g b / a)`, `rgba(...)`, or
  `var(...)`.
- **Tokens hold the resolved value of each property.** One CSS rule block
  resolves a property by two rules. An `!important` declaration beats a normal
  one. Otherwise the later declaration wins. For example, the `!important`
  Tailwind `--primary-foreground` beats the later normal one. The
  ` !important` suffix is not part of the value.
- **A TS value of `undefined` means no token.** When a field the TypeScript
  type declares but never validates (for example `interactive.cursor`) is
  missing, the TS interpolates `undefined`. The browser drops that property, so
  the token is absent here.
- **App quirks are kept on purpose.**
  - `darken` and `lighten` read the whole hex string through `parseInt` and
    `>>`. A 3-digit colour is read as `0x000FFF`. An 8-digit colour wraps
    negative.
  - `adjustHue` is a lighten.
  - `opacity` appends alpha to a 10-digit hex.
  - `...tokens` keeps empty strings and appends unknown syntax keys after the
    defaults, in document order. `OrderedMap` keeps that order.
  - With no `tools` section, the status backgrounds are faded to 15%.
- **Tolerance follows the TS.** `isValidTheme` fields are required and must be
  non-empty after trimming. Other TS-declared fields are `Option`. Sections
  the generator only probes (`pr`, `chat`, `markdown`, `tools`, `loading`,
  `charts`, and the rest) stay raw JSON in `Colors::extra` and are tested for
  JS truthiness.

### Known deviations (malformed custom themes only)

- A non-string value in a typed optional field (for example
  `primary.hover: 5`) counts as absent. The TS would print `5`.
- A non-object `syntax.tokens` counts as empty. JS would spread a string's
  characters.
- Lengths and slices count Unicode scalar values, not UTF-16 code units. They
  differ only for non-BMP characters inside colour strings.
- An integer-like syntax token key (for example `"1"`) keeps its document
  position. JS would move it first.

None of these affect the built-in presets, and the golden test proves it.

## Golden test

`tests/golden/<id>.json` holds, for each built-in theme, the resolved property
map produced by the real TypeScript generator. Ids already end in their
variant, for example `nord-dark` and `vitesse-light-light`.
`tests/golden.rs` recomputes every map in Rust and requires an exact string
match on every key, in both directions.

Regenerate the goldens after you change a theme JSON or the TS generator:

```sh
cd native/tools/theme-golden && /root/.bun/bin/bun gen.mjs   # or any `bun` on PATH
cd native && cargo test -p pc-theme
```

The script needs Bun, because it imports the `.ts` sources and their `@/`
path aliases. Plain Node can't load them. If a Rust change makes the test fail
while the goldens are fresh, the port has drifted from the app. Fix the Rust;
don't edit the goldens by hand.
