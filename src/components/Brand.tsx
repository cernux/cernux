// Cernux mark and logo, drawn inline so the --logo-* custom properties of the active theme apply
// and follow theme changes live (an SVG loaded with <img> does not inherit them). No <style>
// element and no ids: several copies can coexist without leaking classes or duplicating ids.
import {
  ANTLER_PATH,
  BRAND,
  EYES_PATH,
  FACE_PATH,
  ICON,
  LOGO,
  NOSE_PATH,
  OFFICIAL_PALETTE as O,
  opticalStroke,
  STROKE,
} from "../brand";

const v = (name: string, fallback: string) => `var(${name}, ${fallback})`;
const C = {
  background: v("--logo-background", O.background),
  hosts: v("--logo-hosts", O.hosts),
  credentials: v("--logo-credentials", O.credentials),
  face: v("--logo-face", O.face),
  faceFill: v("--logo-face-fill", O.face_fill),
};

/** Antlers and head, centred on x = 0 (the transform places them on the canvas, `scale` times
 * the icon's size). `px` is the rendered width (CSS px) of the `canvas`-unit canvas, for the
 * optical stroke weight of small marks. */
function Head(props: { x: number; y: number; scale?: number; canvas: number; px: number }) {
  const k = props.scale ?? 1;
  const w = (official: number) => opticalStroke(official * k, props.canvas, props.px) / k;
  const antler = (color: string, mirror: boolean) => (
    <g
      transform={mirror ? "scale(-1 1)" : undefined}
      style={{ color }}
      fill="none"
      stroke="currentColor"
      strokeWidth={w(STROKE.mark)}
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d={ANTLER_PATH} />
    </g>
  );
  return (
    <g transform={`translate(${props.x} ${props.y})${k === 1 ? "" : ` scale(${k})`}`} strokeLinecap="round" strokeLinejoin="round">
      {/* Left: host sources / inventories. Right: credential managers. They meet in the head. */}
      {antler(C.hosts, true)}
      {antler(C.credentials, false)}
      <path style={{ stroke: C.face, fill: C.faceFill }} strokeWidth={w(STROKE.mark)} d={FACE_PATH} />
      <path style={{ stroke: C.face }} fill="none" strokeWidth={w(STROKE.eyes)} d={EYES_PATH} />
      <path style={{ fill: C.face }} d={NOSE_PATH} />
    </g>
  );
}

/** The square icon (deer head with both antlers), optionally on its rounded background. */
export function CernuxMark(props: { size: number; background?: boolean; title?: string; className?: string }) {
  const { size } = props;
  return (
    <svg
      className={props.className}
      width={size}
      height={size}
      viewBox={`0 0 ${ICON.size} ${ICON.size}`}
      role="img"
      aria-label={props.title ?? BRAND.name}
    >
      {props.background && <rect style={{ fill: C.background }} width={ICON.size} height={ICON.size} rx={ICON.rx} />}
      <Head x={ICON.origin[0]} y={ICON.origin[1]} canvas={ICON.size} px={size} />
    </svg>
  );
}

/** The full logo: mark, CERNUX wordmark and tagline. */
export function CernuxLogo(props: { width: number; background?: boolean; className?: string }) {
  const { width } = props;
  const height = (width * LOGO.height) / LOGO.width;
  return (
    <svg
      className={props.className}
      width={width}
      height={height}
      viewBox={`0 0 ${LOGO.width} ${LOGO.height}`}
      role="img"
      aria-label={`${BRAND.name} - ${BRAND.tagline}`}
    >
      {props.background && <rect style={{ fill: C.background }} width={LOGO.width} height={LOGO.height} rx={LOGO.rx} />}
      <Head x={LOGO.origin[0]} y={LOGO.origin[1]} scale={LOGO.scale} canvas={LOGO.width} px={width} />
      <text
        style={{ fill: C.face }}
        x={LOGO.wordmark.x}
        y={LOGO.wordmark.y}
        fontFamily={LOGO.font}
        fontSize={LOGO.wordmark.size}
        fontWeight={LOGO.wordmark.weight}
        textAnchor="middle"
        letterSpacing={LOGO.wordmark.spacing}
      >
        {BRAND.name.toUpperCase()}
      </text>
      <text
        style={{ fill: C.hosts }}
        x={LOGO.tagline.x}
        y={LOGO.tagline.y}
        fontFamily={LOGO.font}
        fontSize={LOGO.tagline.size}
        textAnchor="middle"
        letterSpacing={LOGO.tagline.spacing}
      >
        {BRAND.tagline.toUpperCase()}
      </text>
    </svg>
  );
}
