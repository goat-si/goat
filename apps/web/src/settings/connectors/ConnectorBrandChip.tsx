// Production brand/service SVG icon chips for Web & Desktop Connectors Hub, Starter Catalog,
// Bot ToolsCard, and Connector Approval Cards.
// Fixed-size icon tile containers (`size-8` md / `size-5` sm, `shrink-0`) with pixel-aligned
// 24x24 vector geometry (reusing repo Slack/Discord/Telegram brand marks; zero external URLs;
// crisp Light & Dark legibility via `currentColor` + semantic tokens).
import type { ReactNode } from "react";
import { ChannelPlatformLogo } from "../../bot-home/BotChromeChips.tsx";

export type ConnectorBrandKey =
  | "gmail"
  | "google-calendar"
  | "google-drive"
  | "google-docs"
  | "google-sheets"
  | "google-slides"
  | "github"
  | "notion"
  | "linear"
  | "figma"
  | "sentry"
  | "supabase"
  | "cloudflare"
  | "apple-apps"
  | "slack"
  | "discord"
  | "telegram"
  | "generic";

/** Resolves a connector ID or catalog preset ID to a crisp built-in brand key. */
export function resolveConnectorBrandKey(
  connectorId: string,
  presetId?: string | null,
): ConnectorBrandKey {
  const candidates = [presetId, connectorId]
    .filter((v): v is string => typeof v === "string" && v.trim().length > 0)
    .map((v) => v.trim().toLowerCase());

  for (const raw of candidates) {
    if (raw === "gmail" || raw.startsWith("gmail-") || raw.startsWith("google-mail")) {
      return "gmail";
    }
    if (raw === "google-calendar" || raw.includes("calendar")) return "google-calendar";
    if (raw === "google-drive" || raw.includes("drive")) return "google-drive";
    if (raw === "google-docs" || raw.includes("gdocs") || raw.endsWith("-docs")) {
      return "google-docs";
    }
    if (raw === "google-sheets" || raw.includes("sheets")) return "google-sheets";
    if (raw === "google-slides" || raw.includes("slides")) return "google-slides";
    if (raw === "github" || raw.startsWith("github-")) return "github";
    if (raw === "notion" || raw.startsWith("notion-")) return "notion";
    if (raw === "linear" || raw.startsWith("linear-")) return "linear";
    if (raw === "figma" || raw.startsWith("figma-")) return "figma";
    if (raw === "sentry" || raw.startsWith("sentry-")) return "sentry";
    if (raw === "supabase" || raw.startsWith("supabase-")) return "supabase";
    if (raw === "cloudflare" || raw.startsWith("cloudflare-")) return "cloudflare";
    if (
      raw === "apple-apps" ||
      raw.startsWith("apple-") ||
      raw.includes("macos-apps") ||
      raw === "macos"
    ) {
      return "apple-apps";
    }
    if (raw === "slack" || raw.startsWith("slack-")) return "slack";
    if (raw === "discord" || raw.startsWith("discord-")) return "discord";
    if (raw === "telegram" || raw.startsWith("telegram-")) return "telegram";
  }
  return "generic";
}

