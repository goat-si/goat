// Unified 1.75px / 1.5px monochrome geometric SVG iconography for GOAT Apps (ICON-SYSTEM-01, INV-09).
// Zero AI-slop SVGs, zero emoji, zero 2-letter monograms.
import type { ReactNode } from "react";

const STROKE = {
  fill: "none",
  stroke: "currentColor",
  strokeWidth: 1.75,
  strokeLinecap: "round",
  strokeLinejoin: "round",
} as const;

const MICRO = {
  fill: "none",
  stroke: "currentColor",
  strokeWidth: 1.5,
  strokeLinecap: "round",
  strokeLinejoin: "round",
} as const;

function IconFrame({ size = 16, children }: { readonly size?: number; readonly children: ReactNode }) {
  return (
    <svg width={size} height={size} viewBox="0 0 20 20" aria-hidden="true" focusable="false" style={{ flexShrink: 0 }}>
      {children}
    </svg>
  );
}

/** 2x2 modular app grid for the left rail and Apps Hub header. */
export function AppsGridIcon({ size = 15 }: { readonly size?: number }) {
  return (
    <IconFrame size={size}>
      <rect x="2.75" y="2.75" width="5.75" height="5.75" rx="1.5" {...STROKE} />
      <rect x="11.5" y="2.75" width="5.75" height="5.75" rx="1.5" {...STROKE} />
      <rect x="2.75" y="11.5" width="5.75" height="5.75" rx="1.5" {...STROKE} />
      <rect x="11.5" y="11.5" width="5.75" height="5.75" rx="1.5" {...STROKE} />
    </IconFrame>
  );
}

export function AppKindIcon({ icon, size = 16 }: { readonly icon: string; readonly size?: number }) {
  switch (icon) {
    case "canvas":
      return (
        <IconFrame size={size}>
          <rect x="2.5" y="3" width="15" height="14" rx="2" {...STROKE} />
          <rect x="5.5" y="6" width="4.5" height="4.5" rx="0.75" {...MICRO} />
          <path d="M12.25 6.5h2.25M12.25 9.5h2.25M5.5 13.5h9" {...MICRO} />
        </IconFrame>
      );
    case "hwp":
      return (
        <IconFrame size={size}>
          <path d="M5 2.75h6.75L15.5 6.5v10.75a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V3.75a1 1 0 0 1 1-1Z" {...STROKE} />
          <path d="M11.5 2.75v4h4M6.75 10.25h6.5M6.75 13.25h6.5M9.75 10.25v4.5" {...MICRO} />
        </IconFrame>
      );
    case "slides":
      return (
        <IconFrame size={size}>
          <rect x="2.5" y="3.5" width="15" height="10.5" rx="1.75" {...STROKE} />
          <path d="M10 14v3.25M6.75 17.25h6.5M6 7.5h4.5M6 10.25h8" {...MICRO} />
        </IconFrame>
      );
    case "sidecar":
      return (
        <IconFrame size={size}>
          <rect x="2.5" y="3.5" width="9" height="13" rx="1.75" {...STROKE} />
          <rect x="13.5" y="6" width="4" height="8" rx="1.25" {...STROKE} />
          <path d="M11.5 10h2M5.5 8h3M5.5 11.5h3" {...MICRO} />
        </IconFrame>
      );
    default:
      return <AppsGridIcon size={size} />;
  }
}

export function GitBranchIcon({ size = 14 }: { readonly size?: number }) {
  return (
    <IconFrame size={size}>
      <circle cx="6" cy="5" r="2" {...MICRO} />
      <circle cx="14" cy="6.5" r="2" {...MICRO} />
      <circle cx="6" cy="15" r="2" {...MICRO} />
      <path d="M6 7v6M14 8.5v1a3.5 3.5 0 0 1-3.5 3.5H8" {...MICRO} />
    </IconFrame>
  );
}

export function ShieldCheckIcon({ size = 14 }: { readonly size?: number }) {
  return (
    <IconFrame size={size}>
      <path d="M10 2.5 16 5v4.75c0 3.7-2.55 6.45-6 7.75-3.45-1.3-6-4.05-6-7.75V5l6-2.5Z" {...MICRO} />
      <path d="M7.25 10.25 9.1 12.1 13 8.2" {...MICRO} />
    </IconFrame>
  );
}

export function DockPanelIcon({ size = 14 }: { readonly size?: number }) {
  return (
    <IconFrame size={size}>
      <rect x="2.5" y="3.5" width="15" height="13" rx="2" {...MICRO} />
      <path d="M12 3.5v13" {...MICRO} />
    </IconFrame>
  );
}

export function FullTabIcon({ size = 14 }: { readonly size?: number }) {
  return (
    <IconFrame size={size}>
      <rect x="2.5" y="3.5" width="15" height="13" rx="2" {...MICRO} />
      <path d="M2.5 7.5h15" {...MICRO} />
    </IconFrame>
  );
}

export function PublishUpIcon({ size = 14 }: { readonly size?: number }) {
  return (
    <IconFrame size={size}>
      <path d="M10 13.5V4.25M6.5 7.5 10 4l3.5 3.5M3.5 14v1.5a1.5 1.5 0 0 0 1.5 1.5h10a1.5 1.5 0 0 0 1.5-1.5V14" {...MICRO} />
    </IconFrame>
  );
}

export function CloseGlyph({ size = 14 }: { readonly size?: number }) {
  return (
    <IconFrame size={size}>
      <path d="m5 5 10 10M15 5 5 15" {...MICRO} />
    </IconFrame>
  );
}

export function RefreshGlyph({ size = 14 }: { readonly size?: number }) {
  return (
    <IconFrame size={size}>
      <path d="M15.75 10a5.75 5.75 0 1 1-1.45-3.8" {...MICRO} />
      <path d="M15.75 4.25v2.75H13" {...MICRO} />
    </IconFrame>
  );
}
