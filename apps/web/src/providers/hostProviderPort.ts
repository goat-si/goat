// The GOAT 2 side of the provider seam: answers the v1 methods the lifted provider screens call (seam/state/server.ts)
// with the approved provider frames (docs/part2/provider-wire.md) on a HostClient, real host or fake host alike.
// v1 methods GOAT 2 does not serve in Part 2 are refused with a plain sentence instead of pretending to work.
import { newId, type HostClient, type ProviderFeedState } from "../host/client.ts";
import type { ClientFrame, MachineRef } from "@goat2/contracts-rs";
import type { ProviderPortMethod, ProviderPortShape, ProviderPortStream } from "../v1/seam/goat2/surfaces.types.ts";
import type { ProviderAuthState, ProviderCommandBody, ProviderCommandValue, ProviderInstallState, ServerProviderEntry } from "./wire.ts";
import { webT } from "../i18n/index.ts";

export type HostProviderMethod = ProviderPortMethod | "goat2.deleteProviderInstance";
export type HostProviderCommandBody =
  | ProviderCommandBody
  | Omit<Extract<ClientFrame, { type: "delete_provider_instance" }>, "reqId" | "clientRequestId">;

export type UnservedProviderLifecycleMethod =
  | "server.updateProvider"
  | "server.uninstallAcpRegistryManagedBinary"
  | "providerInstall.remove"
  | "providerAuth.complete";

export type SupportedProviderLifecycleMethod = Exclude<HostProviderMethod, UnservedProviderLifecycleMethod>;

export interface UnservedProviderLifecycleCapability {
  readonly method: UnservedProviderLifecycleMethod;
  readonly supported: false;
  readonly hostCommand: string;
  readonly reason: string;
}

export interface SupportedProviderLifecycleCapability {
  readonly method: SupportedProviderLifecycleMethod;
  readonly supported: true;
}

export type ProviderLifecycleCapability =
  | SupportedProviderLifecycleCapability
  | UnservedProviderLifecycleCapability;

export const PROVIDER_LIFECYCLE_CAPABILITIES: Readonly<
  Record<UnservedProviderLifecycleMethod, UnservedProviderLifecycleCapability>
> = Object.freeze({
  "server.updateProvider": Object.freeze({
    method: "server.updateProvider",
    supported: false,
    hostCommand: "update_provider",
    get reason() { return webT("providers.lifecycle.updateProvider"); },
  }),
  "server.uninstallAcpRegistryManagedBinary": Object.freeze({
    method: "server.uninstallAcpRegistryManagedBinary",
    supported: false,
    hostCommand: "uninstall_acp_registry_managed_binary",
    get reason() { return webT("providers.lifecycle.uninstallBinary"); },
  }),
  "providerInstall.remove": Object.freeze({
    method: "providerInstall.remove",
    supported: false,
    hostCommand: "provider_install_remove",
    get reason() { return webT("providers.lifecycle.removeCli"); },
  }),
  "providerAuth.complete": Object.freeze({
    method: "providerAuth.complete",
    supported: false,
    hostCommand: "provider_auth_complete",
    get reason() { return webT("providers.lifecycle.authComplete"); },
  }),
});

export function isUnservedProviderMethod(method: string): method is UnservedProviderLifecycleMethod {
  return Object.prototype.hasOwnProperty.call(PROVIDER_LIFECYCLE_CAPABILITIES, method);
}

export class ProviderLifecycleUnsupportedError extends Error {
  readonly _tag = "ProviderLifecycleUnsupportedError" as const;
  readonly code = "PROVIDER_LIFECYCLE_UNSUPPORTED" as const;
  readonly method: UnservedProviderLifecycleMethod;
  readonly hostCommand: string;
  readonly reason: string;

  constructor(capability: UnservedProviderLifecycleCapability) {
    super(capability.reason);
    this.name = "ProviderLifecycleUnsupportedError";
    this.method = capability.method;
    this.hostCommand = capability.hostCommand;
    this.reason = capability.reason;
  }
}

export function getProviderLifecycleCapability(method: HostProviderMethod): ProviderLifecycleCapability {
  if (isUnservedProviderMethod(method)) {
    return PROVIDER_LIFECYCLE_CAPABILITIES[method];
  }
  return { supported: true, method };
}

