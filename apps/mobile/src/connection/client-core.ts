import { isGoatBotConversationThreadId } from "@goat2/contracts";

import { loadExpo } from "../native/lazyNativeModules";
import { part12Flags } from "../perf/part12Flags";

/**
 * Mobile Rust client core (PRD Part 12 P12-8 / P12-9 / P16-3):
 *
 * When `part12Flags()["mobile.clientCore"] === "rust"` AND the `GoatPenRs` Expo module is linked
 * into this build, each open machine `PenSocket` attaches a `ClientCoreEngine`, routes outgoing
 * `subscribe_thread` subscriptions before the subscribe frame is written to the socket, unroutes on
 * `unsubscribe`, and detaches on close. Any native error or unlinked build falls open cleanly to
 * the standard JavaScript path.
 *
 * When `mobile.clientCore === "rn"` (the safe default, and the automatic fallback after a launch
 * crash-loop), none of this touches `GoatPenRs` or runs any Rust code.
 */

const NATIVE_MODULE = "GoatPenRs";

export interface ClientCoreScope {
  readonly accountGeneration: number;
  readonly environmentId: string;
  readonly machineId?: string;
  readonly threadId?: string;
  readonly botId?: string;
}

export interface ClientCoreSocketStats {
  readonly revision: number;
  readonly pendingChanges: number;
  readonly scopes: number;
  readonly routes: number;
  readonly jsItems: number;
  readonly rawConsumed: number;
  readonly rawRejected: number;
  readonly activityListeners: number;
  readonly listenerFailures: number;
}

export interface ClientCoreErrorEvent {
  readonly socketId?: string;
  readonly message?: string;
}

/** `GoatPenRsModule` (iOS and Android); present only in builds that link `goat-pen-rs`. */
export interface ClientCoreNative {
  readonly attachSocket: (socketId: string) => boolean;
  readonly detachSocket: (socketId: string) => boolean;
  readonly routeSubscription: (socketId: string, subId: string, scope: ClientCoreScope) => boolean;
  readonly unrouteSubscription: (socketId: string, subId: string) => boolean;
  readonly stats?: (socketId: string) => ClientCoreSocketStats | null;
  readonly addListener?: (
    event: "onCoreError",
    listener: (event: ClientCoreErrorEvent) => void,
  ) => { remove(): void };
}

export type RoutableOutboundAction =
  | { readonly kind: "route"; readonly subId: string; readonly scope: ClientCoreScope }
  | { readonly kind: "unroute"; readonly subId: string };

export interface SocketClientCoreSession {
  readonly socketId: string;
  readonly isActive: () => boolean;
  readonly beforeSend: (text: string) => void;
  readonly detach: () => void;
  readonly stats: () => ClientCoreSocketStats | null;
}

function isClientCoreNative(candidate: unknown): candidate is ClientCoreNative {
  if (typeof candidate !== "object" || candidate === null) return false;
  const mod = candidate as Partial<Record<keyof ClientCoreNative, unknown>>;
  return (
    typeof mod.attachSocket === "function" &&
    typeof mod.detachSocket === "function" &&
    typeof mod.routeSubscription === "function" &&
    typeof mod.unrouteSubscription === "function"
  );
}

/** Loads `GoatPenRs` through `lazyNativeModules` on first use; returns `null` when unlinked. */
export async function resolveClientCoreNative(): Promise<ClientCoreNative | null> {
  const { requireOptionalNativeModule } = await loadExpo();
  const mod = requireOptionalNativeModule<unknown>(NATIVE_MODULE);
  return isClientCoreNative(mod) ? mod : null;
}

/** True when this build links `GoatPenRs` with the client core socket-routing methods. */
export async function clientCoreInBuild(): Promise<boolean> {
  return (await resolveClientCoreNative()) !== null;
}

/**
 * Inspects one outbound client JSON frame for subscription routing. Non-subscription frames return
 * `null` on a fast substring check without touching `JSON.parse`.
 */
