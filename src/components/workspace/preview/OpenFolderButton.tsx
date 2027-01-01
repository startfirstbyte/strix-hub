import { useState } from "react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";

/** Shows the file in the OS file manager without opening or running it. */
export default function OpenFolderButton({ path, className }: { path: string; className: string }) {
  // Kept with its path, so a failure is never shown for another file.
  const [failure, setFailure] = useState<{ path: string; reason: string } | null>(null);
  const reason = failure?.path === path ? failure.reason : null;

  async function reveal() {
    try {
      await revealItemInDir(path);
      setFailure(null);
    } catch (error) {
      console.warn("Could not open folder", path, error);
      setFailure({ path, reason: String(error) });
    }
  }

  return (
    <button type="button" className={className} title={reason ?? path} aria-live="polite" onClick={() => void reveal()}>
      {reason === null ? "Open in folder" : "Can't open folder"}
    </button>
  );
}
