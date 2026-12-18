import { useEffect, useRef, useState, type CSSProperties } from "react";
import { Icon } from "../../lib/icons";
import { LIGHT_SWATCH, NIGHT_SWATCH, THEMES, applyTheme, savedTheme, type ThemeId } from "../../lib/theme";
import WindowControls from "./WindowControls";

type ThemeOption = typeof THEMES[number];
type SwatchStyle = CSSProperties & Record<"--sw-a" | "--sw-b" | "--sw-dot", string>;

/** Auto previews Light and Night side by side, without an accent dot. */
function swatchStyle(option: ThemeOption): SwatchStyle {
  if (!option.swatch) return { "--sw-a": LIGHT_SWATCH[1], "--sw-b": NIGHT_SWATCH[1], "--sw-dot": "transparent" };
  const [ground, surface, accent] = option.swatch;
  return { "--sw-a": surface, "--sw-b": ground, "--sw-dot": accent };
}

function SettingsMenu() {
  const [open, setOpen] = useState(false);
  const [theme, setTheme] = useState<ThemeId>(savedTheme);
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => applyTheme(theme), [theme]);
  useEffect(() => {
    if (!open) return;
    const dismiss = (event: Event) => {
      if (!box.current?.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener("pointerdown", dismiss);
    return () => document.removeEventListener("pointerdown", dismiss);
  }, [open]);
  return <div className="settings" ref={box} onKeyDown={event => { if (event.key === "Escape") setOpen(false); }}>
    <button className="btn icon-btn-sm" aria-haspopup="menu" aria-expanded={open}
      aria-label="Settings" title="Settings" onClick={() => setOpen(value => !value)}>{Icon.settings(16)}</button>
    {open && <div className="menu settings-menu" role="menu" aria-label="Settings">
      <div className="settings-title muted xs">Theme</div>
      <div className="theme-grid" role="group" aria-label="Theme">
        {THEMES.map(option => <button key={option.id} role="menuitemradio" aria-checked={theme === option.id}
          title={option.hint} className="btn theme-opt" onClick={() => setTheme(option.id)}>
          <span className="theme-swatch" style={swatchStyle(option)} aria-hidden="true" />
          <span className="cut">{option.label}</span>
          {/* The tooltip reaches only pointer users, so screen readers get the hint as text. */}
          <span className="sr">{option.hint}</span>
        </button>)}
      </div>
    </div>}
  </div>;
}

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
    <SettingsMenu />
    {(previewWindow || (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window)) &&
      <WindowControls preview={previewWindow} />}
  </header>;
}
