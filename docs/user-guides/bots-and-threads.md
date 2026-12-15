# Bots, Threads, and Background Tasks

GOAT separates **who you talk to** (Bots), **what workspace you are working in** (Threads), and **parallel background work** (Worker Tasks).

## Bots

- **Main GOAT Bot** is your everyday assistant for asking questions, organizing work, delegating research or file edits, and coordinating across machines.
- **Member Bots** are optional specialist personas with their own name, icon, model, and standing per-bot instructions (**Settings → Bots & Channels**). Create a member bot only when you want a reusable role you return to repeatedly.

## Threads

- A **Thread** is a focused workspace for one task or project, optionally in its own isolated Git worktree so parallel code changes never collide.
- Use **+ New chat** in the Threads sidebar whenever you want a clean context for a separate project or coding task.

### Group related threads

Drag an unpinned thread onto another row on the same machine. You can also right-click the
thread, choose **Move under thread…**, and search by title or ID. The whole subtree moves
together. Use **Move to top level** to detach it, even if another thread launched it.
Pinned threads keep their place in Pinned until you unpin them.

Expand a group to see the first five children and any others that need your attention.
Choose **+50 more** to load another page. Grouping leaves launch ownership, permissions,
and the destination for replies unchanged.

For MCP, use `thread.organize` with `action: "reparent"`, `threadId`, `parentThreadId` and
a fresh `clientRequestId`. Use `action: "unparent"` without `parentThreadId` to detach.
Reuse the same request ID and arguments when retrying a move.

## Background Tasks (Subagents / Workers)

- When you give GOAT Bot a longer job (research, file edits, multi-step checks), it delegates a bounded background worker task so your main chat stays responsive while work runs.
- When the worker finishes, GOAT wakes your conversation and brings the result back automatically.
- You can inspect active and completed background tasks in the right-hand Bot Inspector (desktop) or under **Bots → GOAT → All tasks** (mobile).
