// Shared catalog action state, single-flight ID reservation, and ACP registry search for Catalog and ProvidersSidebar, and
// the copy buttons' feedback (Catalog, AccountSection).
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { AcpRegistrySearchAgent, AcpRegistrySearchResult, ServerProviderEntry } from "./wire.ts";
import { useProviderCall } from "./context.tsx";
import { customAcpInstanceId, enableBody, registryInstanceId, type CatalogItem } from "./view.ts";

export type ProviderCall = ReturnType<typeof useProviderCall>;

/**
 * Instance ids handed to registry/custom adds this session. HANDED_OUT holds every one and is never cleared: an add's
 * outcome can stay unknown (a timed-out command may still apply on the host), so no moment is safe to free an id, and
 * keeping it costs at most a skipped _2. No other agent ever gets one of them, so no add can overwrite another agent's
 * instance. AGENT_IDS (agent id -> its latest id) lets the same agent get its id again; replacing an entry there never
 * frees the old id, which stays in HANDED_OUT. Module scope on purpose: it outlives individual provider views.
 */
export const HANDED_OUT = new Set<string>();
const AGENT_IDS = new Map<string, string>();

/**
 * The catalog action that is running (its item key, or null) and the last action's failure as a sentence. Module scope,
 * so closing/reopening the catalog or switching between search-to-add and the catalog keeps every other action locked
 * (one catalog action at a time) and surfaces that add's failure when it arrives.
 */
export interface CatalogActionState {
  running: string | null;
  error: string | null;
}

let action: CatalogActionState = { running: null, error: null };
const actionListeners = new Set<() => void>();

function setAction(next: CatalogActionState) {
  action = next;
  for (const listener of actionListeners) listener();
}

const subscribeAction = (listener: () => void) => {
  actionListeners.add(listener);
  return () => {
    actionListeners.delete(listener);
  };
};

export const useCatalogAction = (): CatalogActionState =>
  useSyncExternalStore(subscribeAction, () => action);

export function isAddableCatalogItem(item: CatalogItem): boolean {
  return (
    item.action.kind === "enable" ||
    item.action.kind === "install" ||
    item.action.kind === "registry" ||
    item.action.kind === "localPreset"
  );
}

/** Puts text on the clipboard. False when there is none (a page opened over plain http on the network) or it refuses. */
export async function copyText(value: string): Promise<boolean> {
  try {
    if (!navigator.clipboard?.writeText) return false;
    await navigator.clipboard.writeText(value);
    return true;
  } catch {
    return false;
  }
}

/** How long a copy button reads "Copied". */
const COPIED_MS = 2_000;

/** What the latest copy did, by the key of what was copied. "Copied" goes back by itself; a failure stays until the next copy. */
export function useCopyFeedback() {
  const [last, setLast] = useState<{ readonly key: string; readonly ok: boolean } | null>(null);
  const attempt = useRef(0);
  // oxlint-disable-next-line goat/react-effect-budget -- the "Copied" timer lives in its effect, so unmounting clears it and a copy that settles later starts none
  useEffect(() => {
    if (!last?.ok) return;
    const timer = setTimeout(() => setLast(null), COPIED_MS);
    return () => clearTimeout(timer);
  }, [last]);
  const report = (key: string, ok: boolean) => {
    attempt.current += 1;
    setLast({ key, ok });
  };
  const copy = (key: string, value: string) => {
    attempt.current += 1;
    const mine = attempt.current;
    // A slow answer never replaces a newer copy's.
    void copyText(value).then((ok) => { if (attempt.current === mine) setLast({ key, ok }); });
  };
  return { copied: last?.ok === true ? last.key : null, failed: last?.ok === false ? last.key : null, copy, report };
}

