import { useLatestRef } from "../lib/useLatest";
import { useWebT } from "../i18n/index";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { GitPreparePullRequestThreadResult, MachineRef, PullRequestSummary, RuntimeModeKnown } from "@goat2/contracts-rs";
import { newId } from "@goat2/client";
import type { HostClient } from "../host/client.ts";
import { useOptionalCardsSelector } from "../host/HostProvider.tsx";
import { findThreadCard, threadKey } from "../host/threadIdentity.ts";
import { checkoutStore, type CheckoutSnapshot } from "./prCheckoutStore.ts";
import { toastManager } from "../components/ui/toast";
import { notifyWorkspaceMutation, type ForgePort } from "./forgePort.ts";

const EMPTY: CheckoutSnapshot = { pending: false, uncertain: false, unavailable: false, worktreeUnavailable: false, message: null, prepared: null, mode: null, startedThreadId: null };
const knownMode = (mode: string): mode is RuntimeModeKnown => ["approval-required", "auto-accept-edits", "auto", "full-access"].includes(mode);
/** `worktreeOnMachine`: a remote owner advertised PR worktree checkout (MachineNewThreadOptions.prWorktreeCheckout). */
export function usePrCheckout(client: HostClient | null, port: ForgePort, key: string, cwd: string | null, threadId: string | null, machine: MachineRef | undefined, summary: PullRequestSummary | null, onOpenThread?: (threadId: string) => void, worktreeOnMachine = false) {
  const t = useWebT();
  const store = client ? checkoutStore(client) : null;
  const snapshot = useSyncExternalStore((listener) => store?.subscribe(key, listener) ?? (() => {}), () => store?.get(key) ?? EMPTY, () => EMPTY);
  const mounted = useRef(false);
  const [scope, setScope] = useState(() => ({ key }));
  if (scope.key !== key) setScope({ key });
  const committedScope = useLatestRef(scope);
  // ratchet-allow react-effect-hooks -- v1 opens the prepared thread only while its originating panel is still mounted.
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, [key]);
  // Through the host store: a plain `client.getSnapshot()` read here would be cached for the client's lifetime once
  // compiled, so a card (or model) that arrives later would leave checkout unavailable.
  const card = useOptionalCardsSelector(client, (snapshot) => (threadId ? findThreadCard(snapshot.state.cards, threadId) : undefined), undefined);
  const canStart = !!card?.engine.modelSelection?.instanceId && !!card.engine.modelSelection.model && knownMode(card.engine.runtimeMode);
  const update = (change: (current: CheckoutSnapshot) => CheckoutSnapshot) => store?.update(key, change);
  const invalidateWorkspace = () => { notifyWorkspaceMutation(cwd, machine?.nodeId); if (threadId) port.invalidateThreadPullRequest?.({ threadId, ...(machine ? { machine } : {}) }); };
  const failure = (error: { code?: string; reason?: string; message?: string; retryable?: boolean } | undefined, fallback: string, phase: "checkout" | "thread", mode?: "local" | "worktree") => {
    const unknown = error?.code === "unknown_outcome" || error?.reason === "unknown_outcome";
    if (unknown && phase === "checkout") invalidateWorkspace();
    const unavailable = !!machine && ["remote_outdated", "remote_unsupported", "unsupported", "not_available"].some((value) => error?.reason === value || error?.code === value);
    // Only the host's explicit capability refusal (the owner cannot prepare worktrees) turns the option off; a
    // transient unavailability takes the general path below.
    if (!!machine && phase === "checkout" && mode === "worktree" && (error?.reason === "remote_outdated" || error?.code === "remote_outdated")) {
      update((state) => ({ ...state, pending: false, worktreeUnavailable: true, mode: null, message: t("pullRequestPanel.checkoutUnavailableOnMachine", { machine: machine?.name || machine?.nodeId || "" }) }));
      return;
    }
    const message = unknown ? phase === "checkout" ? t("pullRequestPanel.checkoutUncertainRepo") : t("pullRequestPanel.checkoutUncertainThread") : unavailable ? t("pullRequestPanel.checkoutUnavailableOnMachine", { machine: machine?.name || machine?.nodeId || "" }) : `${error?.reason === "checkout_unsupported" ? `${t("pullRequestPanel.checkoutProviderUnsupported")} ` : ""}${error?.message ? localizeHostError(error.message) : fallback}${error?.retryable ? ` ${t("pullRequestPanel.retryHint")}` : ""}`;
    update((state) => ({ ...state, pending: false, uncertain: unknown, unavailable, message }));
  };
  const startPrepared = async (prepared: GitPreparePullRequestThreadResult, canNavigate: () => boolean) => {
    if (!client || !cwd || !card || !canStart || !knownMode(card.engine.runtimeMode)) { failure(undefined, t("pullRequestPanel.modelUnavailable"), "thread"); return; }
    try {
      const result = await client.startThread({ type: "start_thread", kind: "user", title: `PR #${prepared.pullRequest.number}: ${prepared.pullRequest.title}`, modelSelection: card.engine.modelSelection, runtimeMode: card.engine.runtimeMode, cwd, ...(card.projectId ? { projectId: card.projectId } : {}), ...(machine ? { machine } : {}), ...(prepared.worktreePath ? { workspaceStrategy: { type: "existing_worktree", worktreePath: prepared.worktreePath, branch: prepared.branch } } : {}) });
      if (!result.ok) { failure(result.error, t("pullRequestPanel.checkoutStartFailed"), "thread"); return; }
      if (!result.value?.threadId) { failure({ code: "unknown_outcome" }, "", "thread"); return; }
      const target = threadKey(result.value.threadId, machine);
      let linkWarning: string | null = null;
      if (summary && port.supportsPrMethod?.("link_thread_pull_request")) {
        try {
          const linked = await client.linkThreadPullRequest({ threadId: result.value.threadId, pullRequest: { host: summary.host, repository: summary.repository, number: summary.number }, url: prepared.pullRequest.url, ...(machine ? { machine } : {}) }, newId());
          if (!linked.ok) linkWarning = linked.error?.code === "unknown_outcome" || linked.error?.reason === "unknown_outcome" ? t("pullRequestPanel.threadStartedLinkUncertain") : t("pullRequestPanel.threadStartedLinkFailed", { reason: linked.error ? localizeHostError(linked.error.message) : t("pullRequestPanel.unavailableShort") });
          else port.invalidateThreadPullRequest?.({ threadId: result.value.threadId, ...(machine ? { machine } : {}) });
        } catch { linkWarning = t("pullRequestPanel.threadStartedLinkUncertain"); }
      } else linkWarning = t("pullRequestPanel.threadStartedLinkUnavailable");
      const warnings = [linkWarning, prepared.isOnPullRequestHead ? null : t("pullRequestPanel.checkoutNotLatestCommit")].filter((value): value is string => value !== null);
      update((state) => ({ ...state, pending: false, startedThreadId: target, message: warnings.length ? warnings.join(" ") : null }));
      if (linkWarning) toastManager.add({ type: "warning", title: t("pullRequestPanel.threadStarted"), description: linkWarning });
      if (!prepared.isOnPullRequestHead) toastManager.add({ type: "warning", title: t("pullRequestPanel.checkoutUnconfirmed"), description: t("pullRequestPanel.checkoutUnconfirmedDetail") });
      if (canNavigate()) onOpenThread?.(target);
    } catch { failure({ code: "unknown_outcome" }, "", "thread"); }
  };
  const prepare = async (mode: "local" | "worktree") => {
    if (!client || !store || !cwd || !threadId || !summary || !canStart || (mode === "worktree" && machine && !worktreeOnMachine)) return;
    const current = store.get(key); if (current.pending || current.uncertain || current.unavailable || current.startedThreadId || (mode === "worktree" && current.worktreeUnavailable)) return;
    // A prepared checkout starts its thread only in the mode it was prepared in.
    if (current.prepared && current.mode !== mode) return;
    if (!current.prepared && !port.supportsPrMethod?.("git_prepare_pull_request_thread")) { update((state) => ({ ...state, unavailable: true, message: t("pullRequestPanel.checkoutUnavailable") })); return; }
    const canNavigate = () => mounted.current && committedScope.current === scope;
    update((state) => ({ ...state, pending: true, message: null, mode }));
    if (current.prepared) { await startPrepared(current.prepared, canNavigate); return; }
    try {
      const result = await client.gitPreparePullRequestThread({ cwd, reference: { host: summary.host, repository: summary.repository, number: summary.number }, mode, threadId, ...(machine ? { machine } : {}) }, newId());
      if (!result.ok) { failure(result.error, t("pullRequestPanel.checkoutPrepareFailed"), "checkout", mode); return; }
      const prepared = result.value?.gitPreparePullRequestThread;
      if (!prepared || prepared.pullRequest.number !== summary.number || !prepared.branch.trim() || (mode === "worktree" ? !prepared.worktreePath : prepared.worktreePath !== null)) { failure({ code: "unknown_outcome" }, "", "checkout"); return; }
      invalidateWorkspace();
      update((state) => ({ ...state, prepared }));
      await startPrepared(prepared, canNavigate);
    } catch { failure({ code: "unknown_outcome" }, "", "checkout"); }
  };
  const checkoutAgain = () => update((state) => state.startedThreadId && !state.pending && !state.uncertain
    ? { ...state, startedThreadId: null, prepared: null, mode: null, message: null }
    : state);
  return { ...snapshot, canStart, prepare, checkoutAgain, openStarted: () => { if (snapshot.startedThreadId) onOpenThread?.(snapshot.startedThreadId); } };
}