/** Methods without a GOAT 2 command, and why (shown to the person if a screen ever calls one). */
export const UNSERVED: Readonly<Partial<Record<ProviderPortMethod, string>>> = Object.freeze({
  get "server.updateProvider"() { return PROVIDER_LIFECYCLE_CAPABILITIES["server.updateProvider"].reason; },
  get "server.uninstallAcpRegistryManagedBinary"() { return PROVIDER_LIFECYCLE_CAPABILITIES["server.uninstallAcpRegistryManagedBinary"].reason; },
  get "providerInstall.remove"() { return PROVIDER_LIFECYCLE_CAPABILITIES["providerInstall.remove"].reason; },
  get "providerAuth.complete"() { return PROVIDER_LIFECYCLE_CAPABILITIES["providerAuth.complete"].reason; },
});

type Obj = Record<string, unknown>;
const str = (o: Obj, k: string): string | undefined => (typeof o[k] === "string" ? (o[k] as string) : undefined);

/** v1 payload -> provider command, or null for an unserved method. */
export function toCommand(method: HostProviderMethod, payload: unknown): HostProviderCommandBody | null {
  const p = (payload ?? {}) as Obj;
  const instanceId = str(p, "instanceId") ?? "";
  const cwd = str(p, "cwd");
  switch (method) {
    case "server.refreshProviders":
      // modelCatalogOnly (the model picker) is a plain refresh: in v1 it never reaches a driver's refreshModels
      // (apps/server/src/ws.ts:2164-2170 at 916b5ccc1b2); only Settings' explicit refreshModels reloads catalogs.
      return { type: "refresh_providers", ...(str(p, "instanceId") ? { instanceId } : {}), ...(cwd ? { cwd } : {}), ...(p.refreshModels === true ? { refreshModels: true } : {}) };
    case "server.searchAcpRegistry":
      return { type: "search_acp_registry", query: str(p, "query") ?? "", ...(typeof p.limit === "number" ? { limit: p.limit } : {}) };
    case "server.prepareAcpRegistryAgent":
      return { type: "prepare_acp_registry_agent", agentId: str(p, "agentId") ?? "" };
    case "server.acceptAcpRegistryUrlAuth":
      return { type: "accept_acp_registry_url_auth", instanceId, elicitationId: str(p, "elicitationId") ?? "" };
    case "goat2.setProviderInstance":
      return {
        type: "set_provider_instance", instanceId, driver: str(p, "driver") ?? "", enabled: p.enabled !== false,
        ...(str(p, "acpAgentId") ? { acpAgentId: str(p, "acpAgentId")! } : {}), ...(str(p, "displayName") ? { displayName: str(p, "displayName")! } : {}),
        // Driver settings and variables (values write-only; the host lists names only). Sent once, never stored here.
        ...(p.config && typeof p.config === "object" ? { config: p.config as Record<string, string | null> } : {}),
        ...(Array.isArray(p.environment) ? { environment: p.environment as Array<{ name: string; value: string | null; sensitive?: boolean }> } : {}),
      };
    case "goat2.deleteProviderInstance":
      return { type: "delete_provider_instance", instanceId };
    case "providerInstall.start": return { type: "provider_install_start", instanceId };
    case "providerInstall.cancel": return { type: "provider_install_cancel", instanceId, operationId: str(p, "operationId") ?? "" };
    case "providerAuth.start": return { type: "provider_auth_start", instanceId, ...(str(p, "methodId") ? { methodId: str(p, "methodId")! } : {}) };
    case "providerAuth.cancel": return { type: "provider_auth_cancel", instanceId, flowId: str(p, "flowId") ?? "" };
    case "providerAuth.logout": return { type: "provider_auth_logout", instanceId };
    // A response can carry credentials: it is sent once and never stored (HostClient.command sends directly, no outbox).
    case "providerAuth.respond":
      return { type: "provider_auth_respond", instanceId, flowId: str(p, "flowId") ?? "", interactionId: str(p, "interactionId") ?? "",
        response: p.response as Extract<ProviderCommandBody, { type: "provider_auth_respond" }>["response"] };
    default: return null;
  }
}

