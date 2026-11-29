// Cernux brand (D35): name, tagline, the official 01A geometry and the logo colours of a theme.
// The geometry below is the official one (brand/cernux-icon.svg, brand/cernux-logo.svg), checked
// against those files by brand.test.ts; only colours (and, for small sizes, stroke weight) vary.

export const BRAND = {
  name: "Cernux",
  tagline: "Where hosts meet credentials.",
  /** Cernunnos (the antlered figure of Celtic mythology) + Unix. */
  origin: "Cernunnos + Unix",
} as const;

/** One antler, drawn on the right of the axis; the hosts antler is its mirror image. */
export const ANTLER_PATH = "M34 102 L54 65 L54 12 M54 65 L99 40 L114 10 M82 50 L126 55 M54 40 L24 20 L24 6";
export const ANTLER_TIPS: ReadonlyArray<readonly [number, number]> = [
  [54, 12],
  [114, 10],
  [126, 55],
  [24, 6],
];
export const ANTLER_TIP_R = 4;
export const FACE_PATH = "M-34 102 L-65 87 L-53 112 L-29 123 L-22 148 L-11 162 L0 170 L11 162 L22 148 L29 123 L53 112 L65 87 L34 102 L0 94 Z";
export const DETAILS_PATH = "M-23 126 L-12 130 M23 126 L12 130";
export const NOSE_PATH = "M-8 153 L0 160 L8 153 Z";
export const STROKE = { antler: 4, face: 3.2, details: 2.8 } as const;
/** Icon: 280×280 canvas, rounded background, head centred at (140, 52). */
export const ICON = { size: 280, rx: 40, origin: [140, 52] as const };
/** Full logo: 340×270 canvas, head at (170, 15), wordmark and tagline below. */
export const LOGO = {
  width: 340,
  height: 270,
  rx: 18,
  origin: [170, 15] as const,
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
export function hue(hex: string): number {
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
export const MIN_STROKE_PX = 1.25;

/** Stroke width (in canvas units) for a mark whose `canvas`-unit canvas is drawn `px` wide. */
export function opticalStroke(official: number, canvas: number, px: number): number {
  return Math.max(official, (MIN_STROKE_PX * canvas) / Math.max(1, px));
}
