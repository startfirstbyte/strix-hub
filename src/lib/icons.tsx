// The 1.75, the same design.
import type { ReactNode } from "react";
import type { Provider } from "./api";
import { PROVIDERS } from "./providers";

function I({ children, size = 20 }: { children: ReactNode; size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.75}
      strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" style={{ flex: "none" }}>
      {children}
    </svg>
  );
}

export const Icon = {
  plus: (s?: number) => <I size={s}><path d="M12 5v14M5 12h14" /></I>,
  pin: (s?: number) => <I size={s}><path d="M9 4h6l-1 6 3 3v2H7v-2l3-3zM12 15v6" /></I>,
  folder: (s?: number) => <I size={s}><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" /></I>,
  branch: (s?: number) => <I size={s}><circle cx="6" cy="5" r="2" /><circle cx="6" cy="19" r="2" /><circle cx="18" cy="7" r="2" /><path d="M6 7v10M18 9c0 5-6 4-12 8" /></I>,
  settings: (s?: number) => <I size={s}><circle cx="12" cy="12" r="3" /><path d="M12 2.5v3M12 18.5v3M2.5 12h3M18.5 12h3M5.3 5.3l2.1 2.1M16.6 16.6l2.1 2.1M18.7 5.3l-2.1 2.1M7.4 16.6l-2.1 2.1" /></I>,
  sidebar: (s?: number) => <I size={s}><rect x="2" y="3.5" width="20" height="17" rx="3" /><path d="M7 9v6" /></I>,
  canvas: (s?: number) => <I size={s}><rect x="3" y="4" width="18" height="16" rx="2" /><path d="M14 4v16" /><path d="M17 8h1M17 11h1" /></I>,
  x: (s?: number) => <I size={s}><path d="M6 6l12 12M18 6L6 18" /></I>,
  send: (s?: number) => <I size={s}><path d="M4 12l16-8-6 16-2-7z" /></I>,
  play: (s?: number) => <I size={s}><path d="M7 5l12 7-12 7z" /></I>,
  gauge: (s?: number) => <I size={s}><path d="M4 18a9 9 0 1 1 16 0" /><path d="m12 14 4-5" /></I>,
  clock: (s?: number) => <I size={s}><circle cx="12" cy="12" r="9" /><path d="M12 7v5l3 2" /></I>,
  refresh: (s?: number) => <I size={s}><path d="M20 11a8 8 0 1 0-2.3 5.7" /><path d="M20 4v7h-7" /></I>,
  check: (s?: number) => <I size={s}><path d="M5 12.5l4.5 4.5L19 7.5" /></I>,
  xCircle: (s?: number) => <I size={s}><circle cx="12" cy="12" r="9" /><path d="M9 9l6 6M15 9l-6 6" /></I>,
  okCircle: (s?: number) => <I size={s}><circle cx="12" cy="12" r="9" /><path d="M8 12.5l2.5 2.5L16 9.5" /></I>,
  dashCircle: (s?: number) => <I size={s}><circle cx="12" cy="12" r="9" strokeDasharray="3.5 3.57" /></I>,
  spinner: (s?: number) => <I size={s}><circle cx="12" cy="12" r="9" opacity={0.25} /><path d="M12 3a9 9 0 0 1 9 9" /></I>,
  dotCircle: (s?: number) =><I size={s}><circle cx="12" cy="12" r="9" /><circle cx="12" cy="12" r="2" fill="currentColor" /></I>,
  merge: (s?: number) => <I size={s}><circle cx="6" cy="5" r="2" /><circle cx="6" cy="19" r="2" /><circle cx="18" cy="12" r="2" /><path d="M6 7v10M6 8c0 3 3 4 10 4" /></I>,
  pr: (s?: number) => <I size={s}><circle cx="6" cy="5" r="2" /><circle cx="6" cy="19" r="2" /><circle cx="18" cy="19" r="2" /><path d="M6 7v10M18 17V9a3 3 0 0 0-3-3h-4M13 3.5 10.5 6 13 8.5" /></I>,
  comment: (s?: number) => <I size={s}><path d="M21 12a8 8 0 0 1-11.6 7.1L4 20l1-4.6A8 8 0 1 1 21 12z" /></I>,
  select: (s?: number) => <I size={s}><path d="M5 3l14 7-6 2-2 6z" /></I>,
  target: (s?: number) => <I size={s}><path d="M4 9V5a1 1 0 0 1 1-1h4M15 4h4a1 1 0 0 1 1 1v4M20 15v4a1 1 0 0 1-1 1h-4M9 20H5a1 1 0 0 1-1-1v-4" /><circle cx="12" cy="12" r="2.5" /></I>,
  file: (s?: number) => <I size={s}><path d="M6 3h9l4 4v14H6z" /><path d="M14 3v5h5" /><path d="M9 13h6M9 17h6" /></I>,
  paperclip: (s?: number) => <I size={s}><path d="m21.44 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48" /></I>,
  image: (s?: number) => <I size={s}><rect x="3" y="4" width="18" height="16" rx="2" /><circle cx="9" cy="10" r="2" /><path d="M21 16l-5-5-9 9" /></I>,
  link: (s?: number) => <I size={s}><path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1" /><path d="M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1" /></I>,
  plug: (s?: number) => <I size={s}><path d="M9 7V3M15 7V3M7 7h10v4a5 5 0 0 1-10 0z" /><path d="M12 16v5" /></I>,
  book: (s?: number) => <I size={s}><path d="M4 19.5v-15A2.5 2.5 0 0 1 6.5 2H20v20H6.5a2.5 2.5 0 0 1 0-5H20" /><path d="M8 7h8M8 11h6" /></I>,
  copy: (s?: number) => <I size={s}><rect x="8" y="8" width="12" height="12" rx="2" /><path d="M16 8V5a1 1 0 0 0-1-1H5a1 1 0 0 0-1 1v10a1 1 0 0 0 1 1h3" /></I>,
  warning: (s?: number) => <I size={s}><path d="M12 4 2.8 20h18.4zM12 10v4M12 17v.01" /></I>,
  arrowUp: (s?: number) => <I size={s}><path d="M12 19V5m-6 6 6-6 6 6" /></I>,
  shield: (s?: number) => <I size={s}><path d="M12 3 5 6v5c0 4.5 3 8 7 10 4-2 7-5.5 7-10V6z" /></I>,
  chevronDown: (s?: number) => <I size={s}><path d="m6 9 6 6 6-6" /></I>,
  chevronLeft: (s?: number) => <I size={s}><path d="m15 6-6 6 6 6" /></I>,
  chevronRight: (s?: number) => <I size={s}><path d="m9 6 6 6-6 6" /></I>,
  search: (s?: number) => <I size={s}><circle cx="11" cy="11" r="6.5" /><path d="m16 16 4.5 4.5" /></I>,
  more: (s?: number) => <I size={s}><circle cx="5" cy="12" r="1.2" /><circle cx="12" cy="12" r="1.2" /><circle cx="19" cy="12" r="1.2" /></I>,
  hand: (s?: number) => <I size={s}><path d="M8 11V5a1.5 1.5 0 0 1 3 0v5M11 10V4a1.5 1.5 0 0 1 3 0v6M14 10V5.5a1.5 1.5 0 0 1 3 0V14a6 6 0 0 1-6 6h-.5a6 6 0 0 1-4.9-2.6L3.4 14a1.5 1.5 0 0 1 2.4-1.8L8 14" /></I>,
  expand: (s?: number) => <I size={s}><path d="M14 4h6v6M10 20H4v-6M20 4l-7 7M4 20l7-7" /></I>,
  minus: (s?: number) => <I size={s}><path d="M5 12h14" /></I>,
  edit: (s?: number) => <I size={s}><path d="M4 20h4L19 9l-4-4L4 16z" /><path d="M13.5 6.5l4 4" /></I>,
  star: (s?: number, filled = false) => <I size={s}><path d="M12 2.5l2.9 5.9 6.5.9-4.7 4.6 1.1 6.5L12 17.3l-5.8 3.1 1.1-6.5-4.7-4.6 6.5-.9z" fill={filled ? "currentColor" : "none"} /></I>,
};

