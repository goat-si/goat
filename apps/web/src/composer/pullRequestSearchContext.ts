import type { MachineRef, ThreadCard } from "@goat2/contracts-rs";
import { effectiveThreadCwd } from "../host/threadCwd.ts";

export type PullRequestSearchScope =
  | { readonly kind: "local"; readonly cwd: string }
  | {
      readonly kind: "remote";
      /** Display label of the machine. */
      readonly machine: string;
      readonly cwd: string | null;
      /** The machine identity the search is routed to; without it the search cannot run there. */
      readonly machineRef?: MachineRef;
    }
  | { readonly kind: "none" };

// Repository scope for # pull-request search: distinguishes local repo, remote machine thread/draft,
// and no open repo. An existing thread uses only its own effective directory (never falling back to
// the new-thread draft root while a worktree is preparing or failed).
export function pullRequestSearchContext(
  card: ThreadCard | null | undefined,
  newThreadCwd: string | null,
  newThreadMachine?: MachineRef | null | undefined,
) {
  const cwd = card ? effectiveThreadCwd(card) : newThreadCwd;
  const machine = card ? card.machine : newThreadMachine;
  const remoteMachine = machine ? (machine.name.trim() || machine.nodeId) : null;
  const pullRequestScope: PullRequestSearchScope = remoteMachine
    ? { kind: "remote", machine: remoteMachine, cwd, ...(machine ? { machineRef: machine } : {}) }
    : cwd
      ? { kind: "local", cwd }
      : { kind: "none" };
  return {
    pullRequestCwd: cwd,
    remoteThread: machine != null,
    pullRequestScope,
  };
}
