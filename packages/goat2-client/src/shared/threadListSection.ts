// Moved from packages/v1 client-runtime state/threadListPriority.ts (Cut 2B): the sections a thread list sorts a row
// into, shared by the web sidebar and the phone's thread list.
export type ThreadListSection =
  | "priority"
  | "pinned"
  | "active"
  | "working"
  | "snoozed"
  | "settled";
