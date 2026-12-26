// Demo world for the fake host: the Part 1 boards' content in English (design/paper/part1/*.jsx).
// Faces match the board avatars (2R-1: GOAT round/zinc, Reviewer squircle/ember, CI Watch bean/clay,
// Release Notes hex/goat, Browser Hand cloud/moss, Standup shield/slate, Scout pebble/dusk).
import { blankCard, item, line, type FakeThread, type FakeWorld } from "./fakeHost.ts";
import { DEMO_ARTIFACT_IDS } from "./fakeArtifacts.ts";
import type { BotProfile, LogLine, ThreadCard, TurnItem } from "./wire.ts";
import type { Project } from "@goat2/contracts-rs";

/** The boards' clock: 28 Nov 2026, 3:41 PM local. */
export const DEMO_NOW = new Date(2026, 10, 28, 15, 41, 0);
export function withWorktreeRestore(world: FakeWorld): FakeWorld {
  world.workspaceRestoreScene = true;
  for (const id of ["t-billing", "t-copy"]) {
    const entry = world.threads[id];
    if (!entry) continue;
    const path = `/demo/worktrees/${id}`;
    entry.card = { ...entry.card, workspace: { mode: "worktree", root: "/demo/repo", worktreePath: path, branch: id, baseRef: "main", managed: true, preparation: null }, effectiveCwd: path };
  }
  return world;
}
const at = (h: number, m: number, s = 0, dayOffset = 0) => new Date(2026, 10, 28 + dayOffset, h, m, s).toISOString();
const MODEL = { instanceId: "codex", model: "gpt-6.1-sol" };
const ENGINE = MODEL;

type Ev = Parameters<typeof line>[2];
function thread(card: ThreadCard, events: Array<[string, Ev]>): FakeThread {
  const lines: LogLine[] = events.map(([t, ev], i) => line(i + 1, t, ev));
  return { card: { ...card, appliedSeq: lines.length }, lines };
}
const created = (c: ThreadCard): Ev => ({ type: "thread.created", kind: c.kind, title: c.title, projectId: c.projectId, botId: c.botId, parent: c.parent, engine: c.engine, followUpMode: c.followUpMode });
const tool = (threadId: string, runId: string, id: string, t: string, verb: string, summary: string, status: "completed" | "running" = "completed"): Ev => ({
  type: "item.completed", runId, engineLocator: null,
  item: { ...item(threadId, runId, id, t, { type: "dynamic_tool", toolName: verb, input: null, toolSummary: summary }), status },
});
const say = (threadId: string, runId: string, id: string, t: string, text: string): Ev => ({
  type: "item.completed", runId, engineLocator: null,
  item: item(threadId, runId, id, t, { type: "assistant_message", messageId: `m-${id}`, text, streaming: false }),
});
const userIn = (inputId: string, text: string, from: "user" | "system" = "user"): Ev => ({ type: "input.accepted", inputId, from: { kind: from }, mode: "followup", text, clientRequestId: `demo-${inputId}` });

function botThread(botId: string, title: string, o: Partial<ThreadCard>, events: Array<[string, Ev]> = []): FakeThread {
  const card = { ...blankCard(`t-${botId}`, "bot", title, o.updatedAt ?? at(15, 0), { botId, parent: null, model: MODEL.model, cwd: "~/Developer/opencodex", projectId: "opencodex" }), ...o };
  return thread(card, [[card.updatedAt, created(card)], ...events]);
}

