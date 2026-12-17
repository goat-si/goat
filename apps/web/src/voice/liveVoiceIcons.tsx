// The Live panel's glyphs: one 1.75px monochrome stroke set (DESIGN.md ICON-SYSTEM-01). State is always a glyph
// plus words; no glyph here carries a hue of its own.
import type { ReactNode } from "react";

export type LiveIconName =
  | "mic"
  | "micOff"
  | "stop"
  | "keyboard"
  | "phoneDown"
  | "collapse"
  | "more"
  | "chevronDown"
  | "chevronRight"
  | "arrowDown"
  | "check"
  | "alert"
  | "slash"
  | "ring"
  | "search"
  | "fileText"
  | "send"
  | "branch"
  | "plug"
  | "pointer"
  | "globe"
  | "book"
  | "checkCircle"
  | "wrench"
  | "ear"
  | "volume"
  | "refresh"
  | "pencil";

const PATHS: Readonly<Record<LiveIconName, ReactNode>> = {
  mic: (
    <>
      <rect x="9" y="2" width="6" height="11" rx="3" />
      <path d="M19 10v2a7 7 0 0 1-14 0v-2" />
      <line x1="12" y1="19" x2="12" y2="22" />
    </>
  ),
  micOff: (
    <>
      <line x1="2" y1="2" x2="22" y2="22" />
      <path d="M18.89 13.23A7.12 7.12 0 0 0 19 12v-2" />
      <path d="M5 10v2a7 7 0 0 0 12 5" />
      <path d="M15 9.34V5a3 3 0 0 0-5.68-1.33" />
      <path d="M9 9v3a3 3 0 0 0 5.12 2.12" />
      <line x1="12" y1="19" x2="12" y2="22" />
    </>
  ),
  stop: <rect x="6" y="6" width="12" height="12" rx="2" />,
  keyboard: (
    <>
      <rect x="2" y="5" width="20" height="14" rx="2" />
      <path d="M6 9h.01M10 9h.01M14 9h.01M18 9h.01M6 13h.01M18 13h.01M9 16h6M10 13h.01M14 13h.01" />
    </>
  ),
  phoneDown: (
    <>
      <path d="M10.68 13.31a16 16 0 0 0 3.41 2.6l1.27-1.27a2 2 0 0 1 2.11-.45 12.84 12.84 0 0 0 2.81.7 2 2 0 0 1 1.72 2v3a2 2 0 0 1-2.18 2 19.79 19.79 0 0 1-8.63-3.07 19.42 19.42 0 0 1-3.33-2.67" />
      <path d="M5.19 15.19a19.79 19.79 0 0 1-3.07-8.63A2 2 0 0 1 4.11 4.4h3a2 2 0 0 1 2 1.72 12.84 12.84 0 0 0 .7 2.81 2 2 0 0 1-.45 2.11L8.09 12.3" />
      <line x1="22" y1="2" x2="2" y2="22" />
    </>
  ),
  collapse: (
    <>
      <polyline points="4 14 10 14 10 20" />
      <polyline points="20 10 14 10 14 4" />
      <line x1="14" y1="10" x2="21" y2="3" />
      <line x1="3" y1="21" x2="10" y2="14" />
    </>
  ),
  more: (
    <>
      <circle cx="5" cy="12" r="1" />
      <circle cx="12" cy="12" r="1" />
      <circle cx="19" cy="12" r="1" />
    </>
  ),
  chevronDown: <polyline points="6 9 12 15 18 9" />,
  chevronRight: <polyline points="9 6 15 12 9 18" />,
  arrowDown: (
    <>
      <line x1="12" y1="5" x2="12" y2="19" />
      <polyline points="6 13 12 19 18 13" />
    </>
  ),
  check: <polyline points="5 12.5 10 17.5 19 7" />,
  pencil: <path d="M4 20h4L19 9a2.8 2.8 0 0 0-4-4L4 16v4ZM13.5 6.5l4 4" />,
  alert: (
    <>
      <circle cx="12" cy="12" r="9" />
      <line x1="12" y1="7.5" x2="12" y2="13" />
      <line x1="12" y1="16.5" x2="12.01" y2="16.5" />
    </>
  ),
  slash: (
    <>
      <circle cx="12" cy="12" r="9" />
      <line x1="5.7" y1="5.7" x2="18.3" y2="18.3" />
    </>
  ),
  ring: <circle cx="12" cy="12" r="8" />,
  search: (
    <>
      <circle cx="11" cy="11" r="7" />
      <line x1="21" y1="21" x2="16.2" y2="16.2" />
    </>
  ),
  fileText: (
    <>
      <path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z" />
      <polyline points="14 3 14 8 19 8" />
      <line x1="9" y1="13" x2="15" y2="13" />
      <line x1="9" y1="17" x2="13" y2="17" />
    </>
  ),
  send: (
    <>
      <path d="M21 3 10.5 13.5" />
      <path d="M21 3 14.5 21l-4-7.5L3 9.5z" />
    </>
  ),
  branch: (
    <>
      <circle cx="6" cy="5" r="2.5" />
      <circle cx="6" cy="19" r="2.5" />
      <path d="M6 7.5v9" />
      <path d="M18 9.5a6 6 0 0 1-6 6H8.5" />
      <path d="M18 2.5v5M15.5 5h5" />
    </>
  ),
  plug: (
    <>
      <path d="M9 2v5M15 2v5" />
      <path d="M6 7h12v4a6 6 0 0 1-12 0z" />
      <path d="M12 17v5" />
    </>
  ),
  pointer: (
    <>
      <path d="m4 4 6.5 16 2.3-6.7L19.5 11z" />
      <path d="m13.5 13.5 6 6" />
    </>
  ),
  globe: (
    <>
      <circle cx="12" cy="12" r="9" />
      <path d="M3 12h18" />
      <path d="M12 3a14 14 0 0 1 0 18a14 14 0 0 1 0-18" />
    </>
  ),
  book: (
    <>
      <path d="M4 5a2 2 0 0 1 2-2h13v16H6a2 2 0 0 0-2 2z" />
      <path d="M4 21a2 2 0 0 1 2-2h13" />
    </>
  ),
  checkCircle: (
    <>
      <circle cx="12" cy="12" r="9" />
      <polyline points="8 12.5 11 15.5 16.5 9" />
    </>
  ),
  wrench: <path d="M14.7 6.3a4 4 0 0 0 5 5L21 12.6l-8.4 8.4a2.1 2.1 0 0 1-3-3L18 9.6M14.7 6.3 12 3.6a6 6 0 0 0-7.4 7.4l6.3 6.3" />,
  ear: (
    <>
      <path d="M6 9a6 6 0 0 1 12 0c0 3.5-3 4.5-3 7.5a3 3 0 0 1-5.6 1.5" />
      <path d="M9.5 9a2.5 2.5 0 0 1 5 0" />
    </>
  ),
  volume: (
    <>
      <path d="M4 9.5h3l5-4v13l-5-4H4z" />
      <path d="M16 9a4.5 4.5 0 0 1 0 6" />
      <path d="M18.8 6.5a8 8 0 0 1 0 11" />
    </>
  ),
  refresh: (
    <>
      <path d="M20 11a8 8 0 0 0-14.3-4.6L3.5 9" />
      <polyline points="3.5 4 3.5 9 8.5 9" />
      <path d="M4 13a8 8 0 0 0 14.3 4.6L20.5 15" />
      <polyline points="20.5 20 20.5 15 15.5 15" />
    </>
  ),
};

export function LiveIcon({ name, size = 16 }: { readonly name: LiveIconName; readonly size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      data-live-icon={name}
    >
      {PATHS[name]}
    </svg>
  );
}
