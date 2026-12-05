// Cohesive monochrome SVG icon & chip primitives for Web Bot Sidebar, ConnectHub, and Inspector (Home | Library).
// Design rules: 14-16px primary stroke SVGs (12px inside dense chips), uniform strokeWidth 1.6, round caps/joins,
// currentColor stroke, aria-hidden="true", neutral theme surfaces and 1px hairline borders (FE-COLOR-RESTRAINT-01,
// FE-GRADIENT-02, FE-SIDE-ACCENT-01).
import type { ReactNode } from "react";

export type LibraryFileType = "image" | "code" | "doc" | "sheet" | "file";

const STROKE = {
  fill: "none",
  stroke: "currentColor",
  strokeWidth: 1.6,
  strokeLinecap: "round" as const,
  strokeLinejoin: "round" as const,
  "aria-hidden": true as const,
  focusable: "false" as const,
};

function ChromeSvg({ size = 15, children }: { readonly size?: number; readonly children: ReactNode }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" style={{ display: "block", flexShrink: 0 }} {...STROKE}>
      {children}
    </svg>
  );
}

export function SearchChromeIcon({ size = 14 }: { readonly size?: number }) {
  return (
    <ChromeSvg size={size}>
      <circle cx="11" cy="11" r="7" />
      <path d="m20 20-3.8-3.8" />
    </ChromeSvg>
  );
}

export function PlusChromeIcon({ size = 13 }: { readonly size?: number }) {
  return (
    <ChromeSvg size={size}>
      <path d="M12 5v14M5 12h14" />
    </ChromeSvg>
  );
}

export function PinChromeIcon({ off = false, size = 12 }: { readonly off?: boolean; readonly size?: number }) {
  return (
    <ChromeSvg size={size}>
      <path d="M12 17v5M9 3h6l-1 6 4 4H6l4-4-1-6Z" />
      {off ? <path d="m3 3 18 18" /> : null}
    </ChromeSvg>
  );
}

/** Static 3-bar activity pulse glyph for a bot row in Working state (no spinning noise in the roster). */
export function WorkingPulseIcon({ size = 12 }: { readonly size?: number }) {
  return (
    <ChromeSvg size={size}>
      <path d="M4 14v-4M9 17V7M14 15V9M19 13v-2" />
    </ChromeSvg>
  );
}

export function ComputerChromeIcon({ size = 15 }: { readonly size?: number }) {
  return (
    <ChromeSvg size={size}>
      <rect x="3" y="4" width="18" height="12" rx="2.5" />
      <path d="M8 20h8M12 16v4" />
    </ChromeSvg>
  );
}

export function ServerChromeIcon({ size = 14 }: { readonly size?: number }) {
  return (
    <ChromeSvg size={size}>
      <rect x="3" y="4" width="18" height="7" rx="2" />
      <rect x="3" y="13" width="18" height="7" rx="2" />
      <path d="M7 7.5h.01M7 16.5h.01" />
    </ChromeSvg>
  );
}

export function ChannelChromeIcon({ size = 15 }: { readonly size?: number }) {
  return (
    <ChromeSvg size={size}>
      <path d="M20.5 11.5a8.5 8.5 0 0 1-12.1 7.7L4 20.5l1.3-4.3a8.5 8.5 0 1 1 15.2-4.7Z" />
      <path d="M9.5 10h5M9.5 13.5h3.5" />
    </ChromeSvg>
  );
}

/** Monochrome channel-hash glyph for the Connect Slack suggestion badge. */
export function SlackBadgeIcon({ size = 16 }: { readonly size?: number }) {
  return (
    <ChromeSvg size={size}>
      <path d="M10 4 8 20M16 4l-2 16M4 9h16M3.5 15h16" />
    </ChromeSvg>
  );
}

/** Monochrome scheduled-cycle glyph for the Create a routine suggestion badge. */
export function RoutineSparkIcon({ size = 16 }: { readonly size?: number }) {
  return (
    <ChromeSvg size={size}>
      <path d="M20 12a8 8 0 1 1-2.3-5.6" />
      <path d="M20 4v4.5h-4.5" />
      <path d="M12 8v4l2.8 1.8" />
    </ChromeSvg>
  );
}

export function ClockChromeIcon({ size = 12 }: { readonly size?: number }) {
  return (
    <ChromeSvg size={size}>
      <circle cx="12" cy="12" r="8.5" />
      <path d="M12 7.5V12l3 1.8" />
    </ChromeSvg>
  );
}

export function EditChromeIcon({ size = 13 }: { readonly size?: number }) {
  return (
    <ChromeSvg size={size}>
      <path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L8 18l-4 1 1-4 11.5-11.5Z" />
    </ChromeSvg>
  );
}

export function SlidersChromeIcon({ size = 16 }: { readonly size?: number }) {
  return (
    <ChromeSvg size={size}>
      <path d="M4 7h4M12 7h8M4 12h10M18 12h2M4 17h6M14 17h6" />
      <circle cx="10" cy="7" r="2" />
      <circle cx="16" cy="12" r="2" />
      <circle cx="12" cy="17" r="2" />
    </ChromeSvg>
  );
}

