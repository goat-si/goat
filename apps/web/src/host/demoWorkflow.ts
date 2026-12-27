// Verification scenes of a background workflow in the billing thread (`?fake=v1-workflow…`): one that runs on after its
// turn, one whose end began a new turn, and one a session restart cut short.
import type { ThreadLiveWork, WorkflowAgentSnapshot, WorkflowRunSnapshot } from "@goat2/contracts-rs";
import { DEMO_NOW } from "./demoWorld.ts";
import { item, line, type FakeWorld } from "./fakeHost.ts";

export type DemoWorkflowScene = "running" | "finished" | "interrupted";

const T = "t-billing";
const RUN = "run-workflow";
const TASK = "toolu-workflow";
const ago = (seconds: number) => new Date(DEMO_NOW.getTime() - seconds * 1000).toISOString();

const SCRIPT = `export const meta = {
  name: "Billing audit",
  phases: ["Map the callers", "Check each caller", "Write the report"],
};

const callers = await agent("List every caller of the invoice API", { label: "Find callers" });

phase("Check each caller");
const findings = await parallel(
  callers.files.map((file) => () =>
    agent(\`Check \${file} for a missing currency\`, { label: file }),
  ),
);

phase("Write the report");
return agent("Summarise the findings", { label: "Report", findings });`;

const files = ["invoice/create.ts", "invoice/preview.ts", "refund/partial.ts", "tax/region.ts", "export/csv.ts", "webhooks/stripe.ts", "email/receipt.ts", "admin/adjust.ts"];

function agents(scene: DemoWorkflowScene): WorkflowAgentSnapshot[] {
  const checks = files.map((label, i): WorkflowAgentSnapshot => {
    const base = { index: i + 2, label, phaseIndex: 1, agentId: `agent-${i + 2}`, model: "claude-sonnet-5" };
    if (i === 3) return { ...base, state: "failed", error: "Error: the tax table for region EU-7 could not be read\n    at load (tax.ts:41:9)", tokens: 8_400, durationMs: 41_000 };
    if (scene === "finished" || i < 3) return { ...base, state: "completed", lastToolName: "Read", lastToolSummary: `src/${label}`, tokens: 21_300 + i * 2_100, toolCalls: 14, durationMs: 96_000 + i * 9_000 };
    if (i === 7) return scene === "running" ? { index: base.index, label, phaseIndex: 1, state: "queued" } : { ...base, state: "stopped" };
    return { ...base, state: "running", lastToolName: "Grep", lastToolSummary: `currency in src/${label}`, tokens: 11_800 + i * 900, toolCalls: 7, durationMs: 52_000 + i * 1_000 };
  });
  return [
    { index: 0, label: "Find callers", phaseIndex: 0, agentId: "agent-0", state: "completed", tokens: 18_200, toolCalls: 11, durationMs: 64_000 },
    { index: 1, label: "Read the currency rules", phaseIndex: 0, agentId: "agent-1", state: "completed", tokens: 9_700, toolCalls: 4, durationMs: 38_000 },
    ...checks,
    ...(scene === "finished" ? [{ index: 10, label: "Report", phaseIndex: 2, agentId: "agent-10", state: "completed", tokens: 14_100, toolCalls: 3, durationMs: 47_000 }] : []),
  ];
}

export function demoWorkflowRun(scene: DemoWorkflowScene): WorkflowRunSnapshot {
  const all = agents(scene);
  const counts = (phase: number) => {
    const of = all.filter((agent) => agent.phaseIndex === phase);
    const n = (state: string) => of.filter((agent) => agent.state === state).length;
    return { total: of.length, queued: n("queued"), running: n("running"), completed: n("completed"), failed: n("failed") };
  };
  return {
    runId: "wf_7f3a91", taskId: TASK, workflowName: "Billing audit",
    status: scene === "finished" ? "completed" : scene,
    phases: ["Map the callers", "Check each caller", "Write the report"].map((title, index) => ({ index, title, counts: counts(index) })),
    agents: all, unphasedCounts: { total: 0, queued: 0, running: 0, completed: 0, failed: 0 },
    usage: { totalTokens: 214_600, toolCalls: 93, durationMs: 262_000 }, scriptPath: "~/.claude/workflows/billing-audit.js",
    ...(scene === "interrupted" ? { resumableRunId: "wf_7f3a91", interruptionReason: "The session was restarted." } : {}),
  };
}

const call = (scene: DemoWorkflowScene, status: string, at: string) => item(T, RUN, TASK, at, {
  type: "subagent", subagentId: TASK, origin: "provider_native", driver: "claudeAgent", providerInstanceId: "claudeAgent", childThreadId: null,
  prompt: SCRIPT, progress: "Billing audit", result: null, workflow: demoWorkflowRun(scene),
  status, startedAt: ago(262),
});

