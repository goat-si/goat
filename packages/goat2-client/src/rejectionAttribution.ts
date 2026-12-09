// Which waiting request an older host's anonymous refusal belongs to. A host that does not know a frame answers with
// an `error` (`bad_frame` / `unknown_frame`) that has no reqId or subId; the client ties it to the request group it
// can name, or to the only group that could have sent it. Used by Web (apps/web/src/host/client/frames.ts).
import { namesRejectedCommand, rejectedCommandType } from "./unsupportedCommand.ts";

/** What the client is waiting for when an anonymous refusal arrives. */
export interface AnonymousRejectionContext {
  readonly code: string;
  readonly message: string;
  /** Every pending command_result waiter. */
  readonly pendingCount: number;
  /** client_settings_get / client_settings_update requests by reqId. */
  readonly clientSettings: ReadonlyMap<string, string>;
  readonly usageSubscribed: boolean;
  /** Waiting query_usage requests. */
  readonly usageQueries: number;
  /** read_appearance / update_appearance requests. */
  readonly appearance: ReadonlySet<string>;
  /** fleet_update_check / fleet_update_apply / opencodex_sync / ssh_host_prepare requests by reqId. */
  readonly fleetUpdates: ReadonlyMap<string, string>;
  /** rescan_global_skills / list_desktop_apps requests. */
  readonly forwardReads: ReadonlySet<string>;
}

export type RejectionGroup = "appearance" | "fleetUpdates" | "forwardReads";

/**
 * - none: not a refusal of a waiting request; the rest of the dispatcher reads the frame.
 * - drop: a refusal naming no command while requests overlap; it cannot be attributed and is ignored.
 * - clientSettings: that request is unsupported.
 * - usageSubscription: the usage feed is unavailable.
 * - usageQueries: every waiting usage query answers null.
 * - unsupported: those requests of the group are unsupported.
 */
export type RejectionAttribution =
  | { readonly kind: "none" }
  | { readonly kind: "drop" }
  | { readonly kind: "clientSettings"; readonly reqId: string }
  | { readonly kind: "usageSubscription" }
  | { readonly kind: "usageQueries" }
  | { readonly kind: "unsupported"; readonly group: RejectionGroup; readonly reqIds: ReadonlyArray<string> };

const NONE: RejectionAttribution = { kind: "none" };

/** The attribution of an anonymous error (the caller has checked it has no reqId and no subId). */
export function attributeAnonymousRejection(ctx: AnonymousRejectionContext): RejectionAttribution {
  const badFrame = ctx.code === "bad_frame";
  if (!badFrame && ctx.code !== "unknown_frame") return NONE;
  const { message } = ctx;
  if (ctx.clientSettings.size > 0) {
    const rejectedType = rejectedCommandType(message);
    const named = [...ctx.clientSettings].find(([, type]) => rejectedType === type);
    const sole = !rejectedType && ctx.pendingCount === 1 ? ctx.clientSettings.keys().next().value : undefined;
    const reqId = named?.[0] ?? sole;
    if (reqId !== undefined) return { kind: "clientSettings", reqId };
    if (!rejectedType) return { kind: "drop" };
  }
  if (ctx.usageSubscribed && message.includes("subscribe_usage")) return { kind: "usageSubscription" };
  if (ctx.usageQueries > 0 && (message.includes("query_usage") || (ctx.forwardReads.size === 0 && ctx.appearance.size === 0 && ctx.fleetUpdates.size === 0))) {
    return { kind: "usageQueries" };
  }
  if (ctx.appearance.size > 0 && (ctx.clientSettings.size === 0 || namesRejectedCommand(message, ["read_appearance", "update_appearance"]))) {
    return { kind: "unsupported", group: "appearance", reqIds: [...ctx.appearance] };
  }
  if (!badFrame) return NONE;
  if (ctx.fleetUpdates.size > 0) {
    const lower = message.toLowerCase();
    const matched = [...ctx.fleetUpdates].filter(([, type]) => lower.includes(type)).map(([reqId]) => reqId);
    const reqIds = matched.length > 0 ? matched : ctx.forwardReads.size === 0 ? [...ctx.fleetUpdates.keys()] : [];
    if (reqIds.length > 0) return { kind: "unsupported", group: "fleetUpdates", reqIds };
  }
  if (ctx.forwardReads.size > 0 && (ctx.clientSettings.size === 0 || namesRejectedCommand(message, ["rescan_global_skills", "list_desktop_apps"]))) {
    return { kind: "unsupported", group: "forwardReads", reqIds: [...ctx.forwardReads] };
  }
  return NONE;
}
