# Cernux brand kit

**Cernux** (technical name `cernux`) — *Where hosts meet credentials.*
Cernunnos (the antlered figure of Celtic mythology) + Unix; an invented name.

The files below are the official kit (logo 01B, revised from the owner's original 01A at the
owner's request, DECISIONS D46). Keep them byte for byte: the app, the tests and the asset
generator read them.

| File | Use |
|---|---|
| `cernux-logo.svg` | full logo: mark, CERNUX wordmark, tagline |
| `cernux-icon.svg` | square icon on its rounded background |
| `cernux-icon-transparent.svg` | icon without the background |
| `cernux-identity.md` | identity and implementation guide |
| `cernux-social-preview.png` | GitHub social preview, generated (`scripts/gen-brand-assets.sh`) |

## Logo 01B
A geometric deer with two branching antlers: the **left** antler (hosts, primary colour) stands
for the host sources and inventories, the **right** one (credentials, secondary colour) for the
password managers; the head is the application, where both meet. 01B is the drawing of the
owner's original 01A, cleaned up (D46): no dots at the antler tips, one stroke weight for the
antlers and the head (5 units of 280, the eyes 4.2; round ends and joins), the mark at 83 % and
centred with room around it on a square with rounded corners (radius 56 of 280). The full logo
draws the mark 1.2× (the size 01A had there). The geometry never changes;
only the colours do.

## Official palette — "Celtic green"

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
  `src-tauri/src/brand.rs`. Below ~80 px the strokes are thickened to at least 1.25 px (the
  official 5/280 strokes are under a pixel at 16-32 px); paths and proportions are unchanged.
* The macOS menu bar uses a monochrome template version that macOS tints.
* Installers and shortcuts keep the official icon and palette.
