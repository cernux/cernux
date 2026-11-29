import { lazy } from "react";
import { getTermFont } from "../prefs";
import { loadTermFont } from "../fonts";

/**
 * The terminal view (with xterm.js, the largest part of the app) is loaded only by the windows
 * that show a terminal, together with the terminal font: xterm.js measures its cells once, with
 * the font available at that moment (never waits more than 1.5 s for the font). Render it inside
 * a <Suspense>.
 */
const TerminalView = lazy(() =>
  Promise.all([import("./TerminalView"), Promise.race([loadTermFont(getTermFont()), new Promise((r) => setTimeout(r, 1500))])]).then(
    ([m]) => m,
  ),
);

export default TerminalView;
