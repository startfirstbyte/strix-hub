import { useQuery } from "@tanstack/react-query";
import { hub, type Message } from "../../lib/api";
import { useStickyError } from "../../stores/hubQueries";

const EMPTY_MESSAGES: Message[] = [];

export function useRoomMessages(code: string) {
  const { data, error } = useQuery({
    queryKey: ["room", code, "messages"],
    queryFn: async ({ client, queryKey }) => {
      const previous = client.getQueryData<Message[]>(queryKey) ?? EMPTY_MESSAGES;
      const after = previous.at(-1)?.id ?? 0;
      const fresh = await hub.messages(code, after);
      const byId = new Map(fresh.filter((message) => message.id > after).map((message) => [message.id, message]));
      if (!byId.size) return previous;
      const additions = [...byId.values()].sort((a, b) => a.id - b.id);
      return [...previous, ...additions];
    },
    refetchInterval: 2000,
    refetchIntervalInBackground: true,
  });

  return {
    messages: data ?? EMPTY_MESSAGES,
    error: useStickyError(["room", code, "messages"], error, data !== undefined),
    // Until the first success, including failed reads.
    loading: data === undefined,
  };
}
