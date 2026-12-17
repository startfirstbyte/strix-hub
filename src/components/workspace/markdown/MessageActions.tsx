import { useEffect, useState } from "react";
import { Icon } from "../../../lib/icons";

export function RawToggle({ raw, onToggle }: { raw: boolean; onToggle: () => void }) {
  return (
    <button type="button" className="mini-act" aria-pressed={raw}
      title={raw ? "Show formatted reply" : "Show raw text"} onClick={onToggle}>
      {raw ? "Formatted" : "Raw"}
    </button>
  );
}

export function CopyButton({ text, idleLabel = "Copy" }: { text: string; idleLabel?: string }) {
  const [result, setResult] = useState<"Copied" | "Copy failed" | null>(null);
  useEffect(() => {
    if (!result) return;
    const timer = setTimeout(() => setResult(null), 1500);
    return () => clearTimeout(timer);
  }, [result]);

  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      setResult("Copied");
    } catch {
      setResult("Copy failed");
    }
  }

  return (
    <button type="button" className="mini-act" title="Copy to clipboard" aria-live="polite" onClick={copy}>
      {result === "Copied" ? Icon.check(14) : Icon.copy(14)}{result ?? idleLabel}
    </button>
  );
}
