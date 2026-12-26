// Production brand/service SVG icon chips for Web & Desktop Connectors Hub, Starter Catalog,
// Bot ToolsCard, and Connector Approval Cards.
// Fixed-size icon tile containers (`size-8` md / `size-5` sm, `shrink-0`) with pixel-aligned
// 24x24 vector geometry: the services' own marks (connectorBrandMarks.ts) and the repo's Slack/Discord/Telegram logos;
// zero external URLs.
import type { ReactNode } from "react";
import { ChannelPlatformLogo } from "../../bot-home/BotChromeChips.tsx";
import { CONNECTOR_BRAND_MARKS } from "./connectorBrandMarks.ts";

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

  const mark = CONNECTOR_BRAND_MARKS[brand];
  if (mark) {
    return (
      <svg {...common} fill={mark.color ?? "currentColor"}>
        <path d={mark.path} />
      </svg>
    );
  }

  switch (brand) {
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

const CHIP: Readonly<Record<"sm" | "md" | "lg" | "xl", { readonly icon: number; readonly box: string }>> = {
  sm: { icon: 13, box: "size-5 rounded-md border border-border/70 bg-muted/40" },
  md: { icon: 16, box: "size-8 rounded-lg border border-border/80 bg-muted/40" },
  lg: { icon: 22, box: "size-10 rounded-[10px] bg-muted/50" },
  xl: { icon: 30, box: "size-14 rounded-[14px] bg-muted/50" },
};

/** Fixed-size icon tile: "sm" inline chip, "md" settings card, "lg" App Connections row, "xl" an app's own page. */
export function ConnectorBrandChip({
  connectorId,
  presetId,
  size = "md",
}: {
  readonly connectorId: string;
  readonly presetId?: string | null | undefined;
  readonly size?: keyof typeof CHIP;
}): ReactNode {
  const brand = resolveConnectorBrandKey(connectorId, presetId);
  const { icon, box } = CHIP[size];
  return (
    <span className={"inline-flex shrink-0 items-center justify-center text-foreground " + box} data-connector-brand-chip={brand} aria-hidden="true">
      <BrandGlyph brand={brand} size={icon} />
    </span>
  );
}