function BrandGlyph({ brand, size }: { readonly brand: ConnectorBrandKey; readonly size: number }): ReactNode {
  if (brand === "slack" || brand === "discord" || brand === "telegram") {
    return <ChannelPlatformLogo platform={brand} size={size} />;
  }

  const common = {
    width: size,
    height: size,
    viewBox: "0 0 24 24",
    "aria-hidden": true as const,
    focusable: "false" as const,
    style: { display: "block", flexShrink: 0 },
  };

  switch (brand) {
    case "gmail":
      return (
        <svg {...common} fill="none">
          <rect
            x="2.5"
            y="5"
            width="19"
            height="14"
            rx="2.5"
            stroke="currentColor"
            strokeWidth="1.75"
          />
          <path
            d="M3.5 7.2 12 13.4l8.5-6.2"
            stroke="currentColor"
            strokeWidth="1.75"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
          <path
            d="M6.5 18.5v-8.4M17.5 18.5v-8.4"
            stroke="currentColor"
            strokeWidth="1.6"
            strokeLinecap="round"
          />
        </svg>
      );
    case "google-calendar":
      return (
        <svg {...common} fill="none">
          <rect
            x="3.5"
            y="4.5"
            width="17"
            height="16"
            rx="2.5"
            stroke="currentColor"
            strokeWidth="1.75"
          />
          <path
            d="M3.5 9.5h17M8 3v3M16 3v3"
            stroke="currentColor"
            strokeWidth="1.75"
            strokeLinecap="round"
          />
          <path
            d="M8.5 13.5h2.4a1.1 1.1 0 0 1 0 2.2H9.6m1.3 0a1.15 1.15 0 0 1 0 2.3H8.5M14.8 14.3l1.2-.8V18"
            stroke="currentColor"
            strokeWidth="1.6"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
      );
    case "google-drive":
      return (
        <svg {...common} fill="none">
          <path
            d="M8.8 4h6.4l6 10.4-3.2 5.6H6l-3.2-5.6L8.8 4Z"
            stroke="currentColor"
            strokeWidth="1.7"
            strokeLinejoin="round"
          />
          <path
            d="M8.8 4 15.2 15.1M15.2 4 8.8 15.1M3.2 14.4h17.6"
            stroke="currentColor"
            strokeWidth="1.5"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
      );
    case "google-docs":
      return (
        <svg {...common} fill="none">
          <path
            d="M6.5 3h7.8L19 7.7V19.5A1.5 1.5 0 0 1 17.5 21h-11A1.5 1.5 0 0 1 5 19.5v-15A1.5 1.5 0 0 1 6.5 3Z"
            stroke="currentColor"
            strokeWidth="1.75"
            strokeLinejoin="round"
          />
          <path
            d="M14 3v5h5M8.5 11.5h7M8.5 14.5h7M8.5 17.5h4.5"
            stroke="currentColor"
            strokeWidth="1.6"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
      );
    case "google-sheets":
      return (
        <svg {...common} fill="none">
          <path
            d="M6.5 3h7.8L19 7.7V19.5A1.5 1.5 0 0 1 17.5 21h-11A1.5 1.5 0 0 1 5 19.5v-15A1.5 1.5 0 0 1 6.5 3Z"
            stroke="currentColor"
            strokeWidth="1.75"
            strokeLinejoin="round"
          />
          <path
            d="M14 3v5h5M8 11.5h8v6.5H8v-6.5ZM8 14.75h8M12 11.5V18"
            stroke="currentColor"
            strokeWidth="1.5"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
      );
    case "google-slides":
      return (
        <svg {...common} fill="none">
          <path
            d="M6.5 3h7.8L19 7.7V19.5A1.5 1.5 0 0 1 17.5 21h-11A1.5 1.5 0 0 1 5 19.5v-15A1.5 1.5 0 0 1 6.5 3Z"
            stroke="currentColor"
            strokeWidth="1.75"
            strokeLinejoin="round"
          />
          <path d="M14 3v5h5" stroke="currentColor" strokeWidth="1.6" strokeLinejoin="round" />
          <rect
            x="8"
            y="11.5"
            width="8"
            height="5.5"
            rx="1"
            stroke="currentColor"
            strokeWidth="1.6"
          />
        </svg>
      );
    case "github":
      return (
        <svg {...common} fill="currentColor">
          <path
            fillRule="evenodd"
            clipRule="evenodd"
            d="M12 2.25a9.75 9.75 0 0 0-3.08 19c.49.09.67-.21.67-.47v-1.7c-2.72.59-3.3-1.15-3.3-1.15-.44-1.13-1.09-1.43-1.09-1.43-.89-.61.07-.6.07-.6.98.07 1.5 1.01 1.5 1.01.87 1.5 2.29 1.07 2.85.82.09-.63.34-1.07.62-1.31-2.17-.25-4.46-1.09-4.46-4.84 0-1.07.38-1.94 1.01-2.63-.1-.25-.44-1.24.1-2.59 0 0 .82-.26 2.68 1a9.33 9.33 0 0 1 4.88 0c1.86-1.26 2.68-1 2.68-1 .54 1.35.2 2.34.1 2.59.63.69 1.01 1.56 1.01 2.63 0 3.76-2.29 4.59-4.47 4.83.35.3.66.9.66 1.81v2.68c0 .26.18.57.68.47A9.75 9.75 0 0 0 12 2.25Z"
          />
        </svg>
      );
    case "notion":
      return (
        <svg {...common} fill="none">
          <path
            d="M5 5.2 15.2 4.2 19 6.6V18.8L8.4 19.8 5 16.8V5.2Z"
            stroke="currentColor"
            strokeWidth="1.7"
            strokeLinejoin="round"
          />
          <path
            d="M9 16V9.2l5.6 6.4V9"
            stroke="currentColor"
            strokeWidth="1.8"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
      );
    case "linear":
      return (
        <svg {...common} fill="none">
          <circle cx="12" cy="12" r="8.5" stroke="currentColor" strokeWidth="1.75" />
          <path
            d="M5.6 13.4 10.6 18.4M4.8 9.6 14.4 19.2M7.6 6.6 17.4 16.4"
            stroke="currentColor"
            strokeWidth="1.65"
            strokeLinecap="round"
          />
        </svg>
      );
    case "figma":
      return (
        <svg {...common} fill="none">
          <path
            d="M9.5 3.5h5a2.75 2.75 0 0 1 0 5.5h-5a2.75 2.75 0 0 1 0-5.5Z"
            stroke="currentColor"
            strokeWidth="1.7"
          />
          <path
            d="M9.5 9h2.75v5.5H9.5a2.75 2.75 0 0 1 0-5.5Z"
            stroke="currentColor"
            strokeWidth="1.7"
          />
          <path
            d="M9.5 14.5h2.75v2.75a2.75 2.75 0 1 1-2.75-2.75Z"
            stroke="currentColor"
            strokeWidth="1.7"
          />
          <circle cx="15" cy="11.75" r="2.75" stroke="currentColor" strokeWidth="1.7" />
        </svg>
      );
    case "sentry":
      return (
        <svg {...common} fill="none">
          <path
            d="M12 4 20 18.2h-3.4a7.6 7.6 0 0 0-7.4-6.4M4 18.2h4.2a4.3 4.3 0 0 1 3.8 0h2.8M12 4 7.2 12.6"
            stroke="currentColor"
            strokeWidth="1.75"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
      );
    case "supabase":
      return (
        <svg {...common} fill="none">
          <path
            d="M13 3.2 5.2 13.4h6.5L11 20.8l7.8-10.2h-6.5L13 3.2Z"
            stroke="currentColor"
            strokeWidth="1.75"
            strokeLinejoin="round"
          />
        </svg>
      );
    case "cloudflare":
      return (
        <svg {...common} fill="none">
          <path
            d="M6.8 17.5h11a3.2 3.2 0 0 0 .4-6.38 4.8 4.8 0 0 0-9.12-1.45A3.6 3.6 0 0 0 6.8 17.5Z"
            stroke="currentColor"
            strokeWidth="1.75"
            strokeLinejoin="round"
          />
          <path d="M4 14.5h2M3.5 11.5l1.8.6" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
        </svg>
      );
    case "apple-apps":
      return (
        <svg {...common} fill="none">
          <rect x="4" y="4" width="6.5" height="6.5" rx="1.6" stroke="currentColor" strokeWidth="1.7" />
          <rect x="13.5" y="4" width="6.5" height="6.5" rx="1.6" stroke="currentColor" strokeWidth="1.7" />
          <rect x="4" y="13.5" width="6.5" height="6.5" rx="1.6" stroke="currentColor" strokeWidth="1.7" />
          <path
            d="M16.75 13.75v6M13.75 16.75h6"
            stroke="currentColor"
            strokeWidth="1.75"
            strokeLinecap="round"
          />
        </svg>
      );
    default:
      return (
        <svg {...common} fill="none">
          <path
            d="M12 22v-5M9 8V3M15 8V3M18 8v5a6 6 0 0 1-12 0V8h12Z"
            stroke="currentColor"
            strokeWidth="1.75"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
      );
  }
}

/**
 * Fixed-size connector brand icon chip container (`size="md"` 32x32 card tile, `size="sm"` 20x20 inline chip).
 */
export function ConnectorBrandChip({
  connectorId,
  presetId,
  size = "md",
}: {
  readonly connectorId: string;
  readonly presetId?: string | null | undefined;
  readonly size?: "sm" | "md";
}): ReactNode {
  const brand = resolveConnectorBrandKey(connectorId, presetId);
  const iconSize = size === "sm" ? 13 : 16;
  const boxClass =
    size === "sm"
      ? "inline-flex size-5 shrink-0 items-center justify-center rounded-md border border-border/70 bg-muted/40 text-foreground"
      : "inline-flex size-8 shrink-0 items-center justify-center rounded-lg border border-border/80 bg-muted/40 text-foreground";
  return (
    <span className={boxClass} data-connector-brand-chip={brand} aria-hidden="true">
      <BrandGlyph brand={brand} size={iconSize} />
    </span>
  );
}
