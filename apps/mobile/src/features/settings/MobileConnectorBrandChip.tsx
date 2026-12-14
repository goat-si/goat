// Production brand/service SVG icon chips for Mobile Settings › Connectors.
// Uses Uniwind semantic tokens (`withUniwind(Path)` + `colorClassName`) with ZERO raw color
// literals and zero cross-feature imports.
import { View } from "react-native";
import Svg, { Circle, Path, Rect } from "react-native-svg";
import { withUniwind } from "uniwind";

const ThemedPath = withUniwind(Path);
const ThemedRect = withUniwind(Rect);
const ThemedCircle = withUniwind(Circle);

export type MobileConnectorBrandKey =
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

export function resolveMobileConnectorBrandKey(
  connectorId: string,
  presetId?: string | null,
): MobileConnectorBrandKey {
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

function MobileBrandGlyph(props: {
  readonly brand: MobileConnectorBrandKey;
  readonly size: number;
}) {
  const { brand, size } = props;

  const strokeProps = {
    colorClassName: "accent-foreground",
    fill: "none",
    stroke: "currentColor",
    strokeWidth: 1.75,
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
  };

  return (
    <Svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      accessible={false}
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
    >
      {brand === "slack" ? (
        <>
          <ThemedPath d="M6 14.5a2 2 0 1 1-2-2h2v2Zm1 0a2 2 0 1 1 4 0v5a2 2 0 1 1-4 0v-5Z" {...strokeProps} strokeWidth={1.6} />
          <ThemedPath d="M9.5 6a2 2 0 1 1 2-2v2h-2Zm0 1a2 2 0 1 1 0 4h-5a2 2 0 1 1 0-4h5Z" {...strokeProps} strokeWidth={1.6} />
          <ThemedPath d="M18 9.5a2 2 0 1 1 2 2h-2v-2Zm-1 0a2 2 0 1 1-4 0v-5a2 2 0 1 1 4 0v5Z" {...strokeProps} strokeWidth={1.6} />
          <ThemedPath d="M14.5 18a2 2 0 1 1-2 2v-2h2Zm0-1a2 2 0 1 1 0-4h5a2 2 0 1 1 0 4h-5Z" {...strokeProps} strokeWidth={1.6} />
        </>
      ) : brand === "discord" ? (
        <ThemedPath
          colorClassName="accent-foreground"
          fill="currentColor"
          d="M19.73 4.87A18.2 18.2 0 0 0 15.24 3.5a12.6 12.6 0 0 0-.56 1.15 16.8 16.8 0 0 0-5.36 0A12.6 12.6 0 0 0 8.76 3.5a18.2 18.2 0 0 0-4.49 1.37C1.43 9.08.66 13.18 1.04 17.22a18.4 18.4 0 0 0 5.5 2.78 13.4 13.4 0 0 0 1.18-1.91 11.9 11.9 0 0 1-1.85-.89c.15-.11.3-.23.44-.35a12.9 12.9 0 0 0 11.38 0c.14.12.29.24.44.35-.59.35-1.21.65-1.85.89.34.67.73 1.31 1.18 1.91a18.3 18.3 0 0 0 5.5-2.78c.46-4.7-.78-8.77-3.23-12.35ZM8.52 14.74c-1.08 0-1.97-.99-1.97-2.2s.87-2.2 1.97-2.2c1.1 0 1.98.99 1.97 2.2 0 1.21-.87 2.2-1.97 2.2Zm6.96 0c-1.08 0-1.97-.99-1.97-2.2s.87-2.2 1.97-2.2c1.1 0 1.98.99 1.97 2.2 0 1.21-.87 2.2-1.97 2.2Z"
        />
      ) : brand === "telegram" ? (
        <ThemedPath
          d="M20.5 4.8 3.6 11.4c-.7.28-.68.84-.12 1.02l4.2 1.32 9.5-5.95-7.4 6.72-.24 3.64 2.45-2.1 4.1 3.02c.68.38 1.22.18 1.4-.66L21.4 5.7c.16-.75-.26-1.1-.9-.9Z"
          {...strokeProps}
        />
      ) : brand === "gmail" ? (
        <>
          <ThemedRect x={2.5} y={5} width={19} height={14} rx={2.5} {...strokeProps} />
          <ThemedPath d="M3.5 7.2 12 13.4l8.5-6.2" {...strokeProps} />
          <ThemedPath d="M6.5 18.5v-8.4M17.5 18.5v-8.4" {...strokeProps} strokeWidth={1.6} />
        </>
      ) : brand === "google-calendar" ? (
        <>
          <ThemedRect x={3.5} y={4.5} width={17} height={16} rx={2.5} {...strokeProps} />
          <ThemedPath d="M3.5 9.5h17M8 3v3M16 3v3" {...strokeProps} />
          <ThemedPath
            d="M8.5 13.5h2.4a1.1 1.1 0 0 1 0 2.2H9.6m1.3 0a1.15 1.15 0 0 1 0 2.3H8.5M14.8 14.3l1.2-.8V18"
            {...strokeProps}
            strokeWidth={1.6}
          />
        </>
      ) : brand === "google-drive" ? (
        <>
          <ThemedPath d="M8.8 4h6.4l6 10.4-3.2 5.6H6l-3.2-5.6L8.8 4Z" {...strokeProps} />
          <ThemedPath
            d="M8.8 4 15.2 15.1M15.2 4 8.8 15.1M3.2 14.4h17.6"
            {...strokeProps}
            strokeWidth={1.5}
          />
        </>
      ) : brand === "google-docs" ? (
        <>
          <ThemedPath
            d="M6.5 3h7.8L19 7.7V19.5A1.5 1.5 0 0 1 17.5 21h-11A1.5 1.5 0 0 1 5 19.5v-15A1.5 1.5 0 0 1 6.5 3Z"
            {...strokeProps}
          />
          <ThemedPath
            d="M14 3v5h5M8.5 11.5h7M8.5 14.5h7M8.5 17.5h4.5"
            {...strokeProps}
            strokeWidth={1.6}
          />
        </>
      ) : brand === "google-sheets" ? (
        <>
          <ThemedPath
            d="M6.5 3h7.8L19 7.7V19.5A1.5 1.5 0 0 1 17.5 21h-11A1.5 1.5 0 0 1 5 19.5v-15A1.5 1.5 0 0 1 6.5 3Z"
            {...strokeProps}
          />
          <ThemedPath
            d="M14 3v5h5M8 11.5h8v6.5H8v-6.5ZM8 14.75h8M12 11.5V18"
            {...strokeProps}
            strokeWidth={1.5}
          />
        </>
      ) : brand === "google-slides" ? (
        <>
          <ThemedPath
            d="M6.5 3h7.8L19 7.7V19.5A1.5 1.5 0 0 1 17.5 21h-11A1.5 1.5 0 0 1 5 19.5v-15A1.5 1.5 0 0 1 6.5 3Z"
            {...strokeProps}
          />
          <ThemedPath d="M14 3v5h5" {...strokeProps} strokeWidth={1.6} />
          <ThemedRect x={8} y={11.5} width={8} height={5.5} rx={1} {...strokeProps} strokeWidth={1.6} />
        </>
      ) : brand === "github" ? (
        <ThemedPath
          colorClassName="accent-foreground"
          fill="currentColor"
          fillRule="evenodd"
          clipRule="evenodd"
          d="M12 2.25a9.75 9.75 0 0 0-3.08 19c.49.09.67-.21.67-.47v-1.7c-2.72.59-3.3-1.15-3.3-1.15-.44-1.13-1.09-1.43-1.09-1.43-.89-.61.07-.6.07-.6.98.07 1.5 1.01 1.5 1.01.87 1.5 2.29 1.07 2.85.82.09-.63.34-1.07.62-1.31-2.17-.25-4.46-1.09-4.46-4.84 0-1.07.38-1.94 1.01-2.63-.1-.25-.44-1.24.1-2.59 0 0 .82-.26 2.68 1a9.33 9.33 0 0 1 4.88 0c1.86-1.26 2.68-1 2.68-1 .54 1.35.2 2.34.1 2.59.63.69 1.01 1.56 1.01 2.63 0 3.76-2.29 4.59-4.47 4.83.35.3.66.9.66 1.81v2.68c0 .26.18.57.68.47A9.75 9.75 0 0 0 12 2.25Z"
        />
      ) : brand === "notion" ? (
        <>
          <ThemedPath d="M5 5.2 15.2 4.2 19 6.6V18.8L8.4 19.8 5 16.8V5.2Z" {...strokeProps} />
          <ThemedPath d="M9 16V9.2l5.6 6.4V9" {...strokeProps} />
        </>
      ) : brand === "linear" ? (
        <>
          <ThemedCircle cx={12} cy={12} r={8.5} {...strokeProps} />
          <ThemedPath
            d="M5.6 13.4 10.6 18.4M4.8 9.6 14.4 19.2M7.6 6.6 17.4 16.4"
            {...strokeProps}
            strokeWidth={1.65}
          />
        </>
      ) : brand === "figma" ? (
        <>
          <ThemedPath d="M9.5 3.5h5a2.75 2.75 0 0 1 0 5.5h-5a2.75 2.75 0 0 1 0-5.5Z" {...strokeProps} />
          <ThemedPath d="M9.5 9h2.75v5.5H9.5a2.75 2.75 0 0 1 0-5.5Z" {...strokeProps} />
          <ThemedPath d="M9.5 14.5h2.75v2.75a2.75 2.75 0 1 1-2.75-2.75Z" {...strokeProps} />
          <ThemedCircle cx={15} cy={11.75} r={2.75} {...strokeProps} />
        </>
      ) : brand === "sentry" ? (
        <ThemedPath
          d="M12 4 20 18.2h-3.4a7.6 7.6 0 0 0-7.4-6.4M4 18.2h4.2a4.3 4.3 0 0 1 3.8 0h2.8M12 4 7.2 12.6"
          {...strokeProps}
        />
      ) : brand === "supabase" ? (
        <ThemedPath d="M13 3.2 5.2 13.4h6.5L11 20.8l7.8-10.2h-6.5L13 3.2Z" {...strokeProps} />
      ) : brand === "cloudflare" ? (
        <>
          <ThemedPath
            d="M6.8 17.5h11a3.2 3.2 0 0 0 .4-6.38 4.8 4.8 0 0 0-9.12-1.45A3.6 3.6 0 0 0 6.8 17.5Z"
            {...strokeProps}
          />
          <ThemedPath d="M4 14.5h2M3.5 11.5l1.8.6" {...strokeProps} strokeWidth={1.6} />
        </>
      ) : brand === "apple-apps" ? (
        <>
          <ThemedRect x={4} y={4} width={6.5} height={6.5} rx={1.6} {...strokeProps} />
          <ThemedRect x={13.5} y={4} width={6.5} height={6.5} rx={1.6} {...strokeProps} />
          <ThemedRect x={4} y={13.5} width={6.5} height={6.5} rx={1.6} {...strokeProps} />
          <ThemedPath d="M16.75 13.75v6M13.75 16.75h6" {...strokeProps} />
        </>
      ) : (
        <ThemedPath d="M12 22v-5M9 8V3M15 8V3M18 8v5a6 6 0 0 1-12 0V8h12Z" {...strokeProps} />
      )}
    </Svg>
  );
}

/**
 * Fixed-size connector brand SVG chip (`size="md"` 32x32 card tile, `size="sm"` 24x24 inline tile).
 */
export function MobileConnectorBrandChip(props: {
  readonly connectorId: string;
  readonly presetId?: string | null | undefined;
  readonly size?: "sm" | "md";
  readonly testID?: string;
}) {
  const brand = resolveMobileConnectorBrandKey(props.connectorId, props.presetId);
  const size = props.size ?? "md";
  const iconSize = size === "sm" ? 13 : 16;
  const containerClass =
    size === "sm"
      ? "size-6 shrink-0 items-center justify-center rounded-md border border-border bg-screen"
      : "size-8 shrink-0 items-center justify-center rounded-lg border border-border bg-screen";
  return (
    <View
      testID={props.testID ?? `mobile-connector-brand-${brand}`}
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
      className={containerClass}
    >
      <MobileBrandGlyph brand={brand} size={iconSize} />
    </View>
  );
}
