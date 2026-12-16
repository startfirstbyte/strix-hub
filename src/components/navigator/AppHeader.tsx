import { Icon } from "../../lib/icons";
import WindowControls from "./WindowControls";

export default function AppHeader({ open, onToggle, roomHeader, previewWindow = false }: {
  open: boolean;
  onToggle: () => void;
  previewWindow?: boolean;
  roomHeader?: (element: HTMLDivElement | null) => void;
}) {
  const label = open ? "Collapse sidebar" : "Expand sidebar";
  return <header className="app-header" data-tauri-drag-region="">
    <button className="btn icon-btn-sm nav-toggle" aria-expanded={open} aria-label={label}
      title={label} onClick={onToggle}>{Icon.sidebar(16)}</button>
    <div className="header-content" ref={roomHeader} data-tauri-drag-region="" />
    {(previewWindow || (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window)) &&
      <WindowControls preview={previewWindow} />}
  </header>;
}
