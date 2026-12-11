import { requireOptionalNativeModule } from "expo";
import { sharedWidgetPresenceGate } from "../connection/background-ergonomics";
import { tryOpenInternalAppUrl } from "../lib/openExternalUrl";
import { createGatedWidgetPublisher } from "./gatedWidgetPublisher";
import type { SubscriptionUsageSnapshot } from "./subscriptionUsageSnapshot";

let tapUrl: string | undefined;
let listening = false;

const publishPlaced = createGatedWidgetPublisher(
  "SubscriptionUsage",
  writeSubscriptionUsage,
  sharedWidgetPresenceGate,
);

export async function publishSubscriptionUsage(snapshot: SubscriptionUsageSnapshot) {
  if (!requireOptionalNativeModule("ExpoWidgets")) return;
  await publishPlaced(snapshot);
}

async function writeSubscriptionUsage(snapshot: SubscriptionUsageSnapshot) {
  const [{ default: widget }, { addUserInteractionListener }] = await Promise.all([
    import("./SubscriptionUsage"),
    import("expo-widgets"),
  ]);
  tapUrl = snapshot.url;
  if (!listening) {
    // expo-widgets lacks Android widgetURL. Button events need a live JS runtime to open the app.
    listening = true;
    addUserInteractionListener((event) => {
      if (event.source === "SubscriptionUsage" && tapUrl) void tryOpenInternalAppUrl(tapUrl);
    });
  }
  widget.updateSnapshot(snapshot);
  // Android lacks timelines; alarms re-render snapshots at expiry to mark readings stale.
  requireOptionalNativeModule<{ schedule: (name: string, deadlines: number[]) => void }>(
    "GoatWidgetExpiry",
  )?.schedule(
    "SubscriptionUsage",
    snapshot.providers.map((provider) => provider.expiresAt).filter((at) => at > 0),
  );
}
