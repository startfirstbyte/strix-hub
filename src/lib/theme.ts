export const THEMES = [
  { id: "auto", label: "Auto", hint: "Follow the system" },
  { id: "light", label: "Light", hint: "Morning Mist" },
  { id: "night", label: "Night", hint: "Deep black-blue" },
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
