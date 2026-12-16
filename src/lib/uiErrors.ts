// Forward UI errors to the desktop log. The rules for what is sent are in `uiErrorReport.ts`.
import { hub } from "./api";
import { createReporter, isBrowserNotice } from "./uiErrorReport";
import type { View } from "../App";

let currentRoute: View["kind"] = "lobby";

/** Remember the open view for later reports. Only its kind, so no room code is kept. */
export function setUiRoute(route: View["kind"]): void {
  currentRoute = route;
}

export const reportUiError = createReporter(hub.logUiError, () => currentRoute);

/** Report errors that no React error boundary catches. */
export function installGlobalErrorHandlers(): void {
  // `error` is missing for some browser errors, which then carry only a message.
  window.addEventListener("error", (e) => {
    if (e.error || !isBrowserNotice(e.message)) reportUiError(e.error ?? e.message);
  });
  window.addEventListener("unhandledrejection", (e) => reportUiError(e.reason));
}