const providerMarks: Record<Provider, ReactNode> = {
  claude: <I size={14}><path d="M12 2.5v19M4.2 6.8l15.6 10.4M19.8 6.8L4.2 17.2M2.5 12h19"/></I>,
  antigravity: <I size={14}><path d="M5 19L12 5l7 14"/><path d="M8.5 14.5c2.2-1.4 4.8-1.4 7 0"/><circle cx="12" cy="4" r="1.2" fill="currentColor" stroke="none"/></I>,
  codex: <I size={14}><path d="M12 3l7.5 4.3v9.4L12 21l-7.5-4.3V7.3z"/><circle cx="12" cy="12" r="2.6"/><path d="M12 3v6.4M19.5 7.3L14.2 10.7M19.5 16.7l-5.3-3.4M12 21v-6.4M4.5 16.7l5.3-3.4M4.5 7.3l5.3 3.4"/></I>,
};

export function ProviderBadge({ name }: { name: string }) {
  const key = name.trim().toLowerCase();
  const provider = PROVIDERS.find(({ id, app, subtitle }) =>
    key === id || key === app || key === subtitle.toLowerCase());
  return (
    <span className={`prov-badge ${provider?.dotClass ?? ""}`} aria-hidden="true">
      {provider ? providerMarks[provider.id] : <I size={14}><circle cx="12" cy="12" r="7" /></I>}
    </span>
  );
}
