import type { EnvironmentId } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";

export type ConnectHubIntent = "hub" | "change-hub" | "add-server" | "add-route";

export function resolveConnectHubIntent(input: {
  readonly intent?: string;
  readonly routeFor?: string;
  readonly savedEnvironmentCount: number;
}): ConnectHubIntent {
  if (input.routeFor) return "add-route";
  if (input.intent === "hub" || input.intent === "change-hub" || input.intent === "add-server") {
    return input.intent;
  }
  return input.savedEnvironmentCount === 0 ? "hub" : "change-hub";
}

const HUB_SCAN_HINT =
  "In GOAT Desktop, open Settings › Machines › Devices that can connect › Pair a device, then scan the QR code.";

export const CONNECT_HUB_COPY = {
  hub: { title: "Pair a machine", scanHint: HUB_SCAN_HINT },
  "change-hub": {
    title: "Change machine",
    scanHint: `${HUB_SCAN_HINT} Your current machine is removed from this phone after the new one connects.`,
  },
  "add-server": {
    title: "Pair another machine",
    scanHint: HUB_SCAN_HINT,
  },
  "add-route": {
    title: "Add route",
    scanHint: "Scan the code from goat pair or open Settings › Machines › Devices that can connect › Pair a device in GOAT Desktop and scan the QR code.",
  },
} satisfies Record<ConnectHubIntent, { title: string; scanHint: string }>;

export function selectHubEnvironmentId(
  localEnvironments: ReadonlyArray<{ readonly environmentId: EnvironmentId }>,
  storedHubId: EnvironmentId | null = null,
): EnvironmentId | null {
  return (
    localEnvironments.find((environment) => environment.environmentId === storedHubId)
      ?.environmentId ??
    localEnvironments[0]?.environmentId ??
    null
  );
}

export async function finishHubPairing(input: {
  readonly pairedEnvironmentId: EnvironmentId;
  readonly intent: ConnectHubIntent;
  readonly replaceEnvironmentId: EnvironmentId | null;
  readonly removeEnvironment: (
    id: EnvironmentId,
  ) => Promise<AsyncResult.AsyncResult<unknown, unknown>>;
  /** Asked before the old hub is removed; false keeps it saved. */
  readonly confirmRemoval?: (id: EnvironmentId) => Promise<boolean>;
  /** False once the pairing attempt ended (screen left or replaced); nothing is removed after that. */
  readonly isCurrent?: () => boolean;
}): Promise<{ readonly removed: boolean; readonly removalFailed: boolean }> {
  if (
    input.intent !== "change-hub" ||
    input.replaceEnvironmentId === null ||
    input.replaceEnvironmentId === input.pairedEnvironmentId
  ) {
    return { removed: false, removalFailed: false };
  }
  try {
    if (input.confirmRemoval && !(await input.confirmRemoval(input.replaceEnvironmentId))) {
      return { removed: false, removalFailed: false };
    }
    if (input.isCurrent && !input.isCurrent()) {
      return { removed: false, removalFailed: false };
    }
    const result = await input.removeEnvironment(input.replaceEnvironmentId);
    const removed = AsyncResult.isSuccess(result);
    return { removed, removalFailed: !removed };
  } catch {
    return { removed: false, removalFailed: true };
  }
}
