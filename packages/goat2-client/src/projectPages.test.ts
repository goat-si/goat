import { describe, expect, it } from "vitest";
import type { ProjectCardPage, ProjectCardRequest } from "@goat2/contracts-rs";
import { ProjectCardPager, type ProjectPageAnswer } from "./projectPages.ts";

const launch = (overrides: Partial<ProjectCardPage> = {}): ProjectCardPage => ({
  projectId: null, before: "cursor-1", totalCount: 1344, remaining: 1334, parentThreadId: "launcher", ...overrides,
});

describe("ProjectCardPager launch pages", () => {
  it("counts a launcher's unsent threads and pages them with a children read", async () => {
    const requests: ProjectCardRequest[] = [];
    const pager = new ProjectCardPager(async (request): Promise<ProjectPageAnswer> => {
      requests.push(request);
      return { cards: [], pages: [launch({ before: "cursor-2", remaining: 1309 })] };
    }, () => undefined);
    pager.replace([launch(), { projectId: "p", before: "x", totalCount: 30, remaining: 20 }]);
    expect(pager.launchPage("launcher")?.totalCount).toBe(1344);
    expect(pager.launchPage("launcher", "peer")).toBeUndefined();
    expect(pager.launchPage("other")).toBeUndefined();
    await expect(pager.nextChildren("launcher")).resolves.toBe(true);
    expect(requests).toEqual([{ kind: "children", parentThreadId: "launcher", before: "cursor-1" }]);
    expect(pager.launchPage("launcher")).toMatchObject({ before: "cursor-2", remaining: 1309, loading: false });
    // The project window of the same machine is a different scope and stays as it was.
    expect(pager.getSnapshot().find((page) => page.projectId === "p")?.remaining).toBe(20);
  });

  it("names the machine of a remote launcher and never pages a launch page as a project", async () => {
    const requests: ProjectCardRequest[] = [];
    const pager = new ProjectCardPager(async (request): Promise<ProjectPageAnswer> => {
      requests.push(request);
      return { cards: [], pages: [launch({ nodeId: "peer", before: null, remaining: 0 })] };
    }, () => undefined);
    pager.replace([launch({ nodeId: "peer" })], "peer");
    await expect(pager.next(launch({ nodeId: "peer" }))).resolves.toBe(false);
    await expect(pager.nextChildren("launcher", "peer")).resolves.toBe(true);
    expect(requests).toEqual([{ kind: "children", parentThreadId: "launcher", nodeId: "peer", before: "cursor-1" }]);
    await expect(pager.nextChildren("launcher", "peer")).resolves.toBe(false);
  });
  it("keeps launch pages out of the project snapshot, so project readers never page them", async () => {
    const pager = new ProjectCardPager(async () => ({ cards: [], pages: [launch({ before: "cursor-2", remaining: 5 })] }), () => undefined);
    const project = { projectId: "p", before: "x", totalCount: 30, remaining: 20 };
    pager.replace([project, launch()]);
    expect(pager.getSnapshot().map((page) => page.projectId)).toEqual(["p"]);
    expect(pager.getLaunchSnapshot().map((page) => page.parentThreadId)).toEqual(["launcher"]);
    expect(pager.partial).toBe(true);
    const projects = pager.getSnapshot();
    await pager.nextChildren("launcher");
    expect(pager.getSnapshot()).toBe(projects);
    expect(pager.launchPage("launcher")?.remaining).toBe(5);
  });
});

