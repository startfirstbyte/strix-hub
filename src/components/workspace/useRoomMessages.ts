import { useEffect, useState } from "react";
import { hub, type Message } from "../../lib/api";

export function useRoomMessages(code: string) {
  const [messages, setMessages] = useState<Message[]>([]);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    let after = 0;
    let timer = window.setTimeout(poll, 0);
    setMessages([]);
    setError(null);

    async function poll() {
      try {
        const fresh = await hub.messages(code, after);
        if (!active) return;
        const byId = new Map(fresh.filter((message) => message.id > after).map((message) => [message.id, message]));
        const additions = [...byId.values()].sort((a, b) => a.id - b.id);
        const last = additions.at(-1);
        if (last) {
          after = last.id;
          setMessages((previous) => [...previous, ...additions]);
        }
        setError(null);
      } catch (error) {
        if (active) setError(String(error));
      } finally {
        if (active) timer = window.setTimeout(poll, 2000);
      }
    }

    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [code]);

  return { messages, error };
}
