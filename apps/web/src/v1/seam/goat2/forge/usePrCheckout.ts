import { useEffect, useRef, useSyncExternalStore } from "react";
import type { GitPreparePullRequestThreadResult, MachineRef, PullRequestSummary, RuntimeModeKnown } from "@goat2/contracts-rs";
import { newId, type HostClient } from "../../../../host/client.ts";
import { findThreadCard, threadKey } from "../../../../host/threadIdentity.ts";
import { checkoutStore, type CheckoutSnapshot } from "./prCheckoutStore.ts";
import { toastManager } from "../../../components/ui/toast";
import { notifyWorkspaceMutation, type ForgePort } from "./forgePort.ts";

const EMPTY: CheckoutSnapshot = { pending: false, uncertain: false, unavailable: false, message: null, prepared: null, mode: null, startedThreadId: null };
const knownMode = (mode: string): mode is RuntimeModeKnown => ["approval-required", "auto-accept-edits", "auto", "full-access"].includes(mode);
export function usePrCheckout(client: HostClient | null, port: ForgePort, key: string, cwd: string | null, threadId: string | null, machine: MachineRef | undefined, summary: PullRequestSummary | null, onOpenThread?: (threadId: string) => void) {
  const store = client ? checkoutStore(client) : null;
  const snapshot = useSyncExternalStore((listener) => store?.subscribe(key, listener) ?? (() => {}), () => store?.get(key) ?? EMPTY, () => EMPTY);
  const mounted = useRef(false);
  const currentKey = useRef(key), epoch = useRef(0);
  if (currentKey.current !== key) { currentKey.current = key; epoch.current++; }
  // ratchet-allow react-effect-hooks -- v1 opens the prepared thread only while its originating panel is still mounted.
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, [key]);
  const card = client && threadId ? findThreadCard(client.getSnapshot().state.cards, threadId) : undefined;
  const canStart = !!card?.engine.modelSelection?.instanceId && !!card.engine.modelSelection.model && knownMode(card.engine.runtimeMode);
  const update = (change: (current: CheckoutSnapshot) => CheckoutSnapshot) => store?.update(key, change);
  const invalidateWorkspace = () => { notifyWorkspaceMutation(cwd, machine?.nodeId); if (threadId) port.invalidateThreadPullRequest?.({ threadId, ...(machine ? { machine } : {}) }); };
  const failure = (error: { code?: string; reason?: string; message?: string; retryable?: boolean } | undefined, fallback: string, phase: "checkout" | "thread") => {
    const unknown = error?.code === "unknown_outcome" || error?.reason === "unknown_outcome";
    if (unknown && phase === "checkout") invalidateWorkspace();
    const unavailable = !!machine && ["remote_outdated", "remote_unsupported", "unsupported", "not_available"].some((value) => error?.reason === value || error?.code === value);
    const message = unknown ? phase === "checkout" ? "Checkout may have changed the repository. Check the repository before trying again." : "The thread may have started. Check the sidebar before trying again." : unavailable ? `Pull request checkout unavailable on ${machine?.name || machine?.nodeId}.` : `${error?.reason === "checkout_unsupported" ? "Checkout is unsupported for this provider. " : ""}${error?.message || fallback}${error?.retryable ? " Try again." : ""}`;
    update((state) => ({ ...state, pending: false, uncertain: unknown, unavailable, message }));
  };
  const startPrepared = async (prepared: GitPreparePullRequestThreadResult, canNavigate: () => boolean) => {
    if (!client || !cwd || !card || !canStart || !knownMode(card.engine.runtimeMode)) { failure(undefined, "The current thread's model is unavailable.", "thread"); return; }
    try {
      const result = await client.startThread({ type: "start_thread", kind: "user", title: `PR #${prepared.pullRequest.number}: ${prepared.pullRequest.title}`, modelSelection: card.engine.modelSelection, runtimeMode: card.engine.runtimeMode, cwd, ...(card.projectId ? { projectId: card.projectId } : {}), ...(machine ? { machine } : {}), ...(prepared.worktreePath ? { workspaceStrategy: { type: "existing_worktree", worktreePath: prepared.worktreePath, branch: prepared.branch } } : {}) });
      if (!result.ok) { failure(result.error, "Could not start the pull request thread.", "thread"); return; }
      if (!result.value?.threadId) { failure({ code: "unknown_outcome" }, "", "thread"); return; }
      const target = threadKey(result.value.threadId, machine);
      let linkWarning: string | null = null;
      if (summary && port.supportsPrMethod?.("link_thread_pull_request")) {
        try {
          const linked = await client.linkThreadPullRequest({ threadId: result.value.threadId, pullRequest: { host: summary.host, repository: summary.repository, number: summary.number }, url: prepared.pullRequest.url, ...(machine ? { machine } : {}) }, newId());
          if (!linked.ok) linkWarning = linked.error?.code === "unknown_outcome" || linked.error?.reason === "unknown_outcome" ? "The thread started, but the PR link may not have applied. Check the thread before retrying." : `The thread started, but the PR link could not be added: ${linked.error?.message ?? "unavailable"}`;
          else port.invalidateThreadPullRequest?.({ threadId: result.value.threadId, ...(machine ? { machine } : {}) });
        } catch { linkWarning = "The thread started, but the PR link may not have applied. Check the thread before retrying."; }
      } else linkWarning = "The thread started, but the PR link is unavailable on this host.";
      const warnings = [linkWarning, prepared.isOnPullRequestHead ? null : "Checked out, but not confirmed on the latest commit. This checkout may differ from the pull request."].filter((value): value is string => value !== null);
      update((state) => ({ ...state, pending: false, startedThreadId: target, message: warnings.length ? warnings.join(" ") : null }));
      if (linkWarning) toastManager.add({ type: "warning", title: "Thread started", description: linkWarning });
      if (!prepared.isOnPullRequestHead) toastManager.add({ type: "warning", title: "Checked out, but not confirmed on the latest commit", description: "This checkout could not be confirmed at the pull request's latest commit, so its code may differ. Local commits or uncommitted work keep a checkout where it is." });
      if (canNavigate()) onOpenThread?.(target);
    } catch { failure({ code: "unknown_outcome" }, "", "thread"); }
  };
  const prepare = async (mode: "local" | "worktree") => {
    if (!client || !store || !cwd || !threadId || !summary || !canStart || (mode === "worktree" && machine)) return;
    const current = store.get(key); if (current.pending || current.uncertain || current.unavailable || current.startedThreadId) return;
    if (!current.prepared && !port.supportsPrMethod?.("git_prepare_pull_request_thread")) { update((state) => ({ ...state, unavailable: true, message: "Pull request checkout is unavailable on this host." })); return; }
    const attemptEpoch = epoch.current;
    const canNavigate = () => mounted.current && currentKey.current === key && epoch.current === attemptEpoch;
    update((state) => ({ ...state, pending: true, message: null, mode }));
    if (current.prepared) { await startPrepared(current.prepared, canNavigate); return; }
    try {
      const result = await client.gitPreparePullRequestThread({ cwd, reference: { host: summary.host, repository: summary.repository, number: summary.number }, mode, threadId, ...(machine ? { machine } : {}) }, newId());
      if (!result.ok) { failure(result.error, "Could not prepare the pull request checkout.", "checkout"); return; }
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