/** The v1 result a method resolves with, from the command_result value and the latest provider list. */
function toResult(method: ProviderPortMethod, value: ProviderCommandValue): unknown {
  switch (method) {
    case "server.searchAcpRegistry": return value.registrySearch;
    case "server.prepareAcpRegistryAgent": return value.registryPrepare;
    case "server.acceptAcpRegistryUrlAuth": return { accepted: value.accepted === true };
    case "providerInstall.start": case "providerInstall.cancel": return value.installState;
    case "providerAuth.start": case "providerAuth.cancel": case "providerAuth.logout": case "providerAuth.respond": return value.authState;
    default: return undefined;
  }
}

/** v1's idle states for an instance with no flow running (v1 providerSetup.ts ProviderAuthState / ProviderInstallState). */
export const idleAuth = (instanceId: string): ProviderAuthState =>
  ({ instanceId, phase: "idle", flowId: null, authorizationUrl: null, expiresAt: null, message: null });
export const idleInstall = (driver: string): ProviderInstallState =>
  ({ driver, operationId: null, phase: "idle", downloadedBytes: 0, totalBytes: null, version: null, installedVersion: null, canRemove: false, message: null });

export interface HostProviderPort extends Omit<ProviderPortShape, "call"> {
  call: (method: HostProviderMethod, payload: unknown) => Promise<unknown>;
  /** The host refused the providers subscription (no providers module in this build): the reason. A listener added
   * later gets the current refusal; a list received after it clears it. */
  onRefused(listener: (message: string) => void): () => void;
  /** The providers feed as one snapshot per transition (HostClient.watchProviderState); after dispose, `disposed`. */
  watchState(listener: (state: PortProviderState) => void): () => void;
  /** Ends the port's providers subscription; calls still in flight, and any made later, reject (the app uninstalls the port). */
  dispose(): void;
}

export type PortProviderState = ProviderFeedState | (Omit<ProviderFeedState, "status"> & { readonly status: "disposed" });

const closedMessage = () => webT("providers.port.closed");

const REMOTE_ALLOWED_PROVIDER_METHODS = new Set<HostProviderMethod>([
  "server.refreshProviders",
  "goat2.setProviderInstance",
  "goat2.deleteProviderInstance",
  // Run on the target over Pen 2 (ui_remote_settings.provider_setup/1); progress rides its providers feed.
  "providerInstall.start",
  "providerInstall.cancel",
  "providerAuth.logout",
]);

function remoteProviderMethodUnsupportedMessage(machine: MachineRef): string {
  const label = machine.name.trim() || machine.nodeId;
  return webT("providers.port.remoteOnly", { machine: label });
}

type CommandAnswer = Awaited<ReturnType<HostClient["providerCommand"]>>;
/** No answer says whether it ran: a dropped link, a timeout or a lost connection after the command left. */
const outcomeUnknown = (r: CommandAnswer) => !r.ok && r.error?.code === "unknown_outcome";
/** Refusals made before the target ran anything (this host's or the link's): they say nothing about an earlier try. */
const NOT_FROM_TARGET_CODES = new Set(["unknown_outcome", "unavailable", "timeout"]);
const NOT_FROM_TARGET_REASONS = new Set([
  "remote_outdated", "remote_unreachable", "peer_unreachable", "identity_changed", "no_answer", "disconnected",
]);
/** The target ran the command and answered: ok, or its own refusal. */
const targetAnswered = (r: CommandAnswer) =>
  r.ok || (!NOT_FROM_TARGET_CODES.has(r.error?.code ?? "") && !NOT_FROM_TARGET_REASONS.has(r.error?.reason ?? ""));
/** Provider setup on another machine whose request key is kept while its outcome is unknown (one per action). */
function setupActionKey(body: HostProviderCommandBody): string | null {
  switch (body.type) {
    case "provider_install_start": case "provider_auth_logout": return `${body.type}:${body.instanceId}`;
    case "provider_install_cancel": return `${body.type}:${body.instanceId}:${body.operationId}`;
    default: return null;
  }
}

