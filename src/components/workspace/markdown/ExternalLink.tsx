import type { ReactNode } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";

/** Button instead of `<a href>`: right-clicking an anchor would navigate the whole app window. */
export default function ExternalLink({ url, children }: { url: string; children: ReactNode }) {
  return (
    <button type="button" className="md-link" title={url}
      onClick={() => void openUrl(url).catch((e) => console.warn("Could not open link", url, e))}>
      {children}
    </button>
  );
}
