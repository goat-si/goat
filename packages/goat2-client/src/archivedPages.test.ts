import { describe, expect, it } from "vitest";
import type { ProjectCardPage, ProjectCardRequest, ThreadCard } from "@goat2/contracts-rs";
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
});
