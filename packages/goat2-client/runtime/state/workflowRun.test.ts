import type { WorkflowAgentSnapshot, WorkflowRunSnapshot } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";

import { cleanWorkflowFailure } from "./workflowFailure.ts";
import { projectWorkflowRun, workflowStoppedCount } from "./workflowRun.ts";

const counts = (part: Partial<WorkflowRunSnapshot["unphasedCounts"]> = {}) => ({ total: 0, queued: 0, running: 0, completed: 0, failed: 0, ...part });
const agent = (index: number, state: string, phaseIndex?: number, extra: Partial<WorkflowAgentSnapshot> = {}): WorkflowAgentSnapshot => ({
  index, label: `agent ${index}`, state, ...(phaseIndex === undefined ? {} : { phaseIndex }), ...extra,
});
const run = (extra: Partial<WorkflowRunSnapshot> = {}): WorkflowRunSnapshot => ({
  taskId: "task", status: "running", phases: [], agents: [], unphasedCounts: counts(), ...extra,
});

describe("projectWorkflowRun", () => {
  it("orders agents failed, running, queued, completed, stopped and then by start", () => {
    const view = projectWorkflowRun(run({
      phases: [{ index: 7, title: "Only", counts: counts({ total: 6, queued: 1, running: 1, completed: 2, failed: 1 }) }],
      agents: [agent(5, "stopped", 7), agent(4, "completed", 7), agent(0, "completed", 7), agent(3, "queued", 7), agent(1, "running", 7), agent(2, "failed", 7)],
    }));
    expect(view.phases[0]!.agents.map((row) => row.index)).toEqual([2, 1, 3, 0, 4, 5]);
  });

  it("counts a stopped agent in the total only, never as failed", () => {
    const view = projectWorkflowRun(run({
      phases: [{ index: 0, title: "Read", counts: counts({ total: 3, completed: 1 }) }],
      agents: [agent(0, "completed", 0), agent(1, "stopped", 0), agent(2, "stopped", 0)],
    }));
    expect(view.counts.failed).toBe(0);
    expect(workflowStoppedCount(view.counts)).toBe(2);
    expect(view.phases[0]!.state).toBe("completed");
  });

  it("shows no agent at work once the run ended", () => {
    const view = projectWorkflowRun(run({
      status: "cancelled",
      phases: [{ index: 0, title: "Read", counts: counts({ total: 2, running: 1, completed: 1 }) }, { index: 1, title: "Write", counts: counts({ total: 1, queued: 1 }) }],
      agents: [agent(0, "running", 0), agent(1, "completed", 0), agent(2, "queued", 1)],
      resumableRunId: "wf_1",
    }));
    expect(view).toMatchObject({ status: "stopped", isActive: false, nextPhase: null, resumableRunId: "wf_1" });
    expect(view.phases.flatMap((phase) => phase.agents.map((row) => row.state))).toEqual(["completed", "stopped", "stopped"]);
    expect(view.phases.map((phase) => phase.state)).toEqual(["stopped", "stopped"]);
    expect(view.counts).toEqual(counts({ total: 3, completed: 1 }));
  });

  it("takes waiting and an early end from the task, since the snapshot cannot say it", () => {
    expect(projectWorkflowRun(run(), "waiting")).toMatchObject({ status: "waiting", isActive: true });
    expect(projectWorkflowRun(run(), "interrupted")).toMatchObject({ status: "interrupted", isActive: false });
  });

  it("names the phase that comes next, and offers to resume only what ended early", () => {
    const phases = [
      { index: 0, title: "Read", counts: counts({ total: 1, running: 1 }) },
      { index: 1, title: "Check", counts: counts({ total: 4, queued: 4 }) },
      { index: 2, title: "Report", counts: counts() },
    ];
    expect(projectWorkflowRun(run({ phases })).nextPhase).toMatchObject({ title: "Check", position: 2 });
    expect(projectWorkflowRun(run({ phases, status: "completed", resumableRunId: "wf" })).resumableRunId).toBeNull();
    expect(projectWorkflowRun(run({ phases, status: "interrupted", resumableRunId: " " })).resumableRunId).toBeNull();
  });

  it("keeps agents of no listed phase in a group of their own, outside the phase count", () => {
    const view = projectWorkflowRun(run({
      phases: [{ index: 0, title: "Read", counts: counts({ total: 1, completed: 1 }) }],
      agents: [agent(0, "completed", 0), agent(1, "running", 9)],
      unphasedCounts: counts({ total: 1, running: 1 }),
    }));
    expect(view.phaseCount).toBe(1);
    expect(view.phases.at(-1)).toMatchObject({ index: null, title: null, state: "running" });
    expect(view.phases.at(-1)!.agents.map((row) => row.index)).toEqual([1]);
  });

  it("shows a state of a newer host as unknown instead of failing", () => {
    expect(projectWorkflowRun(run({ agents: [agent(0, "paused")], unphasedCounts: counts({ total: 1 }) })).phases[0]!.agents[0]!.state).toBe("unknown");
  });
});

describe("cleanWorkflowFailure", () => {
  it.each([
    ["exit 1", "exit 1"],
    ["\u001b[31mError: no such file\u001b[0m\n    at read (fs.js:10:3)", "Error: no such file"],
    ["Traceback (most recent call last):\n  File \"a.py\", line 3, in run\n    boom()\nValueError: bad input", "ValueError: bad input"],
    ["Error: timed out at Object.run (/a/b.js:1:2) at next (/a/c.js:3:4)", "Error: timed out"],
    ["Meet me at noon", "Meet me at noon"],
    ["   at a (b.js:1:2)\n   at c (d.js:3:4)", null],
    [" \n\t\n", null],
  ])("%j", (raw, clean) => {
    expect(cleanWorkflowFailure(raw)).toBe(clean);
  });

  it("cuts a long line and never splits a character", () => {
    const long = cleanWorkflowFailure("😀".repeat(500))!;
    expect([...long]).toHaveLength(160);
    expect(long.endsWith("😀…")).toBe(true);
  });
});
