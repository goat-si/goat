// HostClientCore in plain Node: it runs on the platform port alone (no DOM, timers or console of its own), and each
// effect the browser used to get from a global now goes through the platform member that names it.
import { describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { CARD_PUBLISH_HIDDEN_MS, CARD_PUBLISH_MS, TOOL_OUTPUT_BATCH_MS } from "../clientSharedTypes.ts";
import { compareSeen, itemSeenKey, sendSeenKey } from "@goat2/contracts-rs";
import { HostClientCore } from "./core.ts";
import { card, setup } from "./coreSetup.test-utils.ts";

describe("desktop push and launch paging", () => {
  it("negotiates capabilities once per connection and waits for each connection's own host_status", () => {
    const { sent, deliver, transition } = setup();
    const statusId = () => sent.filter((f) => f.type === "subscribe_host_status").at(-1)!.subId;
    expect(sent.filter((f) => f.type === "set_push")).toHaveLength(0);
    expect(sent.filter((f) => f.type === "subscribe_cards")[0]).toMatchObject({ projectPage: { kind: "initial" } });
    deliver({ type: "host_status", subId: statusId(), push: true, launchPages: true });
    deliver({ type: "host_status", subId: statusId(), push: true, launchPages: true });
    expect(sent.filter((f) => f.type === "set_push")).toHaveLength(1);
    expect(sent.filter((f) => f.type === "subscribe_cards").at(-1)).toMatchObject({ projectPage: { kind: "initial", launchChildren: true } });
    transition("closed");
    transition("open");
    // A reconnect may reach an older host behind the same address: no launchChildren before its host_status.
    expect(sent.filter((f) => f.type === "subscribe_cards").at(-1)!.projectPage).toEqual({ kind: "initial" });
    deliver({ type: "host_status", subId: statusId(), push: true, launchPages: true });
    expect(sent.filter((f) => f.type === "set_push")).toHaveLength(2);
    expect(sent.filter((f) => f.type === "subscribe_cards").at(-1)).toMatchObject({ projectPage: { kind: "initial", launchChildren: true } });
  });

  it("ends the earlier cards subscription when it opts into launch paging", () => {
    const { sent, deliver } = setup();
    const statusId = sent.find((f) => f.type === "subscribe_host_status")!.subId;
    const first = sent.filter((f) => f.type === "subscribe_cards")[0]!.subId;
    deliver({ type: "host_status", subId: statusId, launchPages: true });
    expect(sent).toContainEqual({ type: "unsubscribe", subId: first });
    const paged = sent.filter((f) => f.type === "subscribe_cards").at(-1)!;
    expect(paged.subId).not.toBe(first);
    expect(paged).toMatchObject({ after: null, projectPage: { kind: "initial", launchChildren: true } });
  });

  it("subscribes without launch paging when a host refuses it, and does not ask that connection again", () => {
    const { sent, deliver } = setup();
    const statusId = () => sent.filter((f) => f.type === "subscribe_host_status").at(-1)!.subId;
    deliver({ type: "host_status", subId: statusId(), launchPages: true });
    const remembered = sent.filter((f) => f.type === "subscribe_cards").at(-1)!;
    expect(remembered).toMatchObject({ projectPage: { kind: "initial", launchChildren: true } });
    deliver({ type: "error", subId: remembered.subId, code: "bad_frame", message: "unknown field launchChildren" });
    expect(sent).toContainEqual({ type: "unsubscribe", subId: remembered.subId });
    const retry = sent.filter((f) => f.type === "subscribe_cards").at(-1)!;
    expect(retry.subId).not.toBe(remembered.subId);
    expect(retry.projectPage).toEqual({ kind: "initial" });
    const count = sent.filter((f) => f.type === "subscribe_cards").length;
    deliver({ type: "host_status", subId: statusId(), launchPages: true });
    expect(sent.filter((f) => f.type === "subscribe_cards")).toHaveLength(count);
  });

  it("leaves archived threads out of the first answer, before the host's status", () => {
    const { client, sent, deliver, transition } = setup();
    const statusId = () => sent.filter((f) => f.type === "subscribe_host_status").at(-1)!.subId;
    const all = () => sent.filter((f) => f.type === "subscribe_cards");
    expect(all().map((f) => f.projectPage)).toEqual([{ kind: "initial", archivedPages: true }]);
    deliver({ type: "host_status", subId: statusId(), archivedPages: true });
    expect(all()).toHaveLength(1);
    expect(client.projectPages.archived.supported).toBe(false);
    deliver({ type: "card_page", subId: all().at(-1)!.subId, pages: [{ projectId: null, before: null, totalCount: 3, remaining: 3, archived: true }] });
    deliver({ type: "cards_caught_up", subId: all().at(-1)!.subId, cursor: { epoch: "e", cardSeq: 1 } });
    expect(client.projectPages.archived.supported).toBe(true);
    transition("closed");
    transition("open");
    expect(all().at(-1)!.projectPage).toEqual({ kind: "initial", archivedPages: true });
    // Launch pages wait for the status and are asked for together with it.
    deliver({ type: "host_status", subId: statusId(), launchPages: true, crossMachineLaunchPages: true, archivedPages: true });
    expect(all().at(-1)!.projectPage).toEqual({ kind: "initial", launchChildren: true, crossMachineLaunchChildren: true, archivedPages: true });
    // A host that takes launch pages but not this field keeps its launch pages.
    deliver({ type: "error", subId: all().at(-1)!.subId, code: "bad_frame", message: "unknown field" });
    expect(all().at(-1)!.projectPage).toEqual({ kind: "initial", launchChildren: true, crossMachineLaunchChildren: true });
  });

  it("falls back at once when an older host refuses archived pages, and does not ask it again", () => {
    const { client, sent, deliver, transition } = setup();
    const all = () => sent.filter((f) => f.type === "subscribe_cards");
    deliver({ type: "error", subId: all()[0]!.subId, code: "bad_frame", message: "not a valid client frame" });
    expect(all().map((f) => f.projectPage)).toEqual([{ kind: "initial", archivedPages: true }, { kind: "initial" }]);
    deliver({ type: "card_page", subId: all().at(-1)!.subId, pages: [] });
    deliver({ type: "cards_caught_up", subId: all().at(-1)!.subId, cursor: { epoch: "e", cardSeq: 1 } });
    expect(client.projectPages.archived.supported).toBe(false);
    deliver({ type: "host_status", subId: sent.filter((f) => f.type === "subscribe_host_status").at(-1)!.subId, launchPages: true });
    expect(all().at(-1)!.projectPage).toEqual({ kind: "initial", launchChildren: true });
    transition("closed");
    transition("open");
    const next = all().at(-1)!;
    if (next.after === null) expect(next.projectPage).toEqual({ kind: "initial" });
  });

  it("applies batched cards and merges delta cursors", () => {
    const { client, deliver } = setup();
    const individual = setup();
    for (const item of [card("a"), card("b")]) individual.deliver({ type: "card_changed", subId: "cards-1", card: item });
    individual.deliver({ type: "cards_caught_up", subId: "cards-1", cursor: { epoch: "e", cardSeq: 1, remotes: [{ nodeId: "n1", epoch: "r", cardSeq: 1 }] } });
    deliver({ type: "cards_changed", subId: "cards-1", cards: [card("a"), card("b")] });
    deliver({ type: "cards_caught_up", subId: "cards-1", cursor: { epoch: "e", cardSeq: 1, remotes: [{ nodeId: "n1", epoch: "r", cardSeq: 1 }] } });
    deliver({ type: "cards_caught_up", subId: "cards-1", delta: true, cursor: { epoch: "e", cardSeq: 2, remotes: [{ nodeId: "n2", epoch: "r", cardSeq: 2 }] } });
    expect(Object.keys(client.getSnapshot().state.cards).sort()).toEqual(["a", "b"]);
    expect(client.getSnapshot().state.cards).toEqual(individual.client.getSnapshot().state.cards);
    expect(client.getSnapshot().state.cardCursor?.remotes?.map((r) => r.nodeId)).toEqual(["n1", "n2"]);
  });

  it("never opts in when the host does not advertise the capabilities", () => {
    const { sent, deliver, transition } = setup();
    const status = sent.find((f) => f.type === "subscribe_host_status")!;
    deliver({ type: "host_status", subId: status.subId });
    transition("closed");
    transition("open");
    expect(sent.filter((f) => f.type === "set_push")).toHaveLength(0);
    for (const frame of sent.filter((f) => f.type === "subscribe_cards")) {
      expect(frame.projectPage).not.toHaveProperty("launchChildren");
      expect(frame.projectPage).not.toHaveProperty("crossMachineLaunchChildren");
    }
  });

  it("leaves the threads of external jobs out of project pages only on a host that serves jobs", () => {
    const { client, sent, deliver, transition } = setup();
    const statusId = () => sent.filter((f) => f.type === "subscribe_host_status").at(-1)!.subId;
    const cards = () => sent.filter((f) => f.type === "subscribe_cards").at(-1)! as { subId: string; projectPage?: object };
    deliver({ type: "host_status", subId: statusId(), launchPages: true, externalJobs: true });
    expect(cards().projectPage).toEqual({ kind: "initial", launchChildren: true, foldExternalJobs: true });
    deliver({ type: "card_page", subId: cards().subId, pages: [{ projectId: "p", before: "c1", totalCount: 9, remaining: 5 }] });
    deliver({ type: "cards_caught_up", subId: cards().subId, cardSeq: 1 });
    void client.projectPages.next(client.projectPages.getSnapshot()[0]!);
    expect(cards().projectPage).toMatchObject({ kind: "next", projectId: "p", foldExternalJobs: true });
    // Every page is here, and the host still holds job threads: search and an opened thread ask it.
    client.projectPages.replace([]);
    expect(client.projectPages.partial).toBe(true);
    void client.projectPages.search("billing");
    expect(cards().projectPage).toEqual({ kind: "search", query: "billing" });
    transition("closed");
    transition("open");
    deliver({ type: "host_status", subId: statusId(), launchPages: true });
    expect(cards().projectPage).toEqual({ kind: "initial", launchChildren: true });
  });

  it("opts into crossMachineLaunchChildren when advertised and falls back cleanly on bad_frame", () => {
    const { sent, deliver, transition } = setup();
    const statusId = () => sent.filter((f) => f.type === "subscribe_host_status").at(-1)!.subId;
    deliver({ type: "host_status", subId: statusId(), launchPages: true, crossMachineLaunchPages: true });
    const crossSub = sent.filter((f) => f.type === "subscribe_cards").at(-1)!;
    expect(crossSub).toMatchObject({
      projectPage: { kind: "initial", launchChildren: true, crossMachineLaunchChildren: true },
    });
    // Repeat host_status does not resubscribe.
    const countBeforeRepeat = sent.filter((f) => f.type === "subscribe_cards").length;
    deliver({ type: "host_status", subId: statusId(), launchPages: true, crossMachineLaunchPages: true });
    expect(sent.filter((f) => f.type === "subscribe_cards")).toHaveLength(countBeforeRepeat);

    // bad_frame on crossMachineLaunchChildren falls back to same-machine launchChildren: true.
    deliver({ type: "error", subId: crossSub.subId, code: "bad_frame", message: "unknown field crossMachineLaunchChildren" });
    const fallbackLaunch = sent.filter((f) => f.type === "subscribe_cards").at(-1)!;
    expect(fallbackLaunch.projectPage).toEqual({ kind: "initial", launchChildren: true });

    // A second bad_frame falls back all the way to plain initial.
    deliver({ type: "error", subId: fallbackLaunch.subId, code: "bad_frame", message: "unknown field launchChildren" });
    const fallbackPlain = sent.filter((f) => f.type === "subscribe_cards").at(-1)!;
    expect(fallbackPlain.projectPage).toEqual({ kind: "initial" });

    // Reconnecting resets refusal state for the new connection.
    transition("closed");
    transition("open");
    deliver({ type: "host_status", subId: statusId(), launchPages: true, crossMachineLaunchPages: true });
    expect(sent.filter((f) => f.type === "subscribe_cards").at(-1)).toMatchObject({
      projectPage: { kind: "initial", launchChildren: true, crossMachineLaunchChildren: true },
    });
  });
});

describe("sign_in_changed", () => {
  it("reaches every watcher with its kind, keeps going past a failing watcher, and stops after unsubscribe", () => {
    const { client, platform, deliver } = setup();
    const heard: string[] = [];
    const stop = client.watchSignInChanged((kind) => heard.push(`a:${kind}`));
    client.watchSignInChanged(() => { throw new Error("boom"); });
    client.watchSignInChanged((kind) => heard.push(`b:${kind}`));
    deliver({ type: "sign_in_changed", kind: "mcpOAuth" });
    stop();
    deliver({ type: "sign_in_changed", kind: "githubApp" });
    expect(heard).toEqual(["a:mcpOAuth", "b:mcpOAuth", "b:githubApp"]);
    expect(platform.warn).toHaveBeenCalledTimes(2);
  });
});

describe("HostClientCore on its platform", () => {
  it("subscribes on an open transport and answers a command by its reqId, timing it on the platform's timers", async () => {
    const { client, sent, timers, deliver } = setup();
    expect(sent[0]).toMatchObject({ type: "subscribe_cards", subId: "cards-1", includeRemote: true });

    const answered = client.measureStorage("cr-1");
    const frame = sent.at(-1) as { type: string; reqId: string; clientRequestId: string };
    expect(frame).toMatchObject({ type: "measure_storage", clientRequestId: "cr-1" });
    const bound = timers.at(-1);
    expect(bound?.ms).toBe(client.commandTimeoutMs);
    deliver({ type: "command_result", reqId: frame.reqId, ok: true, value: {} });
    await expect(answered).resolves.toMatchObject({ ok: true, reqId: frame.reqId });
    expect(bound?.cleared).toBe(true);

    const lost = client.measureStorage("cr-2");
    timers.at(-1)?.run();
    await expect(lost).resolves.toMatchObject({ ok: false });
  });

  it.each([
    { hidden: false, ms: CARD_PUBLISH_MS },
    { hidden: true, ms: CARD_PUBLISH_HIDDEN_MS },
  ])("publishes cards on the platform timer at the cadence for a hidden=$hidden window", ({ hidden, ms }) => {
    const { client, timers, deliver } = setup({ hidden });
    const heard = vi.fn();
    client.subscribe(heard);
    deliver({ type: "card_changed", subId: "cards-1", card: card("t1") });
    const publish = timers.find((timer) => timer.ms === ms);
    expect(publish).toBeDefined();
    expect(heard).not.toHaveBeenCalled();
    publish?.run();
    expect(heard).toHaveBeenCalled();
    expect(Object.keys(client.getSnapshot().state.cards)).toEqual(["t1"]);
  });

  it("tells the platform once when computer use is stopped", () => {
    const { platform, deliver } = setup();
    deliver({ type: "computer_use_state", emergencyStopped: true, reason: "hotkey", stoppedAt: 1 });
    deliver({ type: "computer_use_state", emergencyStopped: true, reason: "hotkey", stoppedAt: 1 });
    expect(platform.computerUseStopped).toHaveBeenCalledTimes(1);
    expect(platform.computerUseStopped).toHaveBeenCalledWith("hotkey");
  });

  it("reads a bot without a profile from the platform's bot rows and traces the outbox through the platform", () => {
    const { client, platform } = setup();
    expect(client.resolveTarget({ botId: "b1" })).toBe("bot-thread");
    expect(platform.botSessionThreadId).toHaveBeenCalledWith(client.getSnapshot().state, "b1");

    const entry = client.sendMessage({ threadId: "t1" }, "hello", "followup");
    const stages = platform.recordSendTrace.mock.calls.map(([event]) => event.stage);
    expect(stages).toEqual(expect.arrayContaining(["outbox_before_persist", "flush_gate"]));
    expect(platform.recordSendTrace).toHaveBeenCalledWith(expect.objectContaining({ clientRequestId: entry.clientRequestId, stage: "flush_gate" }));
  });

  it("warns through the platform when a providers watcher throws, and the other watchers still hear the list", () => {
    const { client, platform, sent, deliver } = setup();
    const heard = vi.fn();
    client.watchProviders(() => { throw new Error("boom"); });
    client.watchProviders(heard);
    const subscribe = sent.find((frame) => frame.type === "subscribe_providers") as { subId: string };
    deliver({ type: "providers", subId: subscribe.subId, providers: [] });
    expect(platform.warn).toHaveBeenCalledWith("[goat2] providers watcher failed", expect.any(Error));
    expect(heard).toHaveBeenCalledWith([]);
  });

  it("hands notification_dismissed frames to its watchers until they unsubscribe (N-2)", () => {
    const { client, deliver } = setup();
    const seen: unknown[] = [];
    const stop = client.watchNotificationDismissed((frame) => seen.push(frame));
    const frame = { type: "notification_dismissed", sequence: 3, threadId: "t1", reason: "thread_read", threadOpenAsks: 0 };
    deliver(frame);
    expect(seen).toEqual([frame]);
    stop();
    deliver({ ...frame, sequence: 4 });
    expect(seen).toHaveLength(1);
  });

  it("coalesces high-frequency streaming deltas per frame and wakes only matching slice subscribers", () => {
    const { client, sent, flushRaf, deliver } = setup({ raf: true });
    client.watchThread("t1");
    client.watchThread("t2");
    const sub1 = sent.find((f) => f.type === "subscribe_thread" && f.threadId === "t1") as { subId: string };
    flushRaf();

    const snapBefore = client.getSnapshot();
    const allWakes = vi.fn();
    const t1Wakes = vi.fn();
    const t2Wakes = vi.fn();
    const toolWakes = vi.fn();
    const cardWakes = vi.fn();
    client.subscribe(allWakes);
    client.subscribeThread("t1", t1Wakes);
    client.subscribeThread("t2", t2Wakes);
    client.subscribeToolOutput("t1", toolWakes);
    client.subscribeCards(cardWakes);

    for (let i = 0; i < 30; i++) {
      deliver({
        type: "text_append",
        subId: sub1.subId,
        threadId: "t1",
        itemId: "m1",
        offset: i * 2,
        text: "hi",
        streamKind: "assistant_text",
      });
    }
    expect(allWakes).toHaveBeenCalledTimes(0);

    flushRaf();
    expect(allWakes).toHaveBeenCalledTimes(1);
    expect(t1Wakes).toHaveBeenCalledTimes(1);
    expect(t2Wakes).toHaveBeenCalledTimes(0);
    expect(toolWakes).toHaveBeenCalledTimes(0);
    expect(cardWakes).toHaveBeenCalledTimes(0);

    const snapAfter = client.getSnapshot();
    expect(snapAfter.state.threads["t1"]?.streaming["m1"]).toBe("hi".repeat(30));
    expect(snapAfter.state.threads["t2"]).toBe(snapBefore.state.threads["t2"]);
    expect(snapAfter.state.cards).toBe(snapBefore.state.cards);
    // Previously read snapshot remains immutable.
    expect(snapBefore.state.threads["t1"]?.streaming["m1"]).toBeUndefined();
  });

  it("materializes buffered toolOutput silently on getSnapshot() without clearing the batch timer, and wakes toolOutput slice only", () => {
    const { client, sent, timers, deliver } = setup({ raf: false });
    client.watchThread("t1");
    const sub1 = sent.find((f) => f.type === "subscribe_thread" && f.threadId === "t1") as { subId: string };

    const allWakes = vi.fn();
    const t1Wakes = vi.fn();
    const toolWakes = vi.fn();
    client.subscribe(allWakes);
    client.subscribeThread("t1", t1Wakes);
    client.subscribeToolOutput("t1", toolWakes);

    deliver({ type: "text_append", subId: sub1.subId, threadId: "t1", itemId: "cmd1", offset: 0, text: "a", streamKind: "command_output" });
    deliver({ type: "text_append", subId: sub1.subId, threadId: "t1", itemId: "cmd1", offset: 1, text: "b" });
    expect(allWakes).toHaveBeenCalledTimes(0);
    // getSnapshot() flushes silently with 0 wakes and preserves the pending TOOL_OUTPUT_BATCH_MS timer.
    expect(client.getSnapshot().state.toolOutput["t1"]?.["cmd1"]?.text).toBe("ab");
    expect(allWakes).toHaveBeenCalledTimes(0);

    const batchTimer = timers.find((t) => t.ms === TOOL_OUTPUT_BATCH_MS && !t.cleared);
    expect(batchTimer).toBeDefined();
    batchTimer?.run();
    expect(allWakes).toHaveBeenCalledTimes(1);
    expect(toolWakes).toHaveBeenCalledTimes(1);
    expect(t1Wakes).toHaveBeenCalledTimes(0);
  });

  describe("tool output and text in one frame", () => {
    const stream = (options: { raf?: boolean; hidden?: boolean }) => {
      const world = setup(options);
      world.client.watchThread("t1");
      const { subId } = world.sent.find((f) => f.type === "subscribe_thread" && f.threadId === "t1") as { subId: string };
      world.flushRaf();
      const wakes = vi.fn();
      world.client.subscribe(wakes);
      const append = (itemId: string, streamKind: "command_output" | "assistant_text", text: string) =>
        world.deliver({ type: "text_append", subId, threadId: "t1", itemId, offset: 0, text, streamKind });
      const runBatch = () => {
        const timer = world.timers.findLast((t) => t.ms === TOOL_OUTPUT_BATCH_MS && !t.cleared)!;
        timer.cleared = true;
        timer.run();
      };
      const batches = () => world.timers.filter((t) => t.ms === TOOL_OUTPUT_BATCH_MS && !t.cleared).length;
      return { ...world, wakes, append, runBatch, batches };
    };

    it("wakes the listeners once when a batch comes due between two text deltas", () => {
      const s = stream({ raf: true });
      s.append("cmd1", "command_output", "out");
      s.runBatch();
      expect(s.wakes).not.toHaveBeenCalled();
      s.append("m1", "assistant_text", "hi");
      s.flushRaf();
      expect(s.wakes).toHaveBeenCalledTimes(1);
      expect(s.client.getSnapshot().state.toolOutput["t1"]?.["cmd1"]?.text).toBe("out");
      expect(s.batches(), "nothing left to tell").toBe(0);
      s.flushRaf();
      expect(s.wakes).toHaveBeenCalledTimes(1);
    });

    it("tells them without a frame when the window hides after the batch came due", () => {
      const s = stream({ raf: true });
      s.append("cmd1", "command_output", "out");
      s.runBatch();
      s.runBatch();
      expect(s.wakes).toHaveBeenCalledTimes(1);
      s.flushRaf();
      expect(s.wakes, "the late frame has nothing to add").toHaveBeenCalledTimes(1);
    });

    it("tells them at once in a hidden window", () => {
      const s = stream({ raf: true, hidden: true });
      s.append("cmd1", "command_output", "out");
      s.runBatch();
      expect(s.wakes).toHaveBeenCalledTimes(1);
    });
  });

  it("preserves firstSeen ordering when noteSteerSent runs while the first streaming delta is buffered", () => {
    const { client, sent, flushRaf, deliver } = setup({ raf: true });
    client.watchThread("t1");
    const sub1 = sent.find((f) => f.type === "subscribe_thread" && f.threadId === "t1") as { subId: string };
    deliver({ type: "thread_event", subId: sub1.subId, threadId: "t1", line: { v: 1, seq: 1, at: "2026-12-13T00:00:00Z", type: "run.started", runId: "r1", inputIds: [], generation: 1, engineRef: null } });
    deliver({ type: "thread_caught_up", subId: sub1.subId, threadId: "t1", cursor: { epoch: "e1", seq: 1 } });
    flushRaf();

    // Delta 1 is buffered in streamDraft (rAF not yet flushed), then user sends a steer.
    deliver({ type: "text_append", subId: sub1.subId, threadId: "t1", itemId: "m1", offset: 0, text: "hello", streamKind: "assistant_text" });
    const entry = client.actions.sendMessage({ threadId: "t1" }, "steer now", "steer");
    flushRaf();

    const marks = client.getSnapshot().state.threads["t1"]?.firstSeen?.marks;
    const itemMark = marks?.[itemSeenKey("r1", "m1")];
    const sendMark = marks?.[sendSeenKey(entry.clientRequestId)];
    expect(itemMark).toBeDefined();
    expect(sendMark).toBeDefined();
    expect(compareSeen(itemMark!, sendMark!)).toBeLessThan(0);
  });

  it("discards buffered drafts and cancels toolOutputTimer on refusal, unwatch, and close, and keeps frozen static actions (H-21)", () => {
    const { client, sent, timers, deliver, deliverRefusal } = setup({ raf: false });
    const actionsRef = client.actions;
    expect(Object.isFrozen(actionsRef)).toBe(true);
    expect("sendMessage" in client.getSnapshot()).toBe(false);

    const stopWatch = client.actions.watchThread("t1");
    const sub1 = sent.find((f) => f.type === "subscribe_thread" && f.threadId === "t1") as { subId: string };
    deliver({ type: "text_append", subId: sub1.subId, threadId: "t1", itemId: "cmd1", offset: 0, text: "pending", streamKind: "command_output" });
    stopWatch();
    expect(client.getSnapshot().state.toolOutput["t1"]).toBeUndefined();

    // Refusal cancels toolOutputTimer and clears drafts.
    client.actions.watchThread("t2");
    const sub2 = sent.find((f) => f.type === "subscribe_thread" && f.threadId === "t2") as { subId: string };
    deliver({ type: "text_append", subId: sub2.subId, threadId: "t2", itemId: "cmd2", offset: 0, text: "x", streamKind: "command_output" });
    const timer = timers.findLast((t) => t.ms === TOOL_OUTPUT_BATCH_MS);
    deliverRefusal("authentication");
    expect(timer?.cleared).toBe(true);
    expect(client.actions).toBe(actionsRef);
    client.actions.close();
  });

  it("wakes subscribeCards on consecutive card batches even when no listener calls getSnapshot synchronously (cardsShared === false)", () => {
    const { client, timers, deliver } = setup({ raf: false });
    const subId = client.getSnapshot().state.cardsSubId;
    const cardWakes = vi.fn();
    client.subscribeCards(cardWakes);

    // Batch 1: cards cloned (C0 -> C1), cardsShared becomes false; cardWakes does NOT call getSnapshot().
    deliver({ type: "card_changed", subId, card: { id: "c1", title: "First", updatedAt: "2026-12-13T00:00:01Z" } as never });
    for (const t of [...timers]) {
      if (!t.cleared) {
        t.cleared = true;
        t.run();
      }
    }
    expect(cardWakes).toHaveBeenCalledTimes(1);

    // Batch 2: cardsShared is still false, so stageCardWrite mutates C1 in place; subscribeCards MUST still wake!
    deliver({ type: "card_changed", subId, card: { id: "c1", title: "Second", updatedAt: "2026-12-13T00:00:02Z" } as never });
    for (const t of [...timers]) {
      if (!t.cleared) {
        t.cleared = true;
        t.run();
      }
    }
    expect(cardWakes).toHaveBeenCalledTimes(2);
    expect(client.getSnapshot().state.cards["c1"]?.title).toBe("Second");
  });

  it("wakes the listeners once when a tool output batch comes due while a frame is already asked for", () => {
    const { client, sent, timers, deliver, flushRaf } = setup({ raf: true });
    client.watchThread("t1");
    flushRaf();
    const sub1 = sent.find((f) => f.type === "subscribe_thread" && f.threadId === "t1") as { subId: string };

    const allWakes = vi.fn();
    client.subscribe(allWakes);

    // Queue a toolOutput timer first, then a streaming delta that schedules rAF.
    deliver({ type: "text_append", subId: sub1.subId, threadId: "t1", itemId: "cmd1", offset: 0, text: "out", streamKind: "command_output" });
    deliver({ type: "text_append", subId: sub1.subId, threadId: "t1", itemId: "m1", offset: 0, text: "hi" });
    const toolTimer = timers.findLast((t) => t.ms === TOOL_OUTPUT_BATCH_MS && !t.cleared);
    expect(toolTimer).toBeDefined();

    // The batch comes due while a frame is already asked for: it joins that frame.
    toolTimer!.cleared = true;
    toolTimer!.run();
    expect(allWakes).toHaveBeenCalledTimes(0);

    // One wake delivers both drafts, and nothing is left to wake the listeners again.
    flushRaf();
    expect(allWakes).toHaveBeenCalledTimes(1);
    for (const t of timers.filter((timer) => timer.ms === TOOL_OUTPUT_BATCH_MS && !timer.cleared)) t.run();
    flushRaf();
    expect(allWakes).toHaveBeenCalledTimes(1);
  });

  it("ignores identical same-cardSeq card_changed refreshes without notifying subscribers or replacing state.cards", () => {
    const { client, timers, deliver } = setup();
    const subId = client.getSnapshot().state.cardsSubId;
    const allWakes = vi.fn();
    const cardWakes = vi.fn();
    client.subscribe(allWakes);
    client.subscribeCards(cardWakes);

    const flushTimers = () => {
      for (const t of [...timers]) {
        if (!t.cleared) {
          t.cleared = true;
          t.run();
        }
      }
    };

    const waitingCard = (): ThreadCard =>
      ({
        ...card("t1"),
        cardSeq: 7,
        status: "idle",
        activeBackgroundProcesses: [
          {
            processId: "proc-1",
            label: "Watch ci:full 49099445368 (6deac2c68d7d) to completion",
            mode: "command",
            startedAt: "2026-12-13T10:00:00.000Z",
          },
        ],
      }) as unknown as ThreadCard;

    deliver({ type: "card_changed", subId, card: waitingCard() });
    flushTimers();
    expect(allWakes).toHaveBeenCalledTimes(1);
    expect(cardWakes).toHaveBeenCalledTimes(1);
    const cardsBefore = client.getSnapshot().state.cards;

    allWakes.mockClear();
    cardWakes.mockClear();

    // Repeated identical JSON-cloned same-cardSeq refreshes must be complete no-ops.
    for (let i = 0; i < 3; i += 1) {
      deliver({ type: "card_changed", subId, card: waitingCard() });
      flushTimers();
    }
    expect(allWakes).not.toHaveBeenCalled();
    expect(cardWakes).not.toHaveBeenCalled();
    expect(client.getSnapshot().state.cards).toBe(cardsBefore);

    // Genuine change at the same cardSeq (process finished) notifies immediately.
    deliver({ type: "card_changed", subId, card: { ...waitingCard(), activeBackgroundProcesses: [] } as unknown as ThreadCard });
    flushTimers();
    expect(allWakes).toHaveBeenCalledTimes(1);
    expect(cardWakes).toHaveBeenCalledTimes(1);
    expect(client.getSnapshot().state.cards["t1"]?.activeBackgroundProcesses).toEqual([]);
  });
});

describe("project card paging", () => {
  it("requests a bounded bootstrap and does not treat omitted cards as cursor deltas", async () => {
    const { client, sent, deliver } = setup();
    expect(sent[0]).toMatchObject({ type: "subscribe_cards", projectPage: { kind: "initial" } });
    const cursor = { epoch: "initial", cardSeq: 1000 };
    const page = { projectId: "alpha", totalCount: 1000, remaining: 990, before: "after-ten" };
    const bootstrap = { subId: "cards-1" };
    for (let i = 0; i < 10; i++) deliver({ ...bootstrap, type: "card_changed", card: card(String(i)) });
    deliver({ ...bootstrap, type: "card_page", pages: [page] });
    deliver({ ...bootstrap, type: "cards_caught_up", cursor });
    const pager = client.projectPages;
    const first = pager.next(page);
    const duplicate = pager.next(page);
    const reads = sent.filter(f => f.type === "subscribe_cards");
    expect(reads).toHaveLength(2);
    expect(reads[1]).toMatchObject({ after: null, projectPage: { kind: "next", before: page.before, projectId: "alpha" } });
    const subId = reads[1]!.subId;
    for (let i = 10; i < 30; i++) deliver({ subId, type: "card_changed", card: card(String(i)) });
    deliver({ ...bootstrap, type: "card_removed", threadId: "22", cardSeq: 1001 });
    deliver({ ...bootstrap, type: "card_changed", card: { ...card("23"), title: "promoted", cardSeq: 1002 } });
    deliver({ subId, type: "card_page", pages: [{ ...page, remaining: 970, before: "after-thirty" }] });
    expect(await Promise.all([first, duplicate])).toEqual([true, true]);
    const state = client.getSnapshot().state;
    expect(Object.keys(state.cards)).toHaveLength(29);
    expect(state.cards["22"]).toBeUndefined();
    expect(state.cards["23"]?.title).toBe("promoted");
    expect(state.cardCursor).toEqual(cursor);
    expect(pager.getSnapshot()[0]?.remaining).toBe(970);
    expect(sent).toContainEqual({ type: "unsubscribe", subId });
  });
});

describe("project card coverage", () => {
  const scope = { projectId: "a", remaining: 990, totalCount: 1000, before: "a-10" };
  const cursor = { epoch: "e", cardSeq: 1000 };
  const subscribed = () => {
    const kit = setup();
    const { deliver } = kit;
    deliver({ type: "card_changed", subId: "cards-1", card: card("recent") });
    deliver({ type: "card_page", subId: "cards-1", pages: [scope] });
    deliver({ type: "cards_caught_up", subId: "cards-1", cursor });
    return kit;
  };

  it("discards a previous socket's in-flight read and resumes cursorless on downgrade", async () => {
    const { client, sent, deliver, transition } = subscribed();
    const read = client.projectPages.next(scope);
    const old = sent.filter(f => f.type === "subscribe_cards").at(-1)!;
    transition("closed");
    transition("open");
    expect(await read).toBe(false);
    const { subId, after } = sent.filter(f => f.type === "subscribe_cards").at(-1)!;
    expect(after).toBeNull();
    deliver({ type: "card_changed", subId: old.subId, card: card("lost") });
    deliver({ type: "card_page", subId: old.subId, pages: [scope] });
    deliver({ type: "card_changed", subId, card: card("legacy") });
    deliver({ type: "cards_caught_up", subId, cursor });
    expect(Object.keys(client.getSnapshot().state.cards)).toEqual(["legacy"]);
    expect(client.projectPages.partial).toBe(false);
    const count = sent.length;
    expect(await client.projectPages.next(scope)).toBe(false);
    await client.projectPages.search("legacy");
    expect(sent).toHaveLength(count);
  });

  it("retries the same boundary on refusal and restarts from null on sort changes", async () => {
    const { client, sent, deliver } = subscribed();
    const pager = client.projectPages;
    const first = pager.next(scope);
    const last = () => sent.filter(f => f.type === "subscribe_cards").at(-1)!;
    const attempted = last();
    deliver({ type: "error", subId: attempted.subId, code: "busy", message: "Try again" });
    expect(await first).toBe(false);
    expect(pager.getSnapshot()[0]).toMatchObject({ failed: true, loading: false, before: scope.before });
    const retry = pager.next(scope);
    expect(last().projectPage).toEqual(attempted.projectPage);
    deliver({ type: "card_page", subId: last().subId, pages: [{ ...scope, before: "a-30", remaining: 970 }] });
    expect(await retry).toBe(true);
    const restart = pager.next(scope, "created_at");
    expect(last().projectPage).toMatchObject({ before: null, sort: "created_at" });
    deliver({ type: "card_page", subId: last().subId, pages: [{ ...scope, before: "created-20", remaining: 980 }] });
    expect(await restart).toBe(true);
    expect(pager.getSnapshot()[0]).toMatchObject({ sort: "created_at", before: "created-20", failed: false });
  });

  it("hydrates a search and scoped selection without consuming browse rows or crossing machines", async () => {
    const { client, sent, deliver } = subscribed();
    const pager = client.projectPages;
    const previous = pager.getSnapshot();
    const search = pager.search("needle");
    const last = () => sent.filter(f => f.type === "subscribe_cards").at(-1)!;
    expect(last().projectPage).toMatchObject({ kind: "search", query: "needle" });
    deliver({ type: "card_changed", subId: last().subId, card: card("needle") });
    deliver({ type: "card_page", subId: last().subId, pages: [] });
    expect(await search).toBe(true);
    const machine = { nodeId: "other", name: "Other" };
    const remote = ':remote:["other","needle"]';
    const selection = client.lookupProjectCards([remote, "needle"]);
    expect(last().projectPage).toEqual({ kind: "lookup", nodeId: "other", threadIds: ["needle"] });
    deliver({ type: "card_changed", subId: last().subId, card: { ...card("needle"), machine } });
    deliver({ type: "card_page", subId: last().subId, pages: [] });
    expect(await selection).toBe(true);
    expect(client.getSnapshot().state.cards[remote]?.machine).toEqual(machine);
    expect(client.getSnapshot().state.cards.needle?.machine).toBeUndefined();
    expect(pager.getSnapshot()).toBe(previous);
  });
});

it("narrows title hits before the host cap even for a remote project with the same id", async () => {
  const { client, sent, deliver } = setup();
  const scope = { projectId: "atlas", nodeId: "peer" };
  deliver({ type: "card_page", subId: "cards-1", pages: [{ ...scope, before: "10", remaining: 90, totalCount: 100 }] });
  deliver({ type: "cards_caught_up", subId: "cards-1", cursor: { epoch: "epoch", cardSeq: 100 } });
  const request = client.projectPages.search("release", [scope]);
  const read = sent.filter(frame => frame.type === "subscribe_cards").at(-1)!;
  expect(read.projectPage).toEqual({ kind: "search", query: "release", scopes: [scope] });
  deliver({ type: "card_page", subId: read.subId, pages: [] });
  expect(await request).toBe(true);
});

it("offers the last short-title hit without advancing project coverage", async () => {
  const { client, sent, deliver } = setup();
  const page = { projectId: "atlas", before: "10", remaining: 100, totalCount: 110 };
  deliver({ type: "card_page", subId: "cards-1", pages: [page] });
  deliver({ type: "cards_caught_up", subId: "cards-1", cursor: { epoch: "epoch", cardSeq: 110 } });
  const pager = client.projectPages;
  const browse = pager.getSnapshot();
  const last = () => sent.filter(frame => frame.type === "subscribe_cards").at(-1)!;
  const first = pager.search("xy");
  deliver({ type: "card_page", subId: last().subId, pages: [{ projectId: null, before: "xy20", remaining: 1, totalCount: 21 }] });
  expect(await first).toBe(true);
  expect(pager.getSearchSnapshot()?.remaining).toBe(1);
  const more = pager.moreSearchResults();
  expect(last().projectPage).toMatchObject({ kind: "search", query: "xy", before: "xy20" });
  deliver({ type: "card_changed", subId: last().subId, card: card("xy21") });
  deliver({ type: "card_page", subId: last().subId, pages: [] });
  expect(await more).toBe(true);
  expect(client.getSnapshot().state.cards.xy21).toBeDefined();
  expect(pager.getSearchSnapshot()).toBeNull();
  expect(pager.getSnapshot()).toBe(browse);
});

describe("pooled outbox", () => {
  const machine = { nodeId: "hub", name: "Hub" };
  const expectedPoolOwner = {
    clusterId: "0531f674-e63c-46ca-97ec-c80bbde81c3a", nodeId: "hub",
    generation: "9007199254740993", rosterRevision: "3",
  };
  const owner = { ...expectedPoolOwner, v: 1, phase: "ready", roster: { "origin/goat": "goat-2" } };
  const target = { botId: "goat-2", threadId: "t", machine, expectedPoolOwner };
  function connected() {
    const { client, sent, deliver } = setup();
    const subId = sent.find((f) => f.type === "subscribe_host_status")!.subId;
    deliver({ type: "cards_caught_up", subId: "cards-1", cursor: { epoch: "e", cardSeq: 1 } });
    const status = (poolOwner: unknown, local = false) => deliver({
      type: "host_status", subId, poolOwner, ...(local ? {} : { poolMain: { nodeId: "hub", botId: "goat-2" } }),
    });
    return { client, status, deliver, sends: () => sent.filter((f) => f.type === "send_input") };
  }

  it("only pins a ready remote Hub owner for a mapped bot", () => {
    const { client, status } = connected();
    const read = () => client.remoteBotOwner("hub", "goat-2");
    expect(read()).toBeNull();
    status(owner);
    expect(read()).toEqual(expectedPoolOwner);
    expect(client.remoteBotOwner("other", "goat-2")).toBeNull();
    expect(client.remoteBotOwner("hub", "unmapped")).toBeNull();
    status({ ...owner, phase: "pending" });
    expect(read()).toBeNull();
    status(owner, true);
    expect(read()).toBeNull();
    client.close();
  });

  it("waits for live owner status, preserves scope and refuses an old retry after A → B → A", () => {
    const { client, status, sends, deliver } = connected();
    const entry = client.sendMessage(target, "hello", "followup");
    expect(sends()).toHaveLength(0);
    status(owner);
    expect(sends()).toMatchObject([{ threadId: "t", machine, expectedPoolOwner }]);
    expect(client.resolveTarget({ botId: "goat-2", machine, expectedPoolOwner })).toBeNull();
    deliver({ type: "command_result", reqId: sends()[0]!.reqId, ok: false, error: { message: "offline" } });
    expect(client.getSnapshot().outbox[0]?.status).toBe("failed");
    status({ ...owner, nodeId: "b", generation: "9007199254740994" }, true);
    status({ ...owner, generation: "9007199254740995" });
    client.resend(entry.clientRequestId);
    expect(sends()).toHaveLength(1);
    expect(client.getSnapshot().outbox[0]).toMatchObject({
      status: "failed", error: expect.stringContaining("Hub"), target: { expectedPoolOwner },
    });
  });

  it.each([
    { v: 2 }, { phase: "unknown" }, { phase: "preparing" }, { phase: "unavailable" },
    { rosterRevision: "4" }, { rosterRevision: 3 }, { nodeId: "other" }, { clusterId: "other" },
    { roster: {} }, { roster: { "origin/goat": "other" } },
  ])("refuses stale or unreadable status %j without blocking ordinary sends", (patch) => {
    const { client, status, sends } = connected();
    status({ ...owner, ...patch });
    client.sendMessage(target, "stale", "followup");
    client.sendMessage({ threadId: "other" }, "ordinary", "followup");
    expect(sends()).toMatchObject([{ threadId: "other" }]);
  });

  it("never lets a missing machine redirect a remote send to the local chat", () => {
    const { client, status, sends } = connected();
    status(owner);
    const local = { botId: "goat-2", threadId: "t", expectedPoolOwner };
    client.sendMessage(local, "wrong", "followup");
    client.sendMessage({ threadId: "t", botId: "goat-2", machine }, "missing", "followup");
    expect(sends()).toHaveLength(0);
    status(owner, true);
    client.sendMessage(local, "right", "followup");
    expect(sends()).toMatchObject([{ threadId: "t", expectedPoolOwner }]);
    expect(sends()[0]).not.toHaveProperty("machine");
  });

  it("does not route a send to a machine outside its owner scope", () => {
    const { client, status, sends } = connected();
    status(owner);
    client.sendMessage({ ...target, machine: { ...machine, nodeId: "wrong" } }, "wrong", "followup");
    expect(sends()).toHaveLength(0);
  });
});

it("isolates terminal program and size snapshots by active subscription and clears old state", () => {
  const { client, sent, deliver } = setup();
  const stop = client.watchTerminal("t1", { cols: 80, rows: 24 }, () => {});
  const watch = sent.find((frame) => frame.type === "subscribe_terminal");
  if (!watch) throw new Error("missing terminal watch");
  const { subId, terminalId } = watch;
  const status = { type: "terminal_status", subId, terminalId, status: "running", live: true };
  const programState = { state: "blocked", blockedKind: "question", revision: 5, title: "Confirm" };
  deliver({ ...status, programState });
  deliver({ type: "terminal_resized", subId, terminalId, cols: 80, rows: 24, leads: false });
  deliver({ ...status, terminalId: "t2" });
  expect(client.terminalSnapshot(subId)).toEqual({ programState, leads: false });
  deliver(status);
  expect(client.terminalSnapshot(subId)).toEqual({ leads: false });
  deliver({ type: "terminal_exited", subId, terminalId, reason: "core_disconnected" });
  expect(client.terminalSnapshot(subId)).toBeUndefined();
  stop();
  deliver({ ...status, programState });
  expect(client.terminalSnapshot(subId)).toBeUndefined();
});

it("ignores output after an attach's end and keeps the restarted shell's, whatever its numbers", () => {
  const { client, sent, deliver } = setup();
  const received: unknown[] = [];
  client.watchTerminal("t1", { cols: 80, rows: 24 }, (frame) => received.push(frame));
  const watch = sent.find((frame) => frame.type === "subscribe_terminal");
  if (!watch) throw new Error("missing terminal watch");
  const { subId, terminalId } = watch;
  const output = (epoch: number, seq: number) => deliver({ type: "terminal_output", subId, terminalId, cursor: { epoch, position: seq }, data: String(seq), seq });
  output(1, 3);
  deliver({ type: "terminal_exited", subId, terminalId, reason: "signaled", finalSeq: 4 });
  output(1, 5);
  expect(received).toHaveLength(2);
  output(2, 1);
  output(2, 9);
  expect(received).toHaveLength(4);
});

describe("a steady card feed", () => {
  const cursor = (cardSeq: number) => ({ epoch: "e", cardSeq });
  const cached = (stored: unknown = null) => {
    const saves: unknown[] = [];
    const lazy: Array<() => unknown> = [];
    const cache = {
      load: () => stored,
      save: (snapshot: unknown) => { saves.push(snapshot); },
      saveLazily: (build: () => unknown) => { lazy.push(build); },
      flush: vi.fn(),
      clear: vi.fn(),
      setRefusal: () => {},
    };
    return { ...setup({ cache: cache as never }), cache, saves, lazy };
  };

  it("wakes card watchers with the changed ids, never with everything, once caught up", () => {
    const { client, platform, deliver } = setup();
    const run = () => { for (const [task] of platform.queueMicrotask.mock.calls.splice(0)) task(); };
    deliver({ type: "card_changed", subId: "cards-1", card: card("t1") });
    deliver({ type: "cards_caught_up", subId: "cards-1", cursor: cursor(1) });
    const wakes: Array<{ all: boolean; ids: string[] }> = [];
    client.watchCards((changes) => wakes.push({ all: changes.all, ids: [...changes.ids] }), { intervalMs: 0 });
    run();
    expect(wakes).toEqual([{ all: true, ids: [] }]);
    wakes.length = 0;
    for (let n = 2; n < 12; n++) {
      deliver({ type: "card_changed", subId: "cards-1", card: { ...card("t1"), title: "v" + n, cardSeq: n } });
      deliver({ type: "cards_caught_up", subId: "cards-1", cursor: cursor(n), delta: true });
      client.getSnapshot();
      run();
    }
    expect(wakes.length).toBeGreaterThan(0);
    expect(wakes.filter((wake) => wake.all)).toEqual([]);
    expect(wakes.every((wake) => wake.ids.length === 1 && wake.ids[0] === "t1")).toBe(true);
  });

  it("saves the first full sync at once and later flushes lazily, only from a settled state", () => {
    const { deliver, saves, lazy } = cached();
    deliver({ type: "card_changed", subId: "cards-1", card: card("t1") });
    deliver({ type: "cards_caught_up", subId: "cards-1", cursor: cursor(1) });
    expect(saves).toHaveLength(1);
    for (let n = 2; n < 102; n++) {
      deliver({ type: "card_changed", subId: "cards-1", card: { ...card("t1"), title: "v" + n, cardSeq: n } });
      deliver({ type: "cards_caught_up", subId: "cards-1", cursor: cursor(n) });
    }
    expect(saves).toHaveLength(1);
    const build = lazy.at(-1)!;
    expect(build()).toMatchObject({ cards: { t1: { title: "v101" } } });
    // A reset empties the cards until the host has sent them again: the stored copy must stay.
    deliver({ type: "cards_reset", subId: "cards-1", reason: "epoch_changed", epoch: "e2" });
    expect(build()).toBeNull();
    deliver({ type: "card_changed", subId: "cards-1", card: card("t2") });
    deliver({ type: "cards_caught_up", subId: "cards-1", cursor: { epoch: "e2", cardSeq: 1 } });
    expect(build()).toMatchObject({ cards: { t2: { id: "t2" } } });
  });

  it("stores nothing partial when a thread catches up during a card reset, and one failed view stops no save", () => {
    const { client, deliver, saves, lazy } = cached();
    deliver({ type: "card_changed", subId: "cards-1", card: card("t1") });
    deliver({ type: "cards_caught_up", subId: "cards-1", cursor: cursor(1) });
    client.watchThread("t1");
    const subId = client.getSnapshot().state.threads["t1"]!.subId!;
    saves.length = 0;
    deliver({ type: "cards_reset", subId: "cards-1", reason: "epoch_changed", epoch: "e2" });
    deliver({ type: "thread_caught_up", subId, threadId: "t1", cursor: { epoch: "s", seq: 0 } } as never);
    expect(saves).toEqual([]);
    deliver({ type: "card_changed", subId: "cards-1", card: card("t1") });
    deliver({ type: "cards_caught_up", subId: "cards-1", cursor: { epoch: "e2", cardSeq: 1 } });
    client.watchThread("t2");
    deliver({ type: "card_changed", subId: "cards-1", card: { ...card("t1"), cardSeq: 2 } });
    deliver({ type: "cards_caught_up", subId: "cards-1", cursor: { epoch: "e2", cardSeq: 2 } });
    expect(lazy.at(-1)!(), "a view still replaying").toBeNull();
    const view = client.getSnapshot().state.threads["t2"]!;
    deliver({ type: "error", subId: view.subId!, code: "thread_not_found", message: "gone" } as never);
    expect(client.getSnapshot().state.threads["t2"]!.subscriptionError).toBeTruthy();
    expect(lazy.at(-1)!()).toMatchObject({ cards: { t1: { id: "t1" } } });
  });

  it("saves on a cold start before the first sync: the cards from the cache are whole", () => {
    const { client, deliver, saves } = cached({ cards: { t1: card("t1") }, bots: {}, lines: {} });
    client.watchThread("t1");
    const subId = client.getSnapshot().state.threads["t1"]!.subId!;
    deliver({ type: "thread_caught_up", subId, threadId: "t1", cursor: { epoch: "s", seq: 0 } } as never);
    expect(client.getSnapshot().state.cardsCaughtUp).toBe(false);
    expect(saves.at(-1)).toMatchObject({ cards: { t1: { id: "t1" } } });
  });

  it("flushes a waiting save when the client closes and writes nothing for a refused device", () => {
    const { client, deliver, deliverRefusal, cache, lazy } = cached();
    deliver({ type: "card_changed", subId: "cards-1", card: card("t1") });
    deliver({ type: "cards_caught_up", subId: "cards-1", cursor: cursor(1) });
    deliver({ type: "card_changed", subId: "cards-1", card: { ...card("t1"), cardSeq: 2 } });
    deliver({ type: "cards_caught_up", subId: "cards-1", cursor: cursor(2) });
    expect(lazy).toHaveLength(1);
    deliverRefusal("authentication");
    expect(lazy[0]!()).toBeNull();
    client.close();
    expect(cache.flush).toHaveBeenCalled();
  });
});

describe("closed transcripts given back", () => {
  const close = (client: HostClientCore, id: string) => client.watchThread(id)();
  const kept = (client: HostClientCore) => Object.keys(client.getSnapshot().state.threads).sort();

  it("drops the oldest closed threads past keep, never one a view shows", () => {
    const { client } = setup();
    for (const id of ["a", "b", "c", "d"]) close(client, id);
    const stop = client.watchThread("a");
    client.evictClosedThreads(2);
    expect(kept(client)).toEqual(["a", "c", "d"]);
    client.evictClosedThreads(2);
    expect(kept(client)).toEqual(["a", "c", "d"]);
    client.evictClosedThreads(0);
    expect(kept(client)).toEqual(["a"]);
    // A dropped thread opens again from nothing, and an evicted one no longer counts against the closed ones.
    const again = client.watchThread("c");
    expect(client.getSnapshot().state.threads.c).toMatchObject({ caughtUp: false, lines: [] });
    again();
    stop();
    expect(kept(client)).toEqual(["a", "c"]);
  });

  it("keeps them while the host is away, since it could not send them again", () => {
    const { client, transition } = setup();
    close(client, "a");
    transition("closed");
    client.evictClosedThreads(0);
    expect(kept(client)).toEqual(["a"]);
  });

  it("leaves a thread with loaded history until that history is released, which is when its reader's place is settled", () => {
    const { client } = setup();
    for (const id of ["scrolled", "b"]) close(client, id);
    const threads = client.getSnapshot().state.threads as Record<string, unknown>;
    threads.scrolled = { ...client.getSnapshot().state.threads.scrolled, loadedOlder: true };
    client.evictClosedThreads(0);
    expect(kept(client)).toEqual(["scrolled"]);
    expect(client.releaseOlderLines("scrolled")).toBe("released");
    client.evictClosedThreads(0);
    expect(kept(client)).toEqual([]);
  });

  it("says whether older lines went, wait for a page, or were never loaded", () => {
    const { client } = setup();
    client.watchThread("t");
    expect(client.releaseOlderLines("t")).toBe("none");
    expect(client.releaseOlderLines("missing")).toBe("none");
    // Views are plain state here: a reader who loaded a page, then one whose next page is still on its way.
    const threads = client.getSnapshot().state.threads as Record<string, unknown>;
    threads.t = { ...client.getSnapshot().state.threads.t, pageReqId: "p" };
    expect(client.releaseOlderLines("t")).toBe("loading");
    threads.t = { ...client.getSnapshot().state.threads.t, loadedOlder: true };
    expect(client.releaseOlderLines("t")).toBe("loading");
    threads.t = { ...client.getSnapshot().state.threads.t, pageReqId: null };
    expect(client.releaseOlderLines("t")).toBe("released");
    expect(client.getSnapshot().state.threads.t?.loadedOlder).toBe(false);
    expect(client.releaseOlderLines("t")).toBe("none");
  });
});
