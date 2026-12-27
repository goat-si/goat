import type { MachineRef } from "@goat2/contracts-rs";
import { keptPlace } from "../ui-state/keptText.ts";

/** Where an unsent answer waits: one request of one thread on one machine. */
export const inboxAnswerPlace = (threadId: string, machine: MachineRef | undefined, requestId: string) =>
  keptPlace("inbox-answer", machine?.nodeId, threadId, requestId);
