// Verification scene "orchestration" (P15-6, ?fake=orchestration): a lead thread on this machine whose spawn grouped it
// with workers here, on Studio Mac and on Build Box (one thread group across three machines), and a person's "Reviews"
// section in another project. The Live Orchestration Board and the sidebar's thread group sections are checked and
// photographed on it (features/orchestration tests, PR evidence).
import type { ThreadCard, ThreadGroup } from "@goat2/contracts-rs";
import { blankCard, line, type FakeWorld } from "./fakeHost.ts";
import { DEMO_NOW } from "./demoWorld.ts";

export const ORCHESTRATION_LEAD = "t-orch-lead";
export const ORCHESTRATION_MACHINES = {
  studio: { nodeId: "peer-studio", name: "Studio Mac" },
  build: { nodeId: "peer-buildbox", name: "Build Box" },
} as const;

const ago = (seconds: number) => new Date(DEMO_NOW.getTime() - seconds * 1000).toISOString();

/** Adds the scene's threads to `w` and returns the groups its host keeps. */
export function withOrchestration(w: FakeWorld): ThreadGroup[] {
  const add = (id: string, kind: ThreadCard["kind"], title: string, o: Partial<ThreadCard>, parent: string | null = null) => {
    const card: ThreadCard = {
      ...blankCard(id, kind, title, o.updatedAt ?? ago(90), { botId: null, parent: parent ? { threadId: parent, byItemId: "spawn-" + id } : null, model: "gpt-6.1-sol", cwd: "~/Developer/opencodex", projectId: "opencodex" }),
      ...o,
      appliedSeq: 1,
    };
    w.threads[id] = { card, lines: [line(1, card.updatedAt, { type: "thread.created", kind: card.kind, title: card.title, projectId: card.projectId, botId: card.botId, parent: card.parent, engine: card.engine, followUpMode: card.followUpMode })] };
  };
  const usage = (usedTokens: number, amount: number) => ({ usedTokens, maxTokens: 400_000, cost: { amount, currency: "USD" } });
  add(ORCHESTRATION_LEAD, "user", "Ship thread groups across the fleet", {
    status: "running", activeRunId: "run-orch-lead", updatedAt: ago(20), children: { running: 2, total: 3 },
    latestAnswerExcerpt: "Three workers are on it.", contextUsage: usage(182_400, 1.84),
    pullRequests: [{ host: "github.com", repository: "goat-si/goat", number: 5571, url: "https://github.com/goat-si/goat/pull/5571", state: "open", title: "P15-6: thread groups and the orchestration board", headBranch: "goat2_p15_6_thread_groups", baseBranch: "goat2", isDraft: false }],
  });
  add("t-orch-store", "worker", "Store and spawn rollback", {
    status: "idle", updatedAt: ago(600), latestAnswerExcerpt: "13 store tests pass.", contextUsage: usage(96_200, 0.71),
  }, ORCHESTRATION_LEAD);
  add("t-orch-board", "worker", "Board and sidebar sections", {
    status: "needs_you", updatedAt: ago(45), machine: ORCHESTRATION_MACHINES.studio,
    needsYou: { kind: "decision", summary: "Show remote members first or this machine first?" }, contextUsage: usage(140_900, 1.12),
  }, ORCHESTRATION_LEAD);
  add("t-orch-ci", "worker", "Fast CI on the branch", {
    status: "running", activeRunId: "run-orch-ci", updatedAt: ago(10), machine: ORCHESTRATION_MACHINES.build, contextUsage: usage(38_700, 0.29),
  }, ORCHESTRATION_LEAD);
  const at = ago(3600);
  return [
    {
      groupId: "tg-rollout", title: "Thread groups rollout", ownerMachine: "local", projectId: "opencodex", createdBy: ORCHESTRATION_LEAD,
      rollbackOnEmpty: true, position: 0, revision: 4, createdAt: at, updatedAt: ago(30),
      members: [
        { machineId: "local", threadId: ORCHESTRATION_LEAD, role: "parent" },
        { machineId: "local", threadId: "t-orch-store", role: "child" },
        { machineId: ORCHESTRATION_MACHINES.studio.nodeId, threadId: "t-orch-board", role: "child" },
        { machineId: ORCHESTRATION_MACHINES.build.nodeId, threadId: "t-orch-ci", role: "child" },
      ],
    },
    {
      groupId: "tg-reviews", title: "Reviews", ownerMachine: "local", createdBy: "person", rollbackOnEmpty: false, position: 1, revision: 2,
      createdAt: at, updatedAt: at, members: [{ machineId: "local", threadId: "t-billing", role: "member" }],
    },
  ];
}
