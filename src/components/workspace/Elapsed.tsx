import { useEffect, useState } from "react";
import { duration } from "../../lib/duration.ts";

const nowSeconds = () => Math.floor(Date.now() / 1000);

/**
 * A running clock since `since`, in Unix seconds. It is its own component so that each tick draws
 * only the number. Give it a `key` that changes with what it times, so it does not reuse an old "now".
 */
export default function Elapsed({ since, className = "num muted" }: { since: number; className?: string }) {
  const [now, setNow] = useState(nowSeconds);
  useEffect(() => {
    // Twice a second, so a late timer does not make the number skip. An unchanged value draws nothing.
    const t = window.setInterval(() => setNow(nowSeconds()), 500);
    return () => window.clearInterval(t);
  }, []);
  return <span className={className}>{duration(now - since)}</span>;
}
