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

/** Slack's brand colours, part of its mark (brand assets are the one place a fixed colour belongs). */
export const SLACK_MARK_COLORS = { red: "#E01E5A", blue: "#36C5F0", green: "#2EB67D", yellow: "#ECB22E" } as const;

/** Slack's four-colour hash mark, the same on the web and the phone (MobileBotSvgChips SlackLogoMark). */
export const SLACK_MARK_PATHS: ReadonlyArray<{ readonly d: string; readonly color: keyof typeof SLACK_MARK_COLORS }> = [
  { color: "red", d: "M25.8 77.6c0 7.1-5.8 12.9-12.9 12.9S0 84.7 0 77.6s5.8-12.9 12.9-12.9h12.9v12.9zm6.5 0c0-7.1 5.8-12.9 12.9-12.9s12.9 5.8 12.9 12.9v32.3c0 7.1-5.8 12.9-12.9 12.9s-12.9-5.8-12.9-12.9V77.6z" },
  { color: "blue", d: "M45.2 25.8c-7.1 0-12.9-5.8-12.9-12.9S38.1 0 45.2 0s12.9 5.8 12.9 12.9v12.9H45.2zm0 6.5c7.1 0 12.9 5.8 12.9 12.9s-5.8 12.9-12.9 12.9H12.9C5.8 58.1 0 52.3 0 45.2s5.8-12.9 12.9-12.9h32.3z" },
  { color: "green", d: "M97 45.2c0-7.1 5.8-12.9 12.9-12.9s12.9 5.8 12.9 12.9-5.8 12.9-12.9 12.9H97V45.2zm-6.5 0c0 7.1-5.8 12.9-12.9 12.9s-12.9-5.8-12.9-12.9V12.9C64.7 5.8 70.5 0 77.6 0s12.9 5.8 12.9 12.9v32.3z" },
  { color: "yellow", d: "M77.6 97c7.1 0 12.9 5.8 12.9 12.9s-5.8 12.9-12.9 12.9-12.9-5.8-12.9-12.9V97h12.9zm0-6.5c-7.1 0-12.9-5.8-12.9-12.9s5.8-12.9 12.9-12.9h32.3c7.1 0 12.9 5.8 12.9 12.9s-5.8 12.9-12.9 12.9H77.6z" },
];

/** Slack's logo (the four-colour hash mark), decorative: the text beside it names Slack. */
export function SlackLogo({ size = 16 }: { readonly size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 122.8 122.8" aria-hidden="true" focusable="false" data-slack-logo="" style={{ display: "block", flexShrink: 0 }}>
      {SLACK_MARK_PATHS.map((path) => <path key={path.color} d={path.d} fill={SLACK_MARK_COLORS[path.color]} />)}
    </svg>
  );
}

/** Discord's brand mark, decorative: the text beside it names Discord. */
export function DiscordLogo({ size = 16 }: { readonly size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true" focusable="false" data-discord-logo="" style={{ display: "block", flexShrink: 0 }}>
      <path
        fill="#5865F2"
        d="M19.73 4.87A18.2 18.2 0 0 0 15.24 3.5a12.6 12.6 0 0 0-.56 1.15 16.8 16.8 0 0 0-5.36 0A12.6 12.6 0 0 0 8.76 3.5a18.2 18.2 0 0 0-4.49 1.37C1.43 9.08.66 13.18 1.04 17.22a18.4 18.4 0 0 0 5.5 2.78 13.4 13.4 0 0 0 1.18-1.91 11.9 11.9 0 0 1-1.85-.89c.15-.11.3-.23.44-.35a12.9 12.9 0 0 0 11.38 0c.14.12.29.24.44.35-.59.35-1.21.65-1.85.89.34.67.73 1.31 1.18 1.91a18.3 18.3 0 0 0 5.5-2.78c.46-4.7-.78-8.77-3.23-12.35ZM8.52 14.74c-1.08 0-1.97-.99-1.97-2.2s.87-2.2 1.97-2.2c1.1 0 1.98.99 1.97 2.2 0 1.21-.87 2.2-1.97 2.2Zm6.96 0c-1.08 0-1.97-.99-1.97-2.2s.87-2.2 1.97-2.2c1.1 0 1.98.99 1.97 2.2 0 1.21-.87 2.2-1.97 2.2Z"
      />
    </svg>
  );
}

/** Telegram's paper-plane brand mark, decorative: the text beside it names Telegram. */
export function TelegramLogo({ size = 16 }: { readonly size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true" focusable="false" data-telegram-logo="" style={{ display: "block", flexShrink: 0 }}>
      <circle cx="12" cy="12" r="10.5" fill="#26A5E4" />
      <path
        fill="#FFFFFF"
        d="M17.16 7.42c.17-.71-.26-.99-.75-.8L5.98 10.64c-.71.28-.7.68-.13.86l2.67.83 6.2-3.91c.29-.18.56-.08.34.12l-5.02 4.53-.19 2.75c.28 0 .4-.13.56-.28l1.34-1.3 2.79 2.06c.51.28.88.14 1.01-.47l1.61-8.41Z"
      />
    </svg>
  );
}

/** Brand mark for any supported GOAT bot channel platform. */
export function ChannelPlatformLogo({ platform, size = 16 }: { readonly platform: "slack" | "discord" | "telegram"; readonly size?: number }) {
  if (platform === "slack") return <SlackLogo size={size} />;
  if (platform === "discord") return <DiscordLogo size={size} />;
  return <TelegramLogo size={size} />;
}

/** The Connect Slack suggestion badge: Slack's own logo. */
export function SlackBadgeIcon({ size = 16 }: { readonly size?: number }) {
  return <SlackLogo size={size} />;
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
