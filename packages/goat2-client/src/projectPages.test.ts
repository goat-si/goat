import { describe, expect, it } from "vitest";
import type { ProjectCardPage } from "@goat2/contracts-rs";
import { ProjectCardPager, type ProjectPageAnswer } from "./projectPages.ts";

describe("ProjectCardPager fleet list pages", () => {
  const remote = { nodeId: "node-100" };
  const card = (id: string, nodeId = remote.nodeId) =>
    ({ id, machine: { nodeId, name: nodeId } }) as ProjectPageAnswer["cards"][number];
  const page = (before: string | null, totalCount: number, remaining: number): ProjectCardPage =>
    ({ projectId: null, ...remote, before, totalCount, remaining });

  it("invalidates obsolete in-flight list reads across clearList() and reset()", async () => {
    const resolvers: Array<{ resolve: (answer: ProjectPageAnswer) => void; reject: (err: Error) => void }> = [];
    const accepted: string[] = [];
    const pager = new ProjectCardPager(
      () => new Promise<ProjectPageAnswer>((resolve, reject) => { resolvers.push({ resolve, reject }); }),
      (cards) => { for (const c of cards) accepted.push(c.id); },
    );
    pager.replace([{ projectId: "p", before: "x", totalCount: 10, remaining: 5 }]);
    pager.setFleetListSupport(true);

    // Scenario A: start A, clearList(), restart identical A -> must issue 2nd read and ignore A #1.
    const first = pager.list({ nodeId: "node-100" });
    expect(resolvers).toHaveLength(1);
    pager.clearList();
    const second = pager.list({ nodeId: "node-100" });
    expect(resolvers).toHaveLength(2);
    resolvers[0]!.resolve({ cards: [card("stale-card")], pages: [page(null, 1, 0)] });
    await expect(first).resolves.toBe(false);
    expect(accepted).toEqual([]);

    resolvers[1]!.resolve({ cards: [card("fresh-card")], pages: [page("cur-2", 10, 5)] });
    await expect(second).resolves.toBe(true);
    expect(accepted).toEqual(["fresh-card"]);

    // Scenario B: start A, reset(), replace(), setFleetListSupport(true), restart identical A,
    // resolve new read successfully, then reject old read -> fresh window stays intact!
    const oldRun = pager.list({ nodeId: "node-100" });
    expect(resolvers).toHaveLength(3);
    pager.reset();
    expect(pager.fleetListSupported).toBe(false);
    pager.replace([{ projectId: "p", before: "x", totalCount: 10, remaining: 5 }]);
    pager.setFleetListSupport(true);
    const newRun = pager.list({ nodeId: "node-100" });
    expect(resolvers).toHaveLength(4);
    resolvers[3]!.resolve({
      cards: [card("newest-card")], pages: [{ ...page("cur-3", 25, 15), omittedCount: 4 }],
    });
    await expect(newRun).resolves.toBe(true);
    resolvers[2]!.reject(new Error("old transport closed"));
    await expect(oldRun).resolves.toBe(false);
    expect(pager.getListSnapshot()).toMatchObject({
      totalCount: 25,
      remaining: 15,
      omittedCount: 4,
      partial: true,
      loading: false,
      failed: false,
      request: { kind: "list", nodeId: "node-100", before: "cur-3" },
    });
  });

  it("rejects malformed list responses before accepting cards and preserves prior valid window", async () => {
    const answers: ProjectPageAnswer[] = [];
    const accepted: string[] = [];
    const pager = new ProjectCardPager(async () => answers.shift()!, (cards) => {
      for (const c of cards) accepted.push(c.id);
    });
    pager.replace([{ projectId: "p", before: "x", totalCount: 10, remaining: 5 }]);
    pager.setFleetListSupport(true);

    const reject = async (answer: ProjectPageAnswer, query: Parameters<typeof pager.list>[0] = remote) => {
      answers.push(answer);
      await expect(pager.list(query)).resolves.toBe(false);
      expect(accepted).toEqual([]);
    };
    await reject({ cards: [card("no-cursor")], pages: [page(null, 10, 1)] });
    expect(pager.getListSnapshot()?.failed).toBe(true);
    await reject({ cards: [card("missing-page")], pages: [] });
    await reject({
      cards: [card("wrong-node", "node-999")], pages: [{ ...page(null, 1, 0), nodeId: "node-999" }],
    });
    await reject({
      cards: [card("foreign-card", "node-096")], pages: [{ ...page(null, 1, 0), nodeId: "node-095" }],
    }, { nodeId: "node-095" });
    await reject({
      cards: [card("remote-in-local", "node-095")], pages: [{ projectId: null, before: null, totalCount: 1, remaining: 0 }],
    }, { localOnly: true });
    await reject({ cards: [], pages: [page("cur-empty", 1, 1)] });
    await reject({ cards: [card("dup"), card("dup")], pages: [page(null, 2, 0)] });
    await reject({ cards: [card("c1"), card("c2")], pages: [page(null, 2, 0)] }, { ...remote, limit: 1 });

    // Valid first page, then malformed non-advancing cursor on page 2 preserves page 1 window.
    answers.push({ cards: [card("good-1")], pages: [page("cur-1", 10, 5)] });
    await expect(pager.list({ nodeId: "node-100" })).resolves.toBe(true);
    expect(accepted).toEqual(["good-1"]);

    answers.push({ cards: [card("bad-loop")], pages: [page("cur-1", 10, 5)] });
    await expect(pager.moreListResults()).resolves.toBe(false);
    expect(accepted).toEqual(["good-1"]);
    expect(pager.getListSnapshot()).toMatchObject({
      totalCount: 10,
      remaining: 5,
      failed: true,
      loading: false,
      request: { kind: "list", nodeId: "node-100", before: "cur-1" },
    });
  });
});
