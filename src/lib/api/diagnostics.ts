import { invoke } from "@tauri-apps/api/core";
import type { UiErrorReport } from "../uiErrorReport.ts";

export const diagnosticsApi = {
  /** Write a redacted UI error to the desktop log (see `lib/uiErrors.ts`). */
  logUiError: (report: UiErrorReport) => invoke<void>("log_ui_error", { ...report }),
};