export function parseRoutableOutboundFrame(
  text: string,
  environmentId: string,
  accountGeneration = 0,
): RoutableOutboundAction | null {
  if (environmentId.length === 0) return null;
  const maybeSubscribe = text.includes('"subscribe_thread"');
  const maybeUnsubscribe = !maybeSubscribe && text.includes('"unsubscribe"');
  if (!maybeSubscribe && !maybeUnsubscribe) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return null;
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return null;
  const frame = parsed as {
    readonly type?: unknown;
    readonly subId?: unknown;
    readonly threadId?: unknown;
    readonly machine?: unknown;
  };
  if (typeof frame.subId !== "string" || frame.subId.length === 0) return null;
  if (frame.type === "unsubscribe") {
    return { kind: "unroute", subId: frame.subId };
  }
  if (frame.type !== "subscribe_thread") return null;
  if (typeof frame.threadId !== "string" || frame.threadId.length === 0) return null;
  let machineId: string | undefined;
  if (typeof frame.machine === "object" && frame.machine !== null && !Array.isArray(frame.machine)) {
    const nodeId = (frame.machine as { readonly nodeId?: unknown }).nodeId;
    if (typeof nodeId === "string" && nodeId.length > 0) machineId = nodeId;
  }
  const base = {
    accountGeneration,
    environmentId,
    ...(machineId !== undefined ? { machineId } : {}),
  };
  const scope: ClientCoreScope = isGoatBotConversationThreadId(frame.threadId)
    ? { ...base, botId: frame.threadId }
    : { ...base, threadId: frame.threadId };
  return { kind: "route", subId: frame.subId, scope };
}

/**
 * Attaches one `ClientCoreEngine` to `socketId` and routes its thread/bot subscriptions until
 * detached or until a native core error falls back to JavaScript passthrough.
 */
export function createSocketClientCoreSession(
  native: ClientCoreNative,
  socketId: string,
  environmentId: string,
  options?: { readonly accountGeneration?: number; readonly onError?: (cause: unknown) => void },
): SocketClientCoreSession | null {
  let attached = false;
  try {
    attached = native.attachSocket(socketId);
  } catch (error) {
    options?.onError?.(error);
    return null;
  }
  if (!attached) return null;

  let active = true;
  const routedSubIds = new Set<string>();
  const accountGeneration = options?.accountGeneration ?? 0;

  let errorSub: { remove(): void } | undefined;
  try {
    errorSub = native.addListener?.("onCoreError", (event) => {
      if (event?.socketId !== socketId) return;
      active = false;
      routedSubIds.clear();
      errorSub?.remove();
      errorSub = undefined;
      options?.onError?.(event.message ?? "GoatPenRs core error");
    });
  } catch {
    // Listener registration is advisory; routing still works without it.
  }

  const detach = () => {
    if (!active && errorSub === undefined && routedSubIds.size === 0) return;
    active = false;
    routedSubIds.clear();
    errorSub?.remove();
    errorSub = undefined;
    try {
      native.detachSocket(socketId);
    } catch {
      // Never block socket teardown on a native detach failure.
    }
  };

  return {
    socketId,
    isActive: () => active,
    beforeSend: (text) => {
      if (!active) return;
      const action = parseRoutableOutboundFrame(text, environmentId, accountGeneration);
      if (action === null) return;
      try {
        if (action.kind === "route") {
          if (native.routeSubscription(socketId, action.subId, action.scope)) {
            routedSubIds.add(action.subId);
          }
        } else if (routedSubIds.delete(action.subId)) {
          native.unrouteSubscription(socketId, action.subId);
        }
      } catch (error) {
        options?.onError?.(error);
        detach();
      }
    },
    detach,
    stats: () => {
      if (!active || typeof native.stats !== "function") return null;
      try {
        return native.stats(socketId);
      } catch {
        return null;
      }
    },
  };
}

/**
 * Attaches the Rust client core to `socketId` only when this launch runs with
 * `part12Flags()["mobile.clientCore"] === "rust"` and `GoatPenRs` is linked.
 */
export async function attachMobileClientCoreIfEnabled(
  socketId: string,
  environmentId: string,
  options?: {
    readonly flagValue?: "rn" | "rust";
    readonly resolveNative?: () => Promise<ClientCoreNative | null>;
    readonly accountGeneration?: number;
    readonly onError?: (cause: unknown) => void;
  },
): Promise<SocketClientCoreSession | null> {
  const mode = options?.flagValue ?? part12Flags()["mobile.clientCore"];
  if (mode !== "rust") return null;
  let native: ClientCoreNative | null;
  try {
    native = await (options?.resolveNative ?? resolveClientCoreNative)();
  } catch (error) {
    options?.onError?.(error);
    return null;
  }
  if (native === null) return null;
  return createSocketClientCoreSession(native, socketId, environmentId, options);
}
