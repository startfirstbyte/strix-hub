import { useState } from "react";
import { hub, type Member } from "../../../lib/api";
import { mentionName } from "../../../lib/mention";
import { useSubmission } from "./useSubmission";

type MemberWithLabels = Member & { labels?: { name: string }[] };
const EMPTY_ASK = { open: false, draft: { text: "" } };

/** Select `@mention` for the Ask Designer button in the labeling room: Prioritize the agent labeled Design, then Master, then First Member. */
function askDesignerTarget(members?: Member[]): string {
  const active: readonly MemberWithLabels[] = (members ?? []).filter((m) => m.status !== "removed");
  const byDesign = active.find((m) => m.labels?.some((l) => l.name.trim().toLowerCase() === "design"));
  const chosen = byDesign ?? active.find((m) => m.master) ?? active[0];
  return chosen ? chosen.label : "Claude";
}

/** The Ask Designer form over the canvas: its draft, and sending it about `page`. */
export function useAskDesigner(
  code: string,
  page: string | undefined,
  members: Member[] | undefined,
  say: (message: string) => void,
) {
  const [ask, setAsk] = useState(EMPTY_ASK);
  const { pending, submit } = useSubmission();
  const mention = askDesignerTarget(members);

  function send() {
    const { draft } = ask;
    const text = draft.text.trim();
    if (!ask.open || !text) return;
    const where = page === undefined ? "" : ` [.strix/canvas/${page}]`;
    void submit(async () => {
      try {
        await hub.say(code, `@${mentionName(mention)}${where} ${text}`);
        setAsk((latest) => latest.draft === draft ? EMPTY_ASK : latest);
        say(`Sent to ${mention}`);
      } catch (e) {
        say(String(e));
      }
    });
  }

  return {
    open: ask.open,
    text: ask.draft.text,
    mention,
    pending,
    send,
    write: (text: string) => setAsk({ open: true, draft: { text } }),
    show: () => setAsk((latest) => ({ ...latest, open: true })),
    hide: () => setAsk((latest) => ({ ...latest, open: false })),
    /** Moves the draft to a new page, so an earlier send does not clear it, even when the form is hidden. */
    retarget: () => setAsk((latest) => latest.draft.text ? { ...latest, draft: { ...latest.draft } } : latest),
  };
}
