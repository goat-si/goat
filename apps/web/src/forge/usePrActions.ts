import { useEffect, useRef, useState } from "react";
import type { MachineRef, PullRequestActionWireInput, PullRequestPermissionsResult, PullRequestRef, PullRequestUpdateWireInput } from "@goat2/contracts-rs";
import { useWebT, webT } from "../i18n/index.ts";
import "../i18n/groups/prDetail.ts";
import { newId } from "../host/client.ts";
import type { ForgePort } from "./forgePort.ts";
import { localizeForgeError } from "./localizeForgeError.ts";
import type { PrActionScope } from "./forgePrActionsPort.ts";
import { raise } from "../lib/raise.ts";
import { useRenderPhase } from "../lib/renderPhase.ts";
import { runThenCleanup } from "../lib/runThenCleanup.ts";

/** Keyed on useForgePort's version, which moves on every capability change of the port (one identity throughout). */
function supportsPrCapabilities(port: ForgePort, _version: number): boolean {
  return port.supportsPrMethod?.("pull_request_capabilities") === true && !!port.getPrCapabilities;
}

export function usePrActions({ port, enabled, visible, version, refreshTick, cwd, threadId, reference, machineNodeId, machine, externalPending }: { port: ForgePort; enabled: boolean; visible: boolean; version: number; refreshTick: number; cwd: string | null; threadId: string | null; reference: PullRequestRef; machineNodeId: string | null; machine?: MachineRef | undefined; externalPending: boolean }) {
  const t = useWebT();
  const [permissionSnapshot, setPermissionSnapshot] = useState<{ scope: string; version: number; value: PullRequestPermissionsResult } | null>(null);
  const [permissionError, setPermissionError] = useState<string | null>(null);
  const [ownerUnavailable, setOwnerUnavailable] = useState<"action" | "update" | "permissions" | null>(null);
  const [pending, setPending] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [uncertain, setUncertain] = useState<string | null>(null);
  const [refresh, setRefresh] = useState(0);
  const scopeKey = JSON.stringify([machineNodeId, cwd, threadId, reference.host, reference.repository, reference.number]);
  const scopeRef = useRef(scopeKey);
  const scopeEpoch = useRef(0);
  // Scope refs are written during render on purpose (an in-flight action compares its epoch after a scope switch).
  useRenderPhase(() => { if (scopeRef.current !== scopeKey) { scopeRef.current = scopeKey; scopeEpoch.current++; } });
  const busy = useRef<string | null>(null);
  const [seenScope, setSeenScope] = useState(scopeKey);
  const scopeSwitched = seenScope !== scopeKey;
  useRenderPhase(() => { if (scopeSwitched) busy.current = null; });
  if (scopeSwitched) { setSeenScope(scopeKey); setPending(false); setMessage(null); setUncertain(null); setOwnerUnavailable(null); }
  const permissions = permissionSnapshot?.scope === scopeKey && permissionSnapshot.version === version ? permissionSnapshot.value : null;
  const scope: PrActionScope | null = cwd ? { cwd, pullRequest: reference, ...(threadId ? { threadId } : {}), ...(machine ? { machine } : {}) } : null;
  const supportsCapabilities = supportsPrCapabilities(port, version);
  const canLoad = enabled && visible && !!cwd && supportsCapabilities;
  const permissionsUnavailable = ownerUnavailable === "permissions";
  // ratchet-allow react-effect-hooks -- v1 fetches permissions for the active PR and ignores old scope results.
  useEffect(() => {
    let cancelled = false;
    if (permissionsUnavailable) return;
    setPermissionSnapshot(null); setPermissionError(null);
    if (!canLoad || !scope || !port.getPrCapabilities) return;
    void port.getPrCapabilities(scope).then((value) => { if (!cancelled) setPermissionSnapshot({ scope: scopeKey, version, value }); }).catch((error: unknown) => { if (!cancelled) { setPermissionError(error instanceof Error ? localizeForgeError(error.message) : webT("prDetail.permissionsLoadFailed")); if (typeof error === "object" && error !== null && "reason" in error && error.reason === "owner_unavailable") setOwnerUnavailable("permissions"); } });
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
    if (busy.current === scopeKey || externalPending || !scope || !permissions || ownerUnavailable === kind) return false;
    const epoch = scopeEpoch.current;
    const isCurrent = () => scopeRef.current === scopeKey && scopeEpoch.current === epoch;
    busy.current = scopeKey; setPending(true); setMessage(null);
    return runThenCleanup(async () => { try {
      const id = newId();
      if (kind === "action") { if (!port.runPrAction) raise(new Error(t("pullRequestPanel.actionsUnavailable"))); await port.runPrAction({ ...scope, input: input as PullRequestActionWireInput }, id); }
      else { if (!port.updatePr) raise(new Error(t("pullRequestPanel.editingUnavailable"))); await port.updatePr({ ...scope, input: input as PullRequestUpdateWireInput }, id); }
      return isCurrent();
    } catch (error: unknown) {
      if (!isCurrent()) return false;
      const failure = error instanceof Error ? error : new Error(t("pullRequestPanel.actionFailed"));
      const details = typeof error === "object" && error !== null ? error as { code?: string; reason?: string; details?: unknown } : {};
      const count = details.details && typeof details.details === "object" && "acceptedRuns" in details.details ? details.details.acceptedRuns : undefined;
      if (details.code === "unknown_outcome" || details.reason === "unknown_outcome") {
        const isRerun = kind === "action" && "action" in input && input.action === "rerun-all-checks";
        setUncertain(isRerun && typeof count === "number" && Number.isSafeInteger(count) && count >= 0 && count <= 50 ? t("pullRequestPanel.actionUncertainAcceptedRuns", { count }) : t("pullRequestPanel.actionUncertain"));
      }
      else if (details.reason === "owner_unavailable") { setOwnerUnavailable(kind); setMessage(localizeForgeError(failure.message)); }
      else setMessage(details.reason ? `${localizeForgeError(failure.message)} (${details.reason})` : localizeForgeError(failure.message));
      return false;
    } }, () => { if (isCurrent()) { if (busy.current === scopeKey) busy.current = null; setPending(false); } });
  };
  return { permissions, permissionError, ownerUnavailable, pending: pending || externalPending, message, uncertain, perform, canLoad, retryPermissions: () => setRefresh((value) => value + 1) };
}
