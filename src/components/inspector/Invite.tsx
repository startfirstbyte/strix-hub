import { useState } from "react";
import type { RoomInfo } from "../../lib/api";
import { Icon } from "../../lib/icons";

/** Thêm agent: hiện Hub chưa tự mở phiên agent (bước 3), nên dán lời mời vào phiên. */
export default function Invite({ room, onClose }: { room: RoomInfo; onClose: () => void }) {
  const [copied, setCopied] = useState(false);
  return (
    <div className="scrim" onClick={onClose}>
      <div className="dialog" role="dialog" aria-labelledby="it" onClick={(e) => e.stopPropagation()}>
        <div className="row"><h2 id="it">Add agent</h2><button className="btn icon-btn" aria-label="Close" onClick={onClose}>{Icon.x()}</button></div>
        <p className="small muted">Open a Claude Code or Antigravity session in the project folder and paste this. The agent joins and waits for a role.</p>
        <div className="snippet"><pre>{room.invite_text}</pre></div>
        <div className="row">
          <span className="grow" />
          <button className="pri" onClick={() => { void navigator.clipboard.writeText(room.invite_text); setCopied(true); }}>
            {copied ? "Copied" : "Copy invite"}
          </button>
        </div>
      </div>
    </div>
  );
}
