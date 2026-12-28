// Does the chosen account reach the draft's repository, and what of the folder is not on the remote yet. An answer counts only for the
// account, the folder and the branch it was asked for.
import type { CloudAgentRepoTarget, CloudAgentRepoVisibility, CloudAgentAlternative, GitStatusResult, MachineRef, RepositoryIdentity } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { clientStore } from "./clientStore.ts";
import { checkCloudRepos, cloudFailure } from "./cloudAgentClient.ts";
import type { CloudDraft } from "./cloudDraftStore.ts";
import { gateView, type GateView } from "./cloudGate.ts";
import { hasLocalWork } from "./cloudHandoff.ts";
import { loadCloudAccounts } from "./cloudOverviews.ts";
import { cloudTargetKey, type CloudTarget } from "./cloudTargets.ts";

/** The folder a start or a handoff is about. */
export interface CloudCheckout {
  readonly cwd: string;
  readonly machine: MachineRef | null;
  readonly threadId: string | null;
  readonly remoteUrl: string | null;
  /** The remote behind remoteUrl. A handoff has to land there. */
  readonly remoteName: string;
  /** A branch chosen for the draft. null: the one the folder is on. */
  readonly branch: string | null;
  /** The work starts from the folder as it is, so its local changes matter. */
  readonly fromFolder: boolean;
}

/** A fork's own remote when there is one, because that is where its branches are pushed. */
export function repositoryAddress(identity: RepositoryIdentity | null | undefined): { readonly remoteUrl: string | null; readonly remoteName: string } {
  const origin = identity?.origin?.remoteUrl;
  return origin ? { remoteUrl: origin, remoteName: "origin" } : { remoteUrl: identity?.locator.remoteUrl ?? null, remoteName: identity?.locator.remoteName ?? "origin" };
}

export interface CloudCheck {
  readonly key: string;
  readonly phase: "checking" | "done" | "failed";
  readonly gate: GateView | null;
  readonly visibility: CloudAgentRepoVisibility | null;
  readonly alternatives: ReadonlyArray<CloudAgentAlternative>;
  /** The repository and branch a start would name. */
  readonly repo: CloudAgentRepoTarget | null;
  readonly status: GitStatusResult | null;
  readonly message: string | null;
}

type CheckClient = Pick<HostClient, "command" | "gitStatus">;
const store = clientStore<CloudCheck | null>(null);
const turns = new WeakMap<object, number>();
export const useCloudCheck = (client: object | null) => store.use(client);

export const checkKey = (target: CloudTarget, checkout: CloudCheckout): string =>
  JSON.stringify([cloudTargetKey(target), checkout.machine?.nodeId ?? null, checkout.cwd, checkout.remoteUrl, checkout.branch, checkout.fromFolder]);

const repoOf = (checkout: CloudCheckout, branch: string | null): CloudAgentRepoTarget => ({
  ...(checkout.remoteUrl ? { remoteUrl: checkout.remoteUrl } : {}),
  ...(branch ? { branch } : {}),
});

/** One account against one repository and branch, without touching what the panel shows. */
export async function askGate(client: CheckClient, target: CloudTarget, repo: CloudAgentRepoTarget, refresh: boolean) {
  const answer = await checkCloudRepos(client, {
    providerId: target.providerId, providerInstanceId: target.providerInstanceId, repos: [repo], ...(refresh ? { refresh } : {}),
  }, target.machine);
  return answer.ok ? { ok: true as const, value: { gate: gateView(answer.value), visibility: answer.value.repoVisibility, alternatives: answer.value.suggestedAlternatives } } : answer;
}

export async function readGitStatus(client: CheckClient, checkout: Pick<CloudCheckout, "cwd" | "machine" | "threadId">) {
  const result = await client.gitStatus({
    cwd: checkout.cwd, includePr: false,
    ...(checkout.threadId ? { threadId: checkout.threadId } : {}), ...(checkout.machine ? { machine: checkout.machine } : {}),
  });
  const status = result.value?.gitStatus;
  return result.ok && status ? { ok: true as const, value: status } : cloudFailure(result.error);
}

export async function runCloudCheck(client: CheckClient, target: CloudTarget, checkout: CloudCheckout, refresh = false): Promise<CloudCheck> {
  const key = checkKey(target, checkout);
  const turn = (turns.get(client) ?? 0) + 1;
  turns.set(client, turn);
  const known = store.read(client);
  const start: CloudCheck = known?.key === key ? { ...known, phase: "checking", message: null }
    : { key, phase: "checking", gate: null, visibility: null, alternatives: [], repo: null, status: null, message: null };
  const settle = (next: CloudCheck) => {
    if (turns.get(client) === turn) store.write(client, next);
    return next;
  };
  settle(start);
  const local = checkout.remoteUrl && (checkout.fromFolder || checkout.branch === null) ? await readGitStatus(client, checkout) : null;
  if (local && !local.ok) return settle({ ...start, phase: "failed", gate: null, message: local.message });
  const status = local?.value ?? null;
  const prefix = checkout.remoteName + "/";
  const chosen = checkout.branch?.startsWith(prefix) ? checkout.branch.slice(prefix.length) : checkout.branch;
  const repo = repoOf(checkout, chosen ?? status?.refName ?? null);
  const answer = await askGate(client, target, repo, refresh);
  if (!answer.ok) return settle({ ...start, phase: "failed", gate: null, message: answer.message });
  return settle({ ...start, phase: "done", ...answer.value, repo, status });
}

/** The check a person waits for in the panel. A provider names the account's models while it is asked, so what the account can do is
 *  read again after it. */
export async function checkCloudTarget(client: CheckClient, target: CloudTarget, checkout: CloudCheckout, refresh = false): Promise<void> {
  const check = await runCloudCheck(client, target, checkout, refresh);
  if (check.phase === "done") await loadCloudAccounts(client, target.machine);
}

export type StartDecision =
  | { readonly kind: "start"; readonly repos: ReadonlyArray<CloudAgentRepoTarget> }
  /** There is local work, or the branch is not on the remote. skippable: the remote has enough to start without it. */
  | { readonly kind: "handoff"; readonly repo: CloudAgentRepoTarget; readonly skippable: boolean }
  /** The panel has to answer a question first, or says why nothing can start. */
  | { readonly kind: "panel" };

/** What Send does. checkout null: the draft has no project. */
export function startDecision(checkout: CloudCheckout | null, check: CloudCheck | null, draft: Pick<CloudDraft, "target" | "withoutRepository" | "startAnyway">): StartDecision {
  if (!draft.target) return { kind: "panel" };
  if (checkout === null || draft.withoutRepository) return { kind: "start", repos: [] };
  if (!check || check.phase !== "done" || !check.gate || !check.repo || check.key !== checkKey(draft.target, checkout)) return { kind: "panel" };
  const { verdict } = check.gate;
  const reachable = verdict === "start" || (verdict === "confirm" && draft.startAnyway === check.key);
  const local = checkout.fromFolder && check.status !== null && hasLocalWork(check.status, checkout.remoteName);
  // Only the folder's own branch can be pushed from here.
  if (verdict === "handoff") return checkout.fromFolder ? { kind: "handoff", repo: check.repo, skippable: false } : { kind: "panel" };
  if (!reachable) return { kind: "panel" };
  return local ? { kind: "handoff", repo: check.repo, skippable: true } : { kind: "start", repos: [check.repo] };
}
