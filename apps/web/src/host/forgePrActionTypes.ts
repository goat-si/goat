// The pull request action scope and milestone candidates GOAT 2's host client, fake host and demo fixtures share with
// the seam's forge port (PART_HOT W4 §6 W5): declared on the GOAT 2 side so host code types them without reaching into
// the lifted forge code; forge/forgePrActionsPort.ts re-exports them.
import type { MachineRef, PullRequestRef, ThreadId } from "@goat2/contracts-rs";

export type PrActionScope = { cwd: string; pullRequest: PullRequestRef; threadId?: ThreadId; machine?: MachineRef };
export type Milestone = { number: number; title: string; description: string | null; dueOn: string | null };
export type MilestoneCandidates = { candidates: Array<Milestone & { isCurrent: boolean }>; truncated: boolean };