async function performCatalogItemNow(
  call: ProviderCall,
  entries: ReadonlyArray<ServerProviderEntry>,
  item: CatalogItem,
): Promise<{ addedId?: string; copiedKey?: string; copyFailedKey?: string }> {
  const a = item.action;
  const stored = (id: string, driver: string) => {
    const e = entries.find((x) => x.instanceId === id);
    return e ? enableBody(e) : { instanceId: id, driver, enabled: true, createOnly: true };
  };
  if (a.kind === "enable") {
    await call("goat2.setProviderInstance", stored(a.instanceId, a.driver));
    return { addedId: a.instanceId };
  }
  if (a.kind === "install") {
    await call("goat2.setProviderInstance", stored(a.instanceId, a.driver));
    await call("providerInstall.start", { instanceId: a.instanceId });
    return { addedId: a.instanceId };
  }
  if (a.kind === "registry") {
    // Chosen and reserved before the (slow) install, so an add started meanwhile (another click, or the catalog
    // closed and reopened) never picks it: the host would treat that add as an update of this one.
    const instanceId = registryInstanceId(entries, a.agentId, a.name, AGENT_IDS, HANDED_OUT);
    HANDED_OUT.add(instanceId);
    AGENT_IDS.set(a.agentId, instanceId);
    await call("server.prepareAcpRegistryAgent", { agentId: a.agentId });
    await call("goat2.setProviderInstance", {
      instanceId,
      driver: "acpRegistry",
      createOnly: true,
      acpAgentId: a.agentId,
      enabled: true,
      displayName: a.name,
    });
    return { addedId: instanceId };
  }
  if (a.kind === "localPreset") {
    const instanceId = registryInstanceId(entries, a.presetId, a.name, AGENT_IDS, HANDED_OUT);
    HANDED_OUT.add(instanceId);
    AGENT_IDS.set(a.presetId, instanceId);
    await call("goat2.setProviderInstance", {
      instanceId,
      driver: "acpRegistry",
      createOnly: true,
      acpAgentId: a.presetId,
      enabled: true,
      displayName: a.name,
      config: {
        source: "local",
        ...(a.presetId === "minimax-code" ? { readMiniMaxCodeQuota: "true" } : {}),
      },
    });
    return { addedId: instanceId };
  }
  if (a.kind === "copy") {
    return (await copyText(a.text)) ? { copiedKey: item.key } : { copyFailedKey: item.key };
  }
  return {};
}

export function performCatalogItem(
  call: ProviderCall,
  entries: ReadonlyArray<ServerProviderEntry>,
  item: CatalogItem,
  onAdded: (instanceId: string) => void,
  onCopy?: (key: string, ok: boolean) => void,
): Promise<boolean> {
  if (action.running !== null) return Promise.resolve(false); // one at a time, across remounts too
  setAction({ running: item.key, error: null });
  return performCatalogItemNow(call, entries, item).then(
    (result) => {
      setAction({ running: null, error: null });
      if (result.addedId) onAdded(result.addedId);
      if (result.copiedKey) onCopy?.(result.copiedKey, true);
      if (result.copyFailedKey) onCopy?.(result.copyFailedKey, false);
      return result.copyFailedKey === undefined;
    },
    (e: unknown) => {
      setAction({ running: null, error: e instanceof Error ? e.message : String(e) });
      return false;
    },
  );
}

export function addCustomAcpAgent(
  call: ProviderCall,
  entries: ReadonlyArray<ServerProviderEntry>,
  input: { name: string; commandPath: string; commandArgs: string },
  onAdded: (instanceId: string) => void,
): Promise<boolean> {
  if (action.running !== null) return Promise.resolve(false);
  const name = input.name.trim();
  const commandPath = input.commandPath.trim();
  const commandArgs = input.commandArgs.trim();
  if (!name || !commandPath) return Promise.resolve(false);
  setAction({ running: "custom-acp", error: null });
  const instanceId = customAcpInstanceId(entries, name, HANDED_OUT);
  HANDED_OUT.add(instanceId);
  return call("goat2.setProviderInstance", {
    instanceId,
    driver: "acpRegistry",
    enabled: true,
    createOnly: true,
    displayName: name,
    config: {
      source: "local",
      commandPath,
      ...(commandArgs ? { commandArgs } : {}),
    },
  }).then(
    () => {
      setAction({ running: null, error: null });
      onAdded(instanceId);
      return true;
    },
    (e: unknown) => {
      setAction({ running: null, error: e instanceof Error ? e.message : String(e) });
      return false;
    },
  );
}

export function useAcpRegistrySearch(
  query: string,
  enabled: boolean,
): { registry: AcpRegistrySearchAgent[]; registryError: string | null } {
  const call = useProviderCall();
  const [registry, setRegistry] = useState<AcpRegistrySearchAgent[]>([]);
  const [registryError, setRegistryError] = useState<string | null>(null);

  useEffect(() => {
    if (!enabled) {
      setRegistry((prev) => (prev.length === 0 ? prev : []));
      setRegistryError((prev) => (prev === null ? prev : null));
      return;
    }
    let live = true;
    const trimmed = query.trim();
    const timer = setTimeout(() => {
      call<AcpRegistrySearchResult>("server.searchAcpRegistry", { query: trimmed, limit: 20 })
        .then((r) => {
          if (live) {
            setRegistry([...(r?.agents ?? [])]);
            setRegistryError(null);
          }
        })
        .catch((e: unknown) => {
          if (live) {
            setRegistry([]);
            setRegistryError(e instanceof Error ? e.message : String(e));
          }
        });
    }, trimmed ? 250 : 0);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [call, enabled, query]);

  return { registry, registryError };
}
