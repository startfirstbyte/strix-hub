import { useRef, useState } from "react";

/** One write at a time: a second submit is dropped while the first is pending. */
export function useSubmission() {
  const inFlight = useRef(false);
  const [pending, setPending] = useState(false);

  async function submit(write: () => Promise<void>) {
    if (inFlight.current) return;
    inFlight.current = true;
    setPending(true);
    try {
      await write();
    } finally {
      inFlight.current = false;
      setPending(false);
    }
  }

  return { pending, submit };
}
