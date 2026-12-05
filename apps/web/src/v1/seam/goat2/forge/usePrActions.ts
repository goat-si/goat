import { useEffect, useRef, useState } from "react";
import type { PullRequestActionWireInput, PullRequestPermissionsResult, PullRequestRef, PullRequestUpdateWireInput } from "@goat2/contracts-rs";
import { newId } from "../../../../host/client.ts";
import type { ForgePort } from "./forgePort.ts";
import type { PrActionScope } from "./forgePrActionsPort.ts";

export function usePrActions({ port, enabled, visible, version, refreshTick, cwd, threadId, reference, machineNodeId }: { port: ForgePort; enabled: boolean; visible: boolean; version: number; refreshTick: number; cwd: string | null; threadId: string | null; reference: PullRequestRef; machineNodeId: string | null }) {
  const [permissionSnapshot, setPermissionSnapshot] = useState<{ scope: string; version: number; value: PullRequestPermissionsResult } | null>(null);
  const [permissionError, setPermissionError] = useState<string | null>(null);
  const [ownerUnavailable, setOwnerUnavailable] = useState<"action" | "update" | "permissions" | null>(null);
  const [pending, setPending] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [uncertain, setUncertain] = useState<string | null>(null);
  const [refresh, setRefresh] = useState(0);
  const scopeKey = JSON.stringify([machineNodeId, cwd, threadId, reference.host, reference.repository, reference.number]);
  const scopeRef = useRef(scopeKey); scopeRef.current = scopeKey;
  const [seenScope, setSeenScope] = useState(scopeKey);
  if (seenScope !== scopeKey) { setSeenScope(scopeKey); setPending(false); setMessage(null); setUncertain(null); setOwnerUnavailable(null); }
  const busy = useRef<string | null>(null);
  const permissions = permissionSnapshot?.scope === scopeKey && permissionSnapshot.version === version ? permissionSnapshot.value : null;
  const scope: PrActionScope | null = cwd ? { cwd, pullRequest: reference, ...(threadId ? { threadId } : {}) } : null;
  const canLoad = enabled && visible && !!cwd && port.supportsPrMethod?.("pull_request_capabilities") === true && !!port.getPrCapabilities;
  const permissionsUnavailable = ownerUnavailable === "permissions";
  // ratchet-allow react-effect-hooks -- v1 fetches permissions for the active PR and ignores old scope results.
  useEffect(() => {
    let cancelled = false;
    if (permissionsUnavailable) return;
    setPermissionSnapshot(null); setPermissionError(null);
    if (!canLoad || !scope || !port.getPrCapabilities) return;
    void port.getPrCapabilities(scope).then((value) => { if (!cancelled) setPermissionSnapshot({ scope: scopeKey, version, value }); }).catch((error: unknown) => { if (!cancelled) { setPermissionError(error instanceof Error ? error.message : "Could not load permissions."); if (typeof error === "object" && error !== null && "reason" in error && error.reason === "owner_unavailable") setOwnerUnavailable("permissions"); } });
    return () => { cancelled = true; };
  }, [port, canLoad, cwd, threadId, machineNodeId, reference.host, reference.repository, reference.number, version, refresh, refreshTick, permissionsUnavailable]);
  // ratchet-allow react-effect-hooks -- a refocus re-reads forge account and PR permissions after external account changes.
  useEffect(() => {
    if (!canLoad || permissionsUnavailable) return;
    const onFocus = () => setRefresh((value) => value + 1);
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [canLoad, permissionsUnavailable]);
  const perform = async (kind: "action" | "update", input: PullRequestActionWireInput | PullRequestUpdateWireInput): Promise<boolean> => {
    if (busy.current === scopeKey || !scope || !permissions || ownerUnavailable === kind) return false;
    busy.current = scopeKey; setPending(true); setMessage(null);
    try {
      const id = newId();
      if (kind === "action") { if (!port.runPrAction) throw new Error("Pull request actions unavailable on this host."); await port.runPrAction({ ...scope, input: input as PullRequestActionWireInput }, id); }
      else { if (!port.updatePr) throw new Error("Pull request editing unavailable on this host."); await port.updatePr({ ...scope, input: input as PullRequestUpdateWireInput }, id); }
      return scopeRef.current === scopeKey;
    } catch (error: unknown) {
      if (scopeRef.current !== scopeKey) return false;
      const failure = error instanceof Error ? error : new Error("Pull request action failed.");
      const details = typeof error === "object" && error !== null ? error as { code?: string; reason?: string } : {};
      if (details.code === "unknown_outcome" || details.reason === "unknown_outcome") setUncertain("This action may have applied. Check the PR before trying again.");
      else if (details.reason === "owner_unavailable") { setOwnerUnavailable(kind); setMessage(failure.message); }
      else setMessage(details.reason ? `${failure.message} (${details.reason})` : failure.message);
      return false;
    } finally { if (busy.current === scopeKey) busy.current = null; if (scopeRef.current === scopeKey) setPending(false); }
  };
  return { permissions, permissionError, ownerUnavailable, pending, message, uncertain, perform, canLoad, retryPermissions: () => setRefresh((value) => value + 1) };
}
