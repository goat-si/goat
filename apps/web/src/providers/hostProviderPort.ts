// Adapt v1 provider calls to the HostClient frames in docs/part2/provider-wire.md.
import { newId, type ProviderFeedState } from "@goat2/client";
import type { HostClient } from "../host/client.ts";
import type { ClientFrame, CommandValue, MachineRef } from "@goat2/contracts-rs";
import type { ProviderPortMethod, ProviderPortShape, ProviderPortStream } from "./providerPortTypes.ts";
import type { ProviderAuthState, ProviderCommandBody, ProviderCommandValue, ProviderInstallState, ServerProviderEntry } from "./wire.ts";
import { webT } from "../i18n/index.ts";
import { outcomeUnknown, targetAnswered } from "../host/remoteMutationKeys.ts";

export type HostProviderMethod = ProviderPortMethod | "goat2.deleteProviderInstance";
export type HostProviderCommandBody =
  | ProviderCommandBody
  | Omit<Extract<ClientFrame, { type: "delete_provider_instance" }>, "reqId" | "clientRequestId">
  | Omit<Extract<ClientFrame, { type: "provider_consume_reset_credit" }>, "reqId" | "clientRequestId">;

/** The host starts Codex, reads its account and then asks the service: up to 30 s for each half. */
const RESET_CREDIT_TIMEOUT_MS = 75_000;

type Obj = Record<string, unknown>;
const str = (o: Obj, k: string): string | undefined => (typeof o[k] === "string" ? (o[k] as string) : undefined);

/** v1 payload -> provider command, or null for a method without one. */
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
    // v1 AcpRegistryListSessionsInput: GOAT 2 hands out its continuation tokens as nextCursor, so a page is asked with cursor.
    case "server.listAcpRegistrySessions": {
      const cursor = str(p, "cursor");
      return { type: "list_acp_registry_sessions", instanceId, projectId: str(p, "projectId") ?? "", ...(cursor !== undefined ? { cursor } : {}) };
    }
    case "goat2.setProviderInstance": {
      const acpAgentId = str(p, "acpAgentId");
      const displayName = str(p, "displayName");
      return {
        type: "set_provider_instance", instanceId, driver: str(p, "driver") ?? "", enabled: p.enabled !== false,
        ...(acpAgentId ? { acpAgentId } : {}), ...(displayName ? { displayName } : {}), ...(p.createOnly === true ? { createOnly: true } : {}),
        // Driver settings and variables (values write-only; the host lists names only). Sent once, never stored here.
        ...(p.config && typeof p.config === "object" ? { config: p.config as Record<string, string | null> } : {}),
        ...(Array.isArray(p.environment) ? { environment: p.environment as Array<{ name: string; value: string | null; sensitive?: boolean }> } : {}),
      };
    }
    case "goat2.deleteProviderInstance":
      return { type: "delete_provider_instance", instanceId };
    // A hub's account names no instance, and this host has no way to it. Without the account it was confirmed on,
    // nothing says whose reset it is.
    case "provider.consumeResetCredit": {
      const accountKey = str(p, "accountKey");
      const creditId = str(p, "creditId");
      return instanceId && accountKey ? { type: "provider_consume_reset_credit", instanceId, accountKey, ...(creditId ? { creditId } : {}) } : null;
    }
    case "providerInstall.start": return { type: "provider_install_start", instanceId };
    case "providerInstall.cancel": return { type: "provider_install_cancel", instanceId, operationId: str(p, "operationId") ?? "" };
    case "providerAuth.start": {
      const methodId = str(p, "methodId");
      return { type: "provider_auth_start", instanceId, ...(methodId ? { methodId } : {}) };
    }
    case "providerAuth.cancel": return { type: "provider_auth_cancel", instanceId, flowId: str(p, "flowId") ?? "" };
    // The address the browser came back to holds the sign-in code: sent once, never stored, like a respond.
    case "providerAuth.complete":
      return { type: "provider_auth_complete", instanceId, flowId: str(p, "flowId") ?? "", callbackUrl: str(p, "callbackUrl") ?? "" };
    // If v1 omits the instance, the driver ID identifies its default instance.
    case "server.updateProvider": return { type: "update_provider", instanceId: str(p, "instanceId") ?? str(p, "provider") ?? "" };
    case "providerInstall.remove": return { type: "provider_install_remove", instanceId };
    case "server.uninstallAcpRegistryManagedBinary":
      return { type: "uninstall_acp_registry_managed_binary", agentId: str(p, "agentId") ?? "" };
    case "providerAuth.logout": return { type: "provider_auth_logout", instanceId };
    // A response can carry credentials: it is sent once and never stored (HostClient.command sends directly, no outbox).
    case "providerAuth.respond":
      return { type: "provider_auth_respond", instanceId, flowId: str(p, "flowId") ?? "", interactionId: str(p, "interactionId") ?? "",
        response: p.response as Extract<ProviderCommandBody, { type: "provider_auth_respond" }>["response"] };
    default: return null;
  }
}