describe("ProjectCardPager fleet list pages (100-machine scale)", () => {
  it("pages all threads and per-machine threads across 100 machines without mutating project or launch snapshots", async () => {
    const requests: ProjectCardRequest[] = [];
    const accepted: string[] = [];
    const makeCard = (nodeId: string, id: string) => ({
      id,
      machine: { nodeId, name: nodeId },
    }) as unknown as ProjectPageAnswer["cards"][number];

    let call = 0;
    const pager = new ProjectCardPager(async (request): Promise<ProjectPageAnswer> => {
      requests.push(request);
      call += 1;
      if (call === 1) {
        return {
          cards: [makeCard("node-100", "m100-t0199")],
          pages: [{ projectId: null, nodeId: "node-100", before: "cur-1", totalCount: 200, remaining: 150 }],
        };
      }
      return {
        cards: [makeCard("node-100", "m100-t0000")],
        pages: [{ projectId: null, nodeId: "node-100", before: null, totalCount: 200, remaining: 0 }],
      };
    }, (cards) => {
      for (const c of cards) accepted.push(`${c.machine?.nodeId}:${c.id}`);
    });

    const project = { projectId: "p", before: "x", totalCount: 200, remaining: 190 };
    pager.replace([project]);
    // Without explicit fleetThreadPages capability, list() refuses without sending a frame.
    expect(pager.fleetListSupported).toBe(false);
    await expect(pager.list({ nodeId: "node-100", status: "all", limit: 50 })).resolves.toBe(false);
    expect(requests).toHaveLength(0);

    pager.setFleetListSupport(true);
    expect(pager.fleetListSupported).toBe(true);
    const projectsBefore = pager.getSnapshot();
    const launchesBefore = pager.getLaunchSnapshot();

    await expect(pager.list({ nodeId: "node-100", status: "all", limit: 50 })).resolves.toBe(true);
    expect(requests[0]).toEqual({ kind: "list", nodeId: "node-100", status: "all", limit: 50 });
    expect(pager.getListSnapshot()).toMatchObject({
      totalCount: 200,
      remaining: 150,
      omittedCount: 0,
      partial: false,
      loading: false,
      failed: false,
      request: { kind: "list", nodeId: "node-100", status: "all", limit: 50, before: "cur-1" },
    });
    expect(pager.getSnapshot()).toBe(projectsBefore);
    expect(pager.getLaunchSnapshot()).toBe(launchesBefore);

    await expect(pager.moreListResults()).resolves.toBe(true);
    expect(requests[1]).toEqual({ kind: "list", nodeId: "node-100", status: "all", limit: 50, before: "cur-1" });
    expect(pager.getListSnapshot()).toMatchObject({ totalCount: 200, remaining: 0, omittedCount: 0, partial: false, loading: false, failed: false });
    await expect(pager.moreListResults()).resolves.toBe(false);
    expect(accepted).toEqual(["node-100:m100-t0199", "node-100:m100-t0000"]);

    pager.clearList();
    expect(pager.getListSnapshot()).toBeNull();

    // Disconnect clears fleetListSupported until re-negotiated.
    pager.disconnect();
    expect(pager.fleetListSupported).toBe(false);
  });

  it("invalidates obsolete in-flight list reads across clearList() and reset()", async () => {
    const resolvers: Array<{
      resolve: (answer: ProjectPageAnswer) => void;
      reject: (err: Error) => void;
    }> = [];
    const accepted: string[] = [];
    const pager = new ProjectCardPager(
      () =>
        new Promise<ProjectPageAnswer>((resolve, reject) => {
          resolvers.push({ resolve, reject });
        }),
      (cards) => {
        for (const c of cards) accepted.push(c.id);
      },
    );
    pager.replace([{ projectId: "p", before: "x", totalCount: 10, remaining: 5 }]);
    pager.setFleetListSupport(true);

    // Scenario A: start A, clearList(), restart identical A -> must issue 2nd read and ignore A #1.
    const first = pager.list({ nodeId: "node-100" });
    expect(resolvers).toHaveLength(1);
    pager.clearList();
    const second = pager.list({ nodeId: "node-100" });
    expect(resolvers).toHaveLength(2);
    resolvers[0]!.resolve({
      cards: [{ id: "stale-card", machine: { nodeId: "node-100", name: "M100" } } as ProjectPageAnswer["cards"][number]],
      pages: [{ projectId: null, nodeId: "node-100", before: null, totalCount: 1, remaining: 0 }],
    });
    await expect(first).resolves.toBe(false);
    expect(accepted).toEqual([]);

    resolvers[1]!.resolve({
      cards: [{ id: "fresh-card", machine: { nodeId: "node-100", name: "M100" } } as ProjectPageAnswer["cards"][number]],
      pages: [{ projectId: null, nodeId: "node-100", before: "cur-2", totalCount: 10, remaining: 5 }],
    });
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
      cards: [{ id: "newest-card", machine: { nodeId: "node-100", name: "M100" } } as ProjectPageAnswer["cards"][number]],
      pages: [{ projectId: null, nodeId: "node-100", before: "cur-3", totalCount: 25, remaining: 15, omittedCount: 4 }],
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

    // 1. remaining > 0 with null before cursor must fail without accepting cards.
    answers.push({
      cards: [{ id: "bad-1", machine: { nodeId: "node-100", name: "M100" } } as ProjectPageAnswer["cards"][number]],
      pages: [{ projectId: null, nodeId: "node-100", before: null, totalCount: 10, remaining: 1 }],
    });
    await expect(pager.list({ nodeId: "node-100" })).resolves.toBe(false);
    expect(accepted).toEqual([]);
    expect(pager.getListSnapshot()?.failed).toBe(true);

    // 2. Empty pages array, wrong page nodeId, wrong card machine, localOnly remote card, empty
    //    nonterminal page, duplicate card, and cards exceeding limit must all fail before accept.
    answers.push({ cards: [{ id: "bad-2", machine: { nodeId: "node-100", name: "M100" } } as ProjectPageAnswer["cards"][number]], pages: [] });
    await expect(pager.list({ nodeId: "node-100" })).resolves.toBe(false);
    answers.push({
      cards: [{ id: "bad-3", machine: { nodeId: "node-999", name: "M999" } } as ProjectPageAnswer["cards"][number]],
      pages: [{ projectId: null, nodeId: "node-999", before: null, totalCount: 1, remaining: 0 }],
    });
    await expect(pager.list({ nodeId: "node-100" })).resolves.toBe(false);
    // Matching page header but foreign card owner (node-096 in node-095 request):
    answers.push({
      cards: [{ id: "foreign-card", machine: { nodeId: "node-096", name: "M96" } } as ProjectPageAnswer["cards"][number]],
      pages: [{ projectId: null, nodeId: "node-095", before: null, totalCount: 1, remaining: 0 }],
    });
    await expect(pager.list({ nodeId: "node-095" })).resolves.toBe(false);
    // Remote card returned in localOnly request:
    answers.push({
      cards: [{ id: "remote-in-local", machine: { nodeId: "node-095", name: "M95" } } as ProjectPageAnswer["cards"][number]],
      pages: [{ projectId: null, before: null, totalCount: 1, remaining: 0 }],
    });
    await expect(pager.list({ localOnly: true })).resolves.toBe(false);
    // Empty nonterminal page (0 cards with remaining: 1 and a cursor):
    answers.push({
      cards: [],
      pages: [{ projectId: null, nodeId: "node-100", before: "cur-empty", totalCount: 1, remaining: 1 }],
    });
    await expect(pager.list({ nodeId: "node-100" })).resolves.toBe(false);
    // Duplicate card IDs in one page:
    answers.push({
      cards: [
        { id: "dup", machine: { nodeId: "node-100", name: "M100" } } as ProjectPageAnswer["cards"][number],
        { id: "dup", machine: { nodeId: "node-100", name: "M100" } } as ProjectPageAnswer["cards"][number],
      ],
      pages: [{ projectId: null, nodeId: "node-100", before: null, totalCount: 2, remaining: 0 }],
    });
    await expect(pager.list({ nodeId: "node-100" })).resolves.toBe(false);
    // Card count exceeding requested limit:
    answers.push({
      cards: [
        { id: "c1", machine: { nodeId: "node-100", name: "M100" } } as ProjectPageAnswer["cards"][number],
        { id: "c2", machine: { nodeId: "node-100", name: "M100" } } as ProjectPageAnswer["cards"][number],
      ],
      pages: [{ projectId: null, nodeId: "node-100", before: null, totalCount: 2, remaining: 0 }],
    });
    await expect(pager.list({ nodeId: "node-100", limit: 1 })).resolves.toBe(false);
    expect(accepted).toEqual([]);

    // 3. Valid first page, then malformed non-advancing cursor on page 2 preserves page 1 window.
    answers.push({
      cards: [{ id: "good-1", machine: { nodeId: "node-100", name: "M100" } } as ProjectPageAnswer["cards"][number]],
      pages: [{ projectId: null, nodeId: "node-100", before: "cur-1", totalCount: 10, remaining: 5 }],
    });
    await expect(pager.list({ nodeId: "node-100" })).resolves.toBe(true);
    expect(accepted).toEqual(["good-1"]);

    answers.push({
      cards: [{ id: "bad-loop", machine: { nodeId: "node-100", name: "M100" } } as ProjectPageAnswer["cards"][number]],
      pages: [{ projectId: null, nodeId: "node-100", before: "cur-1", totalCount: 10, remaining: 5 }],
    });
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
