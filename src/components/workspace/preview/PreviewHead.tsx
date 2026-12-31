import type { ReactNode } from "react";
import { Icon } from "../../../lib/icons";

export default function PreviewHead({ icon, name, lines, onClose }: {
  icon: ReactNode; name: string; lines?: string | null; onClose: () => void;
}) {
  return (
    <div className="pv-head">
      {icon}<h2 className="cut" title={name}>{name}</h2>
      {lines && <span className="pv-range">:{lines}</span>}
      <span className="grow" />
      <button type="button" className="btn icon-btn" aria-label="Close preview" title="Close preview (Esc)" onClick={onClose}>{Icon.x()}</button>
    </div>
  );
}
