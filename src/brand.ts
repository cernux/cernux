// Cernux brand (D35, logo 01B in D46): name, tagline, the official geometry and the logo colours
// of a theme. The geometry below is the official one (brand/cernux-icon.svg, brand/cernux-logo.svg),
// checked against those files by brand.test.ts; only colours (and, for small sizes, stroke weight)
// vary.

export const BRAND = {
  name: "Cernux",
  tagline: "Where hosts meet credentials.",
  /** Cernunnos (the antlered figure of Celtic mythology) + Unix. */
  origin: "Cernunnos + Unix",
} as const;

/** One antler (the 01A drawing at 83 %), drawn on the right of the axis; the hosts antler is its
 * mirror image. */
export const ANTLER_PATH = "M28.2 84.7 L44.8 53.9 L44.8 10 M44.8 53.9 L82.2 33.2 L94.6 8.3 M68.1 41.5 L104.6 45.6 M44.8 33.2 L19.9 16.6 L19.9 5";
export const FACE_PATH = "M-28.2 84.7 L-53.9 72.2 L-44 93 L-24.1 102.1 L-18.3 122.8 L-9.1 134.5 L0 141.1 L9.1 134.5 L18.3 122.8 L24.1 102.1 L44 93 L53.9 72.2 L28.2 84.7 L0 78 Z";
export const EYES_PATH = "M-19.1 104.6 L-10 107.9 M19.1 104.6 L10 107.9";
export const NOSE_PATH = "M-6.6 127 L0 132.8 L6.6 127 Z";
/** One stroke weight for the antlers and the outline of the head; the eyes slightly lighter. */
export const STROKE = { mark: 5, eyes: 4.2 } as const;
/** Icon: 280×280 canvas, rounded background, head centred at (140, 64). */
export const ICON = { size: 280, rx: 56, origin: [140, 64] as const };
/** Full logo: 340×270 canvas, head at (170, 15) drawn 1.2× (the size 01A had), wordmark and
 * tagline below. */
export const LOGO = {
  width: 340,
  height: 270,
  rx: 18,
  origin: [170, 15] as const,
  scale: 1.2,
  wordmark: { x: 170, y: 228, size: 43, weight: 600, spacing: 8 },
  tagline: { x: 170, y: 252, size: 9, spacing: 3 },
  font: "Arial, Helvetica, sans-serif",
};

/** The official palette ("Celtic green"): installers, website, GitHub and the Cernux theme. */
export const OFFICIAL_PALETTE: LogoPalette = {
  background: "#101915",
  hosts: "#97d8a7",
  credentials: "#dcc18d",
  face: "#e4efe6",
  face_fill: "#17231d",
};

/** The five colours of the logo (the SVG's --logo-* custom properties). Field names match the
 * backend's (brand.rs), which recolours the native icons with them. */
export interface LogoPalette {
  background: string;
  hosts: string;
  credentials: string;
  face: string;
  face_fill: string;
}

/** CSS custom property of each palette field. */
export const LOGO_VARS: Record<keyof LogoPalette, string> = {
  background: "--logo-background",
  hosts: "--logo-hosts",
  credentials: "--logo-credentials",
  face: "--logo-face",
  face_fill: "--logo-face-fill",
};

/** The theme colours the logo is derived from. */
export interface ThemeColors {
  bg: string;
  panel: string;
  text: string;
  accent: string;
  ok: string;
  warn: string;
}

function rgb(hex: string): [number, number, number] {
  const n = parseInt(hex.slice(1, 7), 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}

/** Hue in degrees (0-360). */
function hue(hex: string): number {
  const [r, g, b] = rgb(hex).map((v) => v / 255);
  const max = Math.max(r, g, b);
  const d = max - Math.min(r, g, b);
  if (d === 0) return 0;
  const h = max === r ? ((g - b) / d) % 6 : max === g ? (b - r) / d + 2 : (r - g) / d + 4;
  return (h * 60 + 360) % 360;
}

export function hueDistance(a: string, b: string): number {
  const d = Math.abs(hue(a) - hue(b));
  return Math.min(d, 360 - d);
}

/** WCAG contrast ratio of two colours. */
export function contrast(a: string, b: string): number {
  const lum = (hex: string) => {
    const [r, g, b2] = rgb(hex).map((v) => {
      const c = v / 255;
      return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
    });
    return 0.2126 * r + 0.7152 * g + 0.0722 * b2;
  };
  const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
}

/** Below this hue distance the two antlers would read as one colour. */
export const MIN_ANTLER_HUE_DISTANCE = 40;

/** Logo colours of a theme: the hosts antler (the brand's primary colour) takes the theme's accent,
 * the credentials antler its warm secondary colour ("warn"), or "ok" when the accent is itself warm
 * and the antlers would look alike; the head takes the text colour over the panel colour, on the
 * theme's background. The Cernux theme yields the official palette. */
export function logoPalette(c: ThemeColors): LogoPalette {
  return {
    background: c.bg.toLowerCase(),
    hosts: c.accent.toLowerCase(),
    credentials: (hueDistance(c.accent, c.warn) >= MIN_ANTLER_HUE_DISTANCE ? c.warn : c.ok).toLowerCase(),
    face: c.text.toLowerCase(),
    face_fill: c.panel.toLowerCase(),
  };
}

/** Thinnest stroke, in CSS pixels, when the mark is drawn small (same rule as the native icons,
 * brand.rs MIN_STROKE_PX): only stroke weights grow, never the geometry. */
const MIN_STROKE_PX = 1.25;

/** Stroke width (in canvas units) for a mark whose `canvas`-unit canvas is drawn `px` wide. */
export function opticalStroke(official: number, canvas: number, px: number): number {
  return Math.max(official, (MIN_STROKE_PX * canvas) / Math.max(1, px));
}
