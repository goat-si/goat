import { describe, expect, it } from "vitest";
import type { ProjectCardPage, ProjectCardRequest, ThreadCard } from "@goat2/contracts-rs";
import { archivedCardKey, unseenArchived } from "./archivedPages.ts";
import { ProjectCardPager, type ProjectPageAnswer } from "./projectPages.ts";

const card = (id: string, nodeId?: string) =>
  ({ id, ...(nodeId ? { machine: { nodeId, name: nodeId } } : {}) }) as unknown as ThreadCard;
const page = (remaining: number, before: string | null, extra: Partial<ProjectCardPage> = {}): ProjectCardPage =>
  ({ projectId: null, before, totalCount: 100, remaining, archived: true, ...extra });
const count = (remaining: number, nodeId?: string) => page(remaining, null, { totalCount: remaining, ...(nodeId ? { nodeId } : {}) });
const settle = async () => { for (let i = 0; i < 12; i += 1) await Promise.resolve(); };

function setup() {
  const requests: ProjectCardRequest[] = [];
  const waiting: Array<{ resolve: (answer: ProjectPageAnswer) => void; reject: (error: Error) => void }> = [];
  const accepted: string[] = [];
  const pager = new ProjectCardPager((request) => {
    requests.push(request);
    return new Promise((resolve, reject) => { waiting.push({ resolve, reject }); });
  }, (cards) => { for (const item of cards) accepted.push(item.id); });
  const answer = async (cards: ThreadCard[], pages: ProjectCardPage[]) => {
    waiting.shift()?.resolve({ cards, pages });
    await settle();
  };
  const fail = async () => {
    waiting.shift()?.reject(new Error("busy"));
    await settle();
  };
  pager.replace([count(100)]);
  pager.archived.setSupport(true);
  return { pager, requests, accepted, answer, fail };
}

