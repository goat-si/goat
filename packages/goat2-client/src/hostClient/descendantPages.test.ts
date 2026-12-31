// launch_pages/3: the finished subagents and quiet launched threads the host holds back, read by pages.
import { describe, expect, it } from "vitest";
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

  it("never sends foldDescendants to a host that does not offer it, and steps down when refused", () => {
    expect(JSON.stringify(cards(started([], { launchPages: true, crossMachineLaunchPages: true }).sent))).not.toContain("foldDescendants");
    const { sent, deliver } = started([]);
    deliver({ type: "error", subId: "cards-1", code: "bad_frame", message: "unknown field foldDescendants" });
    expect(cards(sent).at(-1)!.projectPage).toEqual({ kind: "initial", launchChildren: true, crossMachineLaunchChildren: true });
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

  it("allows a visible history reader to request just one subagent page", async () => {
    const { client, sent, deliver } = started();
    const read = client.projectPages.nextChildren("root", undefined, true);
    const sub = cards(sent).at(-1)!;
    expect(sub.projectPage).toMatchObject({ kind: "children", parentThreadId: "root", before: "s-0", subagents: true });
    deliver({ type: "card_page", subId: sub.subId, pages: [{ ...subagents, remaining: 2, before: "s-1" }] });
    expect(await read).toBe(true);
    expect(client.projectPages.subagentPage("root")?.remaining).toBe(2);
    expect(cards(sent).at(-1)).toBe(sub);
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
});
