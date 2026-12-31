# Goliath Brand Assets

> Premium desktop-software identity: a monolithic geometric **G** whose right stem descends into a download arrow.

## Concept

The mark is a single continuous silhouette: a bold, nearly circular **G** carved as a monolith slab, opened at the upper right, with its crossbar and lower-right stem turning into a bold downward **download arrow**. It sits inside a rounded obsidian tile with a thin blue → cyan → violet luminous rim, so the mark reads identically on dark and light surfaces. The large counters and 80px strokes stay legible down to 16 px (favicon, toolbar, extension badge).

- **Tile:** `#0B1020` with layered blue, cyan and violet radial glows, 6 px gradient rim, 2 px inner highlight.
- **Glyph:** linear gradient at 45° — `#4F7CFF` → `#22D3EE` (50%) → `#8B5CF6`.
- **Tile corner radius:** 116 / 512; transparent outside the rounded tile.
- **Glyph geometry (512 grid):** G ring outer radius 166 / inner radius 86, 80 px bar, 92 px arrowhead, 80 px stem.

## Core palette

| Token | Hex | Use |
| --- | --- | --- |
| Obsidian | `#0B1020` | Tile base, dark surfaces, light-theme wordmark ink |
| Electric Blue | `#4F7CFF` | Primary gradient start, accents |
| Cyan | `#22D3EE` | Gradient midpoint, speed/live values |
| Violet | `#8B5CF6` | Gradient end, ambient glow |
| Ice | `#F8FAFF` | Headlines on dark |
| Slate (on dark) | `#9FB0CF` | Small caps / secondary text |
| Slate (on light) | `#52627F` | Small caps / secondary text |
| UI universal slate | `#6B7C9E` | Subtitle in `src/assets/logo-wordmark.svg` |

Typography is **Inter** (SIL Open Font License 1.1, bundled in the app through `@fontsource-variable/inter`). All exported lockups, wordmarks, banners and the social preview use **outlined text paths only** — no live `<text>`, no embedded or downloaded fonts, no external images.

## Asset map

| File | Purpose |
| --- | --- |
| `assets/logo-mark.svg` | **Source of truth for the mark.** 512 viewBox, self-contained obsidian tile, transparent corners. |
| `assets/logo-mark-transparent.svg` | Gradient glyph only, no tile — for placement on dark surfaces. Needs a dark background for contrast. |
| `assets/logo.svg` | Full horizontal lockup for dark/transparent surfaces (same artwork as `logo-on-dark.svg`). |
| `assets/logo-on-dark.svg` / `assets/logo-dark.svg` | Horizontal lockup for dark backgrounds: gradient GOLIATH + `#9FB0CF` small caps. |
| `assets/logo-on-light.svg` / `assets/logo-light.svg` | Horizontal lockup for light backgrounds: obsidian-ink GOLIATH + `#52627F` small caps. |
| `assets/logo-wordmark.svg` | Standalone two-line wordmark (334×96 viewBox) for dark surfaces. |
| `assets/logo-wordmark-on-light.svg` | Standalone wordmark for light surfaces. |
| `public/favicon.svg` | Browser favicon (synced copy of `assets/logo-mark.svg`). |
| `src/assets/logo-mark.svg` | UI mark (synced copy of `assets/logo-mark.svg`) — used by `src/components/Brand.tsx`. |
| `src/assets/logo-wordmark.svg` | Theme-agnostic UI wordmark: balanced mid-tone gradient `#3F6BFF` → `#0E9CC4` → `#7C3AED`, readable on both dark and light titlebars. |
| `assets/extension/icon{16,32,48,128}.png` | Transparent PNG toolbar/store icons for the Chrome and Firefox extensions. |
| `assets/readme-banner.svg` / `.png` | README hero banner, **1600×480**, rounded obsidian card, tagline “Download without limits.” + segmented-download glass card. |
| `assets/social-preview.svg` / `.png` | GitHub social preview, **1280×640**, centered lockup + tagline + compact segmented-download strip. |
| `src-tauri/icons/**` | Windows/macOS/Linux app icons produced by the Tauri CLI: `icon.ico` (16, 24, 32, 48, 64, 256 px PNG frames), `32x32.png`, `64x64.png`, `128x128.png`, `128x128@2x.png`, `icon.png` (512), `icon-256.png`, `icon-512.png`, `Square*Logo.png`, `StoreLogo.png`, `icon.icns`, plus generated mobile sets. |

The banner/social artwork uses a segmented **8-segment** progress engine motif (`4 full + 78% / 64% / 48% / 34%` fills = 78% overall) mirroring the product's work-stealing segments.

## Regenerating raster assets

```bash
npm run brand:build                                  # everything
node scripts/generate-brand-assets.mjs               # same as above
node scripts/generate-brand-assets.mjs --skip-icons  # banners + extension icons only
node scripts/generate-brand-assets.mjs --icons-only  # sync copies + extension + Tauri icons
node scripts/generate-brand-assets.mjs --fallback-icons
node scripts/generate-brand-assets.mjs --fallback-icons --icons-only
node scripts/generate-brand-assets.mjs --help
```

What the script does:

1. Syncs `assets/logo-mark.svg` → `public/favicon.svg` and `src/assets/logo-mark.svg`.
2. Rasterizes `assets/logo-mark.svg` with `@resvg/resvg-js` at 16/32/48/128 px into `assets/extension/`.
3. Rasterizes `assets/readme-banner.svg` and `assets/social-preview.svg` with resvg (asserts the SVGs contain outlined paths only) into PNGs at their exact target dimensions.
4. Renders a 1024 px master of `assets/logo-mark.svg` and runs the local Tauri CLI (`node_modules/@tauri-apps/cli/tauri.js icon <png> -o src-tauri/icons`, equivalent to `npx tauri icon <png>`), then adds `icon-256.png` / `icon-512.png`.
5. With `--fallback-icons` (or if the CLI is unavailable), builds the same PNG set and a PNG-frame `icon.ico` (16/24/32/48/64/128/256) directly with resvg in Node.
6. Validates every PNG with `sharp` metadata and parses `icon.ico` to check directory bounds, frame dimensions and that the required 16/32/48/256 frames exist.

> **Editing note:** the SVG files in `assets/` are authored sources; the Node script rasterizes them and does not rewrite the SVG artwork. Update the SVG, then run `npm run brand:build`. Do not hand-edit generated PNGs or `src-tauri/icons/**`.

## Verification checklist

- `src-tauri/icons/icon.ico` exists with 16, 24, 32, 48, 64 and 256 px frames; `32x32.png`, `128x128.png`, `128x128@2x.png`, `icon.png` (512), `icon-256.png`, `icon-512.png` are valid PNGs with alpha.
- `assets/extension/icon{16,32,48,128}.png` are valid square RGBA PNGs rendered from vector at target size (not downscaled bitmaps).
- `assets/readme-banner.png` is 1600×480 and `assets/social-preview.png` is 1280×640.
- Mark tested re-imported at 16, 24, 32, 48, 128 px on both `#0B1020` and `#F4F6FB` backgrounds; readable silhouette at 16 px.
- `index.html` references `/favicon.svg`; `src/assets/logo-mark.svg` and `src/assets/logo-wordmark.svg` exist for the frontend.
