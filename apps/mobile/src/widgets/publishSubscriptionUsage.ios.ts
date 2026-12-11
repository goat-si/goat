import { requireOptionalNativeModule } from "expo";
import { sharedWidgetPresenceGate } from "../connection/background-ergonomics";
import { createGatedWidgetPublisher } from "./gatedWidgetPublisher";
import {
  subscriptionUsageTimeline,
  type SubscriptionUsageSnapshot,
} from "./subscriptionUsageSnapshot";

const publishPlaced = createGatedWidgetPublisher(
  "SubscriptionUsage",
  async (snapshot: SubscriptionUsageSnapshot) => {
    const { default: widget } = await import("./SubscriptionUsage");
    widget.updateTimeline(subscriptionUsageTimeline(snapshot, Date.now()));
  },
  sharedWidgetPresenceGate,
);

export async function publishSubscriptionUsage(snapshot: SubscriptionUsageSnapshot) {
  if (!requireOptionalNativeModule("ExpoWidgets")) return;
  await publishPlaced(snapshot);
}