/** The v1 result a method resolves with, from the command_result value and the latest provider list. */
function toResult(method: ProviderPortMethod, value: ProviderCommandValue & Pick<CommandValue, "resetCreditOutcome">): unknown {
  switch (method) {
    case "provider.consumeResetCredit": return { outcome: value.resetCreditOutcome };
    case "server.searchAcpRegistry": return value.registrySearch;
    case "server.prepareAcpRegistryAgent": return value.registryPrepare;
    case "server.acceptAcpRegistryUrlAuth": return { accepted: value.accepted === true };
    case "server.listAcpRegistrySessions": return value.acpSessions;
    case "server.uninstallAcpRegistryManagedBinary": return value.registryUninstall;
    case "providerInstall.start": case "providerInstall.cancel": case "providerInstall.remove": return value.installState;
    case "providerAuth.start": case "providerAuth.cancel": case "providerAuth.logout": case "providerAuth.respond": case "providerAuth.complete":
      return value.authState;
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

/** A command the host answered with a refusal: nothing was done. Every other failure leaves the outcome open. */
export class ProviderRefusedError extends Error {
  readonly reason: string | undefined;
  constructor(message: string, reason?: string) { super(message); this.reason = reason; }
}

const closedMessage = () => webT("providers.port.closed");

type CommandAnswer = Awaited<ReturnType<HostClient["providerCommand"]>>;
/** Provider setup on another machine whose request key is kept while its outcome is unknown (one per action). */
function setupActionKey(body: HostProviderCommandBody): string | null {
  switch (body.type) {
    case "provider_install_start": case "provider_auth_logout": case "update_provider": case "provider_install_remove":
      return `${body.type}:${body.instanceId}`;
    case "uninstall_acp_registry_managed_binary": return `${body.type}:${body.agentId}`;
    case "provider_install_cancel": return `${body.type}:${body.instanceId}:${body.operationId}`;
    default: return null;
  }
}

/** Reserve a key per client, machine and action before sending. Retain unanswered keys across port changes
 * so the target can deduplicate retries of installs and sign-outs. */
export const MAX_PENDING_SETUP_KEYS = 128;
const pendingSetupKeys = new WeakMap<HostClient, Map<string, string>>();
function setupKeysOf(client: HostClient): Map<string, string> {
  let keys = pendingSetupKeys.get(client);
  if (!keys) { keys = new Map(); pendingSetupKeys.set(client, keys); }
  return keys;
}
function rememberSetupKey(keys: Map<string, string>, slot: string, clientRequestId: string): void {
  keys.delete(slot);
  keys.set(slot, clientRequestId);
  while (keys.size > MAX_PENDING_SETUP_KEYS) {
    const oldest = keys.keys().next().value;
    if (oldest === undefined) break;
    keys.delete(oldest);
  }
}

/** Share one subscription. A refresh must receive a full list before command_result on the same queue.
 * Use the newest intervening frame. Reject a missing frame immediately to avoid accepting unrelated later data.
 * Remote settings use remote_settings. Setup requires remoteProviderFlows and uses the target's credential store. */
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
  const send = (body: HostProviderCommandBody, chosenId?: string) => new Promise<CommandAnswer>((resolve, reject) => {
    const abort = (error: Error) => { inFlight.delete(abort); reject(error); };
    inFlight.add(abort);
    const scopedBody = targetMachine
      ? ({ ...body, machine: targetMachine } as HostProviderCommandBody)
      : body;
    // On another machine an unknown outcome is asked once more with the same key (the target's request dedupe answers
    // what it already did). A setup action keeps its key (pendingSetupKeys) until the target itself answers.
    const setupKeys = setupKeysOf(client);
    const action = targetMachine ? setupActionKey(body) : null;
    const slot = action && targetMachine ? `${targetMachine.nodeId}:${action}` : null;
    const held = slot ? setupKeys.get(slot) : undefined;
    const clientRequestId = chosenId ?? held ?? newId();
    if (slot) rememberSetupKey(setupKeys, slot, clientRequestId);
    const settle = (answered: boolean) => {
      if (slot && answered && setupKeys.get(slot) === clientRequestId) setupKeys.delete(slot);
    };
    const attempt = () => scopedBody.type === "provider_consume_reset_credit"
      ? client.command(scopedBody, clientRequestId, { timeoutMs: RESET_CREDIT_TIMEOUT_MS })
      : client.providerCommand(scopedBody, clientRequestId);
    const settled = targetMachine && !chosenId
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
        if (slot && !held && setupKeys.get(slot) === clientRequestId) setupKeys.delete(slot);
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
      // GOAT 2 updates with the vendor's installer, which takes the latest release: a pinned version is refused
      // instead of quietly installing another one (v1 ServerProviderUpdateInput.targetVersion).
      if (method === "server.updateProvider" && str((payload ?? {}) as Obj, "targetVersion")) {
        throw new Error(webT("providers.port.updateLatestOnly"));
      }
      // The frame names no machine: sent for another one, it would use a reset of this host's own account.
      const body = method === "provider.consumeResetCredit" && targetMachine ? null : toCommand(method, payload);
      if (!body) throw new Error(webT("providers.port.notServed", { method }));
      const before = frames;
      const chosenId = method === "goat2.setProviderInstance" ? str((payload ?? {}) as Obj, "clientRequestId") : undefined;
      const r = await send(body, chosenId);
      if (!r.ok) {
        const message = r.error?.message ?? webT("providers.port.refused");
        throw (outcomeUnknown(r) || (targetMachine && !targetAnswered(r))) ? new Error(message) : new ProviderRefusedError(message, r.error?.reason);
      }
      if (method === "server.refreshProviders") {
        if (frames === before || !latest) throw new Error(webT("providers.port.noRefreshList"));
        return { providers: latest };
      }
      // v1 ServerProviderUpdatedPayload: the list as it is now; the update's progress follows on the providers feed.
      if (method === "server.updateProvider") return { providers: latest ?? [] };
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
