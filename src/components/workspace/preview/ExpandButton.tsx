import { useContext } from "react";
import { focusTrigger, OpenPreviewContext, previewKey, type PreviewItem } from "./previewItem";

export default function ExpandButton({ item, onDialog }: { item: PreviewItem; onDialog: () => void }) {
  const opener = useContext(OpenPreviewContext);
  return (
    <button type="button" className="mini-act" aria-haspopup={opener ? undefined : "dialog"}
      aria-pressed={opener ? opener.activeKey === previewKey(item) : undefined}
      onClick={(event) => {
        focusTrigger(event);
        if (opener) opener.open(item);
        else onDialog();
      }}>Expand</button>
  );
}
