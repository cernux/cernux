# Cernux brand kit

**Cernux** (technical name `cernux`) — *Where hosts meet credentials.*
Cernunnos (the antlered figure of Celtic mythology) + Unix; an invented name.

The files below are the official kit as delivered by the product owner. Keep them byte for byte:
the app, the tests and the asset generator read them.

| File | Use |
|---|---|
| `cernux-logo.svg` | full logo: mark, CERNUX wordmark, tagline |
| `cernux-icon.svg` | square icon on its rounded background |
| `cernux-icon-transparent.svg` | icon without the background |
| `cernux-identidade.md` | identity and implementation guide (Portuguese, original) |
| `cernux-social-preview.png` | GitHub social preview, generated (`scripts/gen-brand-assets.sh`) |

## Logo 01A
A geometric deer with two branching antlers: the **left** antler (hosts, primary colour) stands
for the host sources and inventories, the **right** one (credentials, secondary colour) for the
password managers; the head is the application, where both meet. The geometry never changes;
only the colours do.

## Official palette — "Verde celta"

| Element | Colour | CSS variable |
|---|---|---|
| Background | `#101915` | `--logo-background` |
| Hosts (primary) | `#97D8A7` | `--logo-hosts` |
| Credentials (secondary) | `#DCC18D` | `--logo-credentials` |
| Outline, details and text | `#E4EFE6` | `--logo-face` |
| Face fill | `#17231D` | `--logo-face-fill` |

Use it for everything public: GitHub, website, installers, shortcuts, release material.

## In the application (DECISIONS D35)
* The logo is drawn inline (`src/components/Brand.tsx`, geometry in `src/brand.ts`, checked
  against these files by `src/brand.test.ts`) and takes the five `--logo-*` variables from the
  active theme (`logoPalette`): hosts = the theme's accent, credentials = its warm secondary colour
  (its green when the accent is itself warm), outline = text, face fill = panel, background =
  theme background. Every theme is tested for contrast (≥ 3:1) and distinct antlers. The
  **Cernux** theme is the official palette.
* Native icons (window, taskbar, tray, Dock) are this SVG with its colours replaced, rendered by
  `src-tauri/src/brand.rs`. Below ~90 px the strokes are thickened to at least 1.25 px (the
  official 4/280 strokes vanish at 16-32 px); paths and proportions are unchanged.
* The macOS menu bar uses a monochrome template version that macOS tints.
* Installers and shortcuts keep the official icon and palette.