/** Request keys of provider setup sent to another machine and not yet answered by it, per HostClient (the connection to
 * this host), machine and action. They outlive any one provider port (a page closed, the machine gone offline, the
 * port made again): asking again reuses the key, so the target's request dedupe answers what it already did instead of
 * installing or signing out a second time. A key is reserved before the command leaves and released only by an answer
 * from the target. */
const pendingSetupKeys = new WeakMap<HostClient, Map<string, string>>();
function setupKeysOf(client: HostClient): Map<string, string> {
  let keys = pendingSetupKeys.get(client);
  if (!keys) { keys = new Map(); pendingSetupKeys.set(client, keys); }
  return keys;
}

/**
 * One providers subscription for the port's life; subscribe and watch streams fan out from it, so no call leaves a
 * subscription behind. A refresh resolves with the list the host sent for it. The wire orders that: every
 * refresh_providers ends with a providers frame on the requesting socket's subscription, sent before the refresh's
 * command_result on the same queue (docs/part2/provider-wire.md; lane E's host). Each frame is the whole current list,
 * so the newest frame received between the request and its result is the refreshed list, or a later one if another
 * change landed in between. A result with no frame since the request breaks that order and is an error; nothing waits
 * past the result, so no later, unrelated frame can answer it. Other commands resolve from their command_result alone.
 *
 * When `machine` is supplied (another machine in the fleet), subscriptions and allowlisted provider commands route to
 * that machine over `remote_settings`, while local-only interactive install/auth/registry flows refuse cleanly.
 */
