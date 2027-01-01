import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useState } from "react";

export default function WindowControls({ preview }: { preview: boolean }) {
  const [appWindow] = useState(() => preview ? null : getCurrentWindow());
  const nativeFullscreen = !!appWindow && /Macintosh/.test(navigator.userAgent);
  const [expanded, setExpanded] = useState(false);
  async function toggleWindow() {
    if (!appWindow) return;
    if (nativeFullscreen) {
      await appWindow.setFullscreen(!(await appWindow.isFullscreen()));
    } else {
      await appWindow.toggleMaximize();
    }
  }

  useEffect(() => {
    if (!appWindow) return;
    let active = true;
    const refresh = async () => {
      const next = nativeFullscreen ? await appWindow.isFullscreen() : await appWindow.isMaximized();
      if (active) setExpanded(next);
    };
    const unlisten = appWindow.onResized(refresh);
    void refresh();
    return () => {
      active = false;
      void unlisten.then(stop => stop());
    };
  }, [appWindow, nativeFullscreen]);

  const restoreIcon = "M3 3V1h8v8H9 M1 3h8v8H1Z";
  const maximizeIcon = "M1 1h10v10H1Z";
  const toggleLabels = nativeFullscreen
    ? { expand: "Enter Full Screen", restore: "Exit Full Screen" }
    : { expand: "Maximize", restore: "Restore" };
  const toggle = expanded ? toggleLabels.restore : toggleLabels.expand;
  return <div className="window-controls">
    <button className="win-btn" aria-label="Minimize" title="Minimize" onClick={() => appWindow?.minimize()}>
      <svg aria-hidden="true" viewBox="0 0 12 12"><path d="M1 6h10" /></svg>
    </button>
    <button className="win-btn" aria-label={toggle} title={toggle} onClick={toggleWindow}>
      <svg aria-hidden="true" viewBox="0 0 12 12">
        <path d={expanded ? restoreIcon : maximizeIcon} data-restore={preview ? restoreIcon : undefined} />
      </svg>
    </button>
    <button className="win-btn is-close" aria-label="Close" title="Close" onClick={() => appWindow?.close()}>
      <svg aria-hidden="true" viewBox="0 0 12 12"><path d="M1 1l10 10M11 1L1 11" /></svg>
    </button>
  </div>;
}
