// launch_pages/3: the finished subagents and quiet launched threads the host holds back, read by pages.
import { describe, expect, it, vi } from "vitest";
import type { ClientFrame } from "@goat2/contracts-rs";
import { card, setup } from "./coreSetup.test-utils.ts";

describe("held descendants (launch_pages/3)", () => {
  const cards = (sent: readonly ClientFrame[]) => sent.filter((f) => f.type === "subscribe_cards");
  const ALL = { launchPages: true, crossMachineLaunchPages: true, descendantPages: true };
  const cursor = { epoch: "e", cardSeq: 1 };
  const launches = { projectId: null, parentThreadId: "root", totalCount: 40, remaining: 30, before: "l-10", unreadCount: 2 };
  const subagents = { projectId: null, parentThreadId: "root", totalCount: 3, remaining: 3, before: "s-0", subagents: true };
  const started = (pages: readonly object[] = [launches, subagents], status: object = ALL) => {
    const kit = setup({ waitForStatus: true });
    kit.deliver({ type: "host_status", subId: kit.sent.find((f) => f.type === "subscribe_host_status")!.subId, ...status });
    kit.deliver({ type: "card_changed", subId: "cards-1", card: card("root") });
    kit.deliver({ type: "card_page", subId: "cards-1", pages });
    kit.deliver({ type: "cards_caught_up", subId: "cards-1", cursor });
    return kit;
  };

  it("asks once per connection: the first subscription waits for host_status, or goes out without paging", () => {
    const waiting = setup({ waitForStatus: true });
    expect(cards(waiting.sent)).toHaveLength(0);
    const { sent } = started();
    expect(cards(sent)).toEqual([expect.objectContaining({
      subId: "cards-1", after: null, projectPage: { kind: "initial", launchChildren: true, crossMachineLaunchChildren: true, foldDescendants: true },
    })]);
    waiting.endCardsWait();
    // Without a status it already leaves archived threads out: they can be most of the answer.
    expect(cards(waiting.sent)).toEqual([expect.objectContaining({ subId: "cards-1", projectPage: { kind: "initial", archivedPages: true } })]);
    // A host that refuses host_status answers at once.
    const refused = setup({ waitForStatus: true });
    refused.deliver({ type: "error", subId: refused.sent.find((f) => f.type === "subscribe_host_status")!.subId, code: "bad_frame", message: "unknown" });
    expect(cards(refused.sent)).toHaveLength(1);
  });

  it("folds external jobs and descendants on one subscription, and keeps the jobs folded when the host refuses descendants", async () => {
    const { client, sent, deliver } = started([launches], { ...ALL, externalJobs: true });
    expect(cards(sent)).toHaveLength(1);
    expect(cards(sent)[0]!.projectPage).toEqual({ kind: "initial", launchChildren: true, crossMachineLaunchChildren: true, foldDescendants: true, foldExternalJobs: true });
    expect(client.projectPages.partial).toBe(true);
    deliver({ type: "error", subId: "cards-1", code: "bad_frame", message: "unknown field foldDescendants" });
    expect(cards(sent).at(-1)!.projectPage).toEqual({ kind: "initial", launchChildren: true, crossMachineLaunchChildren: true, foldExternalJobs: true });
  });

  it("never sends foldDescendants to a host that does not offer it, and steps down when refused", () => {
    expect(JSON.stringify(cards(started([], { launchPages: true, crossMachineLaunchPages: true }).sent))).not.toContain("foldDescendants");
    const { sent, deliver } = started([]);
    deliver({ type: "error", subId: "cards-1", code: "bad_frame", message: "unknown field foldDescendants" });
    expect(cards(sent).at(-1)!.projectPage).toEqual({ kind: "initial", launchChildren: true, crossMachineLaunchChildren: true });
  });

  it("asks for descendants and archived pages together in one subscription, and steps down one field at a time", () => {
    const FULL = { kind: "initial", launchChildren: true, crossMachineLaunchChildren: true, foldDescendants: true };
    const { client, sent, deliver } = started([subagents, { projectId: null, before: null, totalCount: 7, remaining: 7, archived: true }], { ...ALL, archivedPages: true });
    expect(cards(sent)).toEqual([expect.objectContaining({ subId: "cards-1", projectPage: { ...FULL, archivedPages: true } })]);
    const pager = client.projectPages;
    expect(pager.archived.supported).toBe(true);
    // Neither count is a project window, and an update of one leaves the other.
    expect([pager.getSnapshot(), pager.getLaunchSnapshot()]).toEqual([[], []]);
    deliver({ type: "card_page", subId: "cards-1", update: true, pages: [{ ...subagents, remaining: 0, before: null }] });
    expect(pager.subagentPage("root")).toBeUndefined();
    expect(pager.partial).toBe(true);
    const refuse = () => deliver({ type: "error", subId: cards(sent).at(-1)!.subId, code: "bad_frame", message: "unknown field" });
    refuse();
    expect(cards(sent).at(-1)!.projectPage).toEqual(FULL);
    refuse();
    expect(cards(sent).at(-1)!.projectPage).toEqual({ kind: "initial", launchChildren: true, crossMachineLaunchChildren: true });
  });

  it("reads an archived page beside held descendants, then loads the subagents the host counts for it", async () => {
    const { client, sent, deliver } = started([{ projectId: null, before: null, totalCount: 1, remaining: 1, archived: true }], { ...ALL, archivedPages: true });
    const window = client.projectPages.archived.open();
    window.subscribe(() => {});
    const read = cards(sent).at(-1)!;
    expect(read.projectPage).toMatchObject({ kind: "archived" });
    deliver({ type: "card_changed", subId: read.subId, card: { ...card("old"), archivedAt: "2026-12-20T00:00:00Z" } });
    deliver({ type: "card_page", subId: read.subId, pages: [{ projectId: null, before: null, totalCount: 1, remaining: 0, archived: true }] });
    await vi.waitFor(() => expect(window.getSnapshot()).toMatchObject({ loading: false, failed: false, remaining: 0 }));
    expect(client.getSnapshot().state.cards.old?.archivedAt).toBe("2026-12-20T00:00:00Z");
    client.watchThread("old");
    const before = cards(sent).length;
    deliver({ type: "card_page", subId: "cards-1", update: true, pages: [{ ...subagents, parentThreadId: "old" }] });
    expect(cards(sent).slice(before).map((f) => f.projectPage)).toEqual([{ kind: "children", parentThreadId: "old", before: "s-0", subagents: true }]);
  });

  it("loads every subagent of a watched thread, and the first launched threads when it has none", async () => {
    const { client, sent, deliver } = started([{ ...launches, remaining: 40 }, subagents]);
    expect(cards(sent)).toHaveLength(1);
    client.watchThread("root");
    const reads = cards(sent).slice(1);
    expect(reads.map((f) => f.projectPage)).toEqual([
      { kind: "children", parentThreadId: "root", before: "s-0", subagents: true },
      { kind: "children", parentThreadId: "root", before: "l-10" },
    ]);
    deliver({ type: "card_changed", subId: reads[0]!.subId, card: card("sub-1") });
    deliver({ type: "card_page", subId: reads[0]!.subId, pages: [{ ...subagents, remaining: 2, before: "s-1" }] });
    await vi.waitFor(() => expect(cards(sent).at(-1)!.projectPage).toEqual({ kind: "children", parentThreadId: "root", before: "s-1", subagents: true }));
    deliver({ type: "card_changed", subId: cards(sent).at(-1)!.subId, card: card("sub-2") });
    deliver({ type: "card_page", subId: cards(sent).at(-1)!.subId, pages: [{ ...subagents, remaining: 0, before: null }] });
    await vi.waitFor(() => expect(client.projectPages.subagentPage("root")).toBeUndefined());
    expect(Object.keys(client.getSnapshot().state.cards).sort()).toEqual(["root", "sub-1", "sub-2"]);
  });

  it("merges page updates, keeps them apart by kind and drops a page with nothing left", () => {
    const { client, deliver } = started();
    const pager = client.projectPages;
    const projects = pager.getSnapshot();
    deliver({ type: "card_page", subId: "cards-1", update: true, pages: [{ ...launches, remaining: 29, unreadCount: 1 }] });
    expect(pager.launchPage("root")).toMatchObject({ remaining: 29, unreadCount: 1 });
    expect(pager.subagentPage("root")?.remaining).toBe(3);
    deliver({ type: "card_page", subId: "cards-1", update: true, pages: [{ ...launches, remaining: 0, before: null, unreadCount: undefined }] });
    expect(pager.getLaunchSnapshot()).toEqual([]);
    expect(pager.getSnapshot()).toBe(projects);
  });

  it("keeps an answer whose cards the host counts as sent, even when another machine starts over meanwhile", async () => {
    const { client, sent, deliver } = started();
    const read = client.projectPages.nextChildren("root");
    const subId = cards(sent).at(-1)!.subId;
    deliver({ type: "card_changed", subId, card: card("kept") });
    deliver({ type: "card_changed", subId, card: { ...card("old"), machine: { nodeId: "peer", name: "peer" } } });
    deliver({ type: "cards_reset", subId: "cards-1", machine: { nodeId: "peer", name: "peer" }, reason: "epoch_changed", epoch: "p2" });
    expect(sent).not.toContainEqual({ type: "unsubscribe", subId });
    deliver({ type: "card_page", subId, pages: [{ ...launches, remaining: 5, before: "l-35" }] });
    await read;
    expect(Object.keys(client.getSnapshot().state.cards).sort()).toEqual(["kept", "root"]);
    expect(client.projectPages.launchPage("root")).toMatchObject({ remaining: 5, before: "l-35", loading: false });
  });

  it("keeps a read across a full reset: its cards and count join the new answer", async () => {
    const { client, sent, deliver } = started();
    const read = client.projectPages.nextChildren("root");
    const subId = cards(sent).at(-1)!.subId;
    deliver({ type: "cards_reset", subId: "cards-1", reason: "epoch_changed", epoch: "e2" });
    deliver({ type: "card_changed", subId: "cards-1", card: card("root") });
    deliver({ type: "card_page", subId: "cards-1", pages: [launches] });
    deliver({ type: "card_changed", subId, card: card("late") });
    deliver({ type: "card_page", subId, pages: [{ ...launches, remaining: 29 }] });
    await read;
    deliver({ type: "cards_caught_up", subId: "cards-1", cursor: { epoch: "e2", cardSeq: 1 } });
    expect(Object.keys(client.getSnapshot().state.cards).sort()).toEqual(["late", "root"]);
    expect(client.projectPages.launchPage("root")?.remaining).toBe(29);
  });

  it("keeps a card that a read brings again while the full answer is on its way", async () => {
    const { client, sent, timers, deliver } = started();
    const lost = client.projectPages.nextChildren("root");
    timers.findLast((timer) => timer.ms === client.commandTimeoutMs && !timer.cleared)!.run();
    await lost;
    const again = cards(sent).at(-1)!.subId;
    // The client still shows this card from before, at the same cardSeq. The host sends it once, with the read.
    const read = client.projectPages.nextChildren("root");
    const subId = cards(sent).at(-1)!.subId;
    deliver({ type: "card_changed", subId, card: card("root") });
    deliver({ type: "card_page", subId, pages: [{ ...launches, remaining: 29 }] });
    await read;
    deliver({ type: "card_page", subId: again, pages: [launches] });
    deliver({ type: "cards_caught_up", subId: again, cursor });
    expect(Object.keys(client.getSnapshot().state.cards)).toEqual(["root"]);
  });

  it("starts over after a read that is never answered, and stops holding back after the second", async () => {
    const { client, sent, timers, deliver } = started();
    const lose = async () => {
      const read = client.projectPages.nextChildren("root");
      timers.findLast((timer) => timer.ms === client.commandTimeoutMs && !timer.cleared)!.run();
      expect(await read).toBe(false);
    };
    await lose();
    const again = cards(sent).at(-1)!;
    expect(again).toMatchObject({ after: null, projectPage: { kind: "initial", foldDescendants: true } });
    deliver({ type: "card_page", subId: again.subId, pages: [launches] });
    deliver({ type: "cards_caught_up", subId: again.subId, cursor });
    await lose();
    expect(cards(sent).at(-1)!.projectPage).toEqual({ kind: "initial", launchChildren: true, crossMachineLaunchChildren: true });
  });

  it("tries a refused subagent read again when the thread is opened again", async () => {
    const { client, sent, deliver } = started([subagents]);
    const close = client.watchThread("root");
    deliver({ type: "error", subId: cards(sent).at(-1)!.subId, code: "busy", message: "Try again" });
    await vi.waitFor(() => expect(client.projectPages.subagentPage("root")?.failed).toBe(true));
    const count = cards(sent).length;
    deliver({ type: "card_page", subId: "cards-1", update: true, pages: [{ ...subagents, remaining: 2 }] });
    expect(cards(sent)).toHaveLength(count);
    close();
    client.watchThread("root");
    expect(cards(sent).at(-1)!.projectPage).toMatchObject({ kind: "children", subagents: true });
  });

  it("loads the unread threads held under a launcher until none is left", async () => {
    const { client, sent, deliver } = started();
    const loaded = client.projectPages.loadUnread("root");
    expect(cards(sent).at(-1)!.projectPage).toEqual({ kind: "children", parentThreadId: "root", before: null, unreadOnly: true });
    deliver({ type: "card_changed", subId: cards(sent).at(-1)!.subId, card: { ...card("u1"), unread: true } });
    deliver({ type: "card_page", subId: cards(sent).at(-1)!.subId, pages: [{ ...launches, remaining: 29, unreadCount: undefined }] });
    expect((await loaded)?.map((c) => c.id)).toEqual(["u1"]);
  });
});