export function withWorkflow(world: FakeWorld, scene: DemoWorkflowScene): FakeWorld {
  const t = world.threads[T];
  if (!t) return world;
  const add = (at: string, event: Parameters<typeof line>[2]) => { t.lines.push(line((t.lines.at(-1)?.seq ?? 0) + 1, at, event)); };
  const say = (run: string, id: string, at: string, text: string) =>
    add(at, { type: "item.completed", runId: run, engineLocator: null, item: item(T, run, id, at, { type: "assistant_message", messageId: id, text, streaming: false }) });
  // Without the demo's own unfinished run, the workflow stands alone after its turn.
  const open = new Set<string>();
  for (const l of t.lines) if (l.type === "run.started") open.add(l.runId); else if (l.type === "run.finished") open.delete(l.runId);
  const asked = new Set(t.lines.flatMap((l) => (l.type === "run.started" && open.has(l.runId) ? l.inputIds : [])));
  t.lines = t.lines.filter((l) => !("runId" in l && l.runId !== null && open.has(l.runId ?? "")) && !("inputId" in l && asked.has(l.inputId ?? "")));
  t.running = [];
  add(ago(280), { type: "input.accepted", inputId: "workflow-ask", from: { kind: "user" }, text: "Audit every caller of the invoice API for a missing currency. Run it in the background.", attachments: [], clientRequestId: "" } as never);
  add(ago(279), { type: "run.started", runId: RUN, inputIds: ["workflow-ask"], generation: 1, engineRef: null } as never);
  say(RUN, "workflow-started", ago(255), "The audit is running in the background. I will report back when it is done.");
  add(ago(254), { type: "run.finished", runId: RUN, outcome: "completed" } as never);
  if (scene !== "running") {
    add(ago(20), { type: "item.completed", runId: RUN, engineLocator: null, item: call(scene, scene === "finished" ? "completed" : "interrupted", ago(20)) });
  } else {
    const run = demoWorkflowRun(scene);
    t.details = { ...t.details, [TASK]: call(scene, "running", ago(0)) };
    const work = { driver: "claudeAgent", runId: RUN, startedAt: ago(262), updatedAt: ago(0) } as const;
    t.liveWork = {
      revision: 1, total: 6,
      items: [
        { ...work, taskId: TASK, itemId: TASK, kind: "workflow", status: "running", title: "Billing audit", workflow: run },
        ...run.agents.filter((agent) => agent.state === "running").map((agent) => ({
          ...work, taskId: agent.agentId ?? "", kind: "subagent", status: "running" as const, parentTaskId: TASK, title: agent.label, startedAt: ago(55),
          ...(agent.lastToolName ? { lastToolName: agent.lastToolName } : {}), ...(agent.lastToolSummary ? { lastToolSummary: agent.lastToolSummary } : {}),
          ...(agent.tokens ? { tokens: agent.tokens } : {}), ...(agent.toolCalls ? { toolCalls: agent.toolCalls } : {}),
        })),
        { ...work, taskId: "toolu-explore", itemId: "toolu-explore", kind: "subagent", status: "running", title: "Explore the refund tests", lastToolSummary: "Reading refund/partial.test.ts" },
      ],
    } satisfies ThreadLiveWork;
  }
  if (scene === "finished") {
    add(ago(18), { type: "input.accepted", inputId: "continuation:1", from: { kind: "system" }, text: "Claude continued after background work finished.", attachments: [], clientRequestId: "",
      trigger: { taskId: TASK, workflowName: "Billing audit", status: "completed", completedAgents: 10, failedAgents: 1, durationMs: 262_000 } } as never);
    add(ago(18), { type: "run.started", runId: "run-wake", inputIds: ["continuation:1"], generation: 1, engineRef: null } as never);
    say("run-wake", "workflow-answer", ago(6), "The audit is done. Seven of the eight callers pass a currency. `tax/region.ts` could not be checked, because its table for region EU-7 did not load.");
    add(ago(5), { type: "run.finished", runId: "run-wake", outcome: "completed" } as never);
  }
  const { activeRunId: _ended, activeRunStartedAt: _began, ...card } = t.card;
  const selection = { instanceId: "claudeAgent", model: "claude-opus-5" };
  t.card = { ...card, status: "idle", needsYou: null, updatedAt: ago(5), engine: { ...card.engine, providerInstanceId: "claudeAgent", modelSelection: selection } };
  return world;
}
