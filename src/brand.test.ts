import iconSvg from "../brand/cernux-icon.svg?raw";
import transparentSvg from "../brand/cernux-icon-transparent.svg?raw";
import logoSvg from "../brand/cernux-logo.svg?raw";
import {
  ANTLER_PATH,
  BRAND,
  contrast,
  EYES_PATH,
  FACE_PATH,
  hueDistance,
  ICON,
  LOGO,
  logoPalette,
  MIN_ANTLER_HUE_DISTANCE,
  NOSE_PATH,
  OFFICIAL_PALETTE,
  opticalStroke,
  STROKE,
} from "./brand";
import { THEMES, themeLogo } from "./prefs";

const attr = (svg: string, el: string, name: string) => {
  const m = svg.match(new RegExp(`<${el}[^>]*class="${name}"[^>]*>`));
  return m ? m[0] : "";
};

describe("Cernux geometry is the official one (brand/*.svg)", () => {
  for (const [file, svg] of [
    ["cernux-icon.svg", iconSvg],
    ["cernux-icon-transparent.svg", transparentSvg],
    ["cernux-logo.svg", logoSvg],
  ] as const) {
    it(file, () => {
      expect(svg).toContain(`<path d="${ANTLER_PATH}"/>`);
      expect(svg).toMatch(new RegExp(`<g id="antler"[^>]*stroke-width="${STROKE.mark}"`));
      expect(attr(svg, "path", "face")).toContain(`d="${FACE_PATH}"`);
      expect(attr(svg, "path", "face")).toContain(`stroke-width="${STROKE.mark}"`);
      expect(attr(svg, "path", "details")).toContain(`d="${EYES_PATH}"`);
      expect(attr(svg, "path", "details")).toContain(`stroke-width="${STROKE.eyes}"`);
      expect(attr(svg, "path", "nose")).toContain(`d="${NOSE_PATH}"`);
      // 01B: one weight for antlers and head (eyes slightly lighter), no dots at the tips.
      expect(svg.match(/stroke-width="([\d.]+)"/g)).toEqual([STROKE.mark, STROKE.mark, STROKE.eyes].map((w) => `stroke-width="${w}"`));
      expect(svg).not.toContain("<circle");
      // Hosts antler mirrored on the left, credentials on the right.
      expect(svg).toMatch(/class="hosts"[^>]*transform="scale\(-1 1\)"/);
      expect(svg).not.toMatch(/class="credentials"[^>]*transform/);
      // The five official colours, as CSS variables with official fallbacks.
      expect(svg).toContain(`var(--logo-background, ${OFFICIAL_PALETTE.background.toUpperCase()})`);
      expect(svg).toContain(`var(--logo-hosts, ${OFFICIAL_PALETTE.hosts.toUpperCase()})`);
      expect(svg).toContain(`var(--logo-credentials, ${OFFICIAL_PALETTE.credentials.toUpperCase()})`);
      expect(svg).toContain(`var(--logo-face, ${OFFICIAL_PALETTE.face.toUpperCase()})`);
      expect(svg).toContain(`var(--logo-face-fill, ${OFFICIAL_PALETTE.face_fill.toUpperCase()})`);
    });
  }

  it("icon and logo canvases", () => {
    expect(iconSvg).toContain(`viewBox="0 0 ${ICON.size} ${ICON.size}"`);
    expect(iconSvg).toContain(`rx="${ICON.rx}"`);
    expect(iconSvg).toContain(`translate(${ICON.origin[0]} ${ICON.origin[1]})`);
    expect(transparentSvg).not.toContain("<rect");
    expect(logoSvg).toContain(`viewBox="0 0 ${LOGO.width} ${LOGO.height}"`);
    expect(logoSvg).toContain(`rx="${LOGO.rx}"`);
    expect(logoSvg).toContain(`translate(${LOGO.origin[0]} ${LOGO.origin[1]}) scale(${LOGO.scale})`);
    const w = LOGO.wordmark;
    expect(logoSvg).toContain(`x="${w.x}" y="${w.y}" font-family="${LOGO.font}" font-size="${w.size}" font-weight="${w.weight}"`);
    expect(logoSvg).toContain(`letter-spacing="${w.spacing}">${BRAND.name.toUpperCase()}</text>`);
    const t = LOGO.tagline;
    expect(logoSvg).toContain(`x="${t.x}" y="${t.y}" font-family="${LOGO.font}" font-size="${t.size}"`);
    expect(logoSvg).toContain(`letter-spacing="${t.spacing}">${BRAND.tagline.toUpperCase()}</text>`);
  });
});

describe("logo colours follow the theme", () => {
  it("the Cernux theme is the official palette", () => {
    expect(themeLogo(THEMES.find((t) => t.id === "cernux")!)).toEqual(OFFICIAL_PALETTE);
    expect(THEMES[0].id).toBe("cernux");
  });

  for (const theme of THEMES) {
    it(`${theme.id}: legible, antlers distinct`, () => {
      const p = themeLogo(theme);
      for (const v of Object.values(p)) expect(v).toMatch(/^#[0-9a-f]{6}$/);
      // Graphical objects: WCAG 1.4.11 asks for 3:1 against the adjacent colour.
      expect(contrast(p.hosts, p.background)).toBeGreaterThanOrEqual(3);
      expect(contrast(p.credentials, p.background)).toBeGreaterThanOrEqual(3);
      expect(contrast(p.face, p.background)).toBeGreaterThanOrEqual(4.5);
      expect(contrast(p.face, p.face_fill)).toBeGreaterThanOrEqual(4.5);
      // Transparent marks are drawn on panels too.
      expect(contrast(p.hosts, theme.ui.panel)).toBeGreaterThanOrEqual(3);
      expect(contrast(p.credentials, theme.ui.panel)).toBeGreaterThanOrEqual(3);
      expect(hueDistance(p.hosts, p.credentials)).toBeGreaterThanOrEqual(MIN_ANTLER_HUE_DISTANCE);
      // Text on the main button.
      expect(contrast(theme.ui.onAccent, theme.ui.accent)).toBeGreaterThanOrEqual(4.5);
    });
  }

  it("warm accents take the theme's green for credentials", () => {
    const p = logoPalette({ bg: "#18181b", panel: "#1f1f23", text: "#e4e4e7", accent: "#f0a030", ok: "#4ade80", warn: "#fbbf24" });
    expect(p.hosts).toBe("#f0a030");
    expect(p.credentials).toBe("#4ade80");
  });
});

describe("optical stroke weight", () => {
  it("only thickens strokes of small marks", () => {
    expect(opticalStroke(STROKE.mark, 280, 280)).toBe(STROKE.mark);
    expect(opticalStroke(STROKE.mark, 280, 96)).toBe(STROKE.mark);
    expect(opticalStroke(STROKE.mark, 280, 16) * (16 / 280)).toBeCloseTo(1.25);
    expect(opticalStroke(STROKE.eyes, 280, 32) * (32 / 280)).toBeCloseTo(1.25);
  });
});
