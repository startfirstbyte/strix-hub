import { useQuery } from "@tanstack/react-query";
import { hub, type Message } from "../../lib/api";
import { HIDDEN_CRITICAL_POLL_MS, useStickyError, useVisibilityPolling } from "../../stores/hubQueries";

const EMPTY_MESSAGES: Message[] = [];

export function useRoomMessages(code: string) {
  const queryKey = ["room", code, "messages"];
  const refetchInterval = useVisibilityPolling(queryKey, 2000, { hidden: HIDDEN_CRITICAL_POLL_MS });
  const { data, error } = useQuery({
    queryKey,
    queryFn: async ({ client, queryKey: key }) => {
      const previous = client.getQueryData<Message[]>(key) ?? EMPTY_MESSAGES;
      const after = previous.at(-1)?.id ?? 0;
      const fresh = await hub.messages(code, after);
      const byId = new Map(fresh.filter((message) => message.id > after).map((message) => [message.id, message]));
      if (!byId.size) return previous;
      const additions = [...byId.values()].sort((a, b) => a.id - b.id);
      return [...previous, ...additions];
    },
    refetchInterval,
    refetchIntervalInBackground: true,
  });

  return {
    messages: data ?? EMPTY_MESSAGES,
    error: useStickyError(queryKey, error, data !== undefined),
    // Until the first success, including failed reads.
    loading: data === undefined,
  };
}
