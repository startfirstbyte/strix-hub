import { useContext } from "react";
import { OpenPreviewContext, previewKey, type PreviewItem } from "./previewItem";

export default function ExpandButton({ item, onDialog }: { item: PreviewItem; onDialog: () => void }) {
  const opener = useContext(OpenPreviewContext);
  return (
    <button type="button" className="mini-act" aria-haspopup={opener ? undefined : "dialog"}
      aria-pressed={opener ? opener.activeKey === previewKey(item) : undefined}
      onClick={(event) => {
        // WebKit may skip focus on click. Both views restore focus to the trigger.
        event.currentTarget.focus();
        if (opener) opener.open(item);
        else onDialog();
      }}>Expand</button>
  );
}
