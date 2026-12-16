import { Terminal } from "@xterm/xterm";
import { expect, test } from "vitest";
import { serverWidths, wideEmoji } from "./termWidth";

const written = (term: Terminal, s: string) => new Promise<void>((r) => term.write(s, r));

test("characters are as wide as the server counts them", async () => {
  const term = new Terminal({ allowProposedApi: true, cols: 80, rows: 5 });
  serverWidths(term);
  for (const [s, width] of [["a\u00e7\u00e3\u20ac", 4], ["\u65e5\u672c", 4], ["\u{1f680}", 2], ["\u{1fae0}\u{1f7e2}\u{1f972}", 6], ["\u26a0\ufe0f", 1], ["\u{1f1f5}\u{1f1f9}", 2], ["\u2500\u2588", 2], ["e\u0301", 1]] as [string, number][]) {
    await written(term, "\x1bc" + s);
    expect([s, term.buffer.active.cursorX]).toEqual([s, width]);
  }
  expect(wideEmoji(0x1f1f5) || wideEmoji(0x41) || wideEmoji(0x1f321)).toBe(false);
});