export function demoWorld(): FakeWorld {
  const bots: BotProfile[] = [
    { botId: "main", name: "GOAT", purpose: "Runs your other bots and answers you", face: { shape: "round", color: "zinc", goat: false }, role: "main", sessionThreadId: "t-main", defaultModelSelection: MODEL },
    { botId: "reviewer", name: "Reviewer", purpose: "Reviews PRs when they open", face: { shape: "squircle", color: "ember", goat: false }, role: "member", sessionThreadId: "t-reviewer", defaultModelSelection: MODEL },
    { botId: "browser", name: "Browser Hand", purpose: "Does things in your browser", face: { shape: "cloud", color: "moss", goat: false }, role: "member", sessionThreadId: "t-browser", defaultModelSelection: MODEL },
    { botId: "ci", name: "CI Watch", purpose: "Keeps main green", face: { shape: "bean", color: "clay", goat: false }, role: "member", sessionThreadId: "t-ci", defaultModelSelection: MODEL },
    { botId: "release", name: "Release Notes", purpose: "Drafts release notes", face: { shape: "hex", color: "goat", goat: false }, role: "member", sessionThreadId: "t-release", defaultModelSelection: MODEL },
    { botId: "standup", name: "Standup", purpose: "Posts the morning standup", face: { shape: "shield", color: "slate", goat: false }, role: "member", sessionThreadId: "t-standup", defaultModelSelection: MODEL },
    { botId: "scout", name: "Scout", purpose: "Watches new issues", face: { shape: "pebble", color: "dusk", goat: false }, role: "member", sessionThreadId: "t-scout", defaultModelSelection: MODEL },
  ];
  const R = "t-reviewer";
  const threads: Record<string, FakeThread> = {};
  const add = (t: FakeThread) => { threads[t.card.id] = t; };

  add(botThread("main", "GOAT", { updatedAt: at(15, 41), latestAnswerExcerpt: "2 decisions waiting" }));
  add(botThread("reviewer", "Reviewer", {
    updatedAt: at(15, 6), status: "needs_you", needsYou: { kind: "decision", summary: "Your call on #7712" },
    latestAnswerExcerpt: "Finished reviewing opencodex #7712.", children: { running: 1, total: 3 },
  }, [
    [at(15, 2), userIn("in-r1", "Routine On PR opened ran", "system")],
    [at(15, 2), { type: "run.started", runId: "run-r1", inputIds: ["in-r1"], generation: 1, engineRef: null }],
    [at(15, 6), say(R, "run-r1", "r1-a", at(15, 6), "Finished reviewing opencodex #7712. It loads the Antigravity model list per account, and all 81 tests pass. One catch: if the account list fails to load, the model list shows up empty.")],
    [at(15, 2, 10), { type: "child.started", childThreadId: "t-review-7712", task: "Review #7712", byItemId: "r1-tool" }],
    [at(15, 6, 22), { type: "child.reported", childThreadId: "t-review-7712", childRunId: "run-c1", status: "completed", summary: "81 passed. One catch: an empty account list leaves the model list empty.", childCursor: { epoch: "demo", seq: 9 } }],
    [at(15, 6, 30), { type: "request.opened", requestId: "req-merge", runId: "run-r1", itemId: null, kind: "decision", summary: "Merge PR #7712 into main?\nIt goes into the next npm release. The empty list can be fixed in a follow-up PR.", options: [{ id: "merge", label: "Merge", consequence: "Merges #7712 into main; it ships in the next npm release." }, { id: "fix", label: "Fix first", consequence: "Starts a fix for the empty list before merging." }, { id: "later", label: "Not now", consequence: "Leaves the PR open; you can decide later." }], recommended: "merge" }],
    [at(15, 6, 31), { type: "run.finished", runId: "run-r1", outcome: "completed" }],
  ]));
  add(botThread("browser", "Browser Hand", { updatedAt: at(15, 30), status: "needs_you", needsYou: { kind: "signin", summary: "Needs a Luma code" }, latestAnswerExcerpt: "Needs a Luma login code. Check your phone." }));
  add(botThread("ci", "CI Watch", { updatedAt: at(15, 38), status: "running", latestAnswerExcerpt: "3/5 checks passing" }));
  add(botThread("release", "Release Notes", { updatedAt: at(15, 39), status: "running", latestAnswerExcerpt: "Drafting v2.93.0" }));
  add(botThread("standup", "Standup", { updatedAt: at(7, 0, 0, -1), latestAnswerExcerpt: "Next 7:00 AM" }));
  add(botThread("scout", "Scout", { updatedAt: at(13, 40), latestAnswerExcerpt: "Quiet for 2h" }));

  // Reviewer's worker threads (Overview → Tasks, 25D-0).
  const parent = (by: string) => ({ threadId: R, byItemId: by });
  const c7712 = { ...blankCard("t-review-7712", "worker", "Review #7712", at(15, 6, 22), { botId: "reviewer", parent: parent("r1-tool"), model: MODEL.model, cwd: "~/Developer/opencodex", projectId: "opencodex" }), latestAnswerExcerpt: "81 passed." };
  add(thread(c7712, [
    [at(15, 2, 10), created(c7712)],
    [at(15, 2, 10), userIn("in-c1", "Review opencodex #7712 when it opens. Run the tests.")],
    [at(15, 2, 10), { type: "run.started", runId: "run-c1", inputIds: ["in-c1"], generation: 1, engineRef: null }],
    [at(15, 2, 30), tool("t-review-7712", "run-c1", "c1-1", at(15, 2, 30), "Checked out", "codex/pr-7712")],
    [at(15, 3, 0), tool("t-review-7712", "run-c1", "c1-2", at(15, 3, 0), "Read", "3 changed files +42 −7")],
    [at(15, 5, 0), tool("t-review-7712", "run-c1", "c1-3", at(15, 5, 0), "Ran", "pnpm test 81 passed")],
    [at(15, 6, 0), tool("t-review-7712", "run-c1", "c1-4", at(15, 6, 0), "Commented", "12 review comments")],
    [at(15, 6, 22), say("t-review-7712", "run-c1", "c1-a", at(15, 6, 22), "81 passed. One catch: if the account list fails to load, the model list shows up empty. Keeping the previous list looks safer. Track the follow-up in https://github.com/goat-si/goat/issues/7688.")],
    [at(15, 6, 22), { type: "run.finished", runId: "run-c1", outcome: "completed" }],
  ]));
  const cfix = { ...blankCard("t-fix-empty", "worker", "Fix empty list fallback", at(15, 39), { botId: "reviewer", parent: parent("r2-tool"), model: MODEL.model, cwd: "~/Developer/opencodex", projectId: "opencodex" }), status: "running" as const };
  add(thread(cfix, [
    [at(15, 30), created(cfix)],
    [at(15, 30), userIn("in-f1", "Keep the previous model list when the account list fails to load.")],
    [at(15, 30), { type: "run.started", runId: "run-f1", inputIds: ["in-f1"], generation: 1, engineRef: null }],
    [at(15, 32), tool("t-fix-empty", "run-f1", "f1-1", at(15, 32), "Read", "accountModels.ts +2 files")],
  ]));
  const c7709 = { ...blankCard("t-review-7709", "worker", "Review #7709", at(16, 10, 0, -1), { botId: "reviewer", parent: parent("r0-tool"), model: MODEL.model, cwd: "~/Developer/opencodex", projectId: "opencodex" }) };
  add(thread(c7709, [[at(16, 0, 0, -1), created(c7709)]]));

  // A failed run for exercising usage-limit recovery in the demo host.
  const usageCard = blankCard("t-usage-limit", "user", "Usage limit recovery demo", at(14, 2), { botId: null, parent: null, model: MODEL.model, cwd: "~/Developer/opencodex", projectId: "opencodex" });
  add(thread({ ...usageCard, status: "failed", latestRunOutcome: "failed", latestRunCompletedAt: at(14, 2) }, [
    [at(14, 0), created(usageCard)],
    [at(14, 0), userIn("in-limit", "Please continue this task.")],
    [at(14, 0), { type: "run.started", runId: "run-limit", inputIds: ["in-limit"], generation: 1, engineRef: null }],
    [at(14, 0), { type: "input.delivered", inputId: "in-limit", runId: "run-limit", as: "followup", outcome: "accepted" }],
    [at(14, 2), { type: "run.finished", runId: "run-limit", outcome: "failed", reason: "exceeded retry limit, last status: 429 Too Many Requests" }],
    [at(14, 2), { type: "request.opened", requestId: "usage_limit:1:run-limit", runId: null, itemId: null, kind: "usage_limit", summary: "exceeded retry limit, last status: 429 Too Many Requests" }],
  ]));

  // Attachment rendering fixture: bytes are served by the fake host asset command.
  const attachmentCard = blankCard("t-attachments", "user", "Timeline attachments", at(14, 0), { botId: null, parent: null, model: MODEL.model, cwd: "~/Developer/opencodex", projectId: "opencodex" });
  const attachmentThread = thread(attachmentCard, [
    [at(14, 0), created(attachmentCard)],
    [at(14, 0), { type: "input.accepted", inputId: "attachments-input", from: { kind: "user" }, mode: "followup", text: "Please review these attachments.", clientRequestId: "demo-attachments", attachments: [
      { type: "image", id: "demo-image", name: "image.png", mimeType: "image/png", sizeBytes: 193 },
      { type: "file", id: "demo-file", name: "notes.txt", mimeType: "text/plain", sizeBytes: 5 },
    ] }],
    [at(14, 0), { type: "run.started", runId: "attachments-run", inputIds: ["attachments-input"], generation: 1, engineRef: null }],
    [at(14, 0), { type: "input.delivered", inputId: "attachments-input", runId: "attachments-run", as: "followup", outcome: "accepted" }],
    [at(14, 1), { type: "run.finished", runId: "attachments-run", outcome: "completed" }],
  ]);
  attachmentThread.assets = {
    "demo-image": { mime: "image/png", body: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAGAAAABACAIAAABqVuVZAAAAiElEQVR42u3QMQ2AMABFwS44ogZaCWjCCyKqqDNMLDggafLHe3kKrrTzjrxfR+R3bJFnr5ELIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAjQAtCj3wABAgQIECBAgAAJECBAgAABAgRIgADF+gBnXWwzvJGxVQAAAABJRU5ErkJggg==" },
    "demo-file": { mime: "text/plain", body: "hello" },
  };
  add(attachmentThread);

  // Person-started threads (thread mode, 1N65-1 / 1NEM-1 / 1OXX-1).
  const user = (id: string, title: string, projectId: string, o: Partial<ThreadCard>, t: string) => ({ ...blankCard(id, "user", title, t, { botId: null, parent: null, model: MODEL.model, cwd: `~/Developer/${projectId}`, projectId }), ...o });
  const B = "t-billing";
  const billing = user(B, "Refactor billing webhooks", "api-server", { status: "running" }, at(15, 40, 38));
  const cmd = (id: string, t: string, input: string, failed = false, status: "completed" | "running" = "completed"): Ev => ({ type: "item.completed", runId: id.startsWith("b2") ? "run-b2" : "run-b1", engineLocator: null,
    item: { ...item(B, id.startsWith("b2") ? "run-b2" : "run-b1", id, t, { type: "command_execution", input, title: input, ...(failed ? { exitCode: 1, outputIndicatesFailure: true } : { exitCode: 0 }) }), status } });
  add(thread(billing, [
    [at(15, 30), created(billing)],
    [at(15, 30), userIn("in-b1", "The sidebar flickers when I switch threads quickly. Can you find out why and fix it?")],
    [at(15, 30), { type: "run.started", runId: "run-b1", inputIds: ["in-b1"], generation: 1, engineRef: null }],
    [at(15, 31), tool(B, "run-b1", "b1-1", at(15, 31), "Explored", "3 files, 2 searches")],
    [at(15, 32), { type: "item.completed", runId: "run-b1", engineLocator: null, item: item(B, "run-b1", "b1-2", at(15, 32), { type: "file_change", fileName: "Sidebar.tsx", additions: 118, deletions: 22 }) }],
    [at(15, 33), cmd("b1-3", at(15, 33), "bun run typecheck")],
    [at(15, 34), cmd("b1-4", at(15, 34), "bun test sidebar.test.ts", true)],
    [at(15, 34, 12), say(B, "run-b1", "b1-a", at(15, 34, 12), "The flicker came from the sidebar list re-keying every row when the active thread changed, so React remounted the whole list on each switch. I keyed rows by thread id and memoized the row renderer; typecheck passes. Follow-up tracked in [Thread: Fix flaky auth redirect test](thread:t-auth).")],
    [at(15, 34, 12), { type: "run.finished", runId: "run-b1", outcome: "completed" }],
    [at(15, 40, 38), { type: "run.started", runId: "run-b2", inputIds: [], generation: 1, engineRef: null }],
    [at(15, 40, 40), cmd("b2-1", at(15, 40, 40), "bun test sidebar.test.ts", false, "running")],
  ]));
  add(thread(user("t-auth", "Fix flaky auth redirect test", "web-dashboard", { status: "needs_you", needsYou: { kind: "approval", summary: "Run the e2e suite?" } }, at(15, 38)), [
    [at(15, 37), { type: "run.started", runId: "run-a1", inputIds: [], generation: 1, engineRef: null }],
    [at(15, 38), { type: "item.completed", runId: "run-a1", engineLocator: null, item: { ...item("t-auth", "run-a1", "it-e2e", at(15, 38), { type: "approval_request", requestId: "req-e2e", requestKind: "command", prompt: "bun run test:e2e", reason: "Runs the browser suite against the local dev server (about 12 minutes).",
      options: [{ decision: "cancel", label: "Cancel" }, { decision: "decline", label: "Decline" }, { decision: "acceptForSession", label: "Always allow this session" }, { decision: "accept", label: "Approve" }] }), status: "waiting" } }],
    [at(15, 38), { type: "request.opened", requestId: "req-e2e", runId: "run-a1", itemId: "it-e2e", kind: "approval", summary: "Run the e2e suite?" }],
  ]));
  add(thread(user("t-csv", "Add CSV export to reports", "web-dashboard", { status: "needs_you", needsYou: { kind: "question", summary: "Which columns?" } }, at(15, 36)), [
    [at(15, 35), { type: "run.started", runId: "run-c1", inputIds: [], generation: 1, engineRef: null }],
    [at(15, 36), { type: "item.completed", runId: "run-c1", engineLocator: null, item: { ...item("t-csv", "run-c1", "it-cols", at(15, 36), { type: "user_input_request", requestId: "req-cols", questions: [
      { id: "columns", header: "Columns", question: "Which columns go into the export?", multiSelect: true, required: true, options: [{ label: "Date", description: "Report date" }, { label: "Amount", description: "Total" }, { label: "Customer", description: "Customer name" }] },
      { id: "name", header: "File name", question: "What should the file be called?", required: false, options: [{ label: "report.csv", description: "Default name" }], initialAnswer: "" },
      { id: "format", header: "Format", question: "Which delimiter?", required: true, allowCustomAnswer: false, options: [{ label: "Comma", description: "," }, { label: "Semicolon", description: ";" }] },
    ] }), status: "waiting" } }],
    [at(15, 36), { type: "request.opened", requestId: "req-cols", runId: "run-c1", itemId: "it-cols", kind: "question", summary: "Which columns?" }],
  ]));
  add(thread(user("t-cron", "Migrate cron jobs to queue", "api-server", { status: "failed" }, at(15, 20)), []));
  add(thread(user("t-copy", "Update onboarding copy", "web-dashboard", {}, at(15, 10)), []));
  add(thread(user("t-mem", "Investigate memory leak in worker", "api-server", { status: "running" }, at(15, 39)), []));
  add(thread(user("t-inv", "Write migration for invoices table", "api-server", { status: "running" }, at(15, 36)), []));
  return { epoch: "demo", bots, threads };
}

/** Dedicated cleanup scenes; other demo scenes do not show a cleanup notice. */
export function withWorktreeCleanup(world: FakeWorld, requiresConfirmation = false): FakeWorld {
  return { ...world, cleanupPreview: { requiresConfirmation } };
}

function billingThread(w: FakeWorld): FakeThread {
  const thread = w.threads["t-billing"];
  if (!thread) throw new Error("demo world is missing t-billing");
  return thread;
}

function demoLineAt<T>(lines: readonly T[], index: number): T {
  const line = index >= 0 ? lines[index] : undefined;
  if (line === undefined) throw new Error(`demo world is missing line ${index}`);
  return line;
}

/** Verification scene "sidebar-sections" (#6109): t-copy finished a run the person has not opened yet, so its rows show
 * the unread completion beside running and waiting threads. */
export function withUnreadCompletion(w: FakeWorld): FakeWorld {
  const t = w.threads["t-copy"];
  if (!t) throw new Error("demo world is missing t-copy");
  t.card = { ...t.card, unread: true, latestRunOutcome: "completed", latestRunCompletedAt: at(15, 12), latestAnswerExcerpt: "Updated the onboarding copy." };
  // #6198: creation times that order differently from recent activity, so the sidebar's two thread sorts are told apart.
  for (const [id, hour] of [["t-copy", 9], ["t-auth", 10], ["t-billing", 11], ["t-csv", 12], ["t-mem", 8], ["t-cron", 13]] as const) {
    const entry = w.threads[id];
    if (!entry) throw new Error("demo world is missing " + id);
    entry.card = { ...entry.card, createdAt: at(hour, 0) };
  }
  return w;
}

/** 1OXX-1: a queued message behind the running turn. */
export function withQueue(w: FakeWorld): FakeWorld {
  const t = billingThread(w);
  const n = t.lines.length;
  t.lines.push(line(n + 1, at(15, 40, 50), userIn("in-q1", "Also add a regression test for the sidebar key change")));
  return w;
}

/** Verification scene "v1-rows" (lane F wp6): a compaction and a proposed plan in the running billing turn, so the v1
 * timeline's plan card and compaction row are checked end to end (e2e/v1rows.spec.ts). Not a Paper board. */
export function withPlanAndCompaction(w: FakeWorld): FakeWorld {
  const t = billingThread(w);
  const B = "t-billing";
  const n = t.lines.length;
  t.lines.push(line(n + 1, at(15, 40, 52), { type: "item.completed", runId: "run-b2", engineLocator: null,
    item: item(B, "run-b2", "b2-c", at(15, 40, 52), { type: "compaction", driver: "codex", beforeTokenCount: 182000, afterTokenCount: 41000 }) }));
  t.lines.push(line(n + 2, at(15, 40, 55), { type: "item.completed", runId: "run-b2", engineLocator: null,
    item: item(B, "run-b2", "b2-p", at(15, 40, 55), { type: "proposed_plan", planId: "plan-b2", markdown: "# Fix the sidebar flicker\n\n1. Key rows by thread id\n2. Memoize the row renderer", streaming: false }) }));
  return w;
}

/** Verification scene "v1-interrupted" (lane F): the billing thread's running turn ends as the host restart left it
 * (run.finished interrupted with the host's reason), checked in e2e/v1rows.spec.ts. Not a Paper board. */
export function withInterruptedRun(w: FakeWorld): FakeWorld {
  const t = billingThread(w);
  const n = t.lines.length;
  t.lines.push(line(n + 1, at(15, 40, 51), { type: "run.finished", runId: "run-b2", outcome: "interrupted", reason: "The host restarted before the run finished." }));
  t.card = { ...t.card, status: "idle" };
  return w;
}

/** Verification scene "worktree-handoff": the billing thread idle (its run ended as in "v1-interrupted") in its project's
 * own folder with no worktree, so the thread details offer "Create worktree for this thread". */
export function withWorktreeHandoff(w: FakeWorld): FakeWorld {
  const t = billingThread(withInterruptedRun(w));
  t.card = { ...t.card, workspace: { mode: "local", root: "~/Developer/api-server", worktreePath: null, branch: "main", baseRef: null, managed: false, preparation: null } };
  w.worktreeHandoffScene = true;
  return w;
}

/** Verification scene "v1-toolcalls" (P3-R): the billing thread's finished turn explores with Codex-shaped reads and a
 * search (commandActions) in place of the demo's stand-in "Explored" tool row, so v1's "Explored" summary and the
 * tool-call visibility modes are checked end to end (e2e/toolcalls.spec.ts). Not a Paper board. */
export function withExploredReads(w: FakeWorld): FakeWorld {
  const t = billingThread(w);
  const B = "t-billing";
  const read = (path: string) => ({ type: "command_execution", input: "cat " + path, exitCode: 0, outputOmitted: true,
    commandActions: [{ type: "read", command: "cat " + path, name: path, path }] });
  const items = [
    { id: "b1-r1", body: read("src/Sidebar.tsx") },
    { id: "b1-r2", body: read("src/SidebarRow.tsx") },
    { id: "b1-s1", body: { type: "command_execution", input: "rg useThreadKey", exitCode: 0, outputOmitted: true,
      commandActions: [{ type: "search", command: "rg useThreadKey", query: "useThreadKey" }] } },
  ];
  const standIn = t.lines.findIndex((l) => l.type === "item.completed" && l.item.id === "b1-1");
  const reads = items.map(({ id, body }, i) => line(0, at(15, 31, i * 10), { type: "item.completed", runId: "run-b1", engineLocator: null,
    item: item(B, "run-b1", id, at(15, 31, i * 10), body as never) }));
  t.lines.splice(standIn, 1, ...reads);
  t.lines = t.lines.map((l, i) => ({ ...l, seq: i + 1 }));
  return w;
}

/** Verification scene "v1-minimap" (P3-R): the billing thread gets two more finished turns before its running one, so
 * v1's timeline minimap (shown from 2 user messages, timelineMinimapGeometry.ts:2) is checked end to end
 * (e2e/minimap.spec.ts). Not a Paper board. */
export function withMinimapTurns(w: FakeWorld): FakeWorld {
  const t = billingThread(w);
  const B = "t-billing";
  const runB2 = t.lines.findIndex((l) => l.type === "run.started" && l.runId === "run-b2");
  const turns = [
    { n: 2, ask: "Also check the thread list on narrow windows.", say: "Narrow windows reuse the same keyed rows, so they no longer flicker either." },
    { n: 3, ask: "Can you add a test for the keyed rows?", say: "Added a sidebar test that switches threads twenty times and checks no row remounts." },
  ];
  const extra = turns.flatMap(({ n, ask, say }, i) => {
    const runId = "run-m" + n; const t0 = at(15, 35 + i * 2);
    return [
      line(0, t0, userIn("in-m" + n, ask)),
      line(0, t0, { type: "run.started", runId, inputIds: ["in-m" + n], generation: 1, engineRef: null }),
      line(0, at(15, 36 + i * 2), { type: "item.completed", runId, engineLocator: null,
        item: item(B, runId, "m" + n + "-a", at(15, 36 + i * 2), { type: "assistant_message", messageId: "m" + n + "-a", text: say, streaming: false }) }),
      line(0, at(15, 36 + i * 2), { type: "run.finished", runId, outcome: "completed" }),
    ];
  });
  t.lines.splice(runB2, 0, ...extra);
  t.lines = t.lines.map((l, i) => ({ ...l, seq: i + 1 }));
  return w;
}

/** P3-T project scripts (not Paper boards): the demo threads' projects as the host serves them, web-dashboard with two v1
 * project scripts and api-server with none (withProjectScripts), or the projects feed refused as goat2-host refuses it
 * when its projects store cannot open (withRefusedProjects; the store's reason as not_available). Used by
 * seam/goat2/terminal/projectScripts.browser.test.tsx; no scene serves them yet (the control mounts with P3-W's ≡). */
export function withProjectScripts(w: FakeWorld): FakeWorld {
  const project = (id: string, title: string, scripts: Project["scripts"]): Project => ({
    id, title, workspaceRoot: `~/Developer/${id}`, defaultModelSelection: null, scripts,
    createdAt: at(9, 0), updatedAt: at(9, 0), deletedAt: null,
  });
  w.projects = [
    project("web-dashboard", "web-dashboard", [
      { id: "dev", name: "Dev server", command: "pnpm dev", icon: "play", runOnWorktreeCreate: false },
      { id: "test", name: "Test", command: "pnpm test", icon: "test", runOnWorktreeCreate: false },
    ]),
    project("api-server", "api-server", []),
  ];
  return w;
}

export function withRefusedProjects(w: FakeWorld): FakeWorld {
  w.projectsRefused = "projects.json is already open in another GOAT host";
  return w;
}

/** Remote project scripts (#4631 follow-up): t-copy runs on Studio Mac, whose own web-dashboard project has other
 * scripts than this host's project with the same id (withProjectScripts). "current": the connected host relays Studio
 * Mac's projects; "outdated": Studio Mac is older (remote_outdated); "host-outdated": the connected host is older (no
 * host_status.remoteProjects). Used by seam/goat2/terminal/projectScripts.browser.test.tsx and the PR screenshots. */
export const REMOTE_SCRIPTS_MACHINE = { nodeId: "peer-studio", name: "Studio Mac" };
export function withRemoteProjectScripts(w: FakeWorld, owner: "current" | "outdated" | "host-outdated" = "current"): FakeWorld {
  withProjectScripts(w);
  const thread = w.threads["t-copy"];
  if (thread) thread.card = { ...thread.card, machine: REMOTE_SCRIPTS_MACHINE, projectId: "web-dashboard" };
  // The same scene exercises Studio Mac's populated board and member navigation.
  for (const id of ["t-review-7712", "t-fix-empty", "t-review-7709"]) {
    const member = w.threads[id];
    if (member) member.card = { ...member.card, machine: REMOTE_SCRIPTS_MACHINE };
  }
  const project = (id: string, scripts: Project["scripts"]): Project => ({
    id, title: id, workspaceRoot: `~/Developer/${id}`, defaultModelSelection: null, scripts,
    createdAt: at(9, 0), updatedAt: at(9, 0), deletedAt: null,
  });
  if (owner === "current") {
    w.remoteProjects = { [REMOTE_SCRIPTS_MACHINE.nodeId]: [
      project("web-dashboard", [{ id: "serve", name: "Serve", command: "pnpm serve", icon: "play", runOnWorktreeCreate: false }]),
      project("api-server", []),
    ] };
  } else if (owner === "outdated") {
    w.remoteProjects = {};
  }
  return w;
}

/** Verification scene "agents-running" (goat2_ts_agents_panel_render, owner bug 2026-12-05): a person's thread with four
 * delegated child threads, one of them 46 minutes into a second round that a two-character follow-up ("ㄱㄱ") started,
 * with enough work in it that its timeline scrolls. The right panel's Agents tab and its subagent detail are checked and
 * photographed on it (e2e/agents-panel-render.spec.ts). Not a Paper board. */
export const AGENTS_SCENE_PARENT = "t-coordinator";
export const AGENTS_SCENE_RUNNING_CHILD = "t-sub-audit";
export function withRunningSubagents(w: FakeWorld): FakeWorld {
  const ago = (seconds: number) => new Date(DEMO_NOW.getTime() - seconds * 1000).toISOString();
  const P = AGENTS_SCENE_PARENT;
  const parentCard = { ...blankCard(P, "user", "Coordinate the landing train", ago(5), { botId: null, parent: null, model: MODEL.model, cwd: "~/Developer/opencodex", projectId: "opencodex" }),
    status: "running" as const, children: { running: 2, total: 4 }, latestAnswerExcerpt: "Two lanes are still working." };
  const child = (id: string, title: string, o: Partial<ThreadCard>, events: Array<[string, Ev]>): void => {
    const card = { ...blankCard(id, "worker", title, o.updatedAt ?? ago(5), { botId: null, parent: { threadId: P, byItemId: `co-${id}` }, model: MODEL.model, cwd: "~/Developer/opencodex", projectId: "opencodex" }), ...o };
    w.threads[id] = thread(card, [[events[0]?.[0] ?? ago(7200), created(card)], ...events]);
  };
  const A = AGENTS_SCENE_RUNNING_CHILD;
  const auditTask = "Audit the right panel's Agents tab against GOAT 1 and list every visual difference.";
  const firstRound: Array<[string, Ev]> = [
    [ago(7200), userIn("in-a1", auditTask)],
    [ago(7200), { type: "run.started", runId: "run-a1", inputIds: ["in-a1"], generation: 1, engineRef: null }],
    ...["AgentDetail.tsx", "AgentsSurface.tsx", "ThreadRelationshipsControl.tsx", "SubagentRow.tsx"].map((file, i): [string, Ev] =>
      [ago(7100 - i * 60), tool(A, "run-a1", `a1-${i}`, ago(7100 - i * 60), "Read", file)]),
    [ago(5400), say(A, "run-a1", "a1-a", ago(5400), "I compared both panels. The header, the subtitle and the scroll pill differ from GOAT 1; details follow.")],
    [ago(5400), { type: "run.finished", runId: "run-a1", outcome: "completed" }],
  ];
  const secondRound: Array<[string, Ev]> = [
    [ago(2777), userIn("in-a2", "ㄱㄱ")],
    [ago(2777), { type: "run.started", runId: "run-a2", inputIds: ["in-a2"], generation: 1, engineRef: null }],
    ...Array.from({ length: 30 }, (_, i): [string, Ev] => [ago(2700 - i * 80),
      i % 3 === 2 ? say(A, "run-a2", `a2-s${i}`, ago(2700 - i * 80), `Step ${i + 1}: checked the next GOAT 1 file and noted where GOAT 2 differs.`)
        : tool(A, "run-a2", `a2-${i}`, ago(2700 - i * 80), i % 3 === 0 ? "Read" : "Ran", i % 3 === 0 ? `apps/web/src/agents/part${i}.tsx` : "pnpm --filter @goat2/web test:browser")]),
  ];
  child(A, "[goat2_ts_agents_panel_render] Agents panel audit", { status: "running", activeRunId: "run-a2", updatedAt: ago(5) }, [...firstRound, ...secondRound]);
  child("t-sub-review", "Review the merge gate output", { updatedAt: ago(1800), latestAnswerExcerpt: "Gate green.", latestRunOutcome: "completed" }, [
    [ago(3000), userIn("in-r1", "Review the merge gate output and say whether it is green.")],
    [ago(3000), { type: "run.started", runId: "run-r1", inputIds: ["in-r1"], generation: 1, engineRef: null }],
    [ago(1800), say("t-sub-review", "run-r1", "r1-a", ago(1800), "Gate green: typecheck, ratchets and the browser suite pass.")],
    [ago(1800), { type: "run.finished", runId: "run-r1", outcome: "completed" }],
  ]);
  child("t-sub-flake", "Rerun the flaky timeline test", { updatedAt: ago(900), latestRunOutcome: "failed" }, [
    [ago(1500), userIn("in-f1", "Rerun the flaky timeline test three times in isolation.")],
    [ago(1500), { type: "run.started", runId: "run-fl1", inputIds: ["in-f1"], generation: 1, engineRef: null }],
    [ago(900), { type: "run.finished", runId: "run-fl1", outcome: "failed" }],
  ]);
  child("t-sub-docs", "Update the lane doc", { status: "running", activeRunId: "run-d1", updatedAt: ago(5) }, [
    [ago(300), userIn("in-d1", "Update the lane doc with the audit table.")],
    [ago(300), { type: "run.started", runId: "run-d1", inputIds: ["in-d1"], generation: 1, engineRef: null }],
  ]);
  w.threads[P] = thread(parentCard, [
    [ago(7300), created(parentCard)],
    [ago(7300), userIn("in-co1", "Run the agents panel audit, the gate review, the flaky rerun and the doc update in parallel.")],
    [ago(7300), { type: "run.started", runId: "run-co1", inputIds: ["in-co1"], generation: 1, engineRef: null }],
    [ago(7200), { type: "child.started", childThreadId: A, task: auditTask, byItemId: "co-t-sub-audit" }],
    [ago(3000), { type: "child.started", childThreadId: "t-sub-review", task: "Review the merge gate output and say whether it is green.", byItemId: "co-t-sub-review" }],
    [ago(2777), { type: "child.started", childThreadId: A, task: "ㄱㄱ", byItemId: "human:t-sub-audit:in-a2" }],
    [ago(1800), { type: "child.reported", childThreadId: "t-sub-review", childRunId: "run-r1", status: "completed", summary: "Gate green.", childCursor: { epoch: "demo", seq: 5 } }],
    [ago(1500), { type: "child.started", childThreadId: "t-sub-flake", task: "Rerun the flaky timeline test three times in isolation.", byItemId: "co-t-sub-flake" }],
    [ago(900), { type: "child.reported", childThreadId: "t-sub-flake", childRunId: "run-fl1", status: "failed", summary: "Failed twice out of three.", childCursor: { epoch: "demo", seq: 4 } }],
    [ago(300), { type: "child.started", childThreadId: "t-sub-docs", task: "Update the lane doc with the audit table.", byItemId: "co-t-sub-docs" }],
  ]);
  return w;
}

/** Verification scene "agents-native": extends agents-running with Codex and Antigravity provider-native subagents
 * carrying model, durationMs, and structured subagentActivity steps via get_turn_item. */
export function withNativeSubagents(w: FakeWorld): FakeWorld {
  withRunningSubagents(w);
  const ago = (seconds: number) => new Date(DEMO_NOW.getTime() - seconds * 1000).toISOString();
  const P = AGENTS_SCENE_PARENT;
  const parent = w.threads[P];
  if (!parent) return w;
  const codexItemId = "call-native-codex:sub-codex-1";
  const agyItemId = "run-co1:subagent:sub-agy-1";
  const nextSeq = parent.lines.length + 1;
  const codexSubagent: TurnItem = {
    id: codexItemId,
    threadId: P,
    runId: "run-co1",
    providerThreadId: "codex-parent-1",
    providerTurnId: "turn-1",
    nativeItemRef: { driver: "codex", nativeId: codexItemId, strength: "strong" },
    parentItemId: null,
    ordinal: 10,
    status: "completed",
    title: "Galileo",
    startedAt: ago(180),
    completedAt: ago(138),
    updatedAt: ago(138),
    type: "subagent",
    subagentId: "sub-codex-1",
    origin: "provider_native",
    driver: "codex",
    providerInstanceId: "codex",
    childThreadId: null,
    childSessionId: "sub-codex-1",
    model: "gpt-5.4",
    durationMs: 42_000,
    prompt: "Audit the Codex native subagent lifecycle and verify step capture.",
    result: "Verified all step hooks (`CommandExecution`, `McpToolCall`, `FileChange`, `AgentMessage`) and bounded truncation at 128 steps.",
  };
  const agySubagent: TurnItem = {
    id: agyItemId,
    threadId: P,
    runId: "run-co1",
    providerThreadId: "agy-parent-1",
    providerTurnId: "turn-1",
    nativeItemRef: { driver: "antigravity", nativeId: "sub-agy-1", strength: "strong" },
    parentItemId: null,
    ordinal: 11,
    status: "running",
    title: "Verifier",
    startedAt: ago(45),
    completedAt: null,
    updatedAt: ago(5),
    type: "subagent",
    subagentId: "sub-agy-1",
    origin: "provider_native",
    driver: "antigravity",
    providerInstanceId: "antigravity",
    childThreadId: null,
    childSessionId: "f35081eb-9caf-4a72-97e3-0b8a33c7f023",
    model: "gemini-3-pro",
    durationMs: 40_000,
    prompt: "Check visual contrast across Dark OLED and Light Carbon panels.",
    progress: "Inspecting apps/web/src/agents/AgentDetail.tsx",
    result: null,
  };
  parent.lines.push(
    line(nextSeq, ago(138), { type: "item.completed", runId: "run-co1", engineLocator: null, item: codexSubagent }),
  );
  parent.running = [
    ...(parent.running ?? []),
    { item: agySubagent, output: "" },
  ];
  parent.subagentActivities = {
    ...(parent.subagentActivities ?? {}),
    [codexItemId]: {
      truncated: false,
      steps: [
        { kind: "input", at: ago(180), text: "Audit the Codex native subagent lifecycle and verify step capture." },
        { kind: "tool_output", at: ago(172), tools: ["rg -n subagents crates/goat2-engine-codex/src/"], text: "src/subagents.rs:103: struct Agent" },
        { kind: "tool_output", at: ago(164), tools: ["Edit crates/goat2-engine-codex/src/subagents.rs"], text: "crates/goat2-engine-codex/src/subagents.rs" },
        { kind: "tool_output", at: ago(150), tools: ["cargo test -p goat2-engine-codex"], text: "test result: ok. 6 passed; 0 failed" },
        { kind: "model", at: ago(142), model: "gpt-5.4", text: "All step capture and redaction checks passed." },
      ],
    },
    [agyItemId]: {
      truncated: false,
      steps: [
        { kind: "input", at: ago(45), text: "Check visual contrast across Dark OLED and Light Carbon panels." },
        { kind: "model", at: ago(38), model: "gemini-3-pro", tools: ["read_file"] },
        { kind: "tool_output", at: ago(36), tools: ["read_file"], text: "apps/web/src/agents/AgentDetail.tsx" },
        { kind: "model", at: ago(20), model: "gemini-3-pro", text: "Checking header alignment and focus-visible contrast." },
      ],
    },
  };
  return w;
}

/** Verification scene "v1-inspector" (P3-R 2b): the billing thread's failed test run is logged without its output
 * (outputOmitted, as the host logs tool output) and the demo host answers get_turn_item with the output the engine would
 * read back, so v1's expanded inspector reading through get_turn_item is checked end to end (e2e/inspector.spec.ts). */
export const OMITTED_OUTPUT_LINES = Array.from({ length: 60 }, (_, i) => i === 59 ? "FAIL sidebar.test.ts > keyed rows > keeps rows mounted" : "  ok " + (i + 1) + " sidebar case");
/** Verification scene "v1-live-output" (P3-R): the billing thread's second run is still running "bun test sidebar.test.ts";
 * the host sends it as a running item (item_started) with its live output so far and one more chunk later, so v1's
 * CommandOutputPanel streaming a running row's output is checked end to end (e2e/liveoutput.spec.ts). */
export const LIVE_OUTPUT_FIRST = "bun test v1.2\n  ok 1 sidebar keeps rows mounted\n";
export const LIVE_OUTPUT_LATER = "  ok 2 sidebar switches threads quickly\n";
export function withLiveCommand(w: FakeWorld): FakeWorld {
  const t = billingThread(w);
  const i = t.lines.findIndex((l) => l.type === "item.completed" && l.item.id === "b2-1");
  const l = demoLineAt(t.lines, i);
  if (l.type !== "item.completed") return w;
  t.lines.splice(i, 1);
  t.running = [{ item: { ...l.item, status: "running" }, output: LIVE_OUTPUT_FIRST, later: LIVE_OUTPUT_LATER }];
  return w;
}

/** Verification scene "v1-html-render" (P3-R): the billing thread's active run includes the agent publishing an HTML
 * page (goat_call html.render, logged as the Codex driver logs it: target input, output omitted, outputMeta naming the kept page), so v1's html-render
 * row loading the page through create_asset_url into its sandboxed frame is checked end to end (e2e/htmlrender.spec.ts). */
export const HTML_RENDER_PAGE = "<!doctype html><html><body><h1 id=t>Sidebar flicker report</h1><p>Rows keep their keys.</p></body></html>";
export function withHtmlRender(w: FakeWorld): FakeWorld {
  const t = billingThread(w);
  // Settled-turn replay folds earlier tool calls, so publish the page in the latest run.
  const publishedAt = at(15, 40, 41);
  const page = line(t.lines.length + 1, publishedAt, { type: "item.completed", runId: "run-b2", engineLocator: null,
    // As the Codex driver logs a GOAT MCP call (lane B 13b): the goat_call target as input, output omitted, its
    // compact metadata in outputMeta.
    item: item("t-billing", "run-b2", "b2-html", publishedAt, { type: "dynamic_tool", toolName: "goat.goat_call", input: { path: "html.render" },
      outputOmitted: true, outputMeta: { htmlRender: { attachmentId: "page-flicker", title: "Sidebar flicker report", height: 240 } } } as never) });
  t.lines.push(page);
  t.assets = { "page-flicker": { mime: "text/html", body: HTML_RENDER_PAGE } };
  return w;
}

/** Verification scene "v1-html-lost" (P3-R): an html.render row whose engine lost the result, as an Antigravity
 * thread logged it before the host recovered pages: goat_call target input, output omitted, no outputMeta and no
 * engine locator, so get_turn_item refuses it (e2e/htmllost.spec.ts). */
export function withLostHtmlRender(w: FakeWorld): FakeWorld {
  const t = billingThread(w);
  const i = t.lines.findIndex((l) => l.type === "item.completed" && l.item.id === "b1-a");
  const at = (t.lines[i] as { at?: string }).at ?? "2026-11-28T15:34:11Z";
  const lost = line(0, at, { type: "item.completed", runId: "run-b1", engineLocator: null,
    item: item("t-billing", "run-b1", "b1-html-lost", at, { type: "dynamic_tool", toolName: "mcp_goat_goat_call", input: { path: "html.render" },
      outputOmitted: true } as never) });
  t.lines.splice(i, 0, lost);
  t.lines = t.lines.map((l, n) => ({ ...l, seq: n + 1 }));
  return w;
}

/** Verification scene "v1-3use-chips": real goat_screen_run rows for Browser, Computer, and Phone Use
 * with host-sanitized targets and live/completed verbs for e2e/surface-icons-live-chips.spec.ts. */
export function withSurfaceUseChips(w: FakeWorld): FakeWorld {
  const t = w.threads["t-billing"];
  if (!t) return w;
  const i = t.lines.findIndex((l) => l.type === "item.completed" && l.item.id === "b1-a");
  if (i < 0) return w;
  const at = "2026-11-28T15:34:11Z";
  const browserRow = line(0, at, {
    type: "item.completed",
    runId: "run-b1",
    engineLocator: null,
    item: item("t-billing", "run-b1", "b1-screen-browser", at, {
      type: "dynamic_tool",
      toolName: "goat_screen_run",
      input: { code: "await screen.tab().navigate('https://github.com')" },
      outputOmitted: true,
      outputMeta: {
        screenRun: {
          title: "Inspect PR checks",
          status: "completed",
          durationMs: 1240,
          actionCount: 2,
          targets: [
            {
              kind: "tab",
              label: "github.com",
              tabId: "tab-gh",
              iconHash: "d8fe6e1a7b6d7591dd05ee405d3e1d99156791578f03513f6bdfc938e63bbc43",
            },
          ],
          calls: [{ method: "navigate_tab", verb: "open", outcome: "confirmed", durationMs: 320 }],
        },
      },
    } as never),
  });
  const computerRow = line(0, at, {
    type: "item.completed",
    runId: "run-b1",
    engineLocator: null,
    item: item("t-billing", "run-b1", "b1-screen-computer", at, {
      type: "dynamic_tool",
      toolName: "goat_screen_run",
      input: { code: "await screen.app('Notes').click()" },
      outputOmitted: true,
      outputMeta: {
        screenRun: {
          title: "Capture release notes",
          status: "completed",
          durationMs: 890,
          actionCount: 3,
          targets: [
            {
              kind: "app",
              label: "Notes",
              bundleId: "com.apple.Notes",
              iconHash: "11a21a21cb89d372c3abb50c344cb04360c23498d12b792990d5b82f96f7a72b",
            },
          ],
          calls: [{ method: "click", verb: "click", outcome: "confirmed", durationMs: 95 }],
        },
      },
    } as never),
  });
  const phoneRow = line(0, at, {
    type: "item.completed",
    runId: "run-b1",
    engineLocator: null,
    item: item("t-billing", "run-b1", "b1-screen-phone", at, {
      type: "dynamic_tool",
      toolName: "goat_screen_run",
      input: { code: "await screen.phone().tap()" },
      outputOmitted: true,
      outputMeta: {
        screenRun: {
          title: "Verify simulator settings",
          status: "running",
          durationMs: 2100,
          actionCount: 2,
          targets: [{ kind: "phone", label: "GOAT Dev iPhone · Settings", bundleId: "com.apple.Preferences" }],
          calls: [{ method: "phone_tap", verb: "tap", outcome: "confirmed", durationMs: 140 }],
          steps: ["phoneBind", "phoneObserve", "phoneTap"],
        },
      },
    } as never),
  });
  t.lines.splice(i, 0, browserRow, computerRow, phoneRow);
  t.lines = t.lines.map((l, n) => ({ ...l, seq: n + 1 }));
  return w;
}

/** Rich blocks a reply can hold, in the order a person meets them: a paragraph, a short table, a 12-column table, a
 * chart-json card, a live-html visual and a Mermaid diagram. Used by verification scene "v1-rich-blocks". */
export const RICH_BLOCKS_MARKDOWN = [
  "Rich block alignment check: every table, chart, visual and diagram below starts on this paragraph's left edge, and only content wider than the column scrolls inside its own frame.",
  "",
  "| Stage | Owner | Status |",
  "|---|---|---|",
  "| Parse | web | done |",
  "| Layout | web | done |",
  "",
  "| Run | Engine | Model | Effort | Host | Worktree | Tokens in | Tokens out | Wall time | Exit | Retries | Notes |",
  "|---|---|---|---|---|---|---|---|---|---|---|---|",
  "| run-b1 | codex | gpt-6.1-sol | high | mac-studio | goat2_sidebar_flicker | 182,400 | 12,881 | 4m 12s | 0 | 0 | Rows keyed by thread id |",
  "| run-b2 | codex | gpt-6.1-sol | high | mac-studio | goat2_sidebar_flicker | 96,120 | 4,310 | 1m 58s | 1 | 2 | Sidebar test still flaky on narrow windows |",
  "",
  "```chart-json",
  JSON.stringify({ type: "bar", title: "Render time by stage", labels: ["Parse", "Layout", "Paint"], values: [12, 18, 9], unit: "ms" }),
  "```",
  "",
  "```live-html",
  '<div class="card"><h3>Sidebar rows</h3><p>Rows keep their keys across thread switches.</p></div>',
  "```",
  "",
  "```mermaid",
  "flowchart LR",
  "  A[Switch thread] --> B[Keyed rows] --> C[No remount]",
  "```",
].join("\n");

/** Verification scene "v1-rich-blocks": the billing thread (with its html.render page) and the Reviewer bot's chat each
 * get one reply holding RICH_BLOCKS_MARKDOWN, so e2e/chat-rich-block-alignment.spec.ts can measure rich blocks against
 * the prose column in the real thread view and bot chat. Not a Paper board. */
export function withRichBlocks(w: FakeWorld): FakeWorld {
  withHtmlRender(w);
  const add = (threadId: string, runId: string, afterId: string, id: string) => {
    const t = w.threads[threadId];
    if (!t) return;
    const i = t.lines.findIndex((l) => l.type === "item.completed" && l.item.id === afterId);
    const when = (t.lines[i] as { at?: string }).at ?? "2026-11-28T15:34:12Z";
    t.lines.splice(i + 1, 0, line(0, when, say(threadId, runId, id, when, RICH_BLOCKS_MARKDOWN)));
    t.lines = t.lines.map((l, n) => ({ ...l, seq: n + 1 }));
  };
  add("t-billing", "run-b1", "b1-a", "b1-rich");
  add("t-reviewer", "run-r1", "r1-a", "r1-rich");
  return w;
}

export function withOmittedOutput(w: FakeWorld): FakeWorld {
  const t = billingThread(w);
  const i = t.lines.findIndex((l) => l.type === "item.completed" && l.item.id === "b1-4");
  const l = demoLineAt(t.lines, i);
  if (l.type !== "item.completed") return w;
  const { output: _dropped, ...rest } = l.item as typeof l.item & { output?: string };
  const logged = { ...rest, outputOmitted: true } as unknown as typeof l.item;
  t.lines[i] = { ...l, item: logged };
  t.details = { "b1-4": { ...l.item, output: OMITTED_OUTPUT_LINES.join("\n") } as typeof l.item };
  return w;
}

/** Verification scene "bot-long-answer" (#4245): the Reviewer bot answers a follow-up with a long reply holding a wide
 * comparison table and a code block, the kind of answer that folded behind Show more and wrapped in a narrow bubble
 * (e2e/bot-ui-4245.spec.ts). */
export const LONG_BOT_ANSWER = [
  "Here is the comparison of the three model list loaders you asked for. All three were run against the same 12 accounts, twice each, on a cold cache and then on a warm one.",
  "",
  "| Loader | Accounts | Cold load | Warm load | Empty list on failure | Retries | Notes |",
  "| --- | --- | --- | --- | --- | --- | --- |",
  "| perAccountLoader | 12 | 1.84 s | 0.21 s | yes | none | the #7712 behaviour: one failed account empties the whole list |",
  "| batchedLoader | 12 | 1.12 s | 0.19 s | no | 2 with backoff | keeps the accounts that loaded and marks the failed one |",
  "| cachedLoader | 12 | 0.35 s | 0.04 s | no | 1 | serves the last good list while it refreshes in the background |",
  "",
  "The fix I would ship keeps the accounts that loaded and only marks the one that failed:",
  "",
  "```ts",
  "export async function loadModelLists(accounts: readonly Account[]): Promise<ModelListResult[]> {",
  "  const results = await Promise.allSettled(accounts.map((account) => fetchModelList(account, { retries: 2 })));",
  "  return results.map((result, index) => result.status === \"fulfilled\" ? { account: accounts[index]!, models: result.value } : { account: accounts[index]!, error: String(result.reason) });",
  "}",
  "```",
  "",
  "With that change the model list never shows up empty because of one account, and the warm path stays under a quarter of a second. I can open the follow-up PR whenever you are ready.",
].join("\n");
export function withLongBotAnswer(w: FakeWorld): FakeWorld {
  const t = w.threads["t-reviewer"];
  if (!t) return w;
  const asked = at(15, 8);
  const answered = at(15, 9);
  t.lines.push(
    line(0, asked, userIn("in-r2", "Compare the three model list loaders for me, with a table and the fix you would ship.")),
    line(0, asked, { type: "run.started", runId: "run-r2", inputIds: ["in-r2"], generation: 1, engineRef: null }),
    line(0, answered, say("t-reviewer", "run-r2", "r2-a", answered, LONG_BOT_ANSWER)),
    line(0, answered, { type: "run.finished", runId: "run-r2", outcome: "completed" }),
  );
  t.lines = t.lines.map((l, n) => ({ ...l, seq: n + 1 }));
  t.card = { ...t.card, appliedSeq: t.lines.length };
  return w;
}

/** Verification scene "bot-reply-group" (owner 2026-12-26): one group of replies that hold a table, code and plain words, then the
 * short group whose second reply holds a list and a quote (e2e/bot-reply-group.spec.ts). */
export function withBotReplyGroup(w: FakeWorld): FakeWorld {
  const t = w.threads["t-reviewer"];
  if (!t) return w;
  const exchange = (run: string, minute: number, question: string, replies: readonly string[]) => {
    const when = at(15, minute);
    t.lines.push(
      line(0, when, userIn("in-" + run, question)),
      line(0, when, { type: "run.started", runId: run, inputIds: ["in-" + run], generation: 1, engineRef: null }),
      ...replies.map((text, i) => line(0, when, say("t-reviewer", run, run + "-" + i, when, text))),
      line(0, when, { type: "run.finished", runId: run, outcome: "completed" }),
    );
  };
  exchange("run-g1", 8, "What changed since the last deploy?", [
    "Two services changed.",
    "| Service | From | To |\n| --- | --- | --- |\n| API | 2.4.0 | 2.4.1 |\n| Worker | 1.9.2 | 1.9.3 |",
    "```sh\ngoat deploy staging --version 2.4.1\n```",
    "The web app did not change.",
  ]);
  exchange("run-g2", 9, "Is staging healthy?", [
    "Checking staging now.",
    "Staging runs `2.4.1` and every health check passes:\n\n- **API**: 200 in 41 ms\n- **Worker queue**: empty\n\n> The last alert closed at 14:52.",
    "Nothing else needs you.",
  ]);
  // No open question, so Reply is free to use.
  t.lines = t.lines.filter((l) => l.type !== "request.opened" && !(l.type === "item.completed" && l.item.type === "user_input_request"));
  t.lines = t.lines.map((l, n) => ({ ...l, seq: n + 1 }));
  t.card = { ...t.card, status: "idle", appliedSeq: t.lines.length, needsYou: null };
  delete t.card.activeRunId;
  return w;
}

/** Verification scene "bot-file-links" (owner bug 2026-12-11): the Reviewer bot answers with links to a folder and files
 * outside its workspace, as a bot does after writing notes under the person's documents (e2e/bot-file-links.spec.ts), a
 * file:// link to a line range, and the study guide it saved as an artifact (e2e/bot-panel-links.spec.ts, owner 2026-12-12). */
export const BOT_FILE_LINKS_FOLDER = "/Users/jun/Documents/GEHI084";
export const BOT_FILE_LINKS_ANSWER = [
  "정리 끝났어요. 강의 자료는 [📁 GEHI084](" + BOT_FILE_LINKS_FOLDER + ") 폴더에 있고, 목차는 [M↓ INDEX.md](" + BOT_FILE_LINKS_FOLDER + "/INDEX.md)에 정리했어요.",
  "",
  "- 요약본: [대운하요약.pdf](" + BOT_FILE_LINKS_FOLDER + "/대운하요약.pdf)",
  "- 필기: [1강~14강 필기.hwp](<" + BOT_FILE_LINKS_FOLDER + "/1강~14강 필기.hwp>)",
  "- 1주차 메모: [week01.md](file://" + BOT_FILE_LINKS_FOLDER + "/notes/week01.md#L1-L3)",
].join("\n");
/** machine: the Reviewer bot runs on another machine (scene "bot-file-links-remote"), so its links and artifact are that
 * machine's. */
export function withBotFileLinks(w: FakeWorld, machine: { readonly nodeId: string; readonly name: string } | null = null): FakeWorld {
  const t = w.threads["t-reviewer"];
  if (!t) return w;
  if (machine) {
    w.botHomeNodeId = machine.nodeId;
    for (const thread of Object.values(w.threads)) {
      if (thread.card.kind === "bot") thread.card = { ...thread.card, machine };
    }
  }
  const asked = at(15, 8);
  const answered = at(15, 9);
  t.lines.push(
    line(0, asked, userIn("in-r3", "GEHI084 강의 자료 정리해서 어디 있는지 알려줘.")),
    line(0, asked, { type: "run.started", runId: "run-r3", inputIds: ["in-r3"], generation: 1, engineRef: null }),
    line(0, answered, { type: "item.completed", runId: "run-r3", engineLocator: null,
      item: item("t-reviewer", "run-r3", "r3-art", answered, { type: "dynamic_tool", toolName: "mcp__goat__goat_artifact_create", input: { title: "GEHI084 study guide", kind: "markdown", clientRequestId: "demo-bot-art-1" }, outputOmitted: true,
        outputMeta: { artifact: { artifactId: DEMO_ARTIFACT_IDS.studyGuide, version: 1, kind: "markdown", title: "GEHI084 study guide" } } }) }),
    line(0, answered, say("t-reviewer", "run-r3", "r3-a", answered, BOT_FILE_LINKS_ANSWER)),
    line(0, answered, { type: "run.finished", runId: "run-r3", outcome: "completed" }),
  );
  t.lines = t.lines.map((l, n) => ({ ...l, seq: n + 1 }));
  t.card = { ...t.card, appliedSeq: t.lines.length };
  w.hostFiles = {
    [BOT_FILE_LINKS_FOLDER + "/INDEX.md"]: [
      "# GEHI084 강의 노트",
      "",
      "14주 강의를 주차별로 정리했습니다.",
      "",
      "## 자료",
      "",
      "- **1강~14강 필기.hwp**: 손으로 쓴 필기를 옮긴 원본",
      "- **대운하요약.pdf**: 대운하 단원 한 장 요약",
      "- notes/: 주차별 Markdown 메모",
      "",
      "## 다음 할 일",
      "",
      "- [x] 1~7강 정리",
      "- [ ] 8~14강 예시 보강",
    ].join("\n"),
    [BOT_FILE_LINKS_FOLDER + "/notes/week01.md"]: "# 1주차\n\n강의 개요와 평가 방식.\n",
    [BOT_FILE_LINKS_FOLDER + "/대운하요약.pdf"]: null,
    [BOT_FILE_LINKS_FOLDER + "/1강~14강 필기.hwp"]: null,
  };
  return w;
}

/**
 * Scene "artifacts" (ART-UX, e2e/artifacts.spec.ts): a finished thread here creates its flicker report (artifact.create,
 * logged as the host logs it: output omitted, outputMeta naming the artifact) and updates it through goat_call (v2), so
 * its answer gets one artifact chip; a finished thread on Mac Studio makes that machine's dashboard, so a chip opens
 * another machine's artifact through the connected host.
 */
export function withArtifactCalls(w: FakeWorld): FakeWorld {
  const calls = (id: string, runId: string, t: string, entries: ReadonlyArray<{ readonly item: string; readonly toolName: string; readonly input: unknown; readonly ref: Record<string, unknown> }>): Array<[string, Ev]> =>
    entries.map((e) => [t, { type: "item.completed", runId, engineLocator: null,
      item: item(id, runId, e.item, t, { type: "dynamic_tool", toolName: e.toolName, input: e.input, outputOmitted: true, outputMeta: { artifact: e.ref } }) }]);
  const finished = (id: string, title: string, machine: { nodeId: string; name: string } | null, ask: string, answer: string, made: Array<[string, Ev]>, h: number) => {
    const card = { ...blankCard(id, "user", title, at(h, 10), { botId: null, parent: null, model: "gpt-6.1-sol", cwd: "/Users/jun/Developer/goat", projectId: "api-server" }),
      ...(machine ? { machine } : {}), latestAnswerExcerpt: answer, settledAt: at(h, 12) };
    w.threads[id] = thread(card, [
      [at(h, 10), created(card)],
      [at(h, 10), userIn("in-" + id, ask)],
      [at(h, 10), { type: "run.started", runId: "run-" + id, inputIds: ["in-" + id], generation: 1, engineRef: null }],
      ...made,
      [at(h, 12), say(id, "run-" + id, id + "-a", at(h, 12), answer)],
      [at(h, 12), { type: "run.finished", runId: "run-" + id, outcome: "completed" }],
    ]);
  };
  const flicker = (version: number) => ({ artifactId: DEMO_ARTIFACT_IDS.flicker, version, kind: "html", title: "Sidebar flicker report" });
  finished("t-art-report", "Write up the sidebar flicker", null, "Write the flicker findings up as a page.", "The flicker report is saved as an artifact (v2).",
    calls("t-art-report", "run-t-art-report", at(14, 11), [
      { item: "rep-create", toolName: "mcp__goat__goat_artifact_create", input: { title: "Sidebar flicker report", kind: "html", clientRequestId: "demo-art-1" }, ref: flicker(1) },
      { item: "rep-update", toolName: "goat.goat_call", input: { path: "artifact.update", args: { artifactId: DEMO_ARTIFACT_IDS.flicker, expectedVersion: 1, clientRequestId: "demo-art-2" } }, ref: flicker(2) },
    ]), 14);
  finished("t-studio-dash", "Fleet load dashboard", { nodeId: "studio-node", name: "Mac Studio" }, "Make a dashboard of the fleet's load.", "The fleet load dashboard is saved as an artifact.",
    calls("t-studio-dash", "run-t-studio-dash", at(13, 11), [
      { item: "s1-art", toolName: "mcp__goat__goat_artifact_create", input: { title: "Fleet load dashboard", kind: "html", clientRequestId: "demo-art-s1" },
        ref: { artifactId: DEMO_ARTIFACT_IDS.studio, version: 1, kind: "html", title: "Fleet load dashboard" } },
    ]), 13);
  return w;
}

/** Verification scene "bot-no-reply" (Codex "no response", goat2_fix-bot-codex-no-response): the Reviewer bot's runs end
 * with a placeholder instead of an answer. The first is how an older host logged it ("No response." as the final message
 * and as the result); the second is today's host, which answers the person honestly. The chat shows no placeholder
 * bubble (e2e/bot-no-reply.spec.ts). */
export function withBotNoReply(w: FakeWorld): FakeWorld {
  const t = w.threads["t-reviewer"];
  if (!t) return w;
  const notified = (runId: string, text: string, source: "session" | "fixed"): Ev =>
    ({ type: "user.notified", runId, kind: "result", text, source }) as Ev;
  t.lines.push(
    line(0, at(15, 8), userIn("in-nr1", "Did the nightly deploy finish?")),
    line(0, at(15, 8), { type: "run.started", runId: "run-nr1", inputIds: ["in-nr1"], generation: 1, engineRef: null }),
    line(0, at(15, 9), say("t-reviewer", "run-nr1", "nr1-a", at(15, 9), "The nightly deploy finished at 03:12 and all 14 checks passed.")),
    line(0, at(15, 9), say("t-reviewer", "run-nr1", "nr1-b", at(15, 9), "No response.")),
    line(0, at(15, 9), notified("run-nr1", "No response.", "session")),
    line(0, at(15, 9), { type: "run.finished", runId: "run-nr1", outcome: "completed" }),
    line(0, at(15, 10), userIn("in-nr2", "And the staging one?")),
    line(0, at(15, 10), { type: "run.started", runId: "run-nr2", inputIds: ["in-nr2"], generation: 1, engineRef: null }),
    line(0, at(15, 11), say("t-reviewer", "run-nr2", "nr2-a", at(15, 11), "NO_REPLY")),
    line(0, at(15, 11), notified("run-nr2", "I finished without writing a reply. Please ask me again.", "fixed")),
    line(0, at(15, 11), { type: "run.finished", runId: "run-nr2", outcome: "completed" }),
  );
  t.lines = t.lines.map((l, n) => ({ ...l, seq: n + 1 }));
  t.card = { ...t.card, appliedSeq: t.lines.length };
  return w;
}


/** Scene "codex-hooks": Codex refused a changed plugin's hooks in a thread and opened its hook trust notice
 * (crates/goat2-engine-codex/src/engine/hook_trust.rs), so the Inbox and the thread's dock show it. */
export const CODEX_HOOKS_NOTICE_SUMMARY =
  "Codex hooks need approval: 3 hooks from plugin codexclaw@codexclaw changed (sessionStart, stop, userPromptSubmit). Codex skips them until you approve. Approve them in GOAT on a computer: the thread's hook banner, the Inbox or Settings > Providers > Codex.";
export function withCodexHooksNotice(w: FakeWorld): FakeWorld {
  const id = "t-hooks-win";
  const card = {
    ...blankCard(id, "user", "Windows release checks", at(15, 39), { botId: null, parent: null, model: MODEL.model, cwd: "~/Developer/api-server", projectId: "api-server" }),
    status: "needs_you" as const,
    needsYou: { kind: "approval" as const, summary: CODEX_HOOKS_NOTICE_SUMMARY },
  };
  w.threads[id] = thread(card, [
    [at(15, 38), { type: "run.started", runId: "run-h1", inputIds: [], generation: 1, engineRef: null }],
    [at(15, 39), { type: "item.completed", runId: "run-h1", engineLocator: null, item: { ...item(id, "run-h1", "it-hooks", at(15, 39), { type: "approval_request", requestId: "codex:1:hooks:1", requestKind: "codex-hooks", prompt: CODEX_HOOKS_NOTICE_SUMMARY,
      options: [{ decision: "decline", label: "Not now" }] }), status: "waiting" } }],
    [at(15, 39), { type: "request.opened", requestId: "codex:1:hooks:1", runId: "run-h1", itemId: "it-hooks", kind: "approval", summary: CODEX_HOOKS_NOTICE_SUMMARY }],
  ]);
  return w;
}

