import { useState } from "react";
import { hub } from "../../../lib/api";
import type { CommentDraft } from "./Artboard";
import { useSubmission } from "./useSubmission";

/** The comment being written on an artboard of `page`, and sending it to the Designer. */
export function useCommentDraft(code: string, page: string | undefined, say: (message: string) => void) {
  const [draft, setDraft] = useState<CommentDraft | null>(null);
  const { pending, submit } = useSubmission();

  function send() {
    if (!draft || draft.page !== page || !draft.text.trim()) return;
    void submit(async () => {
      try {
        const { page, file, text, x, y } = draft;
        await hub.canvasComment(code, page, file, text.trim(), `at ${Math.round(x)},${Math.round(y)}`);
        setDraft((latest) => latest === draft ? null : latest);
        say("Comment sent to Designer");
      } catch (e) {
        say(String(e));
      }
    });
  }

  return { draft, setDraft, pending, send };
}
