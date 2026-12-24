/**
 * Each swatch previews the theme's --ground, --surface and --accent from src/styles/base.css.
 * Auto has no swatch: the menu splits it between the Light and Night previews.
 */
export const LIGHT_SWATCH = ["#E6EBE8", "#F7F9F8", "#2E6A63"] as const;
export const NIGHT_SWATCH = ["#0B0D11", "#141821", "#8AB4FF"] as const;

export const THEMES = [
  { id: "auto", label: "Auto", hint: "Follow the system", swatch: null },
  { id: "light", label: "Light", hint: "Morning Mist", swatch: LIGHT_SWATCH },
  { id: "night", label: "Night", hint: "Deep black-blue", swatch: NIGHT_SWATCH },
  { id: "graphite", label: "Graphite", hint: "Neutral gray", swatch: ["#121213", "#1A1A1C", "#7FCFE0"] },
  { id: "forest", label: "Forest", hint: "Deep green", swatch: ["#0B1310", "#121C18", "#7FD1A0"] },
  { id: "plum", label: "Plum", hint: "Midnight violet", swatch: ["#110D16", "#19141F", "#C3A6FF"] },
  { id: "ember", label: "Ember", hint: "Warm brown", swatch: ["#120F0C", "#1B1613", "#F0B470"] },
] as const;

export type ThemeId = typeof THEMES[number]["id"];

const KEY = "strix.theme";

export function savedTheme(): ThemeId {
  try {
    const value = localStorage.getItem(KEY);
    return THEMES.some(theme => theme.id === value) ? value as ThemeId : "auto";
  } catch {
    return "auto";
  }
}

/** Auto leaves data-theme off so the system color scheme decides. */
export function applyTheme(theme: ThemeId) {
  const root = document.documentElement;
  if (theme === "auto") root.removeAttribute("data-theme");
  else root.dataset.theme = theme;
  try { localStorage.setItem(KEY, theme); } catch { /* Storage may be unavailable. */ }
}
