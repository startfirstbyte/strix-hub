import { flushSync } from "react-dom";

/**
 * On Linux the webview is WebKitGTK, where capturing the main area can hang the GPU and stop drawing for seconds.
 * The faulty layer is unknown, so every Linux machine skips the transition (docs/design/view-transition.md).
 */
function canAnimate(): boolean {
  if (/Linux/.test(navigator.userAgent)) return false;
  if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) return false;
  return "startViewTransition" in document;
}

/** Run a view change inside the shared main-area transition, or at once where it cannot animate. */
export function withViewTransition(change: () => void) {
  if (!canAnimate()) return change();
  document.startViewTransition(() => flushSync(change));
}
