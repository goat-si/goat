import { describe, expect, it, vi } from "vitest";
import type { ClientFrame, CodexCatalog, CodexCatalogThread, CodexImportReport } from "@goat2/contracts-rs";
import type { CommandResult } from "../host/wire.ts";
import { createCodexImport, IMPORT_BATCH, importGroups, type ImportClient } from "./codexImport.ts";

const thread = (n: number, extra: Partial<CodexCatalogThread> = {}): CodexCatalogThread =>
  ({ id: "s" + n, title: "T" + n, projectKey: "a", archived: false, updatedAt: "2026-12-20T00:00:00Z", sizeBytes: 1, ...extra });
const catalog = (threads: CodexCatalogThread[], next: CodexCatalog["next"] = null): CodexCatalog => ({
  homeFound: true, threads, next, alreadyImported: 0, recentlyDeleted: 0,
  projects: [{ key: "b", title: "Beta", folder: "/b", exists: true, projectId: null }, { key: "a", title: "Alpha", folder: "/a", exists: true, projectId: null }],
  leftOut: { subagents: 0, automated: 0, otherApps: 0, inGoat: 0, unreadable: 0 },
});
const report = (patch: Partial<CodexImportReport>): CodexImportReport =>
  ({ imported: 0, alreadyPresent: 0, projectsCreated: 0, runsImported: 0, itemsImported: 0, itemsSkipped: 0, problems: [], notReached: [], ...patch });
const ok = (value: object) => ({ type: "command_result", reqId: "r", ok: true, value }) as unknown as CommandResult;
const refused = (reason: string, retryable = false) =>
  ({ type: "command_result", reqId: "r", ok: false, error: { code: "unavailable", reason, message: reason, retryable } }) as unknown as CommandResult;

type Sent = { body: ClientFrame; key: string; timeoutMs: number | undefined };
function setup(answers: Array<CommandResult | Error>, machine: { nodeId: string; name: string } | null = null) {
  const sent: Sent[] = [];
  const command = vi.fn(async (body: unknown, key: string, options?: { timeoutMs?: number }) => {
    sent.push({ body: body as ClientFrame, key, timeoutMs: options?.timeoutMs });
    const answer = answers.shift();
    if (!answer) throw new Error("no answer");
    if (answer instanceof Error) throw answer;
    return answer;
  });
  let id = 0;
  return { sent, job: createCodexImport({ command } as unknown as ImportClient, machine, () => "k" + ++id) };
}

