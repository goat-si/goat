// Shared thread mode constants (split from ThreadMode.tsx).
import type { ThreadCard, TurnItem } from "../../host/wire.ts";

/** "Send to main thread" (owner, P3-T wp5b): the side composer's text goes to the main thread with this prefix. */
export const FROM_SIDE_CHAT_PREFIX = "From side chat:";

/** A fenced thread streams nothing (one object, so the timeline memo holds). */
export const NO_STREAMING: Readonly<Record<string, string>> = {};
export const NO_RUNNING: Readonly<Record<string, TurnItem>> = {};

/** Writes a remote thread's machine runs for this view (REMOTE_THREAD_OPS owner); retried with the same key when lost. */
export const REMOTE_FORWARDED_WRITES = new Set<string>(["stop_thread", "change_thread", "edit_queued", "cancel_queued", "reorder_queued", "promote_to_steer", "resume_queue", "hold_queue", "goal_control", "persistence_control", "pre_compact_fork", "retry_thread", "resolve_request", "approve_worktree_script", "stop_agents", "revert_checkpoint"]);

export const EMPTY_CARDS: Readonly<Record<string, ThreadCard>> = Object.freeze({});
