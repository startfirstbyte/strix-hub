import { useState } from "react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";

/** Shows the file in the OS file manager without opening or running it. */
export default function OpenFolderButton({ path, className }: { path: string; className: string }) {
  const [reason, setReason] = useState<string | null>(null);

  async function reveal() {
    try {
      await revealItemInDir(path);
      setReason(null);
    } catch (error) {
      console.warn("Could not open folder", path, error);
      setReason(String(error));
    }
  }

  return (
    <button type="button" className={className} title={reason ?? path} aria-live="polite" onClick={() => void reveal()}>
      {reason === null ? "Open in folder" : "Can't open folder"}
    </button>
  );
}
