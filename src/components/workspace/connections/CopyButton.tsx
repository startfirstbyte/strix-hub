import { useState } from "react";

function copyText(text: string): Promise<void> {
  return navigator.clipboard.writeText(text);
}

export default function CopyButton({ text, onError }: { text: string; onError?: (message: string) => void }) {
  const [copied, setCopied] = useState(false);
  return (
    <button
      className="btn"
      onClick={() => {
        copyText(text)
          .then(() => {
            setCopied(true);
            setTimeout(() => setCopied(false), 1500);
          })
          .catch((e) => onError?.(`Could not copy: ${String(e)}`));
      }}
    >
      {copied ? "Copied" : "Copy"}
    </button>
  );
}
