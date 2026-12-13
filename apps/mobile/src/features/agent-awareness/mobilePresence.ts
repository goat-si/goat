import { EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import { GOAT2_NOTIFICATIONS_METHODS, type Goat2MobilePresenceInput } from "@goat2/client/notifications";
import { createEnvironmentCommand } from "@goat2/client-runtime/state/runtime";
import { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as SubscriptionRef from "effect/SubscriptionRef";

import { connectionAtomRuntime } from "../../connection/runtime";

type DynamicClient = Record<
  string,
  ((payload?: unknown) => Effect.Effect<unknown, unknown>) | undefined
>;

export const sendMobileClientPresenceCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "mobile client presence",
  execute: Effect.fn("MobilePresence.send")(function* (input: Goat2MobilePresenceInput) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) return null;
    const method = (session.value.client as unknown as DynamicClient)[
      GOAT2_NOTIFICATIONS_METHODS.setPresence
    ];
    if (typeof method !== "function") return null;
    return yield* method(input).pipe(Effect.catch(() => Effect.succeed(null)));
  }),
});

/** Extracts `(environmentId, threadId)` from a normalized `/threads/:env/:thread` deep link. */
export function parseThreadOnScreen(
  deepLink: string | null,
): { readonly environmentId: EnvironmentId; readonly threadId: string } | null {
  if (deepLink === null) return null;
  const match = /^\/threads\/([^/]+)\/([^/]+)$/.exec(deepLink);
  if (!match?.[1] || !match[2]) return null;
  try {
    const environmentId = decodeURIComponent(match[1]);
    const threadId = decodeURIComponent(match[2]);
    if (environmentId.length === 0 || threadId.length === 0) return null;
    return { environmentId: EnvironmentId.make(environmentId), threadId };
  } catch {
    return null;
  }
}

export function buildMobilePresencePayload(input: {
  readonly environmentId: EnvironmentId;
  readonly liveEnvironmentId?: EnvironmentId | undefined;
  readonly appActive: boolean;
  readonly threadOnScreen: string | null;
  readonly onInboxScreen: boolean;
}): Goat2MobilePresenceInput {
  const parsed = parseThreadOnScreen(input.threadOnScreen);
  const activeThreadIds =
    input.appActive && parsed !== null && parsed.environmentId === input.environmentId
      ? [parsed.threadId]
      : [];
  return {
    focused: input.appActive,
    visible: input.appActive,
    activeThreadIds,
    viewingInbox: input.appActive && input.onInboxScreen,
    voiceActive: input.appActive && input.liveEnvironmentId === input.environmentId,
    bannersDeliverable: true,
  };
}
