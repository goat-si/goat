// http://localhost:5733/?fake=worker-graph opens Atlas release. In Thread details, expand Worker graph,
// then open Tab order under Browser QA to read the completed worker's reply.
import { DEMO_NOW } from "./demoWorld.ts";
import { blankCard, item, line, type FakeThread, type FakeWorld } from "./fakeHost.ts";

const ago = (seconds: number) => new Date(DEMO_NOW.getTime() - seconds * 1000).toISOString();

function append({ card, lines }: FakeThread, at: string, event: Parameters<typeof line>[2]) {
  card.appliedSeq = lines.push(line(lines.length + 1, at, event));
  card.updatedAt = at;
}

export function workerGraphWorld(): FakeWorld {
  const projectId = "atlas";
  const cwd = "/demo/atlas";
  const threads: FakeWorld["threads"] = {};

  function start(id: string, title: string, task: string, at: string, { parent, launcher }: { parent?: FakeThread; launcher?: FakeThread } = {}) {
    const byItemId = `spawn-${id}`;
    const card = blankCard(id, parent ? "worker" : "user", title, at, {
      botId: null, parent: parent ? { threadId: parent.card.id, byItemId } : null, model: "gpt-6.1-sol", projectId, cwd,
    });
    if (parent) append(parent, at, { type: "child.started", childThreadId: id, byItemId, task });
    if (launcher) card.launchedBy = {
      kind: "launch", via: "thread_launch", threadId: launcher.card.id, threadTitle: launcher.card.title, environmentId: null, environmentLabel: null,
    };
    const inputId = `input-${id}`;
    const runId = `run-${id}`;
    const sender = parent ?? launcher;
    const thread: FakeThread = { card, lines: [] };
    threads[id] = thread;
    append(thread, at, {
      type: "thread.created", kind: card.kind, title, projectId, botId: null, parent: card.parent, engine: card.engine,
      followUpMode: card.followUpMode, ...(card.launchedBy && { launchedBy: card.launchedBy }),
    });
    append(thread, at, {
      type: "input.accepted", inputId, from: { kind: "user" }, mode: "followup", text: task, clientRequestId: inputId,
      ...(sender && { createdBy: "agent", senderThreadId: sender.card.id, creationSource: "mcp" }),
    });
    append(thread, at, { type: "run.started", runId, inputIds: [inputId], generation: 1, engineRef: null });
    append(thread, at, { type: "input.delivered", inputId, runId, as: "turn", outcome: "accepted" });
    card.status = "running";
    card.activeRunId = runId;
    card.activeRunStartedAt = at;
    return { ...thread, runId, parent };
  }

  function reply(thread: ReturnType<typeof start>, at: string, phase: "commentary" | "final_answer", text: string) {
    const { card, runId } = thread;
    const id = `answer-${card.id}`;
    append(thread, at, {
      type: "item.completed", runId, engineLocator: null,
      item: item(card.id, runId, id, at, { type: "assistant_message", messageId: id, phase, text, streaming: false }),
    });
    card.latestAnswerExcerpt = text;
  }

  function finish(worker: ReturnType<typeof start>, at: string, outcome: "completed" | "failed", summary: string) {
    const { card, runId, parent } = worker;
    if (outcome === "completed") reply(worker, at, "final_answer", summary);
    else card.latestRunReason = summary;
    append(worker, at, { type: "run.finished", runId, outcome, ...(outcome === "failed" && { reason: summary }) });
    delete card.activeRunId;
    delete card.activeRunStartedAt;
    card.status = outcome === "completed" ? "idle" : "failed";
    card.latestRunOutcome = outcome;
    card.latestRunCompletedAt = at;
    if (parent) append(parent, at, {
      type: "child.reported", childThreadId: card.id, childRunId: runId, status: outcome,
      summary, childCursor: { epoch: card.epoch, seq: card.appliedSeq },
    });
  }

  const lead = start("t-atlas", "Atlas release", "Prepare the Atlas release. Check the package, links, rollout and browser behavior.", ago(360));
  start("t-atlas-build", "Build package", "Build the offline package for Atlas.", ago(340), { parent: lead });
  const rollout = start("t-atlas-rollout", "Pick rollout", "Confirm who should receive the first build.", ago(320), { parent: lead });
  const links = start("t-atlas-links", "Check links", "Check the links in the release notes.", ago(300), { parent: lead });
  // Workers cannot delegate again. A separately launched thread can own its own worker.
  const qa = start("t-atlas-qa", "Browser QA", "Check keyboard navigation and page layout.", ago(280), { launcher: lead });
  const tabs = start("t-atlas-tabs", "Tab order", "Verify keyboard focus through the search form.", ago(260), { parent: qa });
  lead.card.children = { total: 3, running: 2, needsYou: 1, done: 0, failed: 1 };
  qa.card.children = { total: 1, running: 0, needsYou: 0, done: 1, failed: 0 };

  const decision = { kind: "decision" as const, requestId: "atlas-audience", summary: "Who should receive the first build?" };
  rollout.card.status = "needs_you";
  rollout.card.needsYou = decision;
  rollout.card.openAsks = 1;
  append(rollout, ago(120), {
    type: "request.opened", ...decision, runId: rollout.runId, itemId: null,
    options: [
      { id: "team", label: "Team", consequence: "Limit the preview to the release team." },
      { id: "beta", label: "Beta", consequence: "Include all beta testers." },
    ],
  });

  finish(links, ago(90), "failed", "The migration guide link returned 404.");
  finish(tabs, ago(45), "completed", "Tab moves from Search to Filters to Apply. Shift+Tab reverses the order.");
  reply(lead, ago(15), "commentary", "The package is building. The migration guide link returned 404, and the rollout team needs a choice of audience.");

  return {
    epoch: "demo", bots: [], threads,
    forgePullRequests: { cwd, host: "forge.example.invalid", repository: "demo/atlas", items: [] },
    projects: [{
      id: projectId, title: "Atlas", workspaceRoot: cwd, defaultModelSelection: null, scripts: [],
      createdAt: ago(600), updatedAt: ago(600), deletedAt: null,
    }],
  };
}
