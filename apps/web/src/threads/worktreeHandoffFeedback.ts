import { create } from "zustand";
import type { WorktreeMcpHandoffResult } from "@goat2/contracts-rs";

/** The form unmounts when the worktree appears, but setup failures must stay visible until dismissed. */
export const useWorktreeHandoffFeedback = create<{
  readonly feedback: { readonly threadId: string; readonly result: WorktreeMcpHandoffResult } | null;
  readonly show: (threadId: string, result: WorktreeMcpHandoffResult) => void;
  readonly dismiss: () => void;
}>((set) => ({
  feedback: null,
  show: (threadId, result) => set({ feedback: { threadId, result } }),
  dismiss: () => set({ feedback: null }),
}));
