import type { ClientFrame, FrameOf } from "./wire.ts";

export type MemoryCommandFrame = FrameOf<
  ClientFrame,
  | "memory_list_files"
  | "memory_read_file"
  | "memory_write_file"
  | "memory_search"
  | "memory_forget"
  | "memory_sync_now"
  | "memory_compact"
  | "memory_rebuild_index"
  | "memory_external_sources"
  | "memory_external_source_add"
  | "memory_external_source_refresh"
  | "memory_external_source_remove"
>;

export type MemoryV2CommandFrame = FrameOf<
  ClientFrame,
  | "memory_dream_now"
  | "memory_cancel_dream"
  | "memory_dream_pending"
  | "memory_dream_resolve"
  | "memory_turn_receipt"
  | "memory_approve_pending_l1"
  | "memory_reject_pending_l1"
  | "memory_list_history_runs"
  | "memory_revert_run"
  | "memory_semantic_action"
  | "memory_effective_prompt"
  | "memory_remove_file"
>;

