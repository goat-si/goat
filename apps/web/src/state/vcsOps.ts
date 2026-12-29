// Leaf VCS client/ref state and Git branch command helpers shared by `state/vcs.ts` and UI seams
// (keeps `state/vcs.ts` <-> `palette/branchDelete.tsx` acyclic).
import type { EnvironmentId, VcsListRefsInput, VcsListRefsResult, VcsRef } from "@goat2/contracts";
import type {
  GitCheckoutBranchResult,
  GitCreateBranchResult,
  GitDeleteBranchResult,
  MachineRef,
} from "@goat2/contracts-rs";
import { Atom } from "effect/reactivity";
import type { HostClient } from "../host/client.ts";
import { findThreadCard } from "../host/threadIdentity.ts";
import { webT } from "../i18n/index.ts";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { notifyWorkspaceMutation } from "../forge/forgePort";
import { remoteMachineForEnvironment } from "../newThreadDraft";
import { timelineHostAtom } from "../timeline/hostItems";

/** Fallback message when no host client is connected for branch mutations. */
export const goat2RefsUnavailable = () => webT("thread.action.notConnected");

let refsClient: HostClient | null = null;
let stopWatchingConnection: (() => void) | null = null;
export const vcsClientAtom = Atom.make<HostClient | null>(null).pipe(Atom.keepAlive);
export const vcsClientListeners = new Set<() => void>();

/** The host client the refs & VCS status reads go through (installed by the mounted toolbar; null: not connected).
 * Each time it (re)connects the refs revision goes up, so a read made while disconnected, or a list the host has since
 * changed, is read again (review P1 on cae5ff1). */
export function setGoat2RefsClient(client: HostClient | null): void {
  if (client === refsClient) return;
  stopWatchingConnection?.();
  stopWatchingConnection = null;
  refsClient = client;
  appAtomRegistry.set(vcsClientAtom, client);
  for (const listener of [...vcsClientListeners]) listener();
  if (client === null) return;
  let open = client.getSnapshot().connection === "open";
  const subscribeConn = typeof client.subscribeConnection === "function" ? client.subscribeConnection : client.subscribe;
  stopWatchingConnection = subscribeConn(() => {
    const now = client.getSnapshot().connection === "open";
    if (now && !open) bumpGoat2Refs();
    open = now;
  });
}

let refsRevision = 0;
const refsListeners = new Set<() => void>();
export function bumpGoat2Refs(): void {
  refsRevision++;
  for (const listener of refsListeners) listener();
}
export function subscribeGoat2Refs(listener: () => void): () => void {
  refsListeners.add(listener);
  return () => {
    refsListeners.delete(listener);
  };
}
export function goat2RefsRevision(): number {
  return refsRevision;
}

/** Resolves the active HostClient used for VCS reads and branch mutations. */
export function resolveGoat2VcsClient(): HostClient | null {
  return refsClient ?? appAtomRegistry.get(timelineHostAtom);
}

/** One list_refs read: v1's input (plus target machine/thread when remote), v1's result, or the host's error. */
export async function listGoat2Refs(
  input: VcsListRefsInput & { readonly threadId?: string; readonly machine?: MachineRef },
  environmentId?: EnvironmentId | null,
): Promise<VcsListRefsResult> {
  const client = resolveGoat2VcsClient();
  if (client === null) throw new Error(goat2RefsUnavailable());
  const machine = environmentId ? remoteMachineForEnvironment(environmentId) : null;
  const answer = await client.listRefs({
    ...(input as unknown as Parameters<HostClient["listRefs"]>[0]),
    ...(machine ? { machine } : {}),
  });
  if (!answer.ok) throw new Error(answer.error.message);
  return answer.value as unknown as VcsListRefsResult;
}

export interface CreateGoat2BranchInput {
  readonly cwd: string;
  readonly branch: string;
  readonly startPoint?: string;
  readonly checkout?: boolean;
  readonly threadId?: string;
  readonly machine?: MachineRef;
  readonly cwdOnlyIntent?: "local_draft" | "project";
}

function branchMachineNodeId(client: HostClient, threadId?: string, machine?: MachineRef): string | undefined {
  if (machine?.nodeId) return machine.nodeId;
  if (!threadId || typeof client.getSnapshot !== "function") return undefined;
  return findThreadCard(client.getSnapshot().state.cards, threadId)?.machine?.nodeId;
}

/** Creates a local Git branch via `git_create_branch`, bumping ref & workspace mutation revisions. */
export async function createGoat2Branch(
  input: CreateGoat2BranchInput,
): Promise<GitCreateBranchResult> {
  const client = resolveGoat2VcsClient();
  if (client === null) throw new Error(goat2RefsUnavailable());
  const answer = await client.gitCreateBranch({
    cwd: input.cwd,
    branch: input.branch,
    ...(input.startPoint !== undefined ? { startPoint: input.startPoint } : {}),
    ...(input.checkout !== undefined ? { checkout: input.checkout } : {}),
    ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
    ...(input.machine !== undefined ? { machine: input.machine } : {}),
    ...(input.cwdOnlyIntent !== undefined ? { cwdOnlyIntent: input.cwdOnlyIntent } : {}),
  });
  if (!answer.ok) {
    throw new Error(answer.error?.message ?? webT("appError.branchCreateFailed", { branch: input.branch }));
  }
  const created = answer.value?.gitCreateBranch;
  if (!created) {
    throw new Error("Invalid git_create_branch response from host.");
  }
  bumpGoat2Refs();
  notifyWorkspaceMutation(input.cwd, branchMachineNodeId(client, input.threadId, input.machine));
  return created;
}

