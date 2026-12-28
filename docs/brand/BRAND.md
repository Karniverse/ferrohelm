# FerroHelm Brand Guidelines

Official identity mark: **Angled Dock (`F4`)** — a machined 1U bare-metal chassis with a docked, Ed25519-signed `EXT` module cartridge, live telemetry meter bar, and emerald core status LED, joined by parallel `45°` CNC chamfers.

## Asset Index

| File | Purpose | Surface |
|---|---|---|
| `ferrohelm-mark.svg` | Primary vector mark (`256×256`, `937 B`, `100/100` audit) | Dark (`#0c0e11` / `#13161b`) |
| `ferrohelm-mark-light.svg` | Light-theme vector mark (WCAG AA deepened copper & emerald) | Light (`#f3f5f8` / `#ffffff`) |
| `ferrohelm-mark-mono.svg` | Single-color `#000000` mark (`evenodd` real cutouts) | Print, engraving, light stamps |
| `ferrohelm-mark-reversed.svg` | Single-color `#e8ebf0` reversed mark | Dark single-color badges |
| `ferrohelm-app-icon.svg` | Rounded-square obsidian tile (`rx=54`) | App launchers, Homarr, avatars |
| `ferrohelm-horizontal-dark.svg` / `-light.svg` | Horizontal lockup *(uses system sans font — install Inter for exact match)* | Headers, docs, slides |
| `ferrohelm-banner-dark.png` / `-light.png` | `1280×360` GitHub README hero banners (`<picture>` dark/light auto-switch) | `README.md` |
| `ferrohelm-social-preview.png` | `1280×640` Open Graph card | GitHub Settings → Social preview |
| `ferrohelm-mark-512.png` / `ferrohelm-app-icon-512.png` | Transparent `512×512` rasters | Registries, docs, press |
| `favicon.ico`, `apple-touch-icon.png`, `icon-192.png`, `icon-512.png`, `maskable-512.png` | Web / PWA icon set | Browsers, iOS, dashboards |

## Color Palette

| Role | Dark UI Hex | Light UI Hex | Usage |
|---|---|---|---|
| **Obsidian Ground** | `#0c0e11` | `#f3f5f8` | App canvas & app-icon tile |
| **Steel Chassis** | `#e8ebf0` | `#13161b` | Structural 1U blade & control slab |
| **Iron Orange** | `#e07a3f` | `#a84f1d` | `EXT` cartridge, live meter fill, `Helm` wordmark accent |
| **Live Emerald** | `#34c77b` | `#177a47` | Online core status LED |
| **Meter Track** | `#252b35` | `#dfe4ec` | Inactive bay track behind the live meter fill |

Inside the web UI, `ui/src/components/BrandMark.svelte` binds the mark directly to CSS tokens (`--text`, `--accent`, `--ok`, `--border-strong`), so it automatically follows light/dark themes and all 6 user accent presets.

## Clear Space & Minimum Sizes

- **Clear space:** Maintain at least `24 px` (on the `256`-unit grid, roughly `10%` of mark width — equal to the width of one `45°` outer chamfer) on every side.
- **Minimum digital sizes:** `16×16 px` (favicon / browser tab — prefer the obsidian app-icon tile or `favicon.ico`), `20×20 px` (sidebar header).
- **Minimum monochrome size:** `16×16 px` (`ferrohelm-mark-mono.svg` keeps all gaps and holes open).

## Usage Rules

- **Do** use `ferrohelm-mark-light.svg` on white or pale backgrounds — `#e8ebf0` steel disappears on light surfaces.
- **Do** keep the `45°` chamfer angles, `20–22.6 u` gaps, and flat fills intact.
- **Don't** add drop shadows, gradients, glows, or outlines directly onto the flat mark.
- **Don't** recolor the chassis slabs arbitrarily outside the theme system, rotate the mark, or crop off the docked `EXT` cartridge.
- **GitHub tip:** Upload `docs/brand/ferrohelm-social-preview.png` under **Settings → General → Social preview** so shared links display the branded card.

## Notes

- **Typography:** Horizontal lockup SVGs specify `Inter, Segoe UI, system-ui, -apple-system, sans-serif`; hero banner PNGs and the social preview card are pre-rendered so text displays consistently across every browser.
- **Trademark:** This guide covers visual assets only; conduct a formal trademark / reverse-image check before commercial registration.
