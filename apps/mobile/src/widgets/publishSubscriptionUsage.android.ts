import { requireOptionalNativeModule } from "expo";
import { isAllowedInternalAppUrl } from "../lib/openExternalUrl";
import type { SubscriptionUsageSnapshot } from "./subscriptionUsageSnapshot";

/**
 * The link a widget tap may open: Usage limits only (#5653). Anything else becomes "", which the widget turns into a
 * plain open of GOAT.
 */
function widgetUsageUrl(url: string | undefined): string {
  if (url === undefined || !isAllowedInternalAppUrl(url)) return "";
  const parsed = new URL(url);
  // goat2://settings/usage, or goat2:///settings/usage when the link has no host.
  const route = `${parsed.hostname}${parsed.pathname}`.replace(/^\/+/, "");
  if (route !== "settings/usage") return "";
  for (const [key, value] of parsed.searchParams) {
    if (key !== "tab" || value !== "limits") return "";
  }
  return url;
}

export async function publishSubscriptionUsage(snapshot: SubscriptionUsageSnapshot) {
  if (!requireOptionalNativeModule("ExpoWidgets")) return;
  const { default: widget } = await import("./SubscriptionUsage");
  // A tap starts GOAT natively at this link (the card's widgetURL, patches/expo-widgets), so it needs no running app,
  // e.g. right after a reboot.
  widget.updateSnapshot({ ...snapshot, url: widgetUsageUrl(snapshot.url) });
  // Android lacks timelines; alarms re-render snapshots at expiry to mark readings stale.
  requireOptionalNativeModule<{ schedule: (name: string, deadlines: number[]) => void }>(
    "GoatWidgetExpiry",
  )?.schedule(
    "SubscriptionUsage",
    snapshot.providers.map((provider) => provider.expiresAt).filter((at) => at > 0),
  );
}
