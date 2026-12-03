import type { ThreadCard } from "@goat2/contracts-rs";
import { effectiveThreadCwd } from "../host/threadCwd.ts";

export type PullRequestSearchScope =
  | { readonly kind: "local"; readonly cwd: string }
  | { readonly kind: "remote"; readonly machine: string; readonly cwd: string | null }
  | { readonly kind: "none" };

// Repository scope for # pull-request search: distinguishes local repo, remote machine thread, and
// no open repo. An existing thread uses only its own effective directory (never falling back to the
// new-thread draft root while a worktree is preparing or failed).
export function pullRequestSearchContext(card: ThreadCard | null | undefined, newThreadCwd: string | null) {
  const cwd = card ? effectiveThreadCwd(card) : newThreadCwd;
  const remoteMachine = card?.machine ? (card.machine.name.trim() || card.machine.nodeId) : null;
  const pullRequestScope: PullRequestSearchScope = remoteMachine
    ? { kind: "remote", machine: remoteMachine, cwd }
    : cwd
      ? { kind: "local", cwd }
      : { kind: "none" };
  return {
    pullRequestCwd: cwd,
    remoteThread: card?.machine !== undefined,
    pullRequestScope,
  };
}
