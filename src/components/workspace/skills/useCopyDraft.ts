import { useState } from "react";
import { draftClipboardText, type SkillText } from "./skillDraft";

/** Copy my draft: puts the typed text on the clipboard, for a draft that cannot be saved as it is. */
export function useCopyDraft(aliveRef: { current: boolean }, onError: (message: string | null) => void) {
  const [copied, setCopied] = useState(false);

  function copy(text: SkillText) {
    const payload = draftClipboardText(text);
    const clipboard = globalThis.navigator?.clipboard;
    if (!clipboard?.writeText) {
      onError("Clipboard is unavailable in this window.");
      return;
    }
    void clipboard.writeText(payload).then(
      () => {
        if (aliveRef.current) {
          setCopied(true);
          onError(null);
        }
      },
      (error: unknown) => {
        if (aliveRef.current) onError(`Could not copy draft: ${String(error)}`);
      },
    );
  }

  return { copied, copy, forget: () => setCopied(false) };
}
