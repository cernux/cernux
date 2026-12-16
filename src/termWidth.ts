import { Unicode11Addon } from "@xterm/addon-unicode11";
import type { IUnicodeVersionProvider, Terminal } from "@xterm/xterm";

const EMOJI = /^\p{Emoji_Presentation}$/u;
const FLAG_LETTER = /^\p{Regional_Indicator}$/u;

/** Emoji newer than the add-on's tables (Unicode 11) are two cells wide too. */
export function wideEmoji(code: number): boolean {
  if (code < 0x1f000 || code > 0x1ffff) return false;
  const c = String.fromCodePoint(code);
  return EMOJI.test(c) && !FLAG_LETTER.test(c);
}

/**
 * Count character widths as today's servers do. xterm.js counts emoji as one cell wide by default
 * and shells as two: the cursor was then drawn away from where the typed text really goes.
 */
export function serverWidths(term: Terminal) {
  const register = (p: IUnicodeVersionProvider) => {
    const base = p.wcwidth.bind(p);
    const newer = new Map<number, 0 | 1 | 2>();
    p.wcwidth = (code) => {
      const w = base(code);
      if (w !== 1 || code < 0x1f000) return w;
      let n = newer.get(code);
      if (n === undefined) newer.set(code, (n = wideEmoji(code) ? 2 : 1));
      return n;
    };
    term.unicode.register(p);
  };
  new Unicode11Addon().activate({ unicode: { register } } as unknown as Terminal);
  term.unicode.activeVersion = "11";
}
