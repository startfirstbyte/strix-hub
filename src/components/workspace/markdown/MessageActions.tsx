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

export function CopyButton({ text }: { text: string }) {
  const [label, setLabel] = useState("Copy");
  useEffect(() => {
    if (label === "Copy") return;
    const timer = setTimeout(() => setLabel("Copy"), 1500);
    return () => clearTimeout(timer);
  }, [label]);

  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      setLabel("Copied");
    } catch {
      setLabel("Copy failed");
    }
  }

  return (
    <button type="button" className="mini-act" title="Copy to clipboard" aria-live="polite" onClick={copy}>
      {label === "Copied" ? Icon.check(14) : Icon.copy(14)}{label}
    </button>
  );
}
