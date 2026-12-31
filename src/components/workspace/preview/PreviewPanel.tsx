import type { Ref } from "react";
import { Icon } from "../../../lib/icons";
import { CopyButton } from "../markdown/MessageActions";
import { TableContent, tableTitle } from "../markdown/TableFrame";
import PreviewHead from "./PreviewHead";
import ImageStage from "./ImageStage";
import FileViewer from "../../inspector/FileViewer";
import type { PreviewItem } from "./previewItem";

export default function PreviewPanel({ item, panelRef, onClose }: {
  item: PreviewItem; panelRef: Ref<HTMLElement>; onClose: () => void;
}) {
  return (
    <aside ref={panelRef} tabIndex={-1} className="pv-panel" aria-label="Preview" onKeyDown={(event) => {
      if (event.key === "Escape") {
        event.stopPropagation();
        onClose();
      }
    }}>
      <PreviewContent item={item} onClose={onClose} />
    </aside>
  );
}

function PreviewContent({ item, onClose }: { item: PreviewItem; onClose: () => void }) {
  switch (item.kind) {
    case "file": return <FileViewer file={item.file} onClose={onClose} />;
    case "local": return <FileViewer local={item.file} onClose={onClose} />;
    case "table": return (
      <>
        <PreviewHead icon={Icon.file(16)} name={tableTitle(item.table)} onClose={onClose} />
        <div className="pv-tools"><span className="pv-actions"><CopyButton text={item.table.raw} /></span></div>
        <div className="pv-body"><TableContent table={item.table} /></div>
      </>
    );
    case "graph": return (
      <>
        <PreviewHead icon={Icon.image(16)} name="Graph · Mermaid" onClose={onClose} />
        <ImageStage plain src={item.image.url} name="Graph · Mermaid" path="" dimensions={item.image}
          actions={<CopyButton text={item.code} />} />
      </>
    );
  }
}