export interface CheckoutGoat2BranchInput {
  readonly cwd: string;
  readonly branch: string;
  readonly threadId?: string;
  readonly machine?: MachineRef;
  readonly cwdOnlyIntent?: "local_draft" | "project";
}

/** Checks out a local or remote-tracking Git branch via `git_checkout_branch`, refreshing refs & status. */
export async function checkoutGoat2Branch(
  input: CheckoutGoat2BranchInput,
): Promise<GitCheckoutBranchResult> {
  const client = resolveGoat2VcsClient();
  if (client === null) throw new Error(goat2RefsUnavailable());
  const answer = await client.gitCheckoutBranch({
    cwd: input.cwd,
    branch: input.branch,
    ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
    ...(input.machine !== undefined ? { machine: input.machine } : {}),
    ...(input.cwdOnlyIntent !== undefined ? { cwdOnlyIntent: input.cwdOnlyIntent } : {}),
  });
  if (!answer.ok) {
    throw new Error(answer.error?.message ?? webT("appError.branchSwitchFailed", { branch: input.branch }));
  }
  const checkedOut = answer.value?.gitCheckoutBranch;
  if (!checkedOut) {
    throw new Error("Invalid git_checkout_branch response from host.");
  }
  bumpGoat2Refs();
  notifyWorkspaceMutation(input.cwd, branchMachineNodeId(client, input.threadId, input.machine));
  return checkedOut;
}

export interface DeleteGoat2BranchInput {
  readonly cwd: string;
  readonly branch: string;
  readonly force?: boolean;
  readonly threadId?: string;
  readonly machine?: MachineRef;
  readonly cwdOnlyIntent?: "local_draft" | "project";
}

/** Deletes a local Git branch via `git_delete_branch` (safe `-d` by default, `-D` when `force: true`). */
export async function deleteGoat2Branch(
  input: DeleteGoat2BranchInput,
): Promise<GitDeleteBranchResult> {
  const client = resolveGoat2VcsClient();
  if (client === null) throw new Error(goat2RefsUnavailable());
  const answer = await client.gitDeleteBranch({
    cwd: input.cwd,
    branch: input.branch,
    ...(input.force !== undefined ? { force: input.force } : {}),
    ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
    ...(input.machine !== undefined ? { machine: input.machine } : {}),
    ...(input.cwdOnlyIntent !== undefined ? { cwdOnlyIntent: input.cwdOnlyIntent } : {}),
  });
  if (!answer.ok) {
    throw new Error(answer.error?.message ?? webT("appError.branchDeleteFailed", { branch: input.branch }));
  }
  const deleted = answer.value?.gitDeleteBranch;
  if (!deleted) {
    throw new Error("Invalid git_delete_branch response from host.");
  }
  bumpGoat2Refs();
  notifyWorkspaceMutation(input.cwd, branchMachineNodeId(client, input.threadId, input.machine));
  return deleted;
}

/**
 * Returns true only for local branches that may be deleted from the UI.
 * Never allows deleting the current branch, default branch (`isDefault`, `main`, `master`), or remote refs.
 */
export function isBranchEligibleForDelete(
  ref: Pick<VcsRef, "name" | "current" | "isDefault" | "isRemote">,
  currentBranch?: string | null,
): boolean {
  if (ref.current) return false;
  if (currentBranch && ref.name === currentBranch) return false;
  if (ref.isDefault) return false;
  if (ref.name === "main" || ref.name === "master") return false;
  if (ref.isRemote) return false;
  return true;
}

export interface UnmergedBranchErrorInfo {
  readonly isUnmerged: boolean;
  readonly unmergedCount: number | null;
}

/** Detects host `git_delete_branch` unmerged-branch refusals and parses commit count if present. */
export function parseUnmergedBranchError(error: unknown): UnmergedBranchErrorInfo {
  const message = error instanceof Error ? error.message : String(error ?? "");
  const isUnmerged = /not fully merged|unmerged commit/i.test(message);
  if (!isUnmerged) {
    return { isUnmerged: false, unmergedCount: null };
  }
  const countMatch = /(\d+)\s+unmerged\s+commit/i.exec(message);
  const parsed = countMatch?.[1] ? Number.parseInt(countMatch[1], 10) : Number.NaN;
  return {
    isUnmerged: true,
    unmergedCount: Number.isFinite(parsed) && parsed > 0 ? parsed : null,
  };
}

/** Formats the unmerged-branch confirmation label (`"3 unmerged commits"` or `"Unmerged commits"`). */
export function formatUnmergedDeletePrompt(unmergedCount: number | null): string {
  if (unmergedCount !== null && unmergedCount > 0) {
    return unmergedCount === 1
      ? webT("branchDelete.unmergedOne")
      : webT("branchDelete.unmergedOther", { count: unmergedCount });
  }
  return webT("branchDelete.unmergedUnknown");
}