export function HomeTabIcon({ size = 14 }: { readonly size?: number }) {
  return (
    <ChromeSvg size={size}>
      <path d="M4 10.5 12 4l8 6.5V19a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 19v-8.5Z" />
      <path d="M9.5 20.5v-6h5v6" />
    </ChromeSvg>
  );
}

export function LibraryTabIcon({ size = 14 }: { readonly size?: number }) {
  return (
    <ChromeSvg size={size}>
      <path d="M4 7.5A1.5 1.5 0 0 1 5.5 6h4l1.8 2H18.5A1.5 1.5 0 0 1 20 9.5v9a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 18.5v-11Z" />
    </ChromeSvg>
  );
}

/** Open-book glyph for the separate Memory card in Library so memory is visually distinct from files. */
export function MemoryBookIcon({ size = 16 }: { readonly size?: number }) {
  return (
    <ChromeSvg size={size}>
      <path d="M3 5.5A2.5 2.5 0 0 1 5.5 3H12v17H5.5A2.5 2.5 0 0 0 3 22.5V5.5Z" />
      <path d="M21 5.5A2.5 2.5 0 0 0 18.5 3H12v17h6.5a2.5 2.5 0 0 1 2.5 2.5V5.5Z" />
    </ChromeSvg>
  );
}

export function ChevronRightIcon({ size = 12 }: { readonly size?: number }) {
  return (
    <ChromeSvg size={size}>
      <path d="m9 6 6 6-6 6" />
    </ChromeSvg>
  );
}

const SHEET_EXT = /\.(csv|tsv|xls|xlsx|ods|numbers|parquet)$/i;
const SHEET_MIME = /(csv|tab-separated|spreadsheet|excel)/i;
const CODE_EXT = /\.(ts|tsx|js|jsx|mjs|cjs|py|rs|go|java|c|cc|cpp|h|hpp|rb|php|sh|bash|zsh|css|scss|less|html|htm|xml|sql|swift|kt|kts|toml|yaml|yml|json|jsonc|graphql|proto|vue|svelte)$/i;
const CODE_MIME = /(javascript|typescript|json|(?:\/|\+)xml\b|x-python|x-sh|shellscript|sql|css|html|yaml)/i;
const DOC_EXT = /\.(pdf|doc|docx|md|mdx|txt|rtf|odt|pages|tex|epub)$/i;
const RICH_DOC_MIME = /(application\/pdf|text\/markdown|application\/msword|wordprocessingml|rtf)/i;
const PLAIN_TEXT_MIME = /^text\/plain\b/i;

export function classifyLibraryFileType(item: {
  readonly kind: "media" | "file";
  readonly name: string;
  readonly mimeType: string;
}): LibraryFileType {
  if (item.kind === "media" || /^(image|video|audio)\//i.test(item.mimeType)) return "image";
  if (SHEET_EXT.test(item.name) || SHEET_MIME.test(item.mimeType)) return "sheet";
  if (DOC_EXT.test(item.name) || RICH_DOC_MIME.test(item.mimeType)) return "doc";
  if (CODE_EXT.test(item.name) || CODE_MIME.test(item.mimeType)) return "code";
  if (PLAIN_TEXT_MIME.test(item.mimeType)) return "doc";
  return "file";
}

export function LibraryFileIcon({ fileType, size = 15 }: { readonly fileType: LibraryFileType; readonly size?: number }) {
  switch (fileType) {
    case "image":
      return (
        <ChromeSvg size={size}>
          <rect x="3" y="3" width="18" height="18" rx="3" />
          <circle cx="8.8" cy="8.8" r="1.8" />
          <path d="m21 15.5-4.5-4.5L5.5 21" />
        </ChromeSvg>
      );
    case "code":
      return (
        <ChromeSvg size={size}>
          <path d="m8.5 8.5-4 3.5 4 3.5" />
          <path d="m15.5 8.5 4 3.5-4 3.5" />
          <path d="m13.5 6.5-3 11" />
        </ChromeSvg>
      );
    case "doc":
      return (
        <ChromeSvg size={size}>
          <path d="M14 3H6.5A2 2 0 0 0 4.5 5v14a2 2 0 0 0 2 2h11a2 2 0 0 0 2-2V8.5L14 3Z" />
          <path d="M14 3v5.5h5.5" />
          <path d="M8.5 13h7M8.5 16.5h4.5" />
        </ChromeSvg>
      );
    case "sheet":
      return (
        <ChromeSvg size={size}>
          <rect x="3" y="4" width="18" height="16" rx="2.5" />
          <path d="M3 9.5h18M3 14.5h18M9.5 4v16" />
        </ChromeSvg>
      );
    case "file":
      return (
        <ChromeSvg size={size}>
          <path d="M14 3H6.5A2 2 0 0 0 4.5 5v14a2 2 0 0 0 2 2h11a2 2 0 0 0 2-2V8.5L14 3Z" />
          <path d="M14 3v5.5h5.5" />
        </ChromeSvg>
      );
  }
}