export function hostProviderPort(client: HostClient, machine?: MachineRef | null): HostProviderPort {
  const targetMachine = machine ?? null;
  let latest: ServerProviderEntry[] | null = null;
  let frames = 0;
  let disposed = false;
  const listeners = new Set<(list: ServerProviderEntry[]) => void>();
  /** Rejecters of calls still awaiting their command_result, so dispose settles them at once. */
  const inFlight = new Set<(error: Error) => void>();
  // Declared before any client watch: the client replays its cached list synchronously to a later port.
  let refusal: string | null = null;
  const refusedListeners = new Set<(message: string) => void>();
  const onList = (list: ServerProviderEntry[]) => {
    latest = list;
    frames += 1;
    refusal = null;
    for (const listener of [...listeners]) {
      if (!listeners.has(listener)) continue;
      try { listener(list); } catch (error) { console.warn("[goat2] provider port subscriber failed", error); }
    }
  };
  const stop = targetMachine
    ? client.watchMachineProviders(targetMachine, onList)
    : client.watchProviders(onList);
  const listen = (listener: (list: ServerProviderEntry[]) => void) => {
    if (disposed) return () => {};
    listeners.add(listener);
    if (latest) {
      try { listener(latest); } catch (error) { console.warn("[goat2] provider port subscriber failed", error); }
    }
    return () => { listeners.delete(listener); };
  };
  /** The command's result, or a rejection as soon as the port is disposed. */
  const send = (body: HostProviderCommandBody) => new Promise<CommandAnswer>((resolve, reject) => {
    const abort = (error: Error) => { inFlight.delete(abort); reject(error); };
    inFlight.add(abort);
    const scopedBody = targetMachine
      ? ({ ...body, machine: targetMachine } as HostProviderCommandBody)
      : body;
    // On another machine an unknown outcome is asked once more with the same key (the target's request dedupe answers
    // what it already did). A setup action keeps its key (pendingSetupKeys) until the target itself answers.
    const setupKeys = targetMachine ? setupKeysOf(client) : null;
    const action = targetMachine ? setupActionKey(body) : null;
    const slot = action && targetMachine ? `${targetMachine.nodeId}:${action}` : null;
    const held = slot ? setupKeys!.get(slot) : undefined;
    const clientRequestId = held ?? newId();
    if (slot) setupKeys!.set(slot, clientRequestId);
    const settle = (answered: boolean) => {
      if (slot && answered && setupKeys!.get(slot) === clientRequestId) setupKeys!.delete(slot);
    };
    const attempt = () => client.providerCommand(scopedBody, clientRequestId);
    const settled = targetMachine
      // A retry that could not be sent at all (no connection) leaves the first answer: still unknown.
      ? attempt().then((r) => (outcomeUnknown(r) ? attempt().catch(() => r) : r))
      : attempt();
    settled.then(
      (r) => {
        settle(targetAnswered(r));
        if (!inFlight.delete(abort)) return;
        resolve(r);
      },
      (e: unknown) => {
        // Never sent (no connection): a key reserved only for this call goes; one held from an earlier try stays.
        if (slot && !held && setupKeys!.get(slot) === clientRequestId) setupKeys!.delete(slot);
        if (!inFlight.delete(abort)) return;
        reject(e instanceof Error ? e : new Error(String(e)));
      },
    );
  });
  const onRefuse = (message: string) => {
    refusal = message;
    for (const l of [...refusedListeners]) {
      if (!refusedListeners.has(l)) continue;
      try { l(message); } catch (error) { console.warn("[goat2] provider port refusal listener failed", error); }
    }
  };
  const stopRefusal = targetMachine
    ? client.onMachineProvidersRefused(targetMachine, onRefuse)
    : client.onProvidersRefused(onRefuse);
  let lastState: PortProviderState | null = null;
  const stateListeners = new Set<(state: PortProviderState) => void>();
  const onState = (state: ProviderFeedState) => {
    lastState = state;
    for (const l of [...stateListeners]) {
      if (!stateListeners.has(l)) continue;
      try { l(state); } catch (error) { console.warn("[goat2] provider port state listener failed", error); }
    }
  };
  const stopState = targetMachine
    ? client.watchMachineProviderState(targetMachine, onState)
    : client.watchProviderState(onState);
  return {
    watchState: (listener) => {
      if (disposed) {
        if (lastState) {
          try { listener(lastState); } catch (error) { console.warn("[goat2] provider port state listener failed", error); }
        }
        return () => {};
      }
      stateListeners.add(listener);
      if (lastState) {
        try { listener(lastState); } catch (error) { console.warn("[goat2] provider port state listener failed", error); }
      }
      return () => { stateListeners.delete(listener); };
    },
    onRefused: (listener) => {
      if (disposed) return () => {};
      refusedListeners.add(listener);
      if (refusal) {
        try { listener(refusal); } catch (error) { console.warn("[goat2] provider port refusal listener failed", error); }
      }
      return () => { refusedListeners.delete(listener); };
    },
    subscribe: (listener) => listen(listener),
    call: async (method, payload) => {
      if (disposed) throw new Error(closedMessage());
      if (isUnservedProviderMethod(method)) {
        throw new ProviderLifecycleUnsupportedError(PROVIDER_LIFECYCLE_CAPABILITIES[method]);
      }
      if (targetMachine && !REMOTE_ALLOWED_PROVIDER_METHODS.has(method)) {
        throw new Error(remoteProviderMethodUnsupportedMessage(targetMachine));
      }
      const body = toCommand(method, payload);
      if (!body) throw new Error(webT("providers.port.notServed", { method }));
      const before = frames;
      const r = await send(body);
      if (!r.ok) throw new Error(r.error?.message ?? webT("providers.port.refused"));
      if (method === "server.refreshProviders") {
        if (frames === before || !latest) throw new Error(webT("providers.port.noRefreshList"));
        return { providers: latest };
      }
      if (method === "goat2.deleteProviderInstance") return undefined;
      return toResult(method, r.value ?? {});
    },
    watch: (method: ProviderPortStream, payload, listener) => {
      const instanceId = str((payload ?? {}) as Obj, "instanceId") ?? "";
      return listen((providers) => {
        const entry = providers.find((e) => e.instanceId === instanceId);
        if (!entry) return;
        listener(method === "providerAuth.subscribe" ? entry.authFlow ?? idleAuth(instanceId) : entry.install ?? idleInstall(entry.driver));
      });
    },
    dispose: () => {
      if (disposed) return;
      disposed = true;
      stop();
      stopRefusal();
      stopState();
      if (lastState) {
        lastState = Object.freeze({ ...lastState, status: "disposed" as const });
        for (const l of [...stateListeners]) {
          try { l(lastState); } catch (error) { console.warn("[goat2] provider port state listener failed", error); }
        }
      }
      stateListeners.clear();
      refusedListeners.clear();
      listeners.clear();
      for (const abort of [...inFlight]) abort(new Error(closedMessage()));
    },
  };
}