describe("archived thread windows", () => {
  it("keeps the archived count out of project pages, and counts it as cards the client does not have", async () => {
    const { pager, requests } = setup();
    expect(pager.getSnapshot()).toEqual([]);
    expect(pager.getLaunchSnapshot()).toEqual([]);
    expect(pager.partial).toBe(true);
    await expect(pager.next(count(100))).resolves.toBe(false);
    expect(requests).toEqual([]);
    pager.replace([]);
    expect(pager.partial).toBe(false);
  });

  it("reads nothing until a list shows it, then one page at a time", async () => {
    const { pager, requests, accepted, answer } = setup();
    const window = pager.archived.open({ query: " Fix ", sort: "created_at", scopes: [{ projectId: "p" }] });
    await settle();
    expect(requests).toEqual([]);
    const stop = window.subscribe(() => {});
    const first = { kind: "archived", limit: 50, query: "Fix", sort: "created_at", scopes: [{ projectId: "p" }] };
    expect(requests).toEqual([first]);
    expect(window.getSnapshot()).toMatchObject({ supported: true, loading: true });
    void window.more();
    expect(requests).toHaveLength(1);
    await answer([card("a"), card("b", "peer")], [page(2, "c1", { omittedCount: 3 })]);
    expect(window.getSnapshot()).toMatchObject({ loading: false, failed: false, remaining: 2, omittedCount: 3 });
    expect([...window.getSnapshot().loaded]).toEqual([archivedCardKey("a"), archivedCardKey("b", "peer")]);
    void window.more();
    expect(requests[1]).toEqual({ ...first, before: "c1" });
    await answer([card("c")], [page(0, null)]);
    expect(window.getSnapshot().remaining).toBe(0);
    await window.more();
    expect(requests).toHaveLength(2);
    expect(accepted).toEqual(["a", "b", "c"]);
    stop();
  });

  it("keeps its rows when a page fails and asks for the same page again", async () => {
    const { pager, requests, answer, fail } = setup();
    const window = pager.archived.open();
    window.subscribe(() => {});
    await answer([card("a")], [page(9, "c1")]);
    void window.more();
    await fail();
    expect(window.getSnapshot()).toMatchObject({ failed: true, loading: false, remaining: 9 });
    void window.more();
    expect(requests[2]).toEqual(requests[1]);
    // A page that would repeat itself is a failure too, never an endless list.
    await answer([card("b")], [page(8, "c1")]);
    expect(window.getSnapshot().failed).toBe(true);
  });

  it("retries a first page that failed", async () => {
    const { pager, requests, answer, fail } = setup();
    const window = pager.archived.open();
    window.subscribe(() => {});
    await fail();
    expect(window.getSnapshot()).toMatchObject({ failed: true, remaining: 0 });
    void window.more();
    await answer([card("a")], [page(0, null)]);
    expect(requests).toHaveLength(2);
    expect(window.getSnapshot()).toMatchObject({ failed: false, loading: false });
  });

  it("lets a live change win over a page that was on its way", async () => {
    const { pager, accepted, answer } = setup();
    pager.archived.open().subscribe(() => {});
    pager.changed("b", "peer");
    await answer([card("a"), card("b"), card("b", "peer")], [page(0, null)]);
    expect(accepted).toEqual(["a", "b"]);
  });

  it("reads the open pages again after a reconnect", async () => {
    const { pager, requests, answer } = setup();
    const window = pager.archived.open();
    window.subscribe(() => {});
    await answer([card("a")], [page(9, "c1")]);
    void window.more();
    await answer([card("b")], [page(8, "c2")]);
    pager.disconnect();
    // Offline the list shows the cards the client still has.
    expect(window.getSnapshot()).toMatchObject({ supported: false, loading: false, remaining: 0 });
    pager.replace([count(100)]);
    expect(requests).toHaveLength(2);
    pager.archived.setSupport(true);
    await answer([card("a")], [page(9, "n1")]);
    expect(requests[3]).toMatchObject({ before: "n1" });
    await answer([card("b")], [page(8, "n2")]);
    expect(requests).toHaveLength(4);
    expect(window.getSnapshot()).toMatchObject({ loading: false, remaining: 8 });
  });

  it("reads again once when machines start over, and not for a machine without archived threads", async () => {
    const { pager, requests, answer } = setup();
    const window = pager.archived.open();
    window.subscribe(() => {});
    pager.replace([count(4, "peer")], "peer");
    pager.reset("peer");
    pager.replace([count(5, "peer")], "peer");
    pager.replace([], "empty");
    expect(requests).toHaveLength(1);
    await answer([card("old")], [page(0, null)]);
    expect(requests).toHaveLength(2);
    await answer([card("new")], [page(0, null)]);
    expect(requests).toHaveLength(2);
    expect([...window.getSnapshot().loaded]).toEqual([archivedCardKey("new")]);
  });

  it("reads again when every machine's pages are replaced", async () => {
    const { pager, requests, answer } = setup();
    const window = pager.archived.open();
    window.subscribe(() => {});
    await answer([card("a")], [page(0, null)]);
    pager.replace([count(1), count(3, "late")]);
    expect(requests).toHaveLength(2);
    await answer([card("a"), card("b", "late")], [page(0, null)]);
    expect([...window.getSnapshot().loaded]).toEqual([archivedCardKey("a"), archivedCardKey("b", "late")]);
  });

  it("reads again when a machine without archived threads starts over during a read", async () => {
    const { pager, requests, answer, fail } = setup();
    const window = pager.archived.open();
    window.subscribe(() => {});
    pager.reset("empty");
    await fail();
    expect(window.getSnapshot()).toMatchObject({ failed: false, loading: true });
    expect(requests).toHaveLength(2);
    await answer([card("a")], [page(0, null)]);
    expect(window.getSnapshot()).toMatchObject({ failed: false, loading: false });
    pager.reset("empty");
    expect(requests).toHaveLength(2);
  });

  it("drops the answer of a list that closed, and reads again when it opens", async () => {
    const { pager, requests, accepted, answer } = setup();
    const window = pager.archived.open();
    window.subscribe(() => {})();
    await answer([card("a")], [page(0, null)]);
    expect(accepted).toEqual([]);
    window.subscribe(() => {});
    expect(requests).toHaveLength(2);
    await answer([card("a")], [page(0, null)]);
    expect(accepted).toEqual(["a"]);
  });

  it("asks an older host nothing", async () => {
    const { pager, requests } = setup();
    pager.archived.setSupport(false);
    const window = pager.archived.open();
    window.subscribe(() => {});
    await window.more();
    expect(requests).toEqual([]);
    expect(window.getSnapshot()).toMatchObject({ supported: false, loading: false });
  });

  it("reads nothing for a scope without projects, and everything for more projects than one read may name", () => {
    const { pager, requests } = setup();
    const none = pager.archived.open({ scopes: [] });
    none.subscribe(() => {});
    expect(requests).toEqual([]);
    expect(none.getSnapshot()).toMatchObject({ supported: true, loading: false, remaining: 0 });
    const scopes = Array.from({ length: 201 }, (_, i) => ({ projectId: "p" + i }));
    pager.archived.open({ scopes }).subscribe(() => {});
    expect(requests).toEqual([{ kind: "archived", limit: 50 }]);
  });

  it("does not count a thread twice that the list has from a link", async () => {
    const { pager, answer } = setup();
    const window = pager.archived.open();
    window.subscribe(() => {});
    await answer([card("a"), card("b")], [page(5, "c1")]);
    const state = window.getSnapshot();
    expect(unseenArchived(state, [card("a"), card("b")])).toBe(5);
    expect(unseenArchived(state, [card("just archived"), card("a"), card("b"), card("old")])).toBe(4);
    expect(unseenArchived(state, [])).toBe(5);
    // Side chats and subagents a list also shows are not in the host's count.
    const owned = [{ ...card("side"), sideChatOf: "live" }, { ...card("helper"), parent: { threadId: "live" } }] as unknown as ThreadCard[];
    expect(unseenArchived(state, [card("a"), card("b"), ...owned])).toBe(5);
  });
});