describe("createCodexImport", () => {
  it("picks active conversations first and leaves hidden archived ones out", async () => {
    const { job, sent } = setup([ok({ codexCatalog: catalog([thread(1), thread(2, { archived: true })]) }), ok({ codexImport: report({ imported: 1 }) })]);
    await job.load();
    job.pick(["s2"], true);
    await job.run();
    expect(sent[1]?.body).toMatchObject({ type: "import_codex_threads", threadIds: ["s1"] });
    expect(job.getState()).toMatchObject({ phase: "done", stopped: false, totals: { imported: 1 } });
  });

  it("sends at most fifty at a time, then what the host did not reach", async () => {
    const all = Array.from({ length: IMPORT_BATCH + 5 }, (_, n) => thread(n));
    const { job, sent } = setup([
      ok({ codexCatalog: catalog(all) }),
      ok({ codexImport: report({ imported: 48, notReached: ["s48", "s49"] }) }),
      ok({ codexImport: report({ imported: 6, problems: [{ id: "s50", reason: "in_use" }] }) }),
    ]);
    await job.load();
    await job.run();
    const batches = sent.slice(1).map((s) => (s.body as Extract<ClientFrame, { type: "import_codex_threads" }>).threadIds);
    expect(batches.map((b) => b.length)).toEqual([50, 7]);
    expect(batches[1]?.slice(0, 3)).toEqual(["s48", "s49", "s50"]);
    expect(job.getState().totals.imported).toBe(54);
    expect([...job.getState().totals.problems]).toEqual([["in_use", 1]]);
    expect(job.getState().progress).toEqual({ done: 55, total: 55 });
  });

  it("asks again with the same key after a lost answer", async () => {
    const { job, sent } = setup([ok({ codexCatalog: catalog([thread(1)]) }), new Error("lost"), ok({ codexImport: report({ imported: 1 }) })]);
    await job.load();
    await job.run();
    expect(sent[1]?.key).toBe(sent[2]?.key);
    expect(job.getState().phase).toBe("done");
  });

  it("stops instead of asking forever when a batch handles nothing", async () => {
    const { job, sent } = setup([ok({ codexCatalog: catalog([thread(1)]) }), ok({ codexImport: report({ notReached: ["s1"] }) })]);
    await job.load();
    await job.run();
    expect(job.getState().phase).toBe("failed");
    expect(sent).toHaveLength(2);
  });

  it("ends after the running batch when the person stops it", async () => {
    const all = Array.from({ length: 60 }, (_, n) => thread(n));
    const { job, sent } = setup([ok({ codexCatalog: catalog(all) }), ok({ codexImport: report({ imported: 50 }) })]);
    await job.load();
    const running = job.run();
    job.stop();
    await running;
    expect(sent).toHaveLength(2);
    expect(job.getState()).toMatchObject({ phase: "done", stopped: true, totals: { imported: 50 } });
  });

  it("names the machine, waits longer than a normal command, and pages by the host's cursor", async () => {
    const machine = { nodeId: "n1", name: "studio" };
    const next = { updatedAt: "2026-01-01T00:00:00Z", id: "s1" };
    const { job, sent } = setup([ok({ codexCatalog: catalog([thread(1)], next) }), ok({ codexCatalog: catalog([thread(1), thread(2)]) })], machine);
    await job.load();
    await job.loadOlder();
    expect(sent[0]).toMatchObject({ body: { type: "list_codex_threads", machine }, timeoutMs: 60_000 });
    expect(sent[1]?.body).toMatchObject({ before: next, machine });
    expect(job.getState().threads.map((t) => t.id)).toEqual(["s1", "s2"]);
  });

  it("keeps the list and says so when older conversations cannot be read", async () => {
    const next = { updatedAt: "2026-01-01T00:00:00Z", id: "s1" };
    const { job } = setup([ok({ codexCatalog: catalog([thread(1)], next) }), new Error("lost"), ok({ codexCatalog: catalog([thread(2)]) })]);
    await job.load();
    await job.loadOlder();
    expect(job.getState()).toMatchObject({ phase: "choose", olderFailed: true, loadingOlder: false });
    await job.loadOlder();
    expect(job.getState()).toMatchObject({ olderFailed: false });
    expect(job.getState().threads.map((t) => t.id)).toEqual(["s1", "s2"]);
  });

  it("forgets a failed import when the list is read again", async () => {
    const { job } = setup([ok({ codexCatalog: catalog([thread(1)]) }), refused("not_allowed"), refused("remote_outdated")]);
    await job.load();
    await job.run();
    expect(job.getState()).toMatchObject({ phase: "failed", progress: { done: 0, total: 1 } });
    await job.load();
    expect(job.getState()).toMatchObject({ phase: "failed", error: "remote_outdated", progress: { done: 0, total: 0 } });
  });

  it("keeps the host's reason when the list is refused", async () => {
    const { job } = setup([refused("remote_outdated")]);
    await job.load();
    expect(job.getState()).toMatchObject({ phase: "failed", error: "remote_outdated" });
  });
});

describe("importGroups", () => {
  it("sorts projects by name with conversations without one last", () => {
    const { projects } = catalog([]);
    const groups = importGroups({
      threads: [thread(1, { projectKey: null }), thread(2, { projectKey: "b" }), thread(3), thread(4, { archived: true })],
      projects: new Map(projects.map((p) => [p.key, p])), showArchived: false,
    });
    expect(groups.map((g) => [g.project?.title ?? null, g.threads.map((t) => t.id)])).toEqual([["Alpha", ["s3"]], ["Beta", ["s2"]], [null, ["s1"]]]);
  });
});
